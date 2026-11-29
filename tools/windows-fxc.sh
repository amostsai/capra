#!/usr/bin/env bash
set -euo pipefail
task_cache="${CAPRA_WINDOWS_CACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/capra/windows}"
export WINEPREFIX="$task_cache/wine-prefix"
export WINEDEBUG=-all
export WINEDLLOVERRIDES='d3dcompiler_47=n'
export CAPRA_WINDOWS_CACHE="$task_cache"
exec python3 - "$@" <<'PY'
import os, subprocess, sys
from pathlib import Path
cache = Path(os.environ['CAPRA_WINDOWS_CACHE'])
args = [('Z:' + a.replace('/', '\\')) if a.startswith(('/home/', '/tmp/')) else a for a in sys.argv[1:]]
raise SystemExit(subprocess.call([str(cache / 'wine/usr/lib/x86_64-linux-gnu/wine/wine'), str(cache / 'fxc/fxc.exe'), *args]))
PY
