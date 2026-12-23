//! Small system calls: sysctl values, a child's priority, who holds a file open for writing.

use std::ffi::{c_void, CStr};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

/// A numeric sysctl (`hw.memsize`, ...). The kernel writes 4 or 8 bytes; little-endian either way.
pub fn sysctl_u64(name: &CStr) -> Option<u64> {
    let (mut v, mut len) = (0u64, std::mem::size_of::<u64>());
    // SAFETY: `name` is NUL-terminated; `v` / `len` are valid out pointers for up to 8 bytes.
    let r = unsafe { libc::sysctlbyname(name.as_ptr(), (&mut v as *mut u64).cast(), &mut len, std::ptr::null_mut(), 0) };
    (r == 0).then_some(v)
}

/// A text sysctl (`hw.model`, `kern.osversion`, ...).
pub fn sysctl_string(name: &CStr) -> Option<String> {
    let mut buf = [0u8; 256];
    let mut len = buf.len();
    // SAFETY: as above, for `len` bytes of `buf`.
    let r = unsafe { libc::sysctlbyname(name.as_ptr(), buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) };
    if r != 0 {
        return None;
    }
    CStr::from_bytes_until_nul(&buf).ok().map(|s| s.to_string_lossy().trim().to_string())
}

/// Tests: this Mac is a virtual machine (GitHub's). It has no video decoder or encoder, a third of a Mac's speed and
/// colours of its own, so what measures those skips there.
#[cfg(test)]
pub fn virtual_machine() -> bool {
    let vm = sysctl_string(c"hw.model").is_some_and(|m| m.starts_with("VirtualMac"));
    if vm {
        println!("skipped: a virtual machine");
    }
    vm
}

/// Below-normal priority for a running child, and back. Darwin's background state (what `taskpolicy -b`
/// sets), not `nice`: a user process may not lower a nice value again, and the scheduler ignores it anyway
/// (see `media::bg::command`).
pub fn set_child_low(child: &std::process::Child, low: bool) -> bool {
    let state = if low { libc::PRIO_DARWIN_BG } else { 0 };
    // SAFETY: a plain call on a process id; the `Child` is not reaped while it is borrowed here.
    unsafe { libc::setpriority(libc::PRIO_DARWIN_PROCESS, child.id(), state) == 0 }
}

/// Something of ours (this process or a child it started, like ffmpeg) has `path` open for writing.
/// Windows answers this with a share mode; macOS has no mandatory locks, so the open files are listed.
/// ponytail: grandchildren and other programs are not looked at - nothing else writes the cache.
pub fn open_for_writing(path: &Path) -> bool {
    /// <sys/proc_info.h> `vnode_fdinfo` (not in libc).
    #[repr(C)]
    struct VnodeFd {
        openflags: u32,
        status: u32,
        offset: i64,
        kind: i32,
        guardflags: u32,
        info: libc::vnode_info,
    }
    const PROC_PIDFDVNODEINFO: i32 = 1;
    const PROX_FDTYPE_VNODE: u32 = 1;
    const FWRITE: u32 = 2;
    let Ok(m) = std::fs::metadata(path) else { return false };
    let mut pids = vec![0i32; 1024];
    let me = std::process::id() as i32;
    // SAFETY: every call gets a buffer with its true size in bytes, and only what it filled is read.
    unsafe {
        let n = libc::proc_listchildpids(me, pids.as_mut_ptr().cast::<c_void>(), (pids.len() * 4) as i32);
        pids.truncate(n.max(0) as usize);
        pids.push(me);
        for pid in pids {
            let size = std::mem::size_of::<libc::proc_fdinfo>();
            let need = libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0).max(0) as usize;
            let mut fds: Vec<libc::proc_fdinfo> = Vec::with_capacity(need / size + 16);
            let room = (fds.capacity() * size) as i32;
            let got = libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, fds.as_mut_ptr().cast(), room);
            fds.set_len(got.max(0) as usize / size);
            for fd in fds.iter().filter(|f| f.proc_fdtype == PROX_FDTYPE_VNODE) {
                let mut v: VnodeFd = std::mem::zeroed();
                let len = std::mem::size_of::<VnodeFd>() as i32;
                let got = libc::proc_pidfdinfo(pid, fd.proc_fd, PROC_PIDFDVNODEINFO, (&mut v as *mut VnodeFd).cast(), len);
                let st = &v.info.vi_stat;
                if got == len && v.openflags & FWRITE != 0 && (st.vst_dev as u64, st.vst_ino) == (m.dev(), m.ino()) {
                    return true;
                }
            }
        }
    }
    false
}

/// `chmod +x`: a downloaded program is a plain file until told otherwise. Errors surface when it is started.
pub fn make_executable(exe: &Path) {
    if let Ok(m) = std::fs::metadata(exe) {
        let mut p = m.permissions();
        p.set_mode(p.mode() | 0o755);
        let _ = std::fs::set_permissions(exe, p);
    }
}

/// Files the app itself replaced a moment ago (`keep_attributes` comes right before that).
static OURS: std::sync::Mutex<Vec<(std::path::PathBuf, std::time::Instant)>> = std::sync::Mutex::new(Vec::new());

/// Did the app replace `path` itself in the last half minute? (Whoever did it has already read it again.)
pub fn replaced_by_us(path: &Path) -> bool {
    OURS.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|(p, at)| p == path && at.elapsed().as_secs() < 30)
}

/// `to` takes over what Finder and the user keep about `from` beside its contents: tags, comments, custom
/// icon (the extended attributes), access lists and the creation date. For a file rewritten beside the
/// original and then renamed over it. Best effort: a disk may hold none of it.
pub fn keep_attributes(from: &Path, to: &Path) {
    let mut ours = OURS.lock().unwrap_or_else(|e| e.into_inner());
    ours.retain(|(_, at)| at.elapsed().as_secs() < 30);
    ours.push((from.to_path_buf(), std::time::Instant::now()));
    drop(ours);
    use std::os::macos::fs::FileTimesExt;
    use std::os::unix::ffi::OsStrExt;
    let c = |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes());
    if let (Ok(a), Ok(b)) = (c(from), c(to)) {
        // SAFETY: two NUL-terminated paths; no state object
        unsafe { libc::copyfile(a.as_ptr(), b.as_ptr(), std::ptr::null_mut(), libc::COPYFILE_XATTR | libc::COPYFILE_ACL) };
    }
    if let (Ok(made), Ok(f)) = (std::fs::metadata(from).and_then(|m| m.created()), std::fs::File::options().write(true).open(to)) {
        let _ = f.set_times(std::fs::FileTimes::new().set_created(made));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sysctls_answer() {
        assert!(sysctl_u64(c"hw.memsize").is_some_and(|b| b > 1 << 30));
        assert!(sysctl_string(c"kern.osversion").is_some_and(|s| !s.is_empty()));
        assert_eq!(sysctl_u64(c"no.such.name"), None);
    }

    /// A child drops into the background state and comes back (`ps`: 31 -> 4 -> 31).
    #[test]
    fn a_child_goes_low_and_comes_back() {
        let mut c = std::process::Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let pri = |c: &std::process::Child| -> i32 {
            let o = std::process::Command::new("/bin/ps").args(["-o", "pri=", "-p", &c.id().to_string()]).output().unwrap();
            String::from_utf8_lossy(&o.stdout).trim().parse().unwrap()
        };
        let normal = pri(&c);
        assert!(set_child_low(&c, true));
        assert!(pri(&c) < normal);
        assert!(set_child_low(&c, false));
        assert_eq!(pri(&c), normal);
        let _ = c.kill();
        let _ = c.wait();
    }

    #[test]
    fn a_file_open_for_writing_is_seen() {
        // (another test's child has our files too, from its fork to its exec)
        let closes = |p: &Path| {
            (0..500).any(|_| {
                std::thread::sleep(std::time::Duration::from_millis(10));
                !open_for_writing(p)
            })
        };
        let p = std::env::temp_dir().join(format!("se-sys-open-{}", std::process::id()));
        let w = std::fs::File::create(&p).unwrap();
        assert!(open_for_writing(&p));
        drop(w);
        let r = std::fs::File::open(&p).unwrap();
        assert!(closes(&p), "a reader is not a writer");
        drop(r);
        // a child writing it (its stdout)
        let mut c = std::process::Command::new("/bin/sleep").arg("30").stdout(std::fs::File::create(&p).unwrap()).spawn().unwrap();
        assert!(open_for_writing(&p));
        let _ = c.kill();
        let _ = c.wait();
        assert!(closes(&p));
        let _ = std::fs::remove_file(&p);
    }
}
