//! This process's memory and CPU time, for the Overview's "room to grow".
//! Resident memory is what the operating system has given the process now;
//! CPU time is user plus system time since it started, so a rate comes from
//! two readings. Where the platform gives no answer, the value is `None` and
//! the page leaves the figure out.

use std::time::Duration;

/// Resident memory in bytes.
pub(crate) fn resident_bytes() -> Option<u64> {
    imp::resident_bytes()
}

/// CPU time used so far, user and system together.
pub(crate) fn cpu_time() -> Option<Duration> {
    imp::cpu_time()
}

#[cfg(unix)]
mod imp {
    use std::time::Duration;

    pub(super) fn cpu_time() -> Option<Duration> {
        // SAFETY: getrusage fills the struct it is given and nothing else.
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) } != 0 {
            return None;
        }
        let tv = |t: libc::timeval| {
            Duration::from_secs(t.tv_sec.max(0) as u64)
                + Duration::from_micros(t.tv_usec.max(0) as u64)
        };
        Some(tv(usage.ru_utime) + tv(usage.ru_stime))
    }

    #[cfg(target_os = "linux")]
    pub(super) fn resident_bytes() -> Option<u64> {
        let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
        let pages: u64 = statm.split_whitespace().nth(1)?.parse().ok()?;
        // SAFETY: sysconf reads a constant.
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        (page > 0).then(|| pages * page as u64)
    }

    #[cfg(target_os = "macos")]
    pub(super) fn resident_bytes() -> Option<u64> {
        // SAFETY: proc_pidinfo writes at most `size` bytes into `info`.
        let mut info: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
        let got = unsafe {
            libc::proc_pidinfo(
                std::process::id() as libc::c_int,
                libc::PROC_PIDTASKINFO,
                0,
                (&mut info as *mut libc::proc_taskinfo).cast(),
                size,
            )
        };
        (got == size).then_some(info.pti_resident_size)
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub(super) fn resident_bytes() -> Option<u64> {
        None
    }
}

#[cfg(not(unix))]
mod imp {
    pub(super) fn cpu_time() -> Option<std::time::Duration> {
        None
    }

    pub(super) fn resident_bytes() -> Option<u64> {
        None
    }
}

// Elsewhere there is nothing to measure.
#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;

    #[test]
    fn a_running_process_has_memory_and_cpu_time() {
        assert!(resident_bytes().unwrap() > 1024 * 1024);
        let spin = std::time::Instant::now();
        while spin.elapsed() < Duration::from_millis(20) {}
        assert!(cpu_time().unwrap() > Duration::ZERO);
    }
}
