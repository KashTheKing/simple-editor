#!/usr/bin/env bash
# macOS twin of build.sh: the Stem Separation add-on's program, one tar.gz per kind of Mac
#   se-demucs-macos-arm64.tar.gz   Apple silicon
#   se-demucs-macos-x64.tar.gz     Intel (AVX2 + FMA: every Mac that runs macOS 13)
#
# demucs.cpp (MIT, github.com/sevagh/demucs.cpp) at build.sh's commit, with Apple's clang. Eigen hands its matrix
# products to the system's Accelerate framework (a fifth less processor time than Eigen's own on an M1 Pro); no
# OpenMP: demucs_mt.cpp.main splits the song over its own threads. Nothing beside the program.
#
# Needs: git and the command line tools. Usage: tools/demucs-helper/build-mac.sh [out-dir] [arm64|x64 ...]
# SIGN_ID signs with a Developer ID (hardened runtime); without it the signature is ad hoc.
# Prints each "program" block; scripts/build-helpers-mac.sh runs this and writes the manifests.
set -euo pipefail
export LC_ALL=C # sources that are not UTF-8
HERE="$(cd "$(dirname "$0")" && pwd)"
COMMIT=$(sed -n 's/^COMMIT=\([0-9a-f]*\).*/\1/p' "$HERE/build.sh")
OUT="$(mkdir -p "${1:-target/demucs-helper}" && cd "${1:-target/demucs-helper}" && pwd)"
shift || true
ARCHS=${*:-arm64 x64}
SRC="$OUT/demucs.cpp"
SIGN_ID=${SIGN_ID:--}

[ -d "$SRC/.git" ] || git clone -q https://github.com/sevagh/demucs.cpp "$SRC"
git -C "$SRC" checkout -q --force "$COMMIT"
git -C "$SRC" submodule update -q --init --force --depth 1 vendor/eigen vendor/libnyquist vendor/demucs

# --- build.sh's patch 2 (patch 1 is for Windows' wide paths): the WAV codec only ---------------------------------
NQ="$SRC/vendor/libnyquist"
for c in WavPack Flac Vorbis Opus Musepack Mp3; do
  sed -i '' "/AddDecoderToTable(std::make_shared<${c}Decoder>());/d" "$NQ/src/Common.cpp"
done
grep -q 'make_shared<WavDecoder>' "$NQ/src/Common.cpp"
! grep -q 'make_shared<FlacDecoder>' "$NQ/src/Common.cpp"
if grep -q 'Opus File Encoding' "$NQ/src/Encoders.cpp"; then
  line=$(grep -n 'Opus File Encoding' "$NQ/src/Encoders.cpp" | cut -d: -f1)
  head -n $((line - 2)) "$NQ/src/Encoders.cpp" > "$NQ/src/Encoders.cpp.new"
  mv "$NQ/src/Encoders.cpp.new" "$NQ/src/Encoders.cpp"
fi

SOURCES=("$SRC"/src/*.cpp "$SRC/cli-apps/demucs_mt.cpp" "$NQ/src/Common.cpp" "$NQ/src/WavDecoder.cpp" "$NQ/src/Encoders.cpp")
# upstream's release flags (-Ofast is -O3 -ffast-math; clang warns about the name), minus -march=native
FLAGS=(-std=c++17 -O3 -ffast-math -fno-unsafe-math-optimizations -freciprocal-math -fno-signed-zeros -DNDEBUG -DEIGEN_USE_BLAS
  -I"$SRC/src" -I"$SRC/cli-apps" -I"$SRC/vendor/eigen" -I"$NQ/include" -I"$NQ/include/libnyquist" -I"$NQ/src"
  -w -ffile-prefix-map="$OUT"=. -mmacosx-version-min=13.0 -Wl,-dead_strip)

for arch in $ARCHS; do
  case "$arch" in
    arm64) CPU=(-arch arm64 -mcpu=apple-m1) ;;
    x64) CPU=(-arch x86_64 -march=x86-64-v3 -mtune=generic) ;;
    *) echo "unknown arch $arch" >&2; exit 1 ;;
  esac
  STAGE="$OUT/stage-$arch"
  rm -rf "$STAGE" && mkdir -p "$STAGE/licenses"
  echo "building demucs_mt.cpp.main ($arch)…" >&2
  objs=()
  pids=()
  mkdir -p "$OUT/obj-$arch"
  for s in "${SOURCES[@]}"; do
    o="$OUT/obj-$arch/$(basename "$s").o"
    objs+=("$o")
    xcrun clang++ "${FLAGS[@]}" "${CPU[@]}" -c "$s" -o "$o" &
    pids+=($!)
    if [ ${#pids[@]} -ge 4 ]; then wait "${pids[0]}"; pids=("${pids[@]:1}"); fi
  done
  for p in "${pids[@]}"; do wait "$p"; done
  exe="$STAGE/demucs_mt.cpp.main"
  xcrun clang++ "${FLAGS[@]}" "${CPU[@]}" "${objs[@]}" -framework Accelerate -o "$exe"
  strip "$exe"
  if [ "$SIGN_ID" = - ]; then codesign -f -s - "$exe"; else codesign -f -s "$SIGN_ID" --options runtime --timestamp "$exe"; fi

  cp "$SRC/LICENSE" "$STAGE/licenses/demucs.cpp-MIT.txt"
  cp "$SRC/vendor/demucs/LICENSE" "$STAGE/licenses/demucs-MIT.txt"
  cp "$SRC/vendor/eigen/COPYING.MPL2" "$STAGE/licenses/Eigen-MPL-2.0.txt"
  cp "$NQ/LICENSE" "$STAGE/licenses/libnyquist-BSD-2-Clause.txt"
  cat > "$STAGE/README.txt" <<EOF
Simple Editor - Stem Separation add-on (macOS $arch)

demucs.cpp (https://github.com/sevagh/demucs.cpp, MIT) at commit $COMMIT,
the Python-free C++ port of Demucs v4 (https://github.com/facebookresearch/demucs, MIT).
The htdemucs weights are a separate download (library/bin/demucs-mac-$arch.json, "model").

Built by tools/demucs-helper/build-mac.sh in the Simple Editor repository: ${CPU[*]}, macOS 13 or newer, Accelerate, no OpenMP.
Patch: libnyquist with its WAV decoder and WAV encoder only (no other codecs compiled).

Usage: demucs_mt.cpp.main <model file> <wav file> <out dir> <num threads>
Writes target_0_drums.wav, target_1_bass.wav, target_2_other.wav, target_3_vocals.wav (32-bit float).
Licences: licenses/
EOF
  # fixed times and order: the same compiler gives the same bytes (ad hoc: a timestamped signature never does)
  find "$STAGE" -exec touch -h -t 202401010000 {} +
  TGZ="$OUT/se-demucs-macos-$arch.tar.gz"
  rm -f "$TGZ"
  (cd "$STAGE" && find . -type f | LC_ALL=C sort | sed 's|^\./||' |
    COPYFILE_DISABLE=1 /usr/bin/tar -c --format ustar --uid 0 --gid 0 --no-xattrs -T - -f - | gzip -n -9 > "$TGZ")
  echo "$TGZ"
  cat <<EOF
  "program": {
    "url": "https://github.com/KashTheKing/simple-editor/releases/download/demucs-v1/se-demucs-macos-$arch.tar.gz",
    "sha256": "$(shasum -a 256 "$TGZ" | cut -d' ' -f1)",
    "size": $(/usr/bin/stat -f %z "$TGZ")
  },
EOF
done
