use super::tools_helpers::*;
use super::*;

pub(super) fn dispatch(app: &mut App, name: &str, args: &Value) -> Option<Result<Value, String>> {
    let prefix = name.split('.').next().unwrap_or("");
    if !matches!(prefix, "media") {
        return None;
    }
    pub(super) fn run(app: &mut App, name: &str, args: &Value) -> Result<Value, String> {
        match name {
            "media.import" => {
                let paths: Vec<PathBuf> = req(args.get("paths").and_then(|v| v.as_array()), "paths")?
                    .iter()
                    .filter_map(|v| v.as_str().map(PathBuf::from))
                    .collect();
                let ids = app.import_files(&paths);
                Ok(json!({"ok": true, "asset_ids": ids}))
            }
            "media.list" => super::media_api::list(&app.project, args), // ws:assistant-luau
            "media.set" => {
                let id = req(arg_u64(args, "id"), "id")?;
                let a = app.project.asset_mut(id).ok_or("no such asset")?;
                if let Some(d) = arg_str(args, "description") {
                    a.description = d.to_string();
                }
                if let Some(tags) = args.get("tags").and_then(|v| v.as_array()) {
                    a.tags = tags.iter().filter_map(|t| t.as_str().map(String::from)).collect();
                }
                if let Some(l) = arg_u64(args, "label") {
                    a.label = l.min(8) as u8;
                }
                if let Some(f) = arg_str(args, "folder") {
                    a.folder = f.to_string();
                }
                if let Some(m) = arg_str(args, "proxy") {
                    a.proxy = match m {
                        "on" => Some(true),
                        "off" => Some(false),
                        "auto" => None,
                        _ => return Err("proxy: auto | on | off".into()),
                    };
                }
                Ok(json!({"ok": true}))
            }
            _ => unreachable!(),
        }
    }
    Some(run(app, name, args))
}

// ---- ws:registries-schema-hooks ----
use crate::mcp::tools::{ToolDef, ToolKind, ToolOutcome};

macro_rules! row {
    ($name:literal, $kind:expr, $desc:literal, $args:expr) => {
        ToolDef {
            name: $name,
            desc: $desc,
            args: $args,
            kind: $kind,
            run: |a, v| dispatch(a, $name, v).unwrap().map(ToolOutcome::Done),
        }
    };
}

pub const TOOLS: &[ToolDef] = &[
    // media.import self-manages its own undo push (`App::import_files`) - wrapping it in the generic
    // Mutate snapshot/rollback would double-push, so it stays Read here just as it was absent from the
    // old hand-kept mutating-tool name list.
    row!("media.import", ToolKind::Read, "Import media files into the library; returns asset ids. A folder among the paths imports as a bin (its sub-folders nested bins) in the background and adds no ids - use media.import_folder to choose options or wait for it.", &["paths:array:true:absolute paths (files or folders)"]),
    ToolDef {
        name: "media.import_folder",
        desc: "Import a folder as a library bin named after it (bin_name overrides). linked=true (the default) links it instantly: nothing is scanned or probed, sub-folders show as nested bins, files are listed when a bin is opened (media.linked_bin action=list) and become assets only when used (dropped on the timeline, media.import of the file); the project saves just the folder + bin. linked=false imports every supported media file now, sorted naturally, sub-folders as nested bins up to 8 deep, skipping hidden/system and unsupported files (counted) and reusing files already in the library; it replies once the files are in (\"Imported 84 files into 'SFX' (3 skipped)\"). One undo step either way. media.list shows each asset's bin in `folder`.",
        args: &["path:string:true:absolute folder path", "bin_name:string:false:name of the top bin, default the folder's name", "linked:boolean:false:link the folder instead of importing every file (default true)", "recursive:boolean:false:linked=false only: sub-folders as nested bins, default true", "extensions:array:false:linked=false only: just these, e.g. [\"wav\", \"mp3\"]; default every supported type"],
        kind: ToolKind::Job,
        run: |app, args| {
            let dir = PathBuf::from(req(arg_str(args, "path"), "path")?);
            if !dir.is_dir() {
                return Err(format!("{} is not a folder", dir.display()));
            }
            let done = app.start_folder_import(&dir, crate::engine::folder_import::Options::from_args(args), false);
            Ok(ToolOutcome::Job(done, dir))
        },
    },
    ToolDef {
        name: "media.linked_bin",
        desc: "Linked bins (folders linked by media.import_folder). action=list (default): every linked bin with its folder and online state; with bin (\"Video Assets\" or a sub-bin \"Video Assets/SFX\") also that folder's sub-bins and files, each file with its asset id once it has been used. action=unlink drops the link (files already used stay as assets in a plain bin), relink points bin at path (a moved folder), refresh re-reads it, convert imports every file under it as assets and turns it into a regular bin (in the background; media.list shows them once in). One undo step per change.",
        args: &["action:string:false:list | unlink | relink | refresh | convert", "bin:string:false:the bin's name (required except for a plain list)", "path:string:false:relink: the folder's new location"],
        kind: ToolKind::Read,
        run: |app, args| linked_bin_tool(app, args),
    },
    row!("media.list", ToolKind::Read, "Library assets. With no arguments on a library of up to 100 assets: the array of every asset (id, name, path, kind, duration, width, height, tags, label, folder, description, used). Otherwise a page {total, offset, count, next_offset, assets} of the assets matching the filters, each with just `fields` (default id, name, kind, folder, duration, used, tags, label; \"all\" for every field: also path, ext, width, height, fps, codec, size, audio_streams, description, uses, parent, range, proxy). Read media.summary first on a big library.", &["kind:string:false:video | audio | image | html (a list or comma string for several)", "folder:string:false:a bin path; \"\" = the root", "nested:boolean:false:with folder: include sub-bins (default true)", "used:boolean:false:true = on a timeline, false = unused", "query:string:false:words that must all appear in the name, path, tags or description", "tags:array:false:must have all of these", "label:integer:false:0..8", "ext:string:false:file extensions, e.g. \"wav,mp3\"", "untagged:boolean:false:only assets without tags", "ids:array:false:only these", "fields:array:false:field names, or \"all\"", "sort:string:false:id | name | duration | kind | folder | ext | uses | label | size | created | recorded; '-name' = descending", "limit:integer:false:default 100, at most 5000", "offset:integer:false:skip this many"]),
    row!("media.set", ToolKind::Mutate, "Edit asset metadata.", &["id:integer:true:", "description:string:false:", "tags:array:false:strings", "label:integer:false:0..8", "folder:string:false:", "proxy:string:false:auto | on | off (per-source proxy; auto builds one only when decoding is too slow for real time)"]),
    // Job-kind: never routed through `dispatch` (they don't mutate the project directly, they write a
    // file) - `App::handle_tool` starts the job via `start_tool_job` and replies when it finishes.
    ToolDef {
        name: "media.convert",
        desc: "Convert a file with ffmpeg (gif/mp4/mov/mkv/webm/mp3/wav…); returns the output path when done (blocks up to 10 min).",
        args: &["path:string:true:source", "ext:string:true:target extension", "width:integer:false:", "height:integer:false:", "scaler:string:false:neighbor|bilinear|bicubic|lanczos"],
        kind: ToolKind::Job,
        run: |app, args| app.start_tool_job("media.convert", args).map(|(p, o)| ToolOutcome::Job(p, o)),
    },
    ToolDef {
        name: "export.video",
        desc: "Export the timeline to a file or an image sequence (blocks until done, up to 30 min); encoder/crf/audio/stem_by default to settings. audio=streams adds one audio track per stem after the mix (mp4/mov/mkv/m4v, else one mix); audio=stems writes '<name> stems/NN <stem>.wav' beside the file.",
        args: &[
            "path:string:true:",
            "guide:boolean:false:burn in the platform guide (default: the Export setting)",
            "captions:boolean:false:burn in the subtitles (default: the Export setting, else the preview's toggle)",
            "encoder:string:false:",
            "crf:integer:false:",
            "width:integer:false:",
            "height:integer:false:",
            "scaler:string:false:",
            "audio:string:false:mix | streams | stems",
            "stem_by:string:false:track | bus | role",
            "overflow:boolean:false:include what runs past the Max length (default: stop at it)",
            // ---- ws:gap-alpha-export ----
            "alpha:boolean:false:transparent background (mov = ProRes 4444, or encoder png / qtrle; webm = VP9; png / tiff sequences)",
            "format:string:false:png_sequence | jpg_sequence | tiff_sequence - path is then the folder, frames <folder>_00001.png",
            "every:integer:false:sequences: keep every Nth frame (default 1)",
            "in_out:boolean:false:only the In/Out range (default: the whole timeline)",
            "chapters:boolean:false:embed the timeline markers as chapters (mp4/mov/mkv/webm; default: the Export setting)",
        ],
        kind: ToolKind::Job,
        run: |app, args| app.start_tool_job("export.video", args).map(|(p, o)| ToolOutcome::Job(p, o)),
    },
    // ---- ws:registries-schema-hooks: new this wave ----
    ToolDef {
        name: "media.subclip",
        desc: "Create a subclip asset (a named in/out range into an existing library asset).",
        args: &["asset_id:integer:true:", "in:number:true:seconds", "out:number:true:seconds", "name:string:false:"],
        kind: ToolKind::Mutate,
        run: |app, args| {
            let asset_id = req(arg_u64(args, "asset_id"), "asset_id")?;
            let in_t = req(arg_f64(args, "in"), "in")?;
            let out_t = req(arg_f64(args, "out"), "out")?;
            let name = arg_str(args, "name").map(str::to_string);
            let id = app.project.add_subclip(asset_id, in_t, out_t, name).ok_or("no such asset, or an invalid range")?;
            Ok(ToolOutcome::Done(json!({"ok": true, "id": id})))
        },
    },
    // ---- ws:media-library ----
    ToolDef {
        name: "media.status",
        desc: "AssetStatus per asset id (Ready | Decoding | Offline | ProxyBuilding, with percent) from the same tick that drives the library badge.",
        args: &["id:integer:false:omit for every asset"],
        kind: ToolKind::Read,
        run: |app, args| {
            let one = |app: &App, a: &crate::model::Asset| {
                let s = app.asset_status(a.id);
                let pct = match s {
                    media_sync::AssetStatus::ProxyBuilding(p) => Some(p),
                    _ => None,
                };
                json!({"id": a.id, "path": a.path, "status": s.name(), "progress": pct})
            };
            Ok(ToolOutcome::Done(match arg_u64(args, "id") {
                Some(id) => one(app, app.project.asset(id).ok_or("no such asset")?),
                None => Value::Array(app.project.assets.iter().map(|a| one(app, a)).collect()),
            }))
        },
    },
    ToolDef {
        name: "media.relink",
        desc: "Relink offline assets: by file name, then by duration within one frame, inside dir (+ one level of subfolders); returns {relinked, still_missing}.",
        args: &["ids:array:true:asset ids", "dir:string:true:folder to search"],
        kind: ToolKind::Mutate,
        run: |app, args| {
            let ids = req(arg_ids(args, "ids"), "ids")?;
            let dir = PathBuf::from(req(arg_str(args, "dir"), "dir")?);
            if !dir.is_dir() {
                return Err(format!("{} is not a folder", dir.display()));
            }
            let (ok, missing) = media_sync::relink_assets(&mut app.project, &ids, &dir);
            app.offline_scan_at = None; // badges re-scan on the next frame
            Ok(ToolOutcome::Done(json!({"ok": true, "relinked": ok, "still_missing": missing})))
        },
    },
    ToolDef {
        name: "media.consolidate",
        desc: "Copy every asset from outside dir (default: the project's own folder) into it and repoint the paths - both halves run here, synchronously, as one undo step.",
        args: &["dir:string:false:defaults to the project's folder (the project must be saved)"],
        kind: ToolKind::Mutate,
        run: |app, args| {
            let dir = match arg_str(args, "dir") {
                Some(d) => PathBuf::from(d),
                None => media_sync::project_dir(app)?,
            };
            std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            let list = media_sync::consolidate_list(&app.project, &dir);
            let results = Project::consolidate_assets_copy(&dir, &list);
            let n = app.project.apply_consolidate(&results);
            let failed: Vec<Value> = results
                .iter()
                .filter_map(|(id, _, r)| r.as_ref().err().map(|e| json!({"id": id, "error": e})))
                .collect();
            app.offline_scan_at = None;
            Ok(ToolOutcome::Done(json!({"ok": true, "copied": n, "failed": failed, "dir": dir.to_string_lossy()})))
        },
    },
    ToolDef {
        name: "media.smart_bin",
        desc: "Manage Project.smart_bins: save the current library filter under a name, apply one (by index or name) to the library, list them, or delete one.",
        args: &["op:string:true:save|apply|list|delete", "name:string:false:for save/apply/delete", "id:integer:false:index, for apply/delete"],
        kind: ToolKind::Mutate,
        run: |app, args| {
            let op = req(arg_str(args, "op"), "op")?;
            let find = |app: &App| -> Result<usize, String> {
                if let Some(i) = arg_u64(args, "id") {
                    let i = i as usize;
                    return if i < app.project.smart_bins.len() { Ok(i) } else { Err(format!("no smart bin at index {i}")) };
                }
                let name = req(arg_str(args, "name"), "name or id")?;
                app.project.smart_bins.iter().position(|b| b.name == name).ok_or_else(|| format!("no smart bin '{name}'"))
            };
            match op {
                "save" => {
                    let name = req(arg_str(args, "name"), "name")?.to_string();
                    let bin = crate::model::SmartBin { name: name.clone(), query: library::bin_query(&app.library) };
                    app.project.smart_bins.retain(|b| b.name != name);
                    app.project.smart_bins.push(bin);
                    Ok(ToolOutcome::Done(json!({"ok": true, "index": app.project.smart_bins.len() - 1})))
                }
                "apply" => {
                    let i = find(app)?;
                    let q = app.project.smart_bins[i].query.clone();
                    library::apply_bin(&mut app.library, &q);
                    Ok(ToolOutcome::Done(json!({"ok": true, "query": q})))
                }
                "list" => Ok(ToolOutcome::Done(Value::Array(
                    app.project
                        .smart_bins
                        .iter()
                        .enumerate()
                        .map(|(i, b)| json!({"index": i, "name": b.name, "query": b.query}))
                        .collect(),
                ))),
                "delete" => {
                    let i = find(app)?;
                    app.project.smart_bins.remove(i);
                    Ok(ToolOutcome::Done(json!({"ok": true})))
                }
                _ => Err(format!("unknown op '{op}' (save | apply | list | delete)")),
            }
        },
    },
    ToolDef {
        name: "media.import_sequence",
        desc: "Detect the numbered still run `path` belongs to (3+ frames, same prefix/extension) and bake it to one video asset in the background; fires the `import` hook once when it lands.",
        args: &["path:string:true:one frame of the sequence", "fps:number:false:defaults to the project fps"],
        kind: ToolKind::Job,
        run: |app, args| {
            let path = PathBuf::from(req(arg_str(args, "path"), "path")?);
            let (prog, out) = media_sync::start_import_sequence(app, &path, arg_f64(args, "fps"))?;
            Ok(ToolOutcome::Job(prog, out))
        },
    },
    ToolDef {
        name: "library.select",
        desc: "Set the Library selection (asset ids) and the Media Browser selection (file paths); omit both to clear them.",
        args: &["ids:array:false:asset ids", "paths:array:false:files on disk (selected in the Media Browser pane)"],
        kind: ToolKind::Ui,
        run: |app, args| {
            let ids: Vec<Id> = arg_ids(args, "ids")
                .unwrap_or_default()
                .into_iter()
                .filter(|id| app.project.asset(*id).is_some())
                .collect();
            let paths: Vec<String> = args
                .get("paths")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect())
                .unwrap_or_default();
            // ids select in the Library, paths in the Media Browser (each pane owns its selection)
            let lib = &mut app.library;
            lib.selected = ids.last().copied();
            lib.sel_path = None;
            lib.seen_selected = lib.selected; // our own write: don't let show() collapse it again
            lib.sel_ids = ids;
            lib.sel_paths = Vec::new();
            let mb = &mut app.media_browser;
            mb.sel_path = paths.last().cloned();
            mb.sel_paths = paths;
            Ok(ToolOutcome::Done(json!({"ok": true, "ids": app.library.sel_ids, "paths": app.media_browser.sel_paths})))
        },
    },
    ToolDef {
        name: "library.columns",
        desc: "Get/set Settings.library_columns - the cells a list row shows after the name, in order.",
        args: &["columns:array:false:omit to just read; each one of kind|duration|fps|size|label|tags|proxy"],
        // Settings, not Project: Ui (a Mutate row would mark the project dirty for a settings change)
        kind: ToolKind::Ui,
        run: |app, args| {
            if let Some(cols) = args.get("columns").and_then(|v| v.as_array()) {
                let mut out = Vec::new();
                for c in cols {
                    let c = c.as_str().ok_or("columns: array of strings")?;
                    if !library::COLUMNS.contains(&c) {
                        return Err(format!("unknown column '{c}' ({})", library::COLUMNS.join(" | ")));
                    }
                    if !out.iter().any(|x| x == c) {
                        out.push(c.to_string());
                    }
                }
                app.settings.library_columns = out;
                app.settings.save();
            }
            Ok(ToolOutcome::Done(json!({"ok": true, "columns": app.settings.library_columns})))
        },
    },
    ToolDef {
        name: "media.batch_convert",
        desc: "Convert every id with the same options (the scripted batch path - the Convert… window stays single-target); starts one job per asset and returns their output paths at once.",
        args: &["ids:array:true:asset ids", "ext:string:true:target extension", "width:integer:false:", "height:integer:false:", "scaler:string:false:neighbor|bilinear|bicubic|lanczos"],
        // Read, not Job: one ToolOutcome::Job carries one handle, and this starts N - the app's own
        // convert-job poll imports each result; a script polls media.list for them.
        kind: ToolKind::Read,
        run: |app, args| {
            if media::ffpipe::ffmpeg_exe().is_none() {
                return Err(crate::media::ffpipe::missing("ffmpeg.exe not found").into());
            }
            let ids = req(arg_ids(args, "ids"), "ids")?;
            let ext = req(arg_str(args, "ext"), "ext")?.trim_start_matches('.').to_string();
            let out_size = match (arg_u64(args, "width"), arg_u64(args, "height")) {
                (Some(w), Some(h)) => Some((w as u32, h as u32)),
                _ => None,
            };
            let scaler = arg_str(args, "scaler").unwrap_or(&app.settings.export_scaler).to_string();
            let mut outputs = Vec::new();
            for id in ids {
                let src = PathBuf::from(&app.project.asset(id).ok_or_else(|| format!("no asset {id}"))?.path);
                let out = converted_path(&src, &ext);
                let opts = crate::engine::convert::ConvertOptions {
                    audio_streams: None,
                    src,
                    out: out.clone(),
                    encoder: app.settings.encoder.clone(),
                    crf: app.settings.crf,
                    preset: app.settings.preset.clone(),
                    out_size,
                    scaler: scaler.clone(),
                    gif_fps: 15,
                    target_bytes: None,
                    vf_extra: None,
                    af_extra: None,
                    range: None,
                };
                app.convert_jobs.push((crate::engine::convert::start_convert(opts), out.clone()));
                outputs.push(json!({"id": id, "path": out.to_string_lossy()}));
            }
            Ok(ToolOutcome::Done(json!({"ok": true, "started": outputs.len(), "outputs": outputs})))
        },
    },
];

/// `media.linked_bin`. Read-kind: it pushes its own undo step (like `media.import`), and `convert`'s import
/// runs in the background like a folder dropped on the window.
fn linked_bin_tool(app: &mut App, args: &Value) -> Result<ToolOutcome, String> {
    let action = arg_str(args, "action").unwrap_or("list");
    let bin = arg_str(args, "bin").map(str::to_string);
    let need_bin = || bin.clone().ok_or_else(|| format!("{action} needs bin"));
    let reply = |v: Value| Ok(ToolOutcome::Done(v));
    let linked = app.project.linked_bin_of(bin.as_deref().unwrap_or("")).cloned();
    if action != "list" && linked.is_none() {
        return Err(format!("'{}' is not a linked bin", bin.unwrap_or_default()));
    }
    match action {
        "list" => {
            let cache = app.library.linked.clone();
            cache.set_roots(app.project.linked_bins.iter().map(|b| b.path.as_str()));
            let bins: Vec<Value> = app
                .project
                .linked_bins
                .iter()
                .map(|b| json!({"bin": b.bin, "path": b.path, "online": std::path::Path::new(&b.path).is_dir()}))
                .collect();
            let Some(bin) = bin else { return reply(json!({"linked_bins": bins})) };
            let dir = app.project.linked_bin_dir(&bin).ok_or_else(|| format!("'{bin}' is not a linked bin"))?;
            let l = match cache.listing_now(&dir) {
                crate::engine::linked_bins::State::Ready(l) => l,
                _ => return Err(format!("{} is offline (relink it)", dir.display())),
            };
            let files: Vec<Value> = l
                .files
                .iter()
                .map(|f| json!({"path": f, "asset": app.project.asset_by_path(f).map(|a| a.id)}))
                .collect();
            let subs: Vec<String> = l.dirs.iter().map(|d| format!("{bin}/{d}")).collect();
            reply(json!({"bin": bin, "dir": dir, "bins": subs, "files": files, "linked_bins": bins}))
        }
        "refresh" => {
            let dir = app.project.linked_bin_dir(&need_bin()?).unwrap_or_default();
            app.library.linked.forget(&dir);
            reply(json!({"ok": true}))
        }
        "unlink" | "relink" => {
            let top = linked.map(|l| l.bin).unwrap_or_default();
            let before = app.project.to_json();
            if action == "unlink" {
                app.project.unlink_bin(&top);
            } else {
                let path = req(arg_str(args, "path"), "path")?;
                if !std::path::Path::new(path).is_dir() {
                    return Err(format!("{path} is not a folder"));
                }
                app.project.relink_bin(&top, path);
                app.offline_scan_at = None;
            }
            app.push_undo_labeled(before, if action == "unlink" { "Unlink bin" } else { "Relink bin" });
            app.after_edit();
            reply(json!({"ok": true, "bin": top}))
        }
        "convert" => {
            let top = linked.map(|l| l.bin).unwrap_or_default();
            app.convert_linked_bin(&top).ok_or("not a linked bin")?;
            reply(json!({"ok": true, "bin": top, "status": "importing in the background; media.list shows the assets once they are in"}))
        }
        _ => Err("action: list | unlink | relink | refresh | convert".into()),
    }
}

#[cfg(test)]
mod tests {
    use crate::mcp::tools::{find, input_schema, ToolKind};

    /// `media.import_folder` is a Job (it replies once the folder is in), takes the documented arguments, and
    /// its schema only requires `path`; `media.import` still takes `paths` and says folders are accepted.
    /// (No headless `App` exists - see tools_registry_tests.rs - so the run path is the engine's `scan`/`apply`
    /// plus the `Options::from_args` parse, both tested in engine/folder_import.)
    #[test]
    fn import_folder_tool_is_registered_with_its_arguments() {
        let t = find("media.import_folder").expect("registered");
        assert!(matches!(t.kind, ToolKind::Job));
        let schema = input_schema(t.args);
        for a in ["path", "recursive", "bin_name", "extensions", "linked"] {
            assert!(schema["properties"].get(a).is_some(), "{a} missing from {schema}");
        }
        assert_eq!(schema["required"], serde_json::json!(["path"]));
        assert!(find("media.import").unwrap().desc.contains("folder"));
        assert!(find("media.import").unwrap().args[0].starts_with("paths:"));
    }
}
