"""One helper's library/bin/<name>-mac-<arch>.json, from the Windows manifest beside it: the same models and format,
the macOS program and ONNX Runtime in place of the Windows ones. Used by build-helpers-mac.sh:
helper_manifest.py <se-html|se-matte|se-sam2|demucs> <arm64|x64> <folder with the built files>"""
import hashlib
import json
import pathlib
import re
import sys

REPO = pathlib.Path(__file__).resolve().parents[2]
RELEASES = "https://github.com/KashTheKing/simple-editor/releases/download"
# ONNX Runtime 1.23.2 (Microsoft, MIT) out of its Python wheels: the one build for both kinds of Mac that has CoreML and
# starts on macOS 13 (its own minimum is 13.4). chatterbox and faster-whisper use the same version.
ORT = {
    "arm64": {
        "url": "https://files.pythonhosted.org/packages/1b/9e/f748cd64161213adeef83d0cb16cb8ace1e62fa501033acdd9f9341fff57/onnxruntime-1.23.2-cp312-cp312-macosx_13_0_arm64.whl",
        "size": 17195929, "sha256": "b8f029a6b98d3cf5be564d52802bb50a8489ab73409fa9db0bf583eabb7c2321"},
    "x64": {
        "url": "https://files.pythonhosted.org/packages/91/9d/a81aafd899b900101988ead7fb14974c8a58695338ab6a0f3d6b0100f30b/onnxruntime-1.23.2-cp312-cp312-macosx_13_0_x86_64.whl",
        "size": 19157705, "sha256": "218295a8acae83905f6f1aed8cacb8e3eb3bd7513a13fe4ba3b2664a19fc4a6b"},
}
ORT_LIB = "onnxruntime/capi/libonnxruntime.1.23.2.dylib"


def file_of(path):
    data = path.read_bytes()
    return {"size": len(data), "sha256": hashlib.sha256(data).hexdigest()}


def windows(name):
    return json.loads((REPO / f"library/bin/{name}.json").read_text(encoding="utf-8-sig"))


def crate_version(folder):
    return re.search(r'^version = "(.+)"', (REPO / f"tools/{folder}/Cargo.toml").read_text(), re.M)[1]


def se_html(arch, out):
    name, version = f"se-html-macos-{arch}", crate_version("se-html")
    protocol = int(re.search(r"PROTOCOL: \w+ = (\d+)", (REPO / "tools/se-html/src/proto.rs").read_text())[1])
    return "se-html", {"protocol": protocol, "url": f"{RELEASES}/se-html-v{version}/{name}", "version": version, "min_macos": "13.0", **file_of(out / name)}


def se_matte(arch, out):
    w, name, version = windows("bgremove"), f"se-matte-macos-{arch}", crate_version("se-matte")
    parts = []
    for p in w["parts"]:
        if p["id"] == "helper":
            p = {**p, "url": f"{RELEASES}/bgremove-v{version}/{name}", "save": "se-matte", **file_of(out / name)}
        elif p["id"] == "runtime":
            p = {"id": "runtime", "url": ORT[arch]["url"], "extract": [ORT_LIB, "onnxruntime/LICENSE", "onnxruntime/ThirdPartyNotices.txt"],
                 "size": ORT[arch]["size"], "sha256": ORT[arch]["sha256"], "license": "MIT (ONNX Runtime 1.23.2, Microsoft)"}
        parts.append(p)
    return "bgremove", {"name": w["name"], "version": version, "min_macos": "13.4", "parts": parts}


def se_sam2(arch, out):
    w, name, version = windows("sam2"), f"se-sam2-macos-{arch}", crate_version("sam2-helper")
    files = [
        {"url": f"{RELEASES}/se-sam2-v{version}/{name}", "path": "se-sam2", **file_of(out / name)},
        {**ORT[arch], "take": {
            ORT_LIB: "libonnxruntime.dylib",
            "onnxruntime/LICENSE": "licenses/onnxruntime-LICENSE.txt",
            "onnxruntime/ThirdPartyNotices.txt": "licenses/onnxruntime-ThirdPartyNotices.txt"}},
        *[f for f in w["files"] if f.get("path", "").startswith("models/")],
    ]
    licenses = {"se-sam2": w["licenses"]["se-sam2.exe"], "libonnxruntime.dylib": "MIT (Microsoft ONNX Runtime 1.23.2, PyPI onnxruntime)",
                **{k: v for k, v in w["licenses"].items() if k.startswith("SAM")}}
    return "sam2", {"name": w["name"], "version": w["version"], "min_macos": "13.4", "licenses": licenses, "files": files}


def demucs(arch, out):
    w, name = windows("demucs"), f"se-demucs-macos-{arch}.tar.gz"
    return "demucs", {
        "name": w["name"], "version": w["version"].replace("mingw1", f"macos-{arch}-1"), "min_macos": "13.0",
        "program": {"url": f"{RELEASES}/demucs-v1/{name}", **file_of(out / name)}, "model": w["model"],
        "license": re.sub(r"; built by .*", "; built by tools/demucs-helper/build-mac.sh with Apple clang", w["license"]),
    }


if __name__ == "__main__":
    which, arch, out = sys.argv[1], sys.argv[2], pathlib.Path(sys.argv[3])
    name, manifest = {"se-html": se_html, "se-matte": se_matte, "se-sam2": se_sam2, "demucs": demucs}[which](arch, out)
    path = out / f"library/bin/{name}-mac-{arch}.json"
    path.write_text(json.dumps(manifest, indent=2, ensure_ascii=False) + "\n")
    print(path.relative_to(REPO))
