//! Child processes: whole trees killed by the root's pid, and none of them left behind when this process
//! ends, however it ends (Windows: `taskkill /T` and a kill-on-close job object).

use std::io::Write;
use std::os::unix::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Mutex, OnceLock};

fn children(pid: i32) -> Vec<i32> {
    let mut buf = [0i32; 1024];
    // SAFETY: the buffer and its size in bytes; returns how many pids it wrote
    let n = unsafe { libc::proc_listchildpids(pid, buf.as_mut_ptr().cast(), std::mem::size_of_val(&buf) as i32) };
    buf[..(n.max(0) as usize).min(buf.len())].to_vec()
}

/// SIGKILL `pid` and everything it started. The root goes first, so it cannot start another meanwhile.
pub fn kill_tree(pid: u32) {
    let Some(pid) = i32::try_from(pid).ok().filter(|p| *p > 1) else { return };
    let kids = children(pid);
    // SAFETY: a signal to a process we were asked to end
    unsafe { libc::kill(pid, libc::SIGKILL) };
    kids.into_iter().for_each(|k| kill_tree(k as u32));
}

/// Is process `pid` running? (Someone else's counts: a refused signal still names a live process.)
pub fn alive(pid: u32) -> bool {
    let Some(pid) = i32::try_from(pid).ok().filter(|p| *p > 0) else { return false };
    // SAFETY: signal 0 only asks
    unsafe { libc::kill(pid, 0) == 0 || *libc::__error() == libc::EPERM }
}

/// What the system says about process `pid`; None when there is none, or it is not ours to ask about.
fn info(pid: i32) -> Option<libc::proc_bsdinfo> {
    let n = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
    // SAFETY: plain old data and its size; read only when the call filled all of it
    unsafe {
        let mut i: libc::proc_bsdinfo = std::mem::zeroed();
        (libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&mut i as *mut libc::proc_bsdinfo).cast(), n) == n).then_some(i)
    }
}

/// Is process `pid` `root`, or was it started by it (its parent, their parent, ...)?
pub fn is_or_descends_from(pid: i32, root: i32) -> bool {
    let mut p = pid;
    for _ in 0..32 {
        if p == root {
            return true;
        }
        let Some(parent) = info(p).map(|i| i.pbi_ppid as i32) else { return false };
        if parent <= 1 {
            return false;
        }
        p = parent;
    }
    false
}

/// Reads "pid start" lines until its input closes - which is what our death does to a pipe, a crash and a
/// SIGKILL included - then kills the ones that lost us as their parent (launchd took them: ppid 1) and
/// their children. The start (in seconds since 1970) tells ours from an app that was given the same pid after
/// ours had ended: launchd is the parent of everything opened from Finder and the Dock too.
const WATCHDOG: &str = r#"
export LC_ALL=C TZ=UTC
k() { for c in $(/usr/bin/pgrep -P "$1"); do k "$c"; done; kill -9 "$1" 2>/dev/null; }
all=
while read -r p s; do all="$all $p:$s"; done
sleep 0.2
for x in $all; do
  p=${x%:*}
  [ "$(/bin/ps -o ppid= -p "$p" | tr -d ' ')" = 1 ] || continue
  [ "$(/bin/date -j -f '%a %b %d %T %Y' "$(/bin/ps -o lstart= -p "$p" | sed 's/ *$//')" +%s)" = "${x#*:}" ] && k "$p"
done
"#;

fn watchdog() -> std::io::Result<Child> {
    let mut c = Command::new("/bin/sh");
    c.args(["-c", WATCHDOG]).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0);
    c.spawn()
}

/// Have `child` and everything it starts killed when this process ends. Best effort: one small shell,
/// started with the first child, in a group of its own (a Ctrl+C in the terminal must not take it first).
pub fn tie(child: &Child) {
    static DOG: OnceLock<Option<Mutex<ChildStdin>>> = OnceLock::new();
    let dog = DOG.get_or_init(|| watchdog().ok()?.stdin.take().map(Mutex::new));
    // (a child is nobody else's pid until it is waited for, so what this says is about ours)
    if let (Some(d), Some(i)) = (dog, info(child.id() as i32)) {
        let _ = writeln!(d.lock().unwrap_or_else(|e| e.into_inner()), "{} {}", child.id(), i.pbi_start_tvsec);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What we leave running ends with us; a process of somebody else that has the pid of one of ours by now, and
    /// launchd as its parent like every app, does not.
    #[test]
    fn the_watchdog_knows_a_reused_pid() {
        let orphan = || -> i32 {
            let o = Command::new("/bin/sh").args(["-c", "sleep 60 > /dev/null 2>&1 & echo $!"]).output().unwrap();
            String::from_utf8(o.stdout).unwrap().trim().parse().unwrap()
        };
        let (ours, reused) = (orphan(), orphan());
        let start = |p: i32| info(p).unwrap().pbi_start_tvsec;
        assert_eq!((info(ours).unwrap().pbi_ppid, info(reused).unwrap().pbi_ppid), (1, 1));
        let mut dog = watchdog().unwrap();
        let mut told = dog.stdin.take().unwrap();
        writeln!(told, "{ours} {}\n{reused} {}", start(ours), start(reused) - 100).unwrap();
        drop(told); // our end
        dog.wait().unwrap();
        let t = std::time::Instant::now();
        while alive(ours as u32) && t.elapsed().as_secs() < 5 {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let left = (alive(ours as u32), alive(reused as u32));
        kill_tree(reused as u32);
        assert_eq!(left, (false, true));
    }

    #[test]
    fn a_tree_is_killed_from_its_root() {
        let mut c = Command::new("/bin/sh").args(["-c", "sleep 30 & sleep 30"]).spawn().unwrap();
        let t = std::time::Instant::now();
        while children(c.id() as i32).len() < 2 && t.elapsed().as_secs() < 5 {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let kids = children(c.id() as i32);
        assert_eq!(kids.len(), 2);
        let me = std::process::id() as i32;
        assert!(is_or_descends_from(me, me) && kids.iter().all(|k| is_or_descends_from(*k, me)));
        assert!(!is_or_descends_from(me, kids[0]) && !is_or_descends_from(1, me));
        assert!(alive(c.id()) && kids.iter().all(|k| alive(*k as u32)));
        kill_tree(c.id());
        c.wait().unwrap();
        // launchd reaps the orphans a moment later
        while kids.iter().any(|k| alive(*k as u32)) && t.elapsed().as_secs() < 10 {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!alive(c.id()) && !kids.iter().any(|k| alive(*k as u32)));
    }
}
