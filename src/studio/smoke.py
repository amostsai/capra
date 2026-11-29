#!/usr/bin/env python3
"""Run only against an isolated virtual desktop; never captures the user's screen/audio."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time

parser = argparse.ArgumentParser()
parser.add_argument('--compositor', default=os.environ.get('CAPRA_COMPOSITOR'))
parser.add_argument('--stress-seconds', type=int, default=0)
parser.add_argument('--artifacts', type=Path)
parser.add_argument('--width', type=int, default=640)
parser.add_argument('--height', type=int, default=480)
parser.add_argument('--test-binary', type=Path)
args = parser.parse_args()
root = Path(__file__).resolve().parents[2]
compositor = args.compositor or shutil.which('xcompmgr')
if not compositor:
    raise SystemExit('Install xcompmgr or pass --compositor /path/to/xcompmgr')
artifacts = args.artifacts or Path(tempfile.mkdtemp(prefix='capra-studio-smoke-'))
artifacts.mkdir(parents=True, exist_ok=True)
env = os.environ.copy()
env.pop('WAYLAND_DISPLAY', None)
env['XDG_SESSION_TYPE'] = 'x11'
env['CAPRA_STUDIO_ARTIFACT_DIR'] = str(artifacts.resolve())
xvfb = subprocess.Popen(['Xvfb', '-displayfd', '1', '-screen', '0', f'{args.width}x{args.height}x24', '-nolisten', 'tcp'], stdout=subprocess.PIPE, stderr=(artifacts/'xvfb.log').open('w'), text=True)
manager = None
try:
    display = xvfb.stdout.readline().strip()
    if not display.isdigit():
        raise SystemExit('Xvfb failed; inspect xvfb.log')
    env['DISPLAY'] = ':'+display
    manager = subprocess.Popen([compositor, '-n'], env=env, stdout=(artifacts/'compositor.log').open('w'), stderr=subprocess.STDOUT)
    time.sleep(.4)
    if manager.poll() is not None:
        raise SystemExit('Compositor failed; inspect compositor.log')
    base = [str(args.test_binary.resolve())] if args.test_binary else [str(root/'tools/cargo.sh'), 'test', '--no-default-features', '--lib']
    tail = ['--ignored', '--test-threads=1', '--nocapture']
    separator = [] if args.test_binary else ['--']
    subprocess.run(base+['native_x11_click_overlay_drawing_and_cleanup']+separator+tail, env=env, cwd=root, check=True)
    if args.stress_seconds:
        env['CAPRA_STUDIO_STRESS_SECONDS'] = str(args.stress_seconds)
        subprocess.run(base+['long_studio_x11_synthetic_multitrack']+separator+tail, env=env, cwd=root, check=True)
    print('Studio artifacts:', artifacts)
finally:
    if manager:
        manager.terminate()
        manager.wait()
    xvfb.terminate()
    xvfb.wait()
