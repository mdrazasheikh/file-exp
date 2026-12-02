//! macOS I/O policies. This is the only `unsafe` code in the workspace: two FFI calls into
//! libSystem that are not in the `libc` crate.

use std::io;

#[cfg(target_os = "macos")]
mod ffi {
    #![allow(unsafe_code)]
    use std::ffi::c_int;

    // <sys/resource.h>
    pub const IOPOL_TYPE_DISK: c_int = 0;
    pub const IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES: c_int = 3;
    pub const IOPOL_SCOPE_PROCESS: c_int = 0;
    pub const IOPOL_SCOPE_THREAD: c_int = 1;
    pub const IOPOL_THROTTLE: c_int = 3;
    pub const IOPOL_MATERIALIZE_DATALESS_FILES_OFF: c_int = 1;

    unsafe extern "C" {
        fn setiopolicy_np(iotype: c_int, scope: c_int, policy: c_int) -> c_int;
        fn getiopolicy_np(iotype: c_int, scope: c_int) -> c_int;
    }

    pub fn set(iotype: c_int, scope: c_int, policy: c_int) -> std::io::Result<()> {
        // SAFETY: plain syscall wrapper taking integers; no pointers, no memory effects.
        let rc = unsafe { setiopolicy_np(iotype, scope, policy) };
        if rc == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }

    pub fn get(iotype: c_int, scope: c_int) -> std::io::Result<c_int> {
        // SAFETY: as above.
        let rc = unsafe { getiopolicy_np(iotype, scope) };
        if rc < 0 {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(rc)
        }
    }
}

/// Make the kernel refuse — instead of download — any access to a dataless (cloud-only)
/// file by this process. Accesses then fail with `EDEADLK`. Process-wide; call at startup.
#[cfg(target_os = "macos")]
pub fn forbid_dataless_materialization() -> io::Result<()> {
    ffi::set(
        ffi::IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES,
        ffi::IOPOL_SCOPE_PROCESS,
        ffi::IOPOL_MATERIALIZE_DATALESS_FILES_OFF,
    )
}

#[cfg(target_os = "macos")]
pub fn dataless_materialization_forbidden() -> io::Result<bool> {
    Ok(ffi::get(
        ffi::IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES,
        ffi::IOPOL_SCOPE_PROCESS,
    )? == ffi::IOPOL_MATERIALIZE_DATALESS_FILES_OFF)
}

/// Throttle disk I/O of the calling thread (background jobs).
#[cfg(target_os = "macos")]
pub fn lower_thread_io_priority() -> io::Result<()> {
    ffi::set(
        ffi::IOPOL_TYPE_DISK,
        ffi::IOPOL_SCOPE_THREAD,
        ffi::IOPOL_THROTTLE,
    )
}

#[cfg(not(target_os = "macos"))]
pub fn forbid_dataless_materialization() -> io::Result<()> {
    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub fn dataless_materialization_forbidden() -> io::Result<bool> {
    Ok(true)
}

#[cfg(not(target_os = "macos"))]
pub fn lower_thread_io_priority() -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_can_be_set_and_read_back() {
        forbid_dataless_materialization().unwrap();
        assert!(dataless_materialization_forbidden().unwrap());
        lower_thread_io_priority().unwrap();
    }
}
