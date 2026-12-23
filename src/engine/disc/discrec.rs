//! ---- ws:music-burn ----
//! `disc::imapi` on macOS (same public API, see that file), on DiscRecording.framework: drives and the disc in
//! them, erasing, a data disc made on the fly from the files (ISO 9660 + Joliet + UDF), and audio CDs from a cue
//! sheet over the converted tracks - with the exact gaps asked for, where IMAPI's track-at-once always leaves 2 s.
//! The image target is `hdiutil makehybrid`'s, no drive or framework needed.
//!
//! The framework is loaded on first use (`dlopen`), so starting the app never pays for it. Burns run on the
//! caller's thread, which asks the job for its status a few times a second; Cancel is `abort`. As on Windows
//! `test_only` does every check of a real burn and stops before writing.

use super::{BurnOptions, DataItem, DiscSize, TrackPlace, DATA_BLOCK};
use crate::engine::export::{self, Progress};
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{msg_send, sel};
use objc2_foundation::{NSArray, NSDictionary, NSMutableDictionary, NSNumber, NSString};
use std::ffi::CStr;
use std::path::Path;
use std::process::{Command, Stdio};

/// A burner.
#[derive(Clone, Debug, PartialEq)]
pub struct Drive {
    /// The drive's id (pass back to the other calls).
    pub id: String,
    /// "HL-DT-ST DVDRAM GP65NB60".
    pub name: String,
}

type Dict = NSDictionary<AnyObject, AnyObject>;

/// DiscRecording's class `name`; loads the framework the first time.
fn class(name: &CStr) -> Result<&'static AnyClass, String> {
    static LOADED: std::sync::Once = std::sync::Once::new();
    LOADED.call_once(|| {
        // SAFETY: loads a system framework by its full path; it is never unloaded.
        unsafe { libc::dlopen(c"/System/Library/Frameworks/DiscRecording.framework/DiscRecording".as_ptr(), libc::RTLD_LAZY) };
    });
    AnyClass::get(name).ok_or_else(|| "This version of macOS can't burn discs; write a disc image instead.".into())
}

/// The framework's string constant `name` (`DRStatusStateKey`, ...); each one's text is its own name.
fn key(name: &str) -> Retained<NSString> {
    let sym = std::ffi::CString::new(name).unwrap_or_default();
    // SAFETY: an exported `NSString *const`: the symbol's address holds a pointer to an immortal string.
    unsafe {
        let p = libc::dlsym(libc::RTLD_DEFAULT, sym.as_ptr()).cast::<*mut NSString>();
        p.as_ref().and_then(|s| Retained::retain(*s)).unwrap_or_else(|| NSString::from_str(name))
    }
}

fn get(d: &Dict, name: &str) -> Option<Retained<AnyObject>> {
    let k = key(name);
    // SAFETY: `objectForKey:` with a string key, nil when it is not there
    unsafe { msg_send![d, objectForKey: &*k] }
}
fn dict(d: &Dict, name: &str) -> Option<Retained<Dict>> {
    // SAFETY: checked to be a dictionary; its keys and values are objects whatever they are
    get(d, name).filter(|o| o.downcast_ref::<NSDictionary>().is_some()).map(|o| unsafe { Retained::cast_unchecked(o) })
}
fn num(d: &Dict, name: &str) -> Option<f64> {
    get(d, name)?.downcast_ref::<NSNumber>().map(|n| n.doubleValue())
}
fn flag(d: &Dict, name: &str) -> bool {
    num(d, name).is_some_and(|n| n != 0.0)
}
fn text(d: &Dict, name: &str) -> String {
    get(d, name).and_then(|o| o.downcast_ref::<NSString>().map(|s| s.to_string())).unwrap_or_default()
}

/// Every drive macOS can burn with. Empty when there is none (not an error).
pub fn drives() -> Result<Vec<Drive>, String> {
    let dr = class(c"DRDevice")?;
    Ok(autoreleasepool(|_| {
        // SAFETY: `+devices` returns an array of DRDevice; `info` a dictionary, `ioRegistryEntryPath` a string
        unsafe {
            let all: Option<Retained<NSArray<AnyObject>>> = msg_send![dr, devices];
            let mut out = Vec::new();
            for d in all.iter().flat_map(|a| a.iter()) {
                let info: Option<Retained<Dict>> = msg_send![&*d, info];
                let id: Option<Retained<NSString>> = msg_send![&*d, ioRegistryEntryPath];
                let (Some(info), Some(id)) = (info, id) else { continue };
                if let Some(name) = drive_name(&info) {
                    out.push(Drive { id: id.to_string(), name });
                }
            }
            out
        }
    }))
}

/// "HL-DT-ST DVDRAM GP65NB60" from a drive's `info`; None for one that only reads.
fn drive_name(info: &Dict) -> Option<String> {
    let caps = dict(info, "DRDeviceWriteCapabilitiesKey")?;
    flag(&caps, "DRDeviceCanWriteKey").then(|| {
        let (v, p) = (text(info, "DRDeviceVendorNameKey"), text(info, "DRDeviceProductNameKey"));
        format!("{} {}", v.trim(), p.trim()).trim().to_string()
    })
}

fn device(id: &str) -> Result<Retained<AnyObject>, String> {
    let dr = class(c"DRDevice")?;
    // SAFETY: returns the device at that I/O registry path, or nil; `isValid` is NO once it is unplugged
    unsafe {
        let d: Option<Retained<AnyObject>> = msg_send![dr, deviceForIORegistryEntryPath: &*NSString::from_str(id)];
        d.filter(|d| msg_send![&**d, isValid])
    }
    .ok_or_else(|| "That drive is gone; pick it again.".to_string())
}

/// The disc in a drive.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaInfo {
    pub present: bool,
    pub kind: String,
    pub blank: bool,
    pub rewritable: bool,
    pub cd: bool,
    pub appendable: bool,
    pub write_protected: bool,
    pub total_sectors: u64,
    pub free_sectors: u64,
    /// Write speeds the drive offers for this disc, in sectors per second.
    pub speeds: Vec<i32>,
}

impl MediaInfo {
    /// One line for the dialog.
    pub fn describe(&self) -> String {
        if !self.present {
            return "No disc".into();
        }
        let state = if self.write_protected {
            "write-protected"
        } else if self.blank {
            "blank"
        } else if self.appendable {
            "has data, can add more"
        } else {
            "full or closed"
        };
        let free = if self.cd {
            super::clock(self.free_sectors as f64 / 75.0) + " free"
        } else {
            format!("{} MB free", self.free_sectors * DATA_BLOCK / 1_000_000)
        };
        format!("{} · {state} · {free}", self.kind)
    }
    pub fn check_audio(&self) -> Result<(), String> {
        if !self.present {
            return Err("There is no disc in the drive. Insert a blank CD-R.".into());
        }
        if !self.cd {
            return Err(format!("An audio CD needs a CD-R or CD-RW; the drive has a {}.", self.kind));
        }
        if !self.blank {
            return Err(if self.rewritable {
                "The CD-RW is not blank: erase it first.".into()
            } else {
                "The CD-R is not blank: insert a blank one.".into()
            });
        }
        Ok(())
    }
    pub fn check_data(&self) -> Result<(), String> {
        if !self.present {
            return Err("There is no disc in the drive.".into());
        }
        if self.write_protected {
            return Err("The disc is write-protected.".into());
        }
        if !self.blank {
            return Err(if self.rewritable {
                "The disc is not blank: erase it first.".into()
            } else {
                "The disc is not blank: insert a blank one.".into()
            });
        }
        Ok(())
    }
}

/// (name, cd) from `DRDeviceMediaTypeKey`'s value.
fn kind_name(t: &str) -> (&'static str, bool) {
    match t.trim_start_matches("DRDeviceMediaType") {
        "CDR" => ("CD-R", true),
        "CDRW" => ("CD-RW", true),
        "CDROM" => ("CD-ROM", true),
        "DVDPlusR" => ("DVD+R", false),
        "DVDPlusRW" => ("DVD+RW", false),
        "DVDPlusRDoubleLayer" => ("DVD+R DL", false),
        "DVDPlusRWDoubleLayer" => ("DVD+RW DL", false),
        "DVDR" => ("DVD-R", false),
        "DVDRW" => ("DVD-RW", false),
        "DVDRDualLayer" => ("DVD-R DL", false),
        "DVDRWDualLayer" => ("DVD-RW DL", false),
        "DVDRAM" => ("DVD-RAM", false),
        "DVDROM" => ("DVD-ROM", false),
        "BDR" => ("BD-R", false),
        "BDRE" => ("BD-RE", false),
        "BDROM" => ("BD-ROM", false),
        _ => ("disc", false),
    }
}

/// Bytes in the sector a speed counts (`BurnOptions::speed`): 2352 on a CD (75 a second = 1x), 2048 elsewhere.
fn speed_bytes(cd: bool) -> f64 {
    if cd {
        super::AUDIO_SECTOR as f64
    } else {
        DATA_BLOCK as f64
    }
}

/// The disc a drive's `status` describes.
fn media_from(status: &Dict) -> MediaInfo {
    let state = text(status, "DRDeviceMediaStateKey");
    let info = dict(status, "DRDeviceMediaInfoKey").filter(|_| state == key("DRDeviceMediaStateMediaPresent").to_string());
    let Some(m) = info else { return MediaInfo::default() };
    let (kind, cd) = kind_name(&text(&m, "DRDeviceMediaTypeKey"));
    let (blank, appendable) = (flag(&m, "DRDeviceMediaIsBlankKey"), flag(&m, "DRDeviceMediaIsAppendableKey"));
    let (erasable, over) = (flag(&m, "DRDeviceMediaIsErasableKey"), flag(&m, "DRDeviceMediaIsOverwritableKey"));
    let blocks = |k: &str| num(&m, k).unwrap_or(0.0).max(0.0) as u64;
    let (free, used) = (blocks("DRDeviceMediaBlocksFreeKey"), blocks("DRDeviceMediaBlocksUsedKey"));
    // a formatted DVD+RW has no "free" blocks: the ones it lets a burn write over count
    let free = if blank { free.max(blocks("DRDeviceMediaBlocksOverwritableKey")) } else { free };
    let mut speeds: Vec<i32> = get(status, "DRDeviceBurnSpeedsKey")
        .and_then(|a| {
            // SAFETY: checked to be an array; its items are checked below
            let a: Retained<NSArray<AnyObject>> = unsafe { Retained::cast_unchecked(a.downcast::<NSArray>().ok()?) };
            Some(a.iter().filter_map(|n| n.downcast_ref::<NSNumber>().map(|n| n.doubleValue())).collect::<Vec<f64>>())
        })
        .unwrap_or_default()
        .into_iter()
        // rounded up, so asking for it again never lands just under the drive's own step
        .map(|kb| (kb * 1000.0 / speed_bytes(cd) - 0.01).ceil() as i32)
        .filter(|s| *s > 0)
        .collect();
    speeds.sort_unstable();
    speeds.dedup();
    MediaInfo {
        present: true,
        kind: kind.into(),
        blank,
        rewritable: erasable,
        cd,
        appendable,
        write_protected: !(blank || appendable || erasable || over) && kind.contains("RAM"),
        total_sectors: free + used,
        free_sectors: free,
        speeds,
    }
}

/// What is in drive `id` right now.
pub fn media_info(id: &str) -> Result<MediaInfo, String> {
    autoreleasepool(|_| {
        let d = device(id)?;
        let t = std::time::Instant::now();
        loop {
            // SAFETY: `status` returns a dictionary
            let st: Option<Retained<Dict>> = unsafe { msg_send![&*d, status] };
            let Some(st) = st else { return Err("The drive is not available.".into()) };
            // a disc that was just put in is still being read: that is not "no disc"
            let busy = text(&st, "DRDeviceMediaStateKey") == key("DRDeviceMediaStateInTransition").to_string();
            if !busy || t.elapsed().as_secs() >= 20 {
                return Ok(media_from(&st));
            }
            nap();
        }
    })
}

pub fn eject(id: &str) -> Result<(), String> {
    autoreleasepool(|_| {
        let d = device(id)?;
        // SAFETY: plain calls answering YES when it worked; an empty drive opens its tray instead
        let ok: bool = unsafe {
            let ejected: bool = msg_send![&*d, ejectMedia];
            ejected || msg_send![&*d, openTray]
        };
        ok.then_some(()).ok_or_else(|| "The disc can't be ejected: a program is using it.".into())
    })
}

/// Quick-erase a rewritable disc (about a minute).
pub fn erase(id: &str, prog: &Progress) -> Result<(), String> {
    let m = media_info(id)?;
    if !m.rewritable {
        return Err("The disc in the drive is not rewritable (or there is none).".into());
    }
    let d = device(id)?;
    let c = class(c"DRErase")?;
    prog.set(0.0, "Erasing");
    autoreleasepool(|_| {
        // SAFETY: an erase object for a live device; it keeps itself going until `status` says done
        let e: Option<Retained<AnyObject>> = unsafe { msg_send![c, eraseForDevice: &*d] };
        let e = e.ok_or("The drive is not available.")?;
        // SAFETY: a documented string constant, then the start of an asynchronous job
        unsafe {
            let () = msg_send![&*e, setEraseType: &*key("DREraseTypeQuick")];
            let () = msg_send![&*e, start];
        }
        follow(&e, 0.0, prog)
    })
}

/// A quarter of a second, letting the framework's callbacks for this thread in.
fn nap() {
    use objc2_core_foundation::{kCFRunLoopDefaultMode, CFRunLoop};
    let t = std::time::Instant::now();
    let each = std::time::Duration::from_millis(250);
    // SAFETY: the calling thread's own run loop, in the default mode
    unsafe { CFRunLoop::run_in_mode(kCFRunLoopDefaultMode, each.as_secs_f64(), false) };
    std::thread::sleep(each.saturating_sub(t.elapsed())); // it returns at once when nothing is attached to it
}

/// What a burn's or erase's `status` says.
#[derive(Debug, PartialEq)]
enum Step {
    /// (the operation's own 0..1, below 0 when it can't say; what it is doing)
    Busy(f64, &'static str),
    Done,
    Failed(String),
}

fn step(st: &Dict) -> Step {
    let state = text(st, "DRStatusStateKey");
    let what = match state.trim_start_matches("DRStatusState") {
        "Done" => return Step::Done,
        "Failed" => return Step::Failed(failure(st)),
        "SessionOpen" | "TrackOpen" | "TrackWrite" => "Writing",
        "TrackClose" | "SessionClose" | "Finishing" => "Closing the disc",
        "Verifying" => "Verifying",
        "Erasing" => "Erasing",
        _ => "Preparing the drive",
    };
    Step::Busy(num(st, "DRStatusPercentCompleteKey").unwrap_or(-1.0), what)
}

/// A plain-words error for a failed burn (`DRCoreErrors.h`).
fn failure(st: &Dict) -> String {
    let e = dict(st, "DRErrorStatusKey");
    let code = e.as_ref().and_then(|e| num(e, "DRErrorStatusErrorKey")).unwrap_or(0.0) as i64 as u32;
    let said = e.as_ref().map(|e| text(e, "DRErrorStatusErrorStringKey")).unwrap_or_default();
    match code {
        0x8002_0020 | 0x8002_0022..=0x8002_0024 => "The drive is not available.".into(),
        0x8002_0021 | 0x8002_0040 => "Another program is using the drive.".into(),
        0x8002_0041 => "There is no disc in the drive.".into(),
        0x8002_0042..=0x8002_0044 | 0x8002_0046 => "The disc in the drive can't be written (wrong type, or not blank).".into(),
        0x8002_0045 => "The disc in the drive is not rewritable.".into(),
        0x8002_0060 => "The drive ran out of data while writing (buffer underrun).".into(),
        0x8002_0061 => "This Mac doesn't allow this account to burn discs.".into(),
        0x8002_0062 | 0x8002_0100 => "A file could not be read.".into(),
        0x8002_0063 => "The disc was written, but reading it back gave something else. Try another disc or a lower speed.".into(),
        0x8002_0066 => export::CANCELLED.into(),
        0x8002_006D | 0x8002_006E => "The drive could not write to this disc. Try another disc or a lower speed.".into(),
        _ if said.is_empty() => format!("Disc burning failed (0x{code:08X})"),
        _ => format!("Disc burning failed: {} (0x{code:08X})", said.trim().trim_end_matches('.')),
    }
}

/// Watch a running DRBurn / DRErase to its end, from `base` of `prog` up. Cancel aborts a burn (an erase can't be
/// stopped half way: the disc would be unusable) and waits for the drive to come to rest.
fn follow(job: &AnyObject, base: f32, prog: &Progress) -> Result<(), String> {
    let started = std::time::Instant::now();
    let can_abort = job.class().responds_to(sel!(abort));
    let mut aborted = false;
    loop {
        // SAFETY: both classes answer `status` with a dictionary, before, during and after the job
        let now = autoreleasepool(|_| unsafe {
            let st: Option<Retained<Dict>> = msg_send![job, status];
            st.map_or(Step::Busy(-1.0, "Preparing the drive"), |st| step(&st))
        });
        match now {
            Step::Done => return if aborted { Err(export::CANCELLED.into()) } else { Ok(()) },
            Step::Failed(e) => return Err(if aborted { export::CANCELLED.into() } else { e }),
            Step::Busy(..) if aborted => prog.set(prog.fraction(), "Stopping"),
            Step::Busy(f, what) => {
                let left = started.elapsed().as_secs_f64() * (1.0 - f) / f.max(1e-6);
                let left = if f > 0.03 && f < 1.0 { format!(" · {} left", super::clock(left)) } else { String::new() };
                let at = if f >= 0.0 { base + (0.99 - base) * f.min(1.0) as f32 } else { prog.fraction() };
                prog.set(at.max(prog.fraction()), format!("{what}{left}"));
            }
        }
        if prog.is_cancelled() && !aborted && can_abort {
            aborted = true;
            // SAFETY: checked above that the object has it; it returns at once
            let () = unsafe { msg_send![job, abort] };
        }
        nap();
    }
}

/// Burn `layout` (a DRTrack, or what a cue sheet became) and wait for it.
fn burn(dev: &AnyObject, layout: &AnyObject, opts: &BurnOptions, verify: bool, cd: bool, base: f32, prog: &Progress) -> Result<(), String> {
    let c = class(c"DRBurn")?;
    // SAFETY: documented calls on a burn object for a live device; the layout is one the framework made itself,
    // so `writeLayout:` has nothing to throw about. The reservation is given back whatever happens.
    unsafe {
        let b: Option<Retained<AnyObject>> = msg_send![c, burnForDevice: dev];
        let b = b.ok_or("The drive is not available.")?;
        let props = burn_properties(opts, verify, cd);
        let () = msg_send![&*b, setProperties: &*props];
        let () = msg_send![dev, acquireMediaReservation];
        let () = msg_send![&*b, writeLayout: layout];
        let r = follow(&b, base, prog);
        let () = msg_send![dev, releaseMediaReservation];
        r
    }
}

fn burn_properties(opts: &BurnOptions, verify: bool, cd: bool) -> Retained<NSMutableDictionary<NSString, AnyObject>> {
    let d = NSMutableDictionary::<NSString, AnyObject>::new();
    let set = |k: &str, v: &AnyObject| {
        // SAFETY: a string key (copied) and an object value
        let () = unsafe { msg_send![&*d, setObject: v, forKey: &*key(k)] };
    };
    set("DRBurnAppendableKey", &NSNumber::new_bool(!opts.close));
    set("DRBurnVerifyDiscKey", &NSNumber::new_bool(verify));
    set("DRBurnCompletionActionKey", &key(if opts.eject { "DRBurnCompletionActionEject" } else { "DRBurnCompletionActionMount" }));
    set("DRBurnFailureActionKey", &key("DRBurnFailureActionNone"));
    if opts.speed > 0 {
        set("DRBurnRequestedSpeedKey", &NSNumber::new_f32((opts.speed as f64 * speed_bytes(cd) / 1000.0) as f32));
    }
    d
}

/// ISO / Joliet volume labels are short and plain.
pub fn volume_label(s: &str) -> String {
    let v: String = s.chars().filter(|c| c.is_alphanumeric() || *c == ' ' || *c == '_' || *c == '-').take(15).collect();
    let v = v.trim().to_string();
    if v.is_empty() {
        "DISC".into()
    } else {
        v
    }
}

/// Copy a file or a folder's tree to `to`. On APFS a copy is a clone: no bytes move, no space is used.
fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    let e = |e: std::io::Error| format!("{}: {e}", from.display());
    if !from.is_dir() {
        return std::fs::copy(from, to).map(|_| ()).map_err(e);
    }
    std::fs::create_dir_all(to).map_err(e)?;
    for entry in std::fs::read_dir(from).map_err(e)?.flatten() {
        copy_tree(&entry.path(), &to.join(entry.file_name()))?;
    }
    Ok(())
}

/// Build the image and save it as `out` (`.iso`). Returns its blocks.
pub fn write_iso(volume: &str, items: &[DataItem], size: DiscSize, out: &Path, prog: &Progress) -> Result<u64, String> {
    // hdiutil images one folder: lay the disc out in the work folder first
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let work = crate::settings::Settings::cache_dir().join("burn").join(format!("iso-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let _cleanup = super::scopeguard(work.clone());
    let root = work.join("disc");
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    for it in items {
        let dir = it.dest.split(['/', '\\']).filter(|s| !s.is_empty() && *s != "..").fold(root.clone(), |d, part| d.join(part));
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        copy_tree(&it.src, &dir.join(it.src.file_name().ok_or("bad file name")?))?;
        if prog.is_cancelled() {
            return Err(export::CANCELLED.into());
        }
    }
    prog.set(0.1, "Writing the image");
    let made = work.join("disc.iso");
    let mut child = Command::new("/usr/bin/hdiutil")
        .args(["makehybrid", "-quiet", "-iso", "-joliet", "-udf", "-default-volume-name", &volume_label(volume), "-o"])
        .arg(&made)
        .arg(&root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("hdiutil: {e}"))?;
    let tail = export::stderr_tail(&mut child);
    export::wait_ffmpeg(&mut child, tail, prog).map_err(|e| e.replace("ffmpeg", "hdiutil"))?;
    let blocks = std::fs::metadata(&made).map_err(|e| e.to_string())?.len().div_ceil(DATA_BLOCK);
    super::check_data_capacity(blocks, size)?;
    // the cache folder and the target may be on different volumes
    let _ = std::fs::remove_file(out);
    std::fs::rename(&made, out).or_else(|_| std::fs::copy(&made, out).map(|_| ())).map_err(|e| format!("{}: {e}", out.display()))?;
    Ok(blocks)
}

/// A DRTrack that writes `items` straight from where they are: no image on the Mac's disk first.
fn data_track(volume: &str, items: &[DataItem]) -> Result<Retained<AnyObject>, String> {
    let (folders, files, tracks) = (class(c"DRFolder")?, class(c"DRFile")?, class(c"DRTrack")?);
    let ns = |p: &Path| NSString::from_str(&p.to_string_lossy());
    let made = |o: Option<Retained<AnyObject>>, what: &str| o.ok_or_else(|| format!("can't put {what} on the disc"));
    let named = |name: &str| -> Result<Retained<AnyObject>, String> {
        // SAFETY: an empty folder that exists only on the disc
        made(unsafe { msg_send![folders, virtualFolderWithName: &*NSString::from_str(name)] }, name)
    };
    let root = named(&volume_label(volume))?;
    let mut dirs: std::collections::HashMap<String, Retained<AnyObject>> = Default::default();
    // SAFETY (whole block): documented calls on objects made here; `addChild:` takes a file or folder object that
    // has no parent yet and a virtual folder, which each of these is.
    unsafe {
        for it in items {
            let (mut dir, mut path) = (root.clone(), String::new());
            for part in it.dest.split(['/', '\\']).filter(|s| !s.is_empty() && *s != "..") {
                path = format!("{path}/{part}");
                dir = match dirs.get(&path) {
                    Some(d) => d.clone(),
                    None => {
                        let d = named(part)?;
                        let () = msg_send![&*dir, addChild: &*d];
                        dirs.insert(path.clone(), d.clone());
                        d
                    }
                };
            }
            let child = made(if it.src.is_dir() { msg_send![folders, folderWithPath: &*ns(&it.src)] } else { msg_send![files, fileWithPath: &*ns(&it.src)] }, &it.src.display().to_string())?;
            let () = msg_send![&*dir, addChild: &*child];
        }
        // ISO 9660 | Joliet | UDF, as on Windows (the default adds HFS+)
        let () = msg_send![&*root, setExplicitFilesystemMask: 7u32];
        let t = made(msg_send![tracks, trackForRootFolder: &*root], volume)?;
        // no .DS_Store and friends
        let props: Retained<Dict> = msg_send![&*t, properties];
        let props: Retained<NSMutableDictionary<NSString, AnyObject>> = msg_send![&*props, mutableCopy];
        let () = msg_send![&*props, setObject: &*NSNumber::new_bool(true), forKey: &*key("DRSuppressMacSpecificFiles")];
        let () = msg_send![&*t, setProperties: &*props];
        Ok(t)
    }
}

/// Blocks a track needs.
fn track_blocks(track: &AnyObject) -> u64 {
    // SAFETY: a DRTrack; asks its producer for the size
    unsafe { msg_send![track, estimateLength] }
}

/// Burn a data disc (or, `test_only`, check everything and stop before writing).
pub fn burn_data(id: &str, volume: &str, items: &[DataItem], opts: &BurnOptions, test_only: bool, prog: &Progress) -> Result<String, String> {
    let m = media_info(id)?;
    let d = device(id)?;
    autoreleasepool(|_| {
        let track = data_track(volume, items)?;
        let msg = fits(track_blocks(&track), m.free_sectors)?;
        if test_only {
            return Ok(msg);
        }
        burn(&d, &track, opts, opts.verify, m.cd, 0.0, prog)?;
        Ok(format!("Burned {} MB", items.iter().map(|i| super::tree_bytes(&i.src)).sum::<u64>() / 1_000_000))
    })
}

/// Does a data disc of `blocks` fit in `free`? What a passed test says, or why not.
fn fits(blocks: u64, free: u64) -> Result<String, String> {
    let (need, have) = (blocks * DATA_BLOCK / 1_000_000, free * DATA_BLOCK / 1_000_000);
    if blocks > free {
        return Err(format!("Too big for the disc in the drive: {need} MB, it has {have} MB free."));
    }
    Ok(format!("Test passed: {need} MB fits the disc in the drive ({have} MB free); nothing was written"))
}

/// A cue sheet over the converted tracks, each its own file, the gaps as silence the drive writes.
fn burn_cue(raw: &[std::path::PathBuf], places: &[TrackPlace]) -> String {
    raw.iter()
        .zip(places)
        .enumerate()
        .map(|(i, (r, p))| {
            // the first track's 2 s are the disc's own (`LEAD_PREGAP`)
            let gap = p.start - p.gap_start;
            let gap = if i > 0 && gap > 0 { format!("    PREGAP {}\n", super::msf(gap)) } else { String::new() };
            format!("FILE \"{}\" BINARY\n  TRACK {:02} AUDIO\n{gap}    INDEX 01 00:00:00\n", r.display(), i + 1)
        })
        .collect()
}

/// What the framework makes of an image file (`.cue`, `.iso`): anything `writeLayout:` takes.
fn image_layout(path: &Path) -> Result<Retained<AnyObject>, String> {
    let c = class(c"DRBurn")?;
    // SAFETY: reads the file; nil when it can't (a missing .cue it takes for an empty one)
    let l: Option<Retained<AnyObject>> = unsafe { msg_send![c, layoutForImageFile: &*NSString::from_str(&path.to_string_lossy())] };
    l.filter(|_| path.is_file()).ok_or_else(|| format!("can't read {}", path.display()))
}

/// Burn converted tracks (raw CD audio, whole sectors) with the gaps of `places`, gapless included.
pub fn burn_audio(id: &str, raw: &[std::path::PathBuf], places: &[TrackPlace], opts: &BurnOptions, test_only: bool, prog: &Progress) -> Result<(), String> {
    let m = media_info(id)?;
    m.check_audio()?;
    let (need, free) = (super::total_sectors(places), m.free_sectors);
    if need > free {
        return Err(format!("Too long for the CD in the drive: {} of music, it has {} free.", super::clock(need as f64 / 75.0), super::clock(free as f64 / 75.0)));
    }
    if test_only {
        return Ok(());
    }
    let d = device(id)?;
    let cue = raw.first().ok_or("the playlist is empty")?.with_file_name("burn.cue");
    std::fs::write(&cue, burn_cue(raw, places)).map_err(|e| e.to_string())?;
    // (converting the songs was the first half; music is never read back: a CD's own error correction differs)
    autoreleasepool(|_| burn(&d, &*image_layout(&cue)?, opts, false, true, 0.5, prog))
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2::DefinedClass;

    fn tmpdir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("se-drutil-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// The image target: `hdiutil`'s hybrid image, then its directory read back
    /// with `iso_list` (Joliet names, nested folders, a playlist's songs + `.m3u8`).
    #[test]
    fn data_disc_image_lists_the_files() {
        let d = tmpdir("iso");
        let src = d.join("src");
        std::fs::create_dir_all(src.join("Album/Disc 1")).unwrap();
        std::fs::write(src.join("Album/Disc 1/01 Long name song.mp3"), vec![1u8; 5000]).unwrap();
        std::fs::write(src.join("Album/cover.jpg"), b"jpg").unwrap();
        let single = d.join("readme é.txt");
        std::fs::write(&single, b"hello disc").unwrap();
        let m3u = d.join("Road Trip.m3u8");
        std::fs::write(&m3u, super::super::disc_m3u8(&[("Song".into(), 3.0, "01 Long name song.mp3".into())])).unwrap();
        let items = vec![
            DataItem { src: src.join("Album"), dest: String::new() },
            DataItem { src: single.clone(), dest: String::new() },
            DataItem { src: m3u, dest: "Playlists/Road Trip".into() },
            DataItem { src: src.join("Album/Disc 1/01 Long name song.mp3"), dest: "Playlists/Road Trip".into() },
        ];
        let iso = d.join("out.iso");
        let prog = Progress::new();
        let blocks = write_iso("My Disc", &items, DiscSize::Cd80, &iso, &prog).unwrap();
        assert!(blocks > 0);
        assert_eq!(std::fs::metadata(&iso).unwrap().len(), blocks * DATA_BLOCK);
        let list = super::super::iso_list(&iso).unwrap();
        for want in [
            "Album/",
            "Album/Disc 1/",
            "Album/Disc 1/01 Long name song.mp3",
            "Album/cover.jpg",
            "Playlists/",
            "Playlists/Road Trip/",
            "Playlists/Road Trip/01 Long name song.mp3",
            "Playlists/Road Trip/Road Trip.m3u8",
            "readme é.txt",
        ] {
            assert!(list.iter().any(|x| x == want), "{want} missing from {list:?}");
        }
        assert_eq!(super::super::iso_read(&iso, "readme é.txt").unwrap(), b"hello disc");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A dictionary as the framework hands them out: string keys, any values.
    fn d(rows: &[(&str, &AnyObject)]) -> Retained<Dict> {
        let m = NSMutableDictionary::<NSString, AnyObject>::new();
        for (k, v) in rows {
            let () = unsafe { msg_send![&*m, setObject: *v, forKey: &*key(k)] };
        }
        unsafe { Retained::cast_unchecked(m) }
    }
    fn n(v: f64) -> Retained<NSNumber> {
        NSNumber::new_f64(v)
    }

    #[test]
    fn a_mac_without_a_burner_lists_none() {
        // (one with a burner lists it by name)
        let v = drives().unwrap();
        assert!(v.iter().all(|x| !x.id.is_empty() && !x.name.is_empty()), "{v:?}");
        assert!(media_info("IOService:/nowhere").unwrap_err().contains("gone"));
        assert!(eject("IOService:/nowhere").is_err());
        assert!(erase("IOService:/nowhere", &Progress::new()).is_err());
    }

    /// The constants come from the framework itself, so a renamed one would show here.
    #[test]
    fn the_frameworks_names_are_real() {
        class(c"DRBurn").unwrap();
        for k in ["DRDeviceMediaStateKey", "DRDeviceMediaIsErasableKey", "DRStatusStateKey", "DRStatusPercentCompleteKey", "DRErrorStatusErrorKey", "DRBurnFailureActionNone", "DRBurnRequestedSpeedKey", "DREraseTypeQuick", "DRSuppressMacSpecificFiles"] {
            let sym = std::ffi::CString::new(k).unwrap();
            assert!(!unsafe { libc::dlsym(libc::RTLD_DEFAULT, sym.as_ptr()) }.is_null(), "{k}");
            assert_eq!(key(k).to_string(), k);
        }
    }

    #[test]
    fn a_drives_status_becomes_the_disc_in_it() {
        let yes = NSNumber::new_bool(true);
        let speeds = NSArray::from_retained_slice(&[n(8467.2), n(1764.0), n(176.4)]);
        let present = key("DRDeviceMediaStateMediaPresent");
        let cdr = d(&[
            ("DRDeviceMediaTypeKey", &key("DRDeviceMediaTypeCDR")),
            ("DRDeviceMediaIsBlankKey", &yes),
            ("DRDeviceMediaIsAppendableKey", &yes),
            ("DRDeviceMediaBlocksFreeKey", &n(359_846.0)),
        ]);
        let m = media_from(&d(&[("DRDeviceMediaStateKey", &present), ("DRDeviceMediaInfoKey", &cdr), ("DRDeviceBurnSpeedsKey", &speeds)]));
        assert!(m.present && m.blank && m.cd && !m.rewritable && !m.write_protected);
        assert_eq!((m.kind.as_str(), m.free_sectors), ("CD-R", 359_846));
        assert_eq!(m.speeds, [75, 750, 3600], "1x, 10x and 48x");
        assert_eq!(m.describe(), "CD-R · blank · 79:58 free");
        assert!(m.check_audio().is_ok() && m.check_data().is_ok());
        // a used DVD+RW: erase first; its speed goes back to the drive as at least what it named
        let speeds = NSArray::from_retained_slice(&[n(22_160.0)]);
        let rw = d(&[
            ("DRDeviceMediaTypeKey", &key("DRDeviceMediaTypeDVDPlusRW")),
            ("DRDeviceMediaIsErasableKey", &yes),
            ("DRDeviceMediaIsOverwritableKey", &yes),
            ("DRDeviceMediaBlocksUsedKey", &n(2_295_104.0)),
        ]);
        let m = media_from(&d(&[("DRDeviceMediaStateKey", &present), ("DRDeviceMediaInfoKey", &rw), ("DRDeviceBurnSpeedsKey", &speeds)]));
        assert!(m.rewritable && !m.cd && m.check_data().unwrap_err().contains("erase"));
        assert!(m.check_audio().unwrap_err().contains("DVD+RW"));
        let o = BurnOptions { speed: m.speeds[0], eject: false, ..Default::default() };
        let p: Retained<Dict> = unsafe { Retained::cast_unchecked(burn_properties(&o, true, false)) };
        let kb = num(&p, "DRBurnRequestedSpeedKey").unwrap();
        assert!((22_160.0..22_164.0).contains(&kb), "{kb}");
        assert_eq!(text(&p, "DRBurnCompletionActionKey"), "DRBurnCompletionActionMount");
        assert!(!flag(&p, "DRBurnAppendableKey") && flag(&p, "DRBurnVerifyDiscKey"));
        // nothing in the drive
        assert_eq!(media_from(&d(&[("DRDeviceMediaStateKey", &key("DRDeviceMediaStateNone"))])), MediaInfo::default());
    }

    #[test]
    fn a_drive_is_named_and_a_reader_is_not_a_burner() {
        let caps = |w: bool| d(&[("DRDeviceCanWriteKey", &NSNumber::new_bool(w))]);
        let info = |w: bool| {
            d(&[
                ("DRDeviceVendorNameKey", &NSString::from_str("HL-DT-ST")),
                ("DRDeviceProductNameKey", &NSString::from_str("DVDRW  GX50N ")),
                ("DRDeviceWriteCapabilitiesKey", &caps(w)),
            ])
        };
        assert_eq!(drive_name(&info(true)).as_deref(), Some("HL-DT-ST DVDRW  GX50N"));
        assert_eq!(drive_name(&info(false)), None);
    }

    /// The cue sheet a drive burn uses, read back by the framework: track lengths, exact gaps, gapless.
    #[test]
    fn an_audio_cd_keeps_its_gaps() {
        let dir = tmpdir("cue");
        let raw: Vec<_> = [300u64, 450, 600].iter().enumerate().map(|(i, s)| {
            let p = dir.join(format!("{:02}.raw", i + 1));
            std::fs::write(&p, vec![i as u8; (s * super::super::AUDIO_SECTOR) as usize]).unwrap();
            p
        }).collect();
        for gap in [0.0, 1.5, 3.0] {
            let places = super::super::layout(&[300, 450, 600], gap);
            let cue = dir.join("burn.cue");
            std::fs::write(&cue, burn_cue(&raw, &places)).unwrap();
            let l = image_layout(&cue).unwrap();
            let l: Retained<Dict> = l.downcast::<NSDictionary>().map(|l| unsafe { Retained::cast_unchecked(l) }).unwrap();
            let tracks = get(&l, "_DRBurnCueLayout").unwrap().downcast::<NSArray>().unwrap();
            let tracks: Retained<NSArray<AnyObject>> = unsafe { Retained::cast_unchecked(tracks) };
            let of = |t: &AnyObject| -> (u32, u32, f32) {
                unsafe {
                    let (len, pre): (Retained<AnyObject>, Retained<AnyObject>) = (msg_send![t, length], msg_send![t, preGap]);
                    // (reads the track as a burn would: 0 when the data can't be produced - or came too fast to time)
                    let speed = || -> f32 { msg_send![t, testProductionSpeedForLength: 2352u32 * 300] };
                    (msg_send![&*len, sectors], msg_send![&*pre, sectors], (0..5).map(|_| speed()).fold(0.0, f32::max))
                }
            };
            let got: Vec<_> = tracks.iter().map(|t| of(&t)).collect();
            let g = (gap * 75.0_f64).ceil() as u32;
            assert_eq!(got.iter().map(|t| (t.0, t.1)).collect::<Vec<_>>(), [(300, 150), (450, g), (600, g)], "gap {gap}");
            assert!(got.iter().all(|t| t.2 > 0.0), "{got:?}");
        }
        assert!(image_layout(&dir.join("nope.cue")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The data disc a drive gets has room for the same files as the image of them, and its data can be made.
    #[test]
    fn a_data_track_holds_the_files() {
        let dir = tmpdir("track");
        std::fs::create_dir_all(dir.join("Album/Disc 1")).unwrap();
        std::fs::write(dir.join("Album/Disc 1/song.mp3"), vec![7u8; 3_000_000]).unwrap();
        std::fs::write(dir.join("cover é.jpg"), vec![1u8; 10_000]).unwrap();
        let items = [
            DataItem { src: dir.join("Album"), dest: String::new() },
            DataItem { src: dir.join("cover é.jpg"), dest: "Art/Big".into() },
            DataItem { src: dir.join("cover é.jpg"), dest: "Art".into() },
        ];
        let iso = dir.join("x.iso");
        let image = write_iso("Mix", &items, DiscSize::Cd80, &iso, &Progress::new()).unwrap();
        let t = data_track("Mix", &items).unwrap();
        let blocks = track_blocks(&t);
        assert!(blocks > 1480 && blocks.abs_diff(image) < 400, "{blocks} on the disc, {image} in the image");
        let speed: f32 = unsafe { msg_send![&*t, testProductionSpeedForLength: 2048u32 * 1000] };
        assert!(speed > 0.0);
        assert!(fits(blocks, 359_846).unwrap().contains("fits"));
        assert!(fits(blocks, 100).unwrap_err().contains("Too big"));
        assert!(image_layout(&iso).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A burn that goes through `steps`, one per question; aborted, it fails the way a real one does.
    struct Script {
        steps: Vec<(&'static str, f64)>,
        at: std::cell::Cell<usize>,
        aborted: std::cell::Cell<bool>,
        code: u32,
    }
    impl Script {
        fn next(&self) -> Retained<Dict> {
            let failed = |c: u32| d(&[("DRErrorStatusErrorKey", &n(c as i32 as f64))]);
            if self.aborted.get() {
                return d(&[("DRStatusStateKey", &key("DRStatusStateFailed")), ("DRErrorStatusKey", &failed(0x8002_0066))]);
            }
            let i = self.at.get();
            self.at.set((i + 1).min(self.steps.len() - 1));
            let (state, f) = self.steps[i];
            d(&[("DRStatusStateKey", &NSString::from_str(state)), ("DRStatusPercentCompleteKey", &n(f)), ("DRErrorStatusKey", &failed(self.code))])
        }
    }
    objc2::define_class!(
        // SAFETY: NSObject has no subclassing rules; no Drop
        #[unsafe(super(objc2::runtime::NSObject))]
        #[name = "SEFakeBurn"]
        #[ivars = Script]
        struct FakeBurn;
        impl FakeBurn {
            #[unsafe(method_id(status))]
            fn status(&self) -> Retained<Dict> {
                self.ivars().next()
            }
            #[unsafe(method(abort))]
            fn abort(&self) {
                self.ivars().aborted.set(true);
            }
        }
    );
    fn fake(steps: &[(&'static str, f64)], code: u32) -> Retained<FakeBurn> {
        use objc2::AnyThread;
        let this = FakeBurn::alloc().set_ivars(Script { steps: steps.to_vec(), at: Default::default(), aborted: Default::default(), code });
        unsafe { msg_send![super(this), init] }
    }

    #[test]
    fn a_burn_is_followed_to_its_end() {
        let run = [("DRStatusStatePreparing", -1.0), ("DRStatusStateTrackWrite", 0.5), ("DRStatusStateSessionClose", -1.0), ("DRStatusStateDone", 1.0)];
        let p = Progress::new();
        follow(&fake(&run, 0), 0.5, &p).unwrap();
        assert!((p.fraction() - 0.745).abs() < 0.01, "half of the second half, kept while closing: {}", p.fraction());
        assert_eq!(p.status(), "Closing the disc");
        // a failure is said in words
        let e = follow(&fake(&[("DRStatusStateFailed", 0.0)], 0x8002_0060), 0.0, &p).unwrap_err();
        assert!(e.contains("ran out of data"), "{e}");
        let e = follow(&fake(&[("DRStatusStateFailed", 0.0)], 0x8002_0068), 0.0, &p).unwrap_err();
        assert!(e.contains("0x80020068"), "{e}");
        // Cancel: abort, then wait for the drive
        let p = Progress::new();
        p.cancel.store(true, std::sync::atomic::Ordering::SeqCst);
        let b = fake(&[("DRStatusStateTrackWrite", 0.2)], 0);
        assert_eq!(follow(&b, 0.0, &p).unwrap_err(), export::CANCELLED);
    }

    #[test]
    fn volume_labels_are_short() {
        assert_eq!(volume_label("Summer Mix 2024: the best!"), "Summer Mix 2024");
        assert_eq!(volume_label("???"), "DISC");
    }
}
