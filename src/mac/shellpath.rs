//! Where the user's command-line programs are. An app opened from Finder gets `/usr/bin:/bin:/usr/sbin:/sbin`
//! as its PATH: nothing from Homebrew, npm, nvm, pipx or the native installers. The real list is what the
//! login shell sets up, so it is asked once, on a thread, and remembered. Started from a terminal the app has
//! that PATH already and the shell is not run.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// Folders installers use, tried after everything on PATH.
const USUAL: [&str; 4] = ["/opt/homebrew/bin", "/opt/homebrew/sbin", "/usr/local/bin", "/opt/local/bin"];
const USUAL_HOME: [&str; 8] = [
    ".local/bin", ".claude/local", ".npm-global/bin", ".volta/bin", ".bun/bin", ".deno/bin", ".cargo/bin", ".asdf/shims",
];

/// How long a slow shell start-up file may take before we go on without it.
const PATIENCE: Duration = Duration::from_secs(8);

static SHELL: OnceLock<Option<OsString>> = OnceLock::new();

/// Ask the shell on a thread (at start-up). Costs nothing when the PATH we got is already a full one.
pub fn start() {
    let _ = std::thread::Builder::new().name("shell-path".into()).spawn(|| {
        ask();
    });
}

/// The login shell's PATH, waiting for it. None = ours is already full, or no answer.
fn ask() -> Option<&'static OsStr> {
    SHELL
        .get_or_init(|| {
            let path = std::env::var_os("PATH").unwrap_or_default();
            if !is_bare(&path) {
                return None;
            }
            let shell = std::env::var_os("SHELL").filter(|s| Path::new(s).is_file()).unwrap_or_else(|| "/bin/zsh".into());
            from_shell(Path::new(&shell), PATIENCE)
        })
        .as_deref()
}

/// Only the system's own folders: what launchd gives an app.
fn is_bare(path: &OsStr) -> bool {
    std::env::split_paths(path).all(|d| ["/usr/bin", "/bin", "/usr/sbin", "/sbin", ""].iter().any(|s| d == Path::new(s)))
}

/// PATH as `shell` has it after its start-up files. Login and interactive: Homebrew's line is in `.zprofile`,
/// nvm's in `.zshrc`. `printenv` prints it the same way for every shell (fish keeps a list), between marks,
/// since a start-up file may print too. A session of its own: an interactive shell takes the terminal it
/// finds, and must not stop a run started from one.
fn from_shell(shell: &Path, patience: Duration) -> Option<OsString> {
    use std::os::unix::ffi::OsStringExt;
    use std::os::unix::process::CommandExt;
    const MARK: &str = "__simple_editor_path__";
    let mut c = Command::new(shell);
    c.args(["-l", "-i", "-c", &format!("echo {MARK}; /usr/bin/printenv PATH; echo {MARK}")])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .env("SIMPLE_EDITOR_RESOLVING_PATH", "1");
    // SAFETY: setsid is async-signal-safe and touches nothing of the parent's.
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            Ok(())
        })
    };
    let mut child = c.spawn().ok()?;
    let mut out = child.stdout.take()?;
    // read on a thread: something the start-up files left running can hold the pipe open for ever
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        use std::io::Read;
        let mut buf = [0u8; 4096];
        while let Ok(n @ 1..) = out.read(&mut buf) {
            if tx.send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    let (t, mut text) = (Instant::now(), Vec::new());
    let found = loop {
        match rx.recv_timeout(patience.saturating_sub(t.elapsed())) {
            Ok(b) => text.extend(b),
            Err(_) => break between(&text, MARK),
        }
        if let Some(p) = between(&text, MARK) {
            break Some(p);
        }
    };
    if !matches!(child.try_wait(), Ok(Some(_))) {
        super::proc::kill_tree(child.id());
    }
    let _ = child.wait();
    found.map(OsString::from_vec)
}

/// The line between two marks, when both are there.
fn between(text: &[u8], mark: &str) -> Option<Vec<u8>> {
    let mut lines = text.split(|b| *b == b'\n').skip_while(|l| *l != mark.as_bytes()).skip(1);
    let line = lines.next()?.to_vec();
    lines.any(|l| l == mark.as_bytes()).then_some(line).filter(|l| !l.is_empty())
}

/// Every folder to look for programs in, best first: our PATH, the shell's (when it has answered), the usual
/// install folders. `wait` for the shell to answer (never on the UI thread, whatever is asked).
pub fn dirs(wait: bool) -> Vec<PathBuf> {
    // SAFETY: a plain question about the calling thread.
    let ui = unsafe { libc::pthread_main_np() } != 0;
    let shell = if wait && !ui { ask() } else { SHELL.get().and_then(|s| s.as_deref()) };
    let path = std::env::var_os("PATH").unwrap_or_default();
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let mut out: Vec<PathBuf> = Vec::new();
    let all = std::env::split_paths(&path)
        .chain(shell.map(|s| std::env::split_paths(s).collect::<Vec<_>>()).unwrap_or_default())
        .chain(USUAL.map(PathBuf::from))
        .chain(USUAL_HOME.map(|d| home.join(d)));
    for d in all {
        if d.is_absolute() && !out.contains(&d) {
            out.push(d);
        }
    }
    out
}

/// PATH for a child that starts programs of its own (an agent's node, yt-dlp's JavaScript runtime).
pub fn path(wait: bool) -> OsString {
    std::env::join_paths(dirs(wait)).unwrap_or_else(|_| std::env::var_os("PATH").unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_finder_path_is_bare_and_a_terminals_is_not() {
        assert!(is_bare(OsStr::new("/usr/bin:/bin:/usr/sbin:/sbin")));
        assert!(is_bare(OsStr::new("")));
        assert!(!is_bare(OsStr::new("/opt/homebrew/bin:/usr/bin:/bin")));
    }

    #[test]
    fn the_path_is_found_between_the_marks_only() {
        assert_eq!(between(b"hello\nM\n/a:/b\nM\n", "M"), Some(b"/a:/b".to_vec()));
        assert_eq!(between(b"hello\nM\n/a:/b", "M"), None, "still being written");
        assert_eq!(between(b"M\n\nM\n", "M"), None);
    }

    /// A shell whose start-up prints a greeting and leaves a program running that holds its output: the PATH
    /// still comes back, at once.
    #[test]
    fn a_noisy_shell_is_asked_and_not_waited_for() {
        let sh = std::env::temp_dir().join(format!("se-shell-{}", std::process::id()));
        std::fs::write(&sh, "#!/bin/sh\necho welcome\nPATH=/my/tools:/usr/bin\nexport PATH\nsleep 30 &\neval \"$4\"\nsleep 30\n").unwrap();
        std::fs::set_permissions(&sh, std::fs::Permissions::from_mode(0o755)).unwrap();
        let t = Instant::now();
        assert_eq!(from_shell(&sh, Duration::from_secs(10)), Some("/my/tools:/usr/bin".into()));
        assert!(t.elapsed() < Duration::from_secs(5));
        // one that never answers
        std::fs::write(&sh, "#!/bin/sh\nsleep 30\n").unwrap();
        let t = Instant::now();
        assert_eq!(from_shell(&sh, Duration::from_millis(300)), None);
        assert!(t.elapsed() < Duration::from_secs(3));
        let _ = std::fs::remove_file(&sh);
    }

    /// The user's own shell, from the environment Finder gives an app, knows more than the system's folders.
    #[test]
    fn the_real_login_shell_answers() {
        let p = from_shell(Path::new("/bin/zsh"), PATIENCE).expect("zsh answers");
        assert!(std::env::split_paths(&p).any(|d| d == Path::new("/usr/bin")), "{p:?}");
    }

    /// What a Finder launch finds. Run it with that environment:
    /// `env -i HOME="$HOME" SHELL="$SHELL" PATH=/usr/bin:/bin:/usr/sbin:/sbin <test exe> --ignored --nocapture a_finder_launch`
    #[test]
    #[ignore = "needs a Finder app's environment (see above)"]
    fn a_finder_launch_finds_the_users_tools() {
        assert!(is_bare(&std::env::var_os("PATH").unwrap_or_default()), "run it with a bare PATH");
        let t = Instant::now();
        let all = dirs(true);
        eprintln!("asked in {:.2} s: {all:?}", t.elapsed().as_secs_f64());
        assert!(SHELL.get().is_some_and(|s| s.is_some()), "the shell answered");
        for tool in ["claude", "codex", "node", "python3", "git", "ffmpeg", "yt-dlp"] {
            eprintln!("{tool}: {:?}", crate::engine::agent::which(tool));
        }
        let t = Instant::now();
        path(true);
        assert!(t.elapsed() < Duration::from_millis(50), "remembered");
    }

    #[test]
    fn folders_come_once_and_in_order() {
        let d = dirs(false);
        assert!(d.contains(&PathBuf::from("/opt/homebrew/bin")) && d.contains(&PathBuf::from("/usr/bin")));
        let mut u = d.clone();
        u.dedup();
        assert_eq!(u.len(), d.len());
    }
}
