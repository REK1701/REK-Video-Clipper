//! Two small questions to the OS that the application used to ask a hidden PowerShell: how much
//! room a drive has, and stopping the helper programs a crashed session left running.
//!
//! A program that starts `powershell -Command "... Stop-Process -Force"` carries the text of a
//! malware dropper, and Google Drive and virus scanners read that text in the executable. The
//! Windows calls below do the same work with no script. `crates/platform` is the only crate
//! allowed `unsafe` (AGENTS.md §0.3, ADR 0001); every function here has a safe API, and a failed
//! call is `None` or does nothing.

use std::path::Path;

/// Free bytes the current user can use on the drive that holds `dir`, when Windows says.
#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
pub fn free_disk_space(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows::core::PCWSTR;
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut free = 0u64;
    // SAFETY: `wide` is NUL-terminated and outlives the call; `free` is a valid, writable u64.
    unsafe { GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), Some(&mut free), None, None) }.ok()?;
    Some(free)
}

#[cfg(not(target_os = "windows"))]
pub fn free_disk_space(dir: &Path) -> Option<u64> {
    let _ = dir;
    None
}

/// Stop every running program called `exe_name` whose file is inside `dir` (a helper left over from
/// a session that crashed); programs of that name from anywhere else are left alone. Returns how
/// many were stopped.
#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
pub fn stop_programs_in(dir: &Path, exe_name: &str) -> usize {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, QueryFullProcessImageNameW, TerminateProcess,
    };
    use windows::core::PWSTR;

    /// Closes the handle when it goes out of scope.
    struct Handle(HANDLE);
    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: the handle came from a successful call and is closed once.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }

    let lower = |s: &str| s.to_lowercase().replace('/', "\\");
    let mut prefix = lower(&dir.to_string_lossy());
    if !prefix.ends_with('\\') {
        prefix.push('\\');
    }
    let wanted = lower(exe_name);
    // SAFETY: a snapshot of the process list; the handle is closed by `Handle`.
    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else { return 0 };
    let snapshot = Handle(snapshot);
    let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    let mut stopped = 0;
    // SAFETY: `entry.dwSize` is set and `entry` is valid for the call.
    let mut more = unsafe { Process32FirstW(snapshot.0, &mut entry) }.is_ok();
    while more {
        let len = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
        let name = lower(&String::from_utf16_lossy(&entry.szExeFile[..len]));
        if name == wanted {
            // SAFETY: opens the process by id with the least rights that allow the two calls below.
            if let Ok(process) = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE, false, entry.th32ProcessID) } {
                let process = Handle(process);
                let mut buf = [0u16; 1024];
                let mut size = buf.len() as u32;
                // SAFETY: `buf` is writable for `size` characters.
                let queried = unsafe { QueryFullProcessImageNameW(process.0, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut size) }.is_ok();
                if queried {
                    let path = lower(&String::from_utf16_lossy(&buf[..(size as usize).min(buf.len())]));
                    // SAFETY: the handle has terminate rights.
                    if path.starts_with(&prefix) && unsafe { TerminateProcess(process.0, 1) }.is_ok() {
                        stopped += 1;
                    }
                }
            }
        }
        // SAFETY: as for the first call.
        more = unsafe { Process32NextW(snapshot.0, &mut entry) }.is_ok();
    }
    stopped
}

#[cfg(not(target_os = "windows"))]
pub fn stop_programs_in(dir: &Path, exe_name: &str) -> usize {
    let _ = (dir, exe_name);
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_free_space_of_the_temp_folder_is_known_on_windows() {
        let free = free_disk_space(&std::env::temp_dir());
        if cfg!(target_os = "windows") {
            assert!(free.is_some_and(|f| f > 0), "{free:?}");
        } else {
            assert_eq!(free, None);
        }
    }

    #[test]
    fn a_folder_that_does_not_exist_has_no_free_space_and_nothing_to_stop() {
        let nowhere = std::env::temp_dir().join("rek-no-such-folder-8f3a/inner");
        assert_eq!(free_disk_space(&nowhere), None);
        assert_eq!(stop_programs_in(&nowhere, "llama-server.exe"), 0);
    }

    /// A helper that runs from inside the folder is stopped; one from another folder is not.
    #[cfg(target_os = "windows")]
    #[test]
    fn only_programs_from_the_given_folder_are_stopped() {
        use std::process::{Command, Stdio};
        let exe = std::env::current_exe().expect("test exe");
        let root = std::env::temp_dir().join(format!("rek-stop-{}", std::process::id()));
        let (inside, outside) = (root.join("inside"), root.join("outside"));
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        // two copies of a program that waits: the test program itself, asked to wait on a test that never runs
        let name = "rek-sweep-test.exe";
        std::fs::copy(&exe, inside.join(name)).unwrap();
        std::fs::copy(&exe, outside.join(name)).unwrap();
        let start = |dir: &std::path::Path| {
            Command::new(dir.join(name))
                .args(["--exact", "system::tests::wait_here", "--ignored", "--nocapture"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("start")
        };
        let (mut a, mut b) = (start(&inside), start(&outside));
        std::thread::sleep(std::time::Duration::from_millis(500));
        assert_eq!(stop_programs_in(&inside, name), 1);
        assert!(a.wait().is_ok_and(|s| !s.success()), "the one inside was stopped");
        assert!(b.try_wait().unwrap().is_none(), "the one in the other folder still runs");
        let _ = b.kill();
        let _ = b.wait();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    #[ignore = "started by only_programs_from_the_given_folder_are_stopped, to have something to stop"]
    fn wait_here() {
        std::thread::sleep(std::time::Duration::from_secs(60));
    }
}
