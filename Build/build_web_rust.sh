#!/usr/bin/env bash
# Build a local distributable for the retail Rust browser runtime.
set -euo pipefail
root=$(cd -- "$(dirname -- "$0")/.." && pwd)
source_dir="$root/Web/engine"
build_dir="$root/out/web-rust-build"
public_dir="$build_dir/public"
cargo_features=()
case "${1:-}" in
    "") ;;
    --compiled)
        cargo_features=(--no-default-features --features compiled-scripts)
        public_dir="$build_dir/public-compiled"
        shift
        ;;
esac
if (( $# )); then
    printf 'Usage: %s [--compiled]\n' "$0" >&2
    exit 2
fi
toolchain=${HP2_WEB_TOOLCHAIN:-nightly}
export PATH="${EMSCRIPTEN:-$HOME/Code/emsdk/upstream/emscripten}:$PATH"
export CARGO_TARGET_DIR="${HP2_WEB_CARGO_TARGET_DIR:-$build_dir/target}"
test "$(rustc "+$toolchain" -V | awk '{print $3}')" = "(3e92e1a2d"
emcc --version | grep -q ' 6\.0\.10 '
mkdir -p "$build_dir/deps" "$public_dir/boot-dist"

if [[ ! -f "$build_dir/deps/.patch-ok" ]] || ! cmp -s "$source_dir/wgpu-emscripten.patch" "$build_dir/deps/.patch-ok"; then
    python3 - "$root/Cargo.lock" "$build_dir" <<'PY'
from pathlib import Path
from urllib.request import urlretrieve
import hashlib
import os
import shutil
import subprocess
import sys
import tomllib

lock, root = map(Path, sys.argv[1:])
packages = tomllib.loads(lock.read_text())["package"]
cache = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")) / "registry/cache"
for name in ("wgpu", "wgpu-hal"):
    version = "30.0.1"
    checksum = next(p["checksum"] for p in packages if p["name"] == name and p["version"] == version)
    filename = f"{name}-{version}.crate"
    archive = next(cache.glob(f"*/{filename}"), root / filename)
    if not archive.exists():
        urlretrieve(f"https://static.crates.io/crates/{name}/{filename}", archive)
    with archive.open("rb") as file:
        if hashlib.file_digest(file, "sha256").hexdigest() != checksum:
            raise SystemExit(f"Checksum failed: {archive}")
    destination = root / "deps" / f"{name}-{version}"
    if destination.exists():
        shutil.rmtree(destination)
    subprocess.run(["tar", "-xf", str(archive), "-C", str(destination.parent)], check=True)
PY
    patch -d "$build_dir/deps" -p1 < "$source_dir/wgpu-emscripten.patch"
    cp "$source_dir/wgpu-emscripten.patch" "$build_dir/deps/.patch-ok"
fi

export RUSTFLAGS='-C link-arg=-sFORCE_FILESYSTEM=1 -C link-arg=-sMODULARIZE=1 -C link-arg=-sEXPORT_ES6=1 -C link-arg=-sEXPORTED_RUNTIME_METHODS=FS,callMain,HEAPF32 -C link-arg=-sINVOKE_RUN=0 -C link-arg=-sSTACK_SIZE=8388608'
exports=_main,_hp2_web_frame,_hp2_web_pointer,_hp2_web_key,_hp2_web_audio,_hp2_web_menu_pointer,_hp2_web_player_position
exports+=,_hp2_web_verify_buffer,_hp2_web_verify_begin,_hp2_web_verify_next,_hp2_web_verify_file,_hp2_web_verify_text_ptr,_hp2_web_verify_text_len
cargo "+$toolchain" rustc --locked -Z build-std=std,panic_abort -Z json-target-spec \
    --manifest-path "$source_dir/Cargo.toml" --target "$source_dir/wasm64-unknown-emscripten.json" --release ${cargo_features[@]+"${cargo_features[@]}"} -- \
    -C link-arg=-lidbfs.js -C link-arg=-sALLOW_MEMORY_GROWTH=1 -C link-arg=--profiling-funcs \
    -C link-arg=-sMIN_WEBGL_VERSION=2 -C link-arg=-sMAX_WEBGL_VERSION=2 \
    -C "link-arg=-sEXPORTED_FUNCTIONS=$exports"
python3 - "$CARGO_TARGET_DIR" "$public_dir" <<'PY'
from pathlib import Path
import shutil
import sys

target, public = map(Path, sys.argv[1:])
release = target / "wasm64-unknown-emscripten" / "release"
source = max(release.rglob("hp2_browser_boot_probe.js"), key=lambda path: path.stat().st_mtime_ns)
program = source.read_text()
shader_length = 'var len=length?Number(HEAPU64[(length+i*8)/8]):undefined'
if program.count(shader_length) != 1:
    raise SystemExit("Unexpected Emscripten 6.0.10 shader-length glue")
program = program.replace(shader_length, 'var len=length?HEAP32[(length+i*4)/4]:undefined')
(public / "boot-dist" / source.name).write_text(program)
shutil.copy2(source.with_suffix(".wasm"), public / "boot-dist")
PY
cp "$root/Web/retail-rust.html" "$public_dir/index.html"
cp "$root/Web/retail-input.mjs" "$public_dir/"
printf 'Staged Rust web game: %s\n' "$public_dir"
