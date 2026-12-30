//! File permissions that also hold for root.

use std::marker::PhantomData;

/// Makes this thread obey file permissions until the value is dropped, as those of an ordinary
/// user do, and also the threads it starts meanwhile. Without it, a test that takes the write
/// permission from a folder can still write there when it runs as root, as in many containers.
/// A program it starts as root ignores permissions again.
///
/// Only Linux lets one thread give this up, so elsewhere it does nothing.
#[must_use = "root ignores permissions again once this is dropped"]
pub fn obey_permissions() -> ObeyPermissions {
    ObeyPermissions {
        #[cfg(target_os = "linux")]
        before: linux::give_up_override(),
        _this_thread: PhantomData,
    }
}

/// See [`obey_permissions`].
pub struct ObeyPermissions {
    #[cfg(target_os = "linux")]
    before: linux::Capabilities,
    /// What was given up belongs to the thread, so the value stays on it.
    _this_thread: PhantomData<*const ()>,
}

impl Drop for ObeyPermissions {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        linux::set(&self.before);
    }
}

#[cfg(target_os = "linux")]
mod linux {
    /// `_LINUX_CAPABILITY_VERSION_3`: 64 capabilities, in two halves.
    const VERSION: u32 = 0x2008_0522;
    /// `CAP_DAC_OVERRIDE` and `CAP_DAC_READ_SEARCH`, both in the first half.
    const IGNORE_PERMISSIONS: u32 = 1 << 1 | 1 << 2;

    #[repr(C)]
    struct Header {
        version: u32,
        /// 0 is the calling thread.
        pid: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct Half {
        effective: u32,
        permitted: u32,
        inheritable: u32,
    }

    pub type Capabilities = [Half; 2];

    fn header() -> Header {
        Header {
            version: VERSION,
            pid: 0,
        }
    }

    pub fn give_up_override() -> Capabilities {
        let mut before = Capabilities::default();
        // SAFETY: the kernel writes the two halves this version of the header asks for.
        let read = unsafe { libc::syscall(libc::SYS_capget, &mut header(), before.as_mut_ptr()) };
        assert_eq!(read, 0, "{}", std::io::Error::last_os_error());
        let mut without = before;
        without[0].effective &= !IGNORE_PERMISSIONS;
        set(&without);
        before
    }

    pub fn set(capabilities: &Capabilities) {
        // SAFETY: the kernel reads the two halves this version of the header announces.
        let set = unsafe { libc::syscall(libc::SYS_capset, &mut header(), capabilities.as_ptr()) };
        assert_eq!(set, 0, "{}", std::io::Error::last_os_error());
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_folder_without_write_permission_takes_no_files_from_anyone() {
        let folder = crate::folder("read-only");
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o500)).unwrap();
        let write = |name: &str| std::fs::write(folder.join(name), "text");
        let before = write("before").is_ok();
        {
            let _obeying = obey_permissions();
            let denied = std::io::ErrorKind::PermissionDenied;
            assert_eq!(write("here").unwrap_err().kind(), denied);
            std::thread::scope(|scope| {
                let there = scope.spawn(|| write("there")).join().unwrap();
                assert_eq!(there.unwrap_err().kind(), denied);
            });
        }
        assert_eq!(write("after").is_ok(), before);
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
}
