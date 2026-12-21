//! Windows Job Object wrapper ensuring any spawned child process (such as `shioaji.exe`)
//! is reliably terminated whenever the Tauri application exits
//! (including crashes or forced termination).

use std::process::Child;

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::mem::{size_of, zeroed};
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;
    use std::ptr;

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    pub struct JobObject {
        handle: HANDLE,
    }

    // SAFETY: A Windows Job Object HANDLE is safe to send and share across threads
    // when access is synchronized by Rust ownership / Mutex.
    unsafe impl Send for JobObject {}
    unsafe impl Sync for JobObject {}

    impl JobObject {
        pub fn new_kill_on_close() -> Result<Self, String> {
            // SAFETY: Passing null security attributes and null name creates an anonymous Job Object.
            let handle = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
            if handle.is_null() {
                return Err(format!(
                    "CreateJobObjectW failed: {}",
                    std::io::Error::last_os_error()
                ));
            }

            // SAFETY: Zero-initializing the Win32 C struct is valid before setting LimitFlags.
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;

            let info_size = u32::try_from(size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>())
                .map_err(|e| format!("JobObject info size overflow: {e}"))?;

            // SAFETY: `handle` is valid and `info` lives for the duration of the call.
            let ok = unsafe {
                SetInformationJobObject(
                    handle,
                    JobObjectExtendedLimitInformation,
                    (&raw const info).cast::<c_void>(),
                    info_size,
                )
            };

            if ok == 0 {
                let err = std::io::Error::last_os_error();
                // SAFETY: Closing our newly created handle on error path.
                unsafe {
                    CloseHandle(handle);
                }
                return Err(format!("SetInformationJobObject failed: {err}"));
            }

            Ok(Self { handle })
        }

        pub fn assign_process(&self, child: &Child) -> Result<(), String> {
            let process_handle: HANDLE = child.as_raw_handle();
            // SAFETY: `self.handle` is a valid Job Object handle and `process_handle`
            // belongs to the live `Child` process.
            let ok = unsafe { AssignProcessToJobObject(self.handle, process_handle) };
            if ok == 0 {
                return Err(format!(
                    "AssignProcessToJobObject failed: {}",
                    std::io::Error::last_os_error()
                ));
            }
            Ok(())
        }
    }

    impl Drop for JobObject {
        fn drop(&mut self) {
            if !self.handle.is_null() {
                // SAFETY: `self.handle` is owned exclusively by `JobObject` and closed once here.
                // Because `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` is enabled, closing the last handle
                // immediately terminates all processes in the job tree.
                unsafe {
                    CloseHandle(self.handle);
                }
                self.handle = ptr::null_mut();
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use std::process::Child;

    pub struct JobObject;

    impl JobObject {
        pub fn new_kill_on_close() -> Result<Self, String> {
            Ok(Self)
        }

        pub fn assign_process(&self, _child: &Child) -> Result<(), String> {
            Ok(())
        }
    }
}

pub use imp::JobObject;

/// Best-effort helper to attach a spawned child process to a kill-on-close Job Object.
pub fn attach_kill_on_close(child: &Child) -> Option<JobObject> {
    match JobObject::new_kill_on_close() {
        Ok(job) => match job.assign_process(child) {
            Ok(()) => Some(job),
            Err(err) => {
                eprintln!("[dahow-tauri] Warning: could not assign backend to Job Object: {err}");
                None
            }
        },
        Err(err) => {
            eprintln!("[dahow-tauri] Warning: could not create Job Object: {err}");
            None
        }
    }
}
