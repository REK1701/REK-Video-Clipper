//! How busy each graphics card is, for the meter in the window's top bar.
//!
//! On Windows the cards come from DXGI (name, vendor, dedicated memory, and the LUID that names a
//! card in the performance counters) and the load from the same performance counters Task Manager
//! reads (`GPU Engine` utilization and `GPU Adapter Memory`), which cover every vendor. Elsewhere
//! no card is reported and the meter is left out. A [`Monitor`] samples on a thread of its own, so
//! the interface only ever reads the latest numbers.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

/// A hardware graphics card (the software "Basic Render Driver" is left out).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Adapter {
    pub name: String,
    pub vendor_id: u32,
    pub device_id: u32,
    /// Dedicated video memory.
    pub vram_mb: u64,
    /// Monitors connected to this card.
    pub outputs: u32,
    luid_low: u32,
    luid_high: i32,
}

/// How much one card is being used.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Load {
    /// 0 to 100: the busiest kind of work (3D, compute, copy, video) of all programs together.
    pub utilization: f32,
    /// Dedicated memory in use, by all programs.
    pub vram_used_mb: u32,
    /// The part of `utilization` that is this program's own (the same kind of work, 0 to 100).
    pub app_utilization: f32,
}

/// The cards of this computer, found once.
pub fn adapters() -> &'static [Adapter] {
    static ALL: OnceLock<Vec<Adapter>> = OnceLock::new();
    ALL.get_or_init(imp::enumerate)
}

/// The names of the cards that have a monitor connected, the one with the most monitors first (the
/// window is best drawn on one of them: a card without a monitor has to copy each picture across).
pub fn display_adapters() -> Vec<String> {
    let mut cards: Vec<&Adapter> = adapters().iter().filter(|a| a.outputs > 0).collect();
    cards.sort_by_key(|a| std::cmp::Reverse(a.outputs));
    cards.into_iter().map(|a| a.name.clone()).collect()
}

/// Samples [`adapters`]' load about once a second until it is dropped.
pub struct Monitor {
    latest: Arc<Mutex<Vec<Load>>>,
    stop: Arc<AtomicBool>,
}

impl Monitor {
    pub fn start() -> Self {
        let latest = Arc::new(Mutex::new(vec![Load::default(); adapters().len()]));
        let stop = Arc::new(AtomicBool::new(false));
        if !adapters().is_empty() {
            let (slot, flag) = (latest.clone(), stop.clone());
            let spawned = std::thread::Builder::new().name("rek-gpu-meter".into()).spawn(move || {
                while !flag.load(Ordering::Relaxed) {
                    // a failure in one sample leaves the last numbers up
                    let sample = std::panic::catch_unwind(|| imp::sample(adapters())).ok().flatten();
                    if let Some(loads) = sample {
                        *slot.lock().unwrap_or_else(PoisonError::into_inner) = loads;
                    }
                    for _ in 0..8 {
                        if flag.load(Ordering::Relaxed) {
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(100));
                    }
                }
            });
            // no thread: the meter stays at nothing
            drop(spawned);
        }
        Self { latest, stop }
    }

    /// The last load of each card, in the order of [`adapters`].
    pub fn latest(&self) -> Vec<Load> {
        self.latest.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// The load of each card from the counters' instances: `(instance name, value)` for the engines'
/// utilization and for the memory in use. A card's instances carry its LUID in their names.
fn load_of(adapter: &Adapter, engines: &[(String, f64)], memory: &[(String, f64)], vram_bytes_known: bool, own_pid: u32) -> Load {
    let tag = format!("luid_0x{:08x}_0x{:08x}", adapter.luid_high as u32, adapter.luid_low);
    let of_card = |name: &&(String, f64)| name.0.to_ascii_lowercase().contains(&tag);
    let used: f64 = memory.iter().filter(of_card).map(|(_, v)| *v).sum();
    // each kind of engine summed over the programs, then the busiest kind (what Task Manager shows)
    let mut per_kind: Vec<(String, f64)> = Vec::new();
    for (name, value) in engines.iter().filter(of_card) {
        let lower = name.to_ascii_lowercase();
        let kind = lower.split("engtype_").nth(1).unwrap_or("other").to_string();
        match per_kind.iter_mut().find(|(k, _)| *k == kind) {
            Some((_, sum)) => *sum += *value,
            None => per_kind.push((kind, *value)),
        }
    }
    let utilization = per_kind.iter().map(|(_, v)| *v).fold(0.0_f64, f64::max).clamp(0.0, 100.0);
    // this program's own work on the card: the same sum, over its instances only (`pid_<n>_`)
    let own = format!("pid_{own_pid}_");
    let mut own_kinds: Vec<(String, f64)> = Vec::new();
    for (name, value) in engines.iter().filter(of_card).filter(|(n, _)| n.to_ascii_lowercase().contains(&own)) {
        let lower = name.to_ascii_lowercase();
        let kind = lower.split("engtype_").nth(1).unwrap_or("other").to_string();
        match own_kinds.iter_mut().find(|(k, _)| *k == kind) {
            Some((_, sum)) => *sum += *value,
            None => own_kinds.push((kind, *value)),
        }
    }
    let app_utilization = own_kinds.iter().map(|(_, v)| *v).fold(0.0_f64, f64::max).clamp(0.0, utilization);
    let used_mb = if vram_bytes_known { (used / (1024.0 * 1024.0)).clamp(0.0, f64::from(u32::MAX)) as u32 } else { 0 };
    Load { utilization: utilization as f32, vram_used_mb: used_mb, app_utilization: app_utilization as f32 }
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
mod imp {
    use super::{Adapter, Load, load_of};
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1};
    use windows::Win32::System::Performance::{
        PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA, PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData,
        PdhGetFormattedCounterArrayW, PdhOpenQueryW,
    };
    use windows::core::PCWSTR;

    /// Most cards one computer is taken to have.
    const MAX_ADAPTERS: u32 = 16;
    /// Most monitors counted on one card.
    const MAX_OUTPUTS: u32 = 16;

    pub fn enumerate() -> Vec<Adapter> {
        // SAFETY: plain DXGI factory creation, no arguments; the result is checked.
        let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else { return Vec::new() };
        let mut out = Vec::new();
        for i in 0..MAX_ADAPTERS {
            // SAFETY: `EnumAdapters1` only reads the factory; an index past the last card is an error.
            let Ok(adapter) = (unsafe { factory.EnumAdapters1(i) }) else { break };
            // SAFETY: `GetDesc1` fills a description by value.
            let Ok(desc) = (unsafe { adapter.GetDesc1() }) else { continue };
            if desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 {
                continue;
            }
            let len = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
            let name = String::from_utf16_lossy(desc.Description.get(..len).unwrap_or_default()).trim().to_string();
            // SAFETY: `EnumOutputs` only reads the adapter; past the last monitor it is an error.
            let outputs = (0..MAX_OUTPUTS).take_while(|&k| unsafe { adapter.EnumOutputs(k) }.is_ok()).count() as u32;
            out.push(Adapter {
                name,
                vendor_id: desc.VendorId,
                device_id: desc.DeviceId,
                vram_mb: (desc.DedicatedVideoMemory as u64) / (1024 * 1024),
                outputs,
                luid_low: desc.AdapterLuid.LowPart,
                luid_high: desc.AdapterLuid.HighPart,
            });
        }
        out
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Every instance of a wildcard counter as `(instance name, value)`.
    ///
    /// # Safety
    /// `counter` must belong to a query that has collected data and is still open.
    unsafe fn read_array(counter: PDH_HCOUNTER) -> Vec<(String, f64)> {
        let (mut size, mut count) = (0u32, 0u32);
        // SAFETY: the first call only asks how much room is needed (no buffer).
        let rc = unsafe { PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, None) };
        if rc != PDH_MORE_DATA || size == 0 || size > 64 * 1024 * 1024 {
            return Vec::new();
        }
        // u64 elements keep the buffer aligned for the item structs
        let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
        let items = buffer.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        // SAFETY: `buffer` has at least `size` bytes, as the first call asked for.
        if unsafe { PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut count, Some(items)) } != 0 {
            return Vec::new();
        }
        // SAFETY: the call wrote `count` items at the start of `buffer`, whose strings point into it.
        let items = unsafe { std::slice::from_raw_parts(items, count as usize) };
        items
            .iter()
            .filter(|item| item.FmtValue.CStatus == 0 || item.FmtValue.CStatus == 1)
            // SAFETY: the value was asked for as a double, and its status says it is valid.
            .map(|item| (unsafe { item.szName.to_string() }.unwrap_or_default(), unsafe { item.FmtValue.Anonymous.doubleValue }))
            .collect()
    }

    pub fn sample(adapters: &[Adapter]) -> Option<Vec<Load>> {
        let mut query = PDH_HQUERY::default();
        // SAFETY: opens a query on this machine's counters; the handle is closed below.
        if unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) } != 0 {
            return None;
        }
        let (mut memory_counter, mut engine_counter) = (PDH_HCOUNTER::default(), PDH_HCOUNTER::default());
        let (memory_path, engine_path) = (wide(r"\GPU Adapter Memory(*)\Dedicated Usage"), wide(r"\GPU Engine(*)\Utilization Percentage"));
        // SAFETY: `query` is open, the paths are NUL-ended and outlive the calls.
        let memory_ok = unsafe { PdhAddEnglishCounterW(query, PCWSTR(memory_path.as_ptr()), 0, &mut memory_counter) } == 0;
        // SAFETY: as above.
        let engine_ok = unsafe { PdhAddEnglishCounterW(query, PCWSTR(engine_path.as_ptr()), 0, &mut engine_counter) } == 0;
        if !memory_ok && !engine_ok {
            // SAFETY: `query` is open and nothing uses it after this.
            unsafe { PdhCloseQuery(query) };
            return None;
        }
        // utilization is a rate: it needs two readings a moment apart
        // SAFETY: `query` is open.
        unsafe { PdhCollectQueryData(query) };
        std::thread::sleep(std::time::Duration::from_millis(250));
        // SAFETY: `query` is open.
        unsafe { PdhCollectQueryData(query) };
        // SAFETY: both counters belong to `query`, which has collected data and is still open.
        let memory = if memory_ok { unsafe { read_array(memory_counter) } } else { Vec::new() };
        // SAFETY: as above.
        let engines = if engine_ok { unsafe { read_array(engine_counter) } } else { Vec::new() };
        // SAFETY: `query` is open and nothing uses it after this.
        unsafe { PdhCloseQuery(query) };
        let own = std::process::id();
        Some(adapters.iter().map(|a| load_of(a, &engines, &memory, memory_ok, own)).collect())
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use super::{Adapter, Load};

    pub fn enumerate() -> Vec<Adapter> {
        Vec::new()
    }

    pub fn sample(_adapters: &[Adapter]) -> Option<Vec<Load>> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn adapter(low: u32) -> Adapter {
        Adapter { name: format!("Card {low}"), vendor_id: 0x10de, device_id: 1, vram_mb: 8192, outputs: 1, luid_low: low, luid_high: 0 }
    }

    #[test]
    fn a_cards_load_is_its_busiest_kind_of_work_summed_over_programs() {
        let engines = vec![
            ("pid_10_luid_0x00000000_0x0000f0a1_phys_0_eng_0_engtype_3D".to_string(), 30.0),
            ("pid_11_luid_0x00000000_0x0000f0a1_phys_0_eng_0_engtype_3D".to_string(), 25.0),
            ("pid_10_luid_0x00000000_0x0000f0a1_phys_0_eng_3_engtype_Copy".to_string(), 10.0),
            ("pid_10_luid_0x00000000_0x0000f0a2_phys_0_eng_0_engtype_3D".to_string(), 90.0),
        ];
        let memory = vec![
            ("luid_0x00000000_0x0000f0a1_phys_0".to_string(), 2.0 * 1024.0 * 1024.0 * 1024.0),
            ("luid_0x00000000_0x0000f0a2_phys_0".to_string(), 1024.0 * 1024.0 * 1024.0),
        ];
        let first = load_of(&adapter(0xf0a1), &engines, &memory, true, 10);
        assert_eq!((first.utilization, first.vram_used_mb, first.app_utilization), (55.0, 2048, 30.0), "program 10 is 30 of the 55");
        let second = load_of(&adapter(0xf0a2), &engines, &memory, true, 10);
        assert_eq!((second.utilization, second.vram_used_mb, second.app_utilization), (90.0, 1024, 90.0));
        let other = load_of(&adapter(0xf0a1), &engines, &memory, true, 99);
        assert_eq!(other.app_utilization, 0.0, "a program that is not on the card has none");
        let none = load_of(&adapter(0xbeef), &engines, &memory, true, 10);
        assert_eq!(none, Load::default());
    }

    #[test]
    fn load_is_kept_within_bounds() {
        let engines = vec![("luid_0x00000000_0x00000001_engtype_3D".to_string(), 450.0), ("luid_0x00000000_0x00000001_engtype_3D".to_string(), -3.0)];
        assert_eq!(load_of(&adapter(1), &engines, &[], false, 1).utilization, 100.0);
    }

    #[test]
    fn a_monitor_starts_and_stops_on_any_computer() {
        let monitor = Monitor::start();
        assert_eq!(monitor.latest().len(), adapters().len());
        drop(monitor);
    }
}

#[cfg(all(test, target_os = "windows"))]
mod live_tests {
    use super::*;

    /// On a Windows computer with a graphics card: the cards are found and a sample has a value for each.
    /// (`cargo test -p filmcraft-platform -- --ignored --nocapture live_sample`)
    #[test]
    #[ignore = "needs a graphics card and the Windows performance counters"]
    fn live_sample() {
        let cards = adapters();
        println!("{cards:#?}");
        assert!(!cards.is_empty());
        let loads = imp::sample(cards).expect("a sample");
        println!("{loads:#?}");
        assert_eq!(loads.len(), cards.len());
    }
}
