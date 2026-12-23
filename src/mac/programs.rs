//! The command-line programs the app runs but does not bring: FFmpeg (exports, proxies, unusual formats) and
//! yt-dlp (Import from URL). Windows has an installer that fetches them; a Mac app is only dragged into
//! Applications, so here they are a click in Settings ▸ Add-ons, or wherever the app misses one: the library's
//! manifest names a pinned build, its size and SHA-256, and it lands in `<data>/bin/<name>`.
//!
//! The other half is `with`: Homebrew's plain FFmpeg has no `zscale` (HDR), libwebp or libvorbis, so a feature
//! that needs one of them asks for the first FFmpeg on this Mac that has it.

use super::addons;
use crate::engine::blitz;
use crate::engine::export::{self, Progress};
use crate::media::ffpipe;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Program {
    Ffmpeg,
    YtDlp,
}

impl Program {
    pub const ALL: [Program; 2] = [Program::Ffmpeg, Program::YtDlp];
    pub fn label(self) -> &'static str {
        match self {
            Program::Ffmpeg => "FFmpeg",
            Program::YtDlp => "yt-dlp",
        }
    }
    fn id(self) -> &'static str {
        match self {
            Program::Ffmpeg => "ffmpeg",
            Program::YtDlp => "yt-dlp",
        }
    }
    fn manifest_name(self) -> &'static str {
        match self {
            Program::Ffmpeg => crate::mac_manifest!("ffmpeg"),
            Program::YtDlp => crate::mac_manifest!("yt-dlp"),
        }
    }
    /// The download, named before the click.
    pub fn mb(self) -> u32 {
        match self {
            Program::Ffmpeg if cfg!(target_arch = "aarch64") => 57,
            Program::Ffmpeg => 68,
            Program::YtDlp => 38,
        }
    }
    /// `<data>/bin/<id>`: the folder our copy lives in.
    pub fn dir(self) -> PathBuf {
        blitz::bin_dir().join(self.id())
    }
    /// Our own copy is installed.
    pub fn downloaded(self) -> bool {
        self.dir().join(self.id()).is_file()
    }
    pub fn version(self) -> Option<String> {
        let text = std::fs::read_to_string(self.dir().join("manifest.json")).ok()?;
        parse(&text).ok().map(|m| m.version)
    }
    /// The one the app would start now, ours or the user's.
    pub fn found(self) -> Option<PathBuf> {
        match self {
            Program::Ffmpeg => ffpipe::ffmpeg_exe(),
            Program::YtDlp => crate::media::ytdlp::exe(),
        }
    }
}

/// Where our copy of `name` (an executable's file name) would be, for the search in `ffpipe::find_all_exe`.
pub fn own(name: &str) -> Option<PathBuf> {
    match name {
        "ffmpeg" | "ffprobe" => Some(Program::Ffmpeg.dir().join(name)),
        "yt-dlp" => Some(Program::YtDlp.dir().join(name)),
        _ => None,
    }
}

// ---------------------------------------------------------------------------------------------------
// install

#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
struct File {
    url: String,
    sha256: String,
    size: u64,
    /// The program's file name: taken out of the download when that is a zip, else what it is saved as.
    exe: String,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
struct Manifest {
    version: String,
    files: Vec<File>,
}

fn parse(text: &str) -> Result<Manifest, String> {
    let m: Manifest = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())?;
    let bad = |f: &File| f.sha256.len() != 64 || f.size == 0 || !f.url.starts_with("https://") || f.exe.is_empty() || f.exe.contains('/');
    if m.files.is_empty() || m.files.iter().any(bad) {
        return Err("the download list is incomplete".into());
    }
    Ok(m)
}

/// Download, check and unpack `p` into a fresh folder, see that every program in it starts, then swap it in.
/// Blocking: a background job only, started by a click.
pub fn install(p: Program, prog: &Progress) -> Result<(), String> {
    let src = crate::engine::library::Source::of(&crate::settings::Settings::load());
    prog.set(0.01, format!("Looking up {}…", p.label()));
    let text = crate::engine::library::manifest(&src, p.manifest_name())?;
    let m = parse(&text)?;
    let bin = blitz::bin_dir();
    let (fresh, part) = (bin.join(format!("{}.new", p.id())), bin.join(format!("{}.part", p.id())));
    let clean = || {
        let _ = std::fs::remove_file(&part);
        let _ = std::fs::remove_dir_all(&fresh);
    };
    clean();
    std::fs::create_dir_all(&fresh).map_err(|e| format!("{}: {e}", fresh.display()))?;
    let total = m.files.iter().map(|f| f.size).sum::<u64>().max(1) as f32;
    let mut done = 0u64;
    let r = m
        .files
        .iter()
        .try_for_each(|f| {
            let at = |b: u64| 0.02 + 0.9 * b as f32 / total;
            fetch(f, &part, prog, (at(done), at(done + f.size)))?;
            done += f.size;
            let exe = fresh.join(&f.exe);
            if f.url.ends_with(".zip") {
                addons::unpack(&part, &fresh, std::slice::from_ref(&f.exe))?;
            } else {
                std::fs::rename(&part, &exe).map_err(|e| format!("{}: {e}", exe.display()))?;
            }
            addons::ready(&exe);
            prog.set(at(done), format!("Checking {} starts…", f.exe));
            let flag = if p == Program::Ffmpeg { "-version" } else { "--version" };
            let out = ffpipe::command(&exe).arg(flag).stdin(Stdio::null()).output().map_err(|e| format!("{} does not start: {e}", f.exe))?;
            if out.status.success() && !out.stdout.is_empty() {
                Ok(())
            } else {
                Err(format!("{} does not start: {}", f.exe, String::from_utf8_lossy(&out.stderr).trim()))
            }
        })
        .and_then(|_| {
            std::fs::write(fresh.join("manifest.json"), &text).map_err(|e| e.to_string())?;
            let _ = std::fs::remove_dir_all(p.dir());
            std::fs::rename(&fresh, p.dir()).map_err(|e| format!("{}: {e}", p.dir().display()))
        });
    clean();
    r?;
    changed(p);
    prog.set(1.0, format!("{} installed", p.label()));
    Ok(())
}

fn fetch(f: &File, dest: &Path, prog: &Progress, (lo, hi): (f32, f32)) -> Result<(), String> {
    let curl = ffpipe::find_exe("curl.exe", "").ok_or("curl not found")?;
    let mut child = ffpipe::command(&curl)
        .args(["--fail", "--location", "--silent", "--show-error", "--retry", "2", "-o"])
        .arg(dest)
        .arg(&f.url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("curl: {e}"))?;
    let tail = export::stderr_tail(&mut child);
    loop {
        if prog.is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(export::CANCELLED.into());
        }
        if let Some(st) = child.try_wait().map_err(|e| e.to_string())? {
            if !st.success() {
                let msg = tail.and_then(|t| t.join().ok()).unwrap_or_default();
                return Err(if msg.trim().is_empty() { format!("download failed ({st})") } else { msg.trim().to_string() });
            }
            break;
        }
        let got = std::fs::metadata(dest).map(|m| m.len()).unwrap_or(0);
        let k = (got as f32 / f.size as f32).min(1.0);
        prog.set(lo + (hi - lo) * k, format!("Downloading {} ({:.0} of {:.0} MB)…", f.exe, got as f64 / 1e6, f.size as f64 / 1e6));
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    let size = std::fs::metadata(dest).map(|m| m.len()).unwrap_or(0);
    if size != f.size {
        return Err(format!("{}: the download is {size} bytes, expected {}", f.exe, f.size));
    }
    if addons::sha256(dest)? != f.sha256 {
        return Err(format!("{}: the download does not match its checksum", f.exe));
    }
    Ok(())
}

/// Remove our copy (one the user installed elsewhere is not touched).
pub fn uninstall(p: Program) -> Result<(), String> {
    let r = if p.dir().exists() { std::fs::remove_dir_all(p.dir()).map_err(|e| format!("{}: {e}", p.dir().display())) } else { Ok(()) };
    changed(p);
    r
}

/// Another program answers from here on: forget what was remembered about the last one.
fn changed(p: Program) {
    match p {
        Program::Ffmpeg => {
            export::forget_encoders();
            crate::engine::encoders::start();
        }
        Program::YtDlp => {
            crate::media::ytdlp::forget();
            // look for it again here, not on the UI thread: each candidate is started once
            std::thread::spawn(crate::media::ytdlp::exe);
        }
    }
    GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

static GENERATION: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// The one the app would start now, without starting anything (yt-dlp is looked up by `detect_ytdlp`).
pub fn found_quick(p: Program) -> Option<PathBuf> {
    match p {
        Program::Ffmpeg => ffpipe::ffmpeg_exe(),
        Program::YtDlp => crate::media::ytdlp::known(),
    }
}

/// Bring our yt-dlp up to date with its own updater (it replaces itself, and checks what it fetched).
pub fn start_update() -> Arc<Progress> {
    let p = Program::YtDlp;
    let mut slot = jobs();
    if let Some((_, j)) = slot.iter().find(|(x, j)| *x == p && !j.is_done()) {
        return j.clone();
    }
    let j = export::spawn_job("ytdlp-install", move |prog| {
        prog.set(0.1, "Updating yt-dlp…");
        let exe = p.dir().join(p.id());
        let mut child = ffpipe::command(&exe)
            .arg("-U")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("yt-dlp: {e}"))?;
        let tail = export::stderr_tail(&mut child);
        export::wait_ffmpeg(&mut child, tail, prog)?;
        // the version shown is what it says of itself from now on
        let out = ffpipe::command(&exe).arg("--version").stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
        let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let file = p.dir().join("manifest.json");
        if let Some(mut m) = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()) {
            m["version"] = v.clone().into();
            let _ = std::fs::write(&file, m.to_string());
        }
        changed(p);
        prog.set(1.0, format!("yt-dlp {v}"));
        Ok(())
    });
    slot.retain(|(x, _)| *x != p);
    slot.push((p, j.clone()));
    j
}

/// `gaps`, found out on a thread: empty until it is known, then a repaint.
pub fn gaps_soon(ctx: &eframe::egui::Context) -> Vec<&'static str> {
    static KNOWN: Mutex<Option<(u32, Option<Vec<&'static str>>)>> = Mutex::new(None);
    let mut k = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    let g = generation();
    if let Some((at, v)) = k.as_ref().filter(|(at, _)| *at == g) {
        let _ = at;
        return v.clone().unwrap_or_default();
    }
    *k = Some((g, None));
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let v = gaps();
        *KNOWN.lock().unwrap_or_else(|e| e.into_inner()) = Some((g, Some(v)));
        ctx.request_repaint();
    });
    Vec::new()
}

/// "ffmpeg.exe not found", which the code says on both systems, in this Mac's words (`ffpipe::missing`).
pub fn missing(e: &'static str) -> &'static str {
    match e.split([' ', '.']).next().filter(|_| e.contains("not found")).unwrap_or("") {
        "ffmpeg" | "ffprobe" => NO_FFMPEG,
        "yt-dlp" => "yt-dlp is not installed. Get it in Settings ▸ Add-ons",
        "curl" => "curl not found",
        "tar" => "tar not found",
        _ => e,
    }
}

/// Counts installs and removals: a view that remembers "FFmpeg not found" looks again when it moves.
pub fn generation() -> u32 {
    GENERATION.load(std::sync::atomic::Ordering::Relaxed)
}

static INSTALLING: Mutex<Vec<(Program, Arc<Progress>)>> = Mutex::new(Vec::new());

fn jobs() -> std::sync::MutexGuard<'static, Vec<(Program, Arc<Progress>)>> {
    INSTALLING.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn installing(p: Program) -> Option<Arc<Progress>> {
    jobs().iter().find(|(x, j)| *x == p && !j.is_done()).map(|(_, j)| j.clone())
}

/// Why the last install failed (until the next try).
pub fn install_error(p: Program) -> Option<String> {
    jobs().iter().find(|(x, j)| *x == p && j.is_done() && !j.is_cancelled()).and_then(|(_, j)| j.error())
}

/// The click on Install: a background job (the Jobs pane shows it). A second click returns the running one.
pub fn start_install(p: Program) -> Arc<Progress> {
    let mut slot = jobs();
    if let Some((_, j)) = slot.iter().find(|(x, j)| *x == p && !j.is_done()) {
        return j.clone();
    }
    let j = export::spawn_job(if p == Program::Ffmpeg { "ffmpeg-install" } else { "ytdlp-install" }, move |prog| install(p, prog));
    slot.retain(|(x, _)| *x != p);
    slot.push((p, j.clone()));
    j
}

// ---------------------------------------------------------------------------------------------------
// an FFmpeg that has what a feature needs

/// Shown wherever no FFmpeg was found.
pub const NO_FFMPEG: &str = "FFmpeg is not installed. Get it in Settings ▸ Add-ons";

/// The names (filters and encoders) an FFmpeg was built with; asked once per file.
fn parts(exe: &Path) -> Arc<HashSet<String>> {
    type Key = (PathBuf, Option<std::time::SystemTime>);
    static KNOWN: Mutex<Option<HashMap<Key, Arc<HashSet<String>>>>> = Mutex::new(None);
    let key = (exe.to_path_buf(), std::fs::metadata(exe).and_then(|m| m.modified()).ok());
    if let Some(p) = KNOWN.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&key)) {
        return p.clone();
    }
    let list = |flag| {
        let o = ffpipe::command(exe).args(["-hide_banner", flag]).stdin(Stdio::null()).output();
        o.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
    };
    // " TS zscale  V->V  Apply resizing…" / " V....D libwebp  libwebp WebP image…"
    let names: HashSet<String> = [list("-filters"), list("-encoders")]
        .iter()
        .flat_map(|t| t.lines().filter_map(|l| l.split_whitespace().nth(1).map(String::from)).collect::<Vec<_>>())
        .collect();
    let names = Arc::new(names);
    KNOWN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(key, names.clone());
    names
}

/// The first FFmpeg on this Mac built with the filter or encoder `part` ("zscale", "libwebp"). `what` starts
/// the sentence when there is none: "HDR video", "Saving WebP".
/// Asks each candidate for its lists the first time (some 50 ms): background threads, or a click.
pub fn with(part: &str, what: &str) -> Result<PathBuf, String> {
    let all = ffpipe::ffmpeg_all();
    if let Some(p) = all.iter().find(|p| parts(p).contains(part)) {
        return Ok(p.clone());
    }
    Err(match all.first() {
        None => NO_FFMPEG.into(),
        Some(p) => format!(
            "{what} needs a more complete FFmpeg: {} has no {part}. Get the app's own in Settings ▸ Add-ons ▸ FFmpeg",
            p.display()
        ),
    })
}

/// HDR to SDR where no FFmpeg here has `zscale`: swscale's own conversion (FFmpeg 7.1 on). A little brighter
/// than `ffpipe::TONEMAP` and some four times slower, but footage from a phone shows instead of nothing.
const PLAIN_TONEMAP: &str = "scale=out_primaries=bt709:out_transfer=bt709:out_range=pc,format=gbrp";
const PLAIN_TONEMAP_YUV: &str = "scale=out_primaries=bt709:out_transfer=bt709:out_color_matrix=bt709:out_range=tv,format=yuv420p";

/// The FFmpeg that runs `filters` when they tone-map (`ffpipe::TONEMAP*`), and those filters as it can run
/// them: `exe` itself unless it lacks `zscale` and another one here has it. Anything else comes back as it is.
pub fn for_tonemap(exe: PathBuf, filters: &str) -> (PathBuf, String) {
    if !filters.contains("zscale=") {
        return (exe, filters.to_string());
    }
    match with("zscale", "") {
        Ok(p) => (p, filters.to_string()),
        Err(_) => {
            let f = filters.replace(ffpipe::TONEMAP_YUV, PLAIN_TONEMAP_YUV).replace(ffpipe::TONEMAP, PLAIN_TONEMAP);
            (exe, f)
        }
    }
}

/// What the FFmpeg in use cannot do, named by feature (empty = nothing is missing). For Settings.
pub fn gaps() -> Vec<&'static str> {
    [("zscale", "HDR export"), ("libwebp", "WebP")]
        .into_iter()
        .filter(|(part, what)| with(part, what).is_err())
        .map(|(_, what)| what)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifests_name_every_program() {
        for p in Program::ALL {
            let src = crate::engine::library::bundled(p.manifest_name()).expect("compiled in");
            let m = parse(src).unwrap();
            let exes: Vec<&str> = m.files.iter().map(|f| f.exe.as_str()).collect();
            assert_eq!(exes, if p == Program::Ffmpeg { vec!["ffmpeg", "ffprobe"] } else { vec!["yt-dlp"] });
            let mb = m.files.iter().map(|f| f.size).sum::<u64>() as f64 / 1e6;
            assert!((mb - p.mb() as f64).abs() < 1.0, "{p:?}: {mb}");
        }
        assert!(parse(r#"{"version":"1","files":[]}"#).is_err());
        let one = format!(r#"{{"version":"1","files":[{{"url":"https://x/y","sha256":"{}","size":1,"exe":"../y"}}]}}"#, "a".repeat(64));
        assert!(parse(&one).is_err(), "no escaping the folder");
        assert!(parse(&one.replace("../y", "y")).is_ok());
    }

    #[test]
    fn errors_speak_of_this_mac() {
        assert_eq!(missing("ffmpeg.exe not found - set its folder in Settings ▸ General"), NO_FFMPEG);
        assert_eq!(missing("curl.exe not found (it ships with Windows 10 1803+)"), "curl not found");
        assert!(missing("yt-dlp.exe not found").contains("Add-ons"));
        assert_eq!(missing("No space left on device"), "No space left on device");
    }

    #[test]
    fn a_missing_part_says_what_to_do() {
        match with("no-such-filter", "HDR video") {
            Err(e) => assert!(e.contains("Settings ▸ Add-ons"), "{e}"),
            Ok(p) => panic!("{}", p.display()),
        }
        if ffpipe::ffmpeg_exe().is_some() {
            assert!(with("scale", "x").is_ok() && with("aac", "x").is_ok());
        }
    }

    /// White at 203 nits in PQ comes back bright from every FFmpeg here, with zscale or without: its own tone map
    /// either way, not the washed-out grey of PQ codes read as BT.709.
    #[test]
    fn hdr_is_tone_mapped_with_and_without_zscale() {
        let Ok(maker) = with("zscale", "HDR video") else { return eprintln!("skipped: nothing here writes HDR") };
        let dir = std::env::temp_dir().join(format!("se-tonemap-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (raw, pq) = (dir.join("white.rgba"), dir.join("pq.mp4"));
        std::fs::write(&raw, vec![255u8; 64 * 64 * 4 * 5]).unwrap();
        let o = ffpipe::command(&maker)
            .args(["-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgba", "-s", "64x64", "-r", "10", "-i"])
            .arg(&raw)
            .args(["-vf", "zscale=tin=bt709:pin=bt709:rin=full:t=smpte2084:p=bt2020:m=bt2020nc:r=tv:npl=203,format=yuv420p10le"])
            .args(["-c:v", "libx265", "-x265-params", "log-level=error:colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc"])
            .args(["-color_primaries", "bt2020", "-color_trc", "smpte2084", "-colorspace", "bt2020nc"])
            .arg(&pq)
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let first = |exe: &Path, vf: &str| -> u8 {
            let o = ffpipe::command(exe).args(["-v", "error", "-i"]).arg(&pq).args(["-frames:v", "1", "-vf", vf, "-f", "rawvideo", "-pix_fmt", "rgba", "-"]).output().unwrap();
            assert_eq!(o.stdout.len(), 64 * 64 * 4, "{}: {}", exe.display(), String::from_utf8_lossy(&o.stderr));
            o.stdout[0]
        };
        for exe in ffpipe::ffmpeg_all() {
            let full = parts(&exe).contains("zscale");
            let (rgb, yuv) = if full { (ffpipe::TONEMAP, ffpipe::TONEMAP_YUV) } else { (PLAIN_TONEMAP, PLAIN_TONEMAP_YUV) };
            let (raw, a, b) = (first(&exe, "null"), first(&exe, rgb), first(&exe, yuv));
            eprintln!("{} zscale {full}: raw {raw}, mapped {a} / {b}", exe.display());
            assert!(a > raw + 20 && a.abs_diff(b) < 4, "{raw} {a} {b}");
        }
        assert_eq!(for_tonemap(maker.clone(), "scale=2:2"), (maker, "scale=2:2".to_string()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The real thing: both programs from their upstreams into a scratch profile, then used (ignored: 95 MB).
    #[test]
    #[ignore = "downloads 95 MB"]
    fn real_install_ffmpeg_and_ytdlp() {
        for p in Program::ALL {
            let t = std::time::Instant::now();
            install(p, &Progress::new()).unwrap();
            eprintln!("{p:?} {:?} in {:.0} s", p.version(), t.elapsed().as_secs_f64());
            assert!(p.downloaded());
        }
        assert_eq!(ffpipe::ffmpeg_exe(), own("ffmpeg"), "ours comes before Homebrew's");
        assert_eq!(ffpipe::ffprobe_exe(), own("ffprobe"));
        assert!(gaps().is_empty(), "{:?}", gaps());
        assert!(crate::media::ytdlp::exe().is_some());
    }
}
