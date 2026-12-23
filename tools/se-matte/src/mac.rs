//! The macOS half: ONNX Runtime with CoreML (the GPU and the Neural Engine) where Windows has DirectML.

use crate::{Args, Kind};
use ort::execution_providers::coreml::{CoreMLComputeUnits, CoreMLExecutionProvider, CoreMLModelFormat};
use ort::execution_providers::CPUExecutionProvider;
use ort::session::builder::GraphOptimizationLevel;
use ort::session::Session;
use std::path::PathBuf;

/// Beside the program, as onnxruntime.dll on Windows.
pub const RUNTIME: &str = "libonnxruntime.dylib";

/// Where CoreML keeps what it compiled (seconds of work for a big model), for this model file only: a new
/// download at the same path is compiled again. `SE_COREML_CACHE` moves it, "" = none.
fn cache(model: &std::path::Path) -> Option<PathBuf> {
    let root = match std::env::var_os("SE_COREML_CACHE") {
        Some(d) if d.is_empty() => return None,
        Some(d) => PathBuf::from(d),
        None => std::env::current_exe().ok()?.parent()?.join("coreml-cache"),
    };
    let m = std::fs::metadata(model).ok()?;
    let at = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    let dir = root.join(format!("{}-{}-{at}", model.file_stem()?.to_string_lossy(), m.len()));
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

/// `--ep auto` (MODNet: CoreML, else the CPU; BiRefNet: the CPU), `coreml`, `cpu`.
pub fn session(a: &Args) -> Result<(Session, &'static str), String> {
    let e = |e: ort::Error| e.to_string();
    let coreml = || -> Result<Session, String> {
        let mut ep = CoreMLExecutionProvider::default()
            .with_model_format(CoreMLModelFormat::MLProgram)
            .with_compute_units(CoreMLComputeUnits::CPUAndGPU); // the Neural Engine is slower here (45 against 25 ms)
        if let Some(d) = cache(&a.model) {
            ep = ep.with_model_cache_dir(d.display());
        }
        let mut b = Session::builder().map_err(e)?.with_optimization_level(GraphOptimizationLevel::Level3).map_err(e)?;
        if a.kind == Kind::Modnet {
            // CoreML splits a graph of unknown sizes into many small ones and is then slower than the CPU: say
            // the size, which is the same for every frame of a run
            let (w, h) = crate::input_size((-1, -1), a.w, a.h, 512);
            for (name, n) in [("batch_size", 1), ("height", h), ("width", w)] {
                b = b.with_dimension_override(name, n as i64).map_err(e)?;
            }
        }
        b.with_execution_providers([ep.build().error_on_failure()])
            .map_err(e)?
            .commit_from_file(&a.model)
            .map_err(e)
    };
    let cpu = || -> Result<Session, String> {
        let mut b = Session::builder().map_err(e)?.with_optimization_level(GraphOptimizationLevel::Level3).map_err(e)?;
        if a.threads > 0 {
            b = b.with_intra_threads(a.threads).map_err(e)?;
        }
        b.with_execution_providers([CPUExecutionProvider::default().build()]).map_err(e)?.commit_from_file(&a.model).map_err(e)
    };
    match a.ep.as_str() {
        "cpu" => cpu().map(|s| (s, "cpu")),
        "coreml" => coreml().map(|s| (s, "coreml")),
        // BiRefNet stays off CoreML (ONNX Runtime 1.23): the converter leaves out a parameter of its deformable
        // convolutions, and with that repaired a frame took 166 s and 17 GB of swap
        _ if a.kind == Kind::Birefnet => cpu().map(|s| (s, "cpu")),
        _ => match coreml() {
            Ok(s) => Ok((s, "coreml")),
            Err(d) => cpu().map(|s| (s, "cpu")).map_err(|c| format!("CoreML: {d}; CPU: {c}")),
        },
    }
}

/// The first frame compiles the model, and is where CoreML finds out it cannot run it: `auto` then goes on on
/// the CPU (the DirectML build does the same after its own first frame).
pub fn warm_up(a: &Args, s: &mut Session, ep: &mut &'static str, mut frame: impl FnMut(&mut Session) -> Result<(), String>) -> Result<(), String> {
    if *ep != "coreml" || a.ep != "auto" {
        return Ok(());
    }
    if let Err(e) = frame(s) {
        eprintln!("CoreML failed on the first frame, using the CPU: {e}");
        let cpu = Args { ep: "cpu".into(), model: a.model.clone(), ..*a };
        *s = session(&cpu)?.0;
        *ep = "cpu";
    }
    Ok(())
}
