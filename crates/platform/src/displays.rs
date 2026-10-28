//! Where the monitors are, so a saved window position is only restored onto a screen that still exists.
//!
//! A window remembered on a second monitor must not reopen out of sight when that monitor is unplugged or
//! the resolution changed. Only Windows can say today; elsewhere the list is empty and callers fall back to
//! what the windowing layer does (macOS and the Linux compositors keep windows on a screen themselves).
//!
//! Like [`crate::cursor`], this is a single read-only OS call kept here because this is the one crate allowed
//! `unsafe` (AGENTS.md §0.3, ADR 0001). The safe API returns plain data and never fails: an error is an
//! empty list.

/// A monitor's usable area (the screen less the taskbar) on the virtual desktop, in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkArea {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// The work area of every connected monitor, in physical pixels (the primary one first); empty where the
/// operating system cannot say.
#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
pub fn work_areas() -> Vec<WorkArea> {
    use windows::Win32::Foundation::{LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};
    use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext};
    use windows::core::BOOL;

    /// Called once per monitor; `data` is the `Vec` being filled.
    unsafe extern "system" fn each(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        // SAFETY: `data` is the address of the `Vec<(bool, WorkArea)>` that `work_areas` passes and keeps
        // alive until `EnumDisplayMonitors` returns; the callback runs on that same thread.
        let found = unsafe { &mut *(data.0 as *mut Vec<(bool, WorkArea)>) };
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        // SAFETY: `info` is a valid MONITORINFO with `cbSize` set, and `monitor` came from the enumeration.
        if unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
            let r = info.rcWork;
            let primary = info.dwFlags & 1 != 0; // MONITORINFOF_PRIMARY
            found.push((primary, WorkArea { x: r.left, y: r.top, width: r.right - r.left, height: r.bottom - r.top }));
        }
        BOOL(1)
    }

    let mut found: Vec<(bool, WorkArea)> = Vec::new();
    // The process may not be DPI aware yet (the window layer makes it so when it starts): without this the
    // numbers would be scaled. The change is for this thread and for this call only.
    // SAFETY: setting a thread's DPI context has no memory effects; the old value is put back below.
    let before = unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    // SAFETY: `found` outlives the call and `each` only touches it through the pointer passed here.
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut found as *mut _ as isize)) };
    // SAFETY: restores the context the thread had.
    unsafe { SetThreadDpiAwarenessContext(before) };
    found.sort_by_key(|(primary, _)| !*primary);
    found.into_iter().map(|(_, area)| area).filter(|a| a.width > 0 && a.height > 0).collect()
}

#[cfg(not(target_os = "windows"))]
pub fn work_areas() -> Vec<WorkArea> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    #[test]
    fn listing_the_monitors_never_fails() {
        // A machine with a screen reports at least one usable area; one without (or another OS) reports none.
        for area in super::work_areas() {
            assert!(area.width > 0 && area.height > 0);
        }
    }
}
