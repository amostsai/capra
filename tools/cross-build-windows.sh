#!/usr/bin/env bash
set -euo pipefail
# Developer-only cross build. A successful PE still needs native Windows acceptance.
task_repo="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
task_cache="${CAPRA_WINDOWS_CACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/capra/windows}"
task_rust="${CAPRA_RUST_TOOLCHAIN:-${XDG_CACHE_HOME:-$HOME/.cache}/capra/toolchains/1.95.0}"
task_sdk="${CAPRA_WINDOWS_GSTREAMER_SDK:-$task_cache/development/PFiles64/gstreamer/1.0/msvc_x86_64}"
export PATH="$task_rust/bin:$task_cache/host/usr/lib/llvm-20/bin:$HOME/.local/bin:$PATH"
export LD_LIBRARY_PATH="$task_cache/host/usr/lib/x86_64-linux-gnu${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export XWIN_ARCH=x86_64
export XWIN_CACHE_DIR="$task_cache/xwin"
export PKG_CONFIG_ALLOW_CROSS=1
export PKG_CONFIG_PATH_x86_64_pc_windows_msvc="$task_sdk/lib/pkgconfig"
export PKG_CONFIG_LIBDIR_x86_64_pc_windows_msvc="$task_sdk/lib/pkgconfig"
export CARGO_TARGET_DIR="${CAPRA_WINDOWS_TARGET_DIR:-$task_cache/target}"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"
export RC_PATH="$task_cache/host/usr/lib/llvm-20/bin/llvm-rc"
export INCLUDE="$task_cache/xwin/xwin/sdk/include/um;$task_cache/xwin/xwin/sdk/include/shared;$task_cache/xwin/xwin/sdk/include/ucrt;$task_cache/xwin/xwin/crt/include"
export GPUI_FXC_PATH="$task_repo/tools/windows-fxc.sh"
export CAPRA_WINDOWS_CACHE="$task_cache"
test -f "$task_sdk/lib/pkgconfig/gstreamer-1.0.pc" || { echo 'Windows GStreamer SDK not staged' >&2; exit 1; }
command -v clang-cl >/dev/null
command -v lld-link >/dev/null
command -v cargo-xwin >/dev/null
python3 "$task_repo/tools/windows-gpui-cross.py" --repo "$task_repo" --cache "$task_cache" >/dev/null
cd "$task_cache/source"
# The local GPUI path patch deliberately updates only the isolated snapshot's lock.
exec cargo xwin build --offline --release --target x86_64-pc-windows-msvc "$@"
