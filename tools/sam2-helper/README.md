# se-sam2: the object-mask helper

Simple Editor's SAM 2 runner. A separate program, never linked into `simple-editor.exe`: the editor starts it
as a child process (`se-sam2 serve`) and talks JSON lines over stdin / stdout (the protocol is at the top of
`src/main.rs`; the editor's side is `src/engine/sam2.rs`).

It runs SAM 2.1 hiera-tiny as five ONNX graphs (vision encoder, mask decoder, memory encoder, memory
attention, object-pointer positions: the
[square-zero-labs export](https://huggingface.co/square-zero-labs/sam2.1-tiny-video-onnx), numerically checked
against the PyTorch video predictor by its authors) through ONNX Runtime, on the GPU with DirectML or on the
CPU. Frames come from `ffmpeg.exe` (rgb24 at 1024×1024), masks go out as 8-bit greyscale PNGs. The video
loop is SAM 2's: the prompted frame's memory plus the six most recent frames' memories (padded to seven
blocks) and up to sixteen object pointers condition every new frame; tracking runs forwards from the
prompted frame, then backwards in chunks of 24 frames.

## Build

`scripts/build-sam2.ps1` (plain `cargo build`; the dev profile is optimised) writes `dist/sam2/se-sam2.exe`
and updates its entry in `library/bin/sam2.json`. The add-on's other parts (ONNX Runtime and DirectML from
NuGet, the models from Hugging Face, each pinned by SHA-256) are fetched by the editor's installer.

Layout of an installed add-on (`%APPDATA%\SimpleEditor\bin\sam2`):

```
se-sam2.exe  onnxruntime.dll  onnxruntime_providers_shared.dll  DirectML.dll  sam2.json
models\vision_encoder.onnx  mask_decoder.onnx  memory_encoder.onnx  memory_attention.onnx  pointer_tpos.onnx  constants.json
licenses\...
```

## macOS

Same protocol, with `libonnxruntime.dylib` and CoreML (`src/mac.rs`). It runs on the CPU, ready for the first click in
under a second. On a Mac with 32 GB of memory or more it also prepares the GPU's copies of the graphs on a thread and
moves over between two frames; every reply says where it ran (`"device"`). `SE_SAM2_GPU=1` / `0` decides by hand, and
`--cpu` never starts the GPU. The mask decoder stays on the CPU.

Measured on an M1 Pro with 16 GB that was busy with other builds, with the same masks from both:

| | CPU | GPU |
|---|---|---|
| Per tracked frame | 5.5 to 11 s | 4.4 to 7.5 s |
| Memory | 3.7 GB | 9 to 11 GB |
| Until ready | 0.4 s | 75 to 100 s the first time, then from 6 s |
| Disk | - | 940 MB in `coreml-cache/` beside the program (uninstalling the add-on removes it) |

Build: `scripts/build-helpers-mac.sh se-sam2` (its header has the publishing steps).

## Knobs

- `--cpu`: never try DirectML.
- `SE_SAM2_CPU_GRAPHS=enc,dec,menc,mattn`: graphs kept on the CPU with DirectML on (default `dec`: on
  DirectML the decoder recompiles for every new number of click points, 48 s for the first click on an
  RTX 2060 Super; 1.4 s on the CPU).
- `SE_SAM2_OPT=0|1|2`: ONNX Runtime graph optimisation level (default all).

## Licences

| Part | Licence |
|---|---|
| this helper | MIT |
| SAM 2.1 weights (Meta, facebookresearch/sam2) and the ONNX export | Apache-2.0 |
| ONNX Runtime (`onnxruntime.dll`) | MIT |
| DirectML (`DirectML.dll`, NuGet Microsoft.AI.DirectML) | Microsoft DirectML redistributable terms (redistribution with applications allowed; not open source) |
| `ort` crate (Rust bindings) | MIT OR Apache-2.0 |
