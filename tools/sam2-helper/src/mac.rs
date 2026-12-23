//! The macOS half: ONNX Runtime with CoreML (the GPU) where Windows has DirectML.
//!
//! CoreML takes a minute or more to prepare these graphs the first time, then runs a tracked frame up to twice as fast
//! as the CPU, and holds 9 to 11 GB of memory where the CPU needs under 4. So the helper starts on the CPU, ready in
//! under a second for the first clicks. On a Mac with the memory for it (`gpu_fits`) it prepares the GPU's copies
//! on a thread and moves over when they are warm (`Later`).

use crate::{e, Sam, C, F, HW, M, MAX_PTRS, NUM_MASKMEM, R, S};
use ort::ep::coreml::{ComputeUnits, CoreML, ModelFormat};
use ort::session::{builder::GraphOptimizationLevel, Session};
use ort::value::Tensor;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::time::Instant;

/// Beside the program, as onnxruntime.dll on Windows.
pub const RUNTIME: &str = "libonnxruntime.dylib";

/// Where CoreML keeps the models it converted, for this model file only: a new download at the same path is
/// converted again. `SE_COREML_CACHE` moves it, "" = none.
fn cache(model: &Path) -> Option<PathBuf> {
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

pub fn session(path: &Path, gpu: bool) -> R<Session> {
    let t = Instant::now();
    let mut b = Session::builder().map_err(e)?.with_optimization_level(GraphOptimizationLevel::Level3).map_err(e)?;
    if gpu {
        let mut ep = CoreML::default().with_model_format(ModelFormat::MLProgram).with_compute_units(ComputeUnits::CPUAndGPU);
        if let Some(d) = cache(path) {
            ep = ep.with_model_cache_dir(d.display());
        }
        b = b.with_execution_providers([ep.build().error_on_failure()]).map_err(e)?;
    } else {
        let n = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        b = b.with_intra_threads(n.saturating_sub(1).max(1)).map_err(e)?;
    }
    let s = b.commit_from_file(path).map_err(|x| format!("{}: {x}", path.display()))?;
    eprintln!("se-sam2: {} on the {} in {} ms", path.file_name().unwrap_or_default().to_string_lossy(), if gpu { "GPU" } else { "CPU" }, t.elapsed().as_millis());
    Ok(s)
}

/// 32 GB of memory or more: the editor, the system and the user's other apps need theirs. `SE_SAM2_GPU=1` / `0` decides
/// by hand.
pub fn gpu_fits() -> bool {
    extern "C" {
        fn sysctlbyname(name: *const std::ffi::c_char, old: *mut u64, len: *mut usize, new: *const u8, new_len: usize) -> i32;
    }
    if let Some(v) = std::env::var_os("SE_SAM2_GPU") {
        return v != "0";
    }
    let (mut bytes, mut len) = (0u64, size_of::<u64>());
    // SAFETY: a NUL-terminated name and a buffer of the length given; hw.memsize is a 64-bit number
    let ok = unsafe { sysctlbyname(c"hw.memsize".as_ptr(), &mut bytes, &mut len, std::ptr::null(), 0) } == 0;
    ok && bytes >= 32 << 30
}

/// The GPU's copies of the vision encoder, memory encoder and memory attention, on their way. The mask decoder
/// stays on the CPU, as on Windows: every new number of clicks would be compiled again.
pub struct Later(Receiver<R<[Session; 3]>>);

impl Later {
    pub fn start(models: &Path) -> Later {
        let (tx, rx) = channel();
        let models = models.to_path_buf();
        std::thread::spawn(move || {
            let t = Instant::now();
            let r = load(&models);
            match &r {
                Ok(_) => eprintln!("se-sam2: the GPU is ready after {} ms", t.elapsed().as_millis()),
                Err(x) => eprintln!("se-sam2: CoreML unavailable ({x}); staying on the CPU"),
            }
            let _ = tx.send(r);
        });
        Later(rx)
    }
}

fn load(models: &Path) -> R<[Session; 3]> {
    let mut enc = session(&models.join("vision_encoder.onnx"), true)?;
    let mut menc = session(&models.join("memory_encoder.onnx"), true)?;
    let mut mattn = session(&models.join("memory_attention.onnx"), true)?;
    // the first run is another few seconds: not on the user's time
    let zero = |shape: &[usize]| Tensor::from_array((shape.to_vec(), vec![0f32; shape.iter().product()])).map_err(e);
    enc.run(ort::inputs!["pixel_values" => zero(&[1, 3, S, S])?]).map_err(e)?;
    menc.run(ort::inputs![
        "feats2" => zero(&[1, C, F, F])?,
        "high_res_mask" => zero(&[1, 1, S, S])?,
        "object_score_logits" => zero(&[1, 1])?,
        "binarize" => zero(&[])?,
    ])
    .map_err(e)?;
    let n = NUM_MASKMEM * HW + MAX_PTRS * (C / M);
    mattn
        .run(ort::inputs![
            "current_vision_features" => zero(&[HW, 1, C])?,
            "current_vision_position_embeddings" => zero(&[HW, 1, C])?,
            "memory" => zero(&[n, 1, M])?,
            "memory_pos" => zero(&[n, 1, M])?,
        ])
        .map_err(e)?;
    Ok([enc, menc, mattn])
}

impl Sam {
    /// Move to the GPU once it is ready. Between frames: both give the same masks.
    pub fn upgrade(&mut self) {
        let Some(r) = self.later.as_ref().and_then(|l| l.0.try_recv().ok()) else { return };
        self.later = None;
        if let Ok([enc, menc, mattn]) = r {
            (self.enc, self.menc, self.mattn) = (enc, menc, mattn);
            self.device = "gpu";
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_gpu_can_be_chosen_by_hand() {
        let auto = super::gpu_fits();
        std::env::set_var("SE_SAM2_GPU", "1");
        assert!(super::gpu_fits());
        std::env::set_var("SE_SAM2_GPU", "0");
        assert!(!super::gpu_fits());
        std::env::remove_var("SE_SAM2_GPU");
        assert_eq!(super::gpu_fits(), auto);
    }
}
