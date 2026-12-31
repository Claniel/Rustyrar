//! What the computer has for 7Z archives.

/// The memory of this computer in bytes.
#[cfg(unix)]
pub(crate) fn physical_memory() -> u64 {
    // SAFETY: `sysconf` only reads its argument.
    let (pages, page) = unsafe {
        (
            libc::sysconf(libc::_SC_PHYS_PAGES),
            libc::sysconf(libc::_SC_PAGESIZE),
        )
    };
    match (u64::try_from(pages), u64::try_from(page)) {
        (Ok(pages), Ok(page)) if pages > 0 && page > 0 => pages.saturating_mul(page),
        _ => UNKNOWN_MEMORY,
    }
}

#[cfg(windows)]
pub(crate) fn physical_memory() -> u64 {
    /// `MEMORYSTATUSEX`
    #[repr(C)]
    #[derive(Default)]
    struct MemoryStatus {
        length: u32,
        load: u32,
        total: u64,
        others: [u64; 6],
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalMemoryStatusEx(status: *mut MemoryStatus) -> i32;
    }
    let length = size_of::<MemoryStatus>() as u32;
    let mut status = MemoryStatus {
        length,
        ..Default::default()
    };
    // SAFETY: `status` has the layout and the length that the function expects.
    if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 || status.total == 0 {
        return UNKNOWN_MEMORY;
    }
    status.total
}

/// Assumed if the system does not tell.
const UNKNOWN_MEMORY: u64 = 4 << 30;
