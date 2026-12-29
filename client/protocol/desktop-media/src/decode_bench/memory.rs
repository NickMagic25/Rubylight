//! Available bytes immediately before encoding. Fail closed on unavailable counters.
#[cfg(target_os = "linux")]
pub(super) fn available() -> Option<u64> {
    std::fs::read_to_string("/proc/meminfo")
        .ok()?
        .lines()
        .find_map(|line| {
            line.strip_prefix("MemAvailable:")?
                .split_whitespace()
                .next()?
                .parse::<u64>()
                .ok()?
                .checked_mul(1024)
        })
}
#[cfg(windows)]
pub(super) fn available() -> Option<u64> {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: status is sized and writable for the duration of the call.
    unsafe { GlobalMemoryStatusEx(&mut status) }.ok()?;
    Some(status.ullAvailPhys)
}
#[cfg(any(target_os = "ios", target_os = "tvos"))]
pub(super) fn available() -> Option<u64> {
    unsafe extern "C" {
        fn os_proc_available_memory() -> usize;
    }
    // SAFETY: no arguments, reads this application's remaining memory allowance.
    Some(unsafe { os_proc_available_memory() } as u64)
}
#[cfg(target_os = "macos")]
pub(super) fn available() -> Option<u64> {
    let mut vm = std::mem::MaybeUninit::<libc::vm_statistics64>::uninit();
    let mut count = libc::HOST_VM_INFO64_COUNT;
    // SAFETY: count describes the entire output buffer; release our host port on both paths.
    unsafe {
        unsafe extern "C" {
            fn mach_port_deallocate(
                task: libc::mach_port_t,
                name: libc::mach_port_t,
            ) -> libc::kern_return_t;
        }
        #[allow(deprecated)]
        let host = libc::mach_host_self();
        let status = libc::host_statistics64(
            host,
            libc::HOST_VM_INFO64,
            vm.as_mut_ptr().cast(),
            &mut count,
        );
        #[allow(deprecated)]
        mach_port_deallocate(libc::mach_task_self(), host);
        if status != 0 || count != libc::HOST_VM_INFO64_COUNT {
            return None;
        }
        let vm = vm.assume_init();
        let page = u64::try_from(libc::sysconf(libc::_SC_PAGESIZE)).ok()?;
        Some((u64::from(vm.free_count) + u64::from(vm.inactive_count)) * page)
    }
}
