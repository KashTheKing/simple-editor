//! The macOS half: the memory figures Windows takes from psapi.

/// `struct rusage_info_v0` (sys/resource.h).
#[repr(C)]
#[derive(Default)]
struct RusageInfoV0 {
    uuid: [u8; 16],
    /// user and system time, two wake-up counts, page-ins, wired size
    before: [u64; 6],
    resident_size: u64,
    /// physical footprint, process start and exit
    after: [u64; 3],
}

/// `struct rusage` (sys/resource.h): two `timeval`s, then 14 `long`s, `ru_maxrss` (bytes on macOS) first.
#[repr(C)]
#[derive(Default)]
struct Rusage {
    times: [i64; 4],
    maxrss: i64,
    rest: [i64; 13],
}

extern "C" {
    fn getpid() -> i32;
    fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut RusageInfoV0) -> i32;
    fn getrusage(who: i32, usage: *mut Rusage) -> i32;
}

/// (resident memory, its peak) of this process in MB.
pub fn memory_mb() -> (f64, f64) {
    let (mut now, mut peak) = (RusageInfoV0::default(), Rusage::default());
    // SAFETY: both fill a struct of the layout their flavour (RUSAGE_INFO_V0 = 0, RUSAGE_SELF = 0) documents
    unsafe {
        proc_pid_rusage(getpid(), 0, &mut now);
        getrusage(0, &mut peak);
    }
    (now.resident_size as f64 / 1048576.0, peak.maxrss as f64 / 1048576.0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn memory_is_a_plausible_number() {
        let hold = vec![1u8; 64 << 20];
        let (now, peak) = super::memory_mb();
        assert!(now > 60.0 && now < 2000.0 && peak >= now * 0.9 && peak < 4000.0, "{now} {peak} {}", hold[5]);
    }
}
