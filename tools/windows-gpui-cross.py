#!/usr/bin/env python3
"""Prepare an isolated source snapshot with GPUI's host-only shader build corrected.

No shared Cargo/Rust source or global Cargo registry files are modified. The patch,
original build script hash and every snapshot input hash are recorded for review.
"""
import argparse
import difflib
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


parser = argparse.ArgumentParser()
parser.add_argument('--repo', type=Path, default=Path(__file__).resolve().parent.parent)
parser.add_argument('--cache', type=Path, default=Path(os.environ.get('CAPRA_WINDOWS_CACHE', Path.home() / '.cache/capra/windows')))
args = parser.parse_args()
repo, cache = args.repo.resolve(), args.cache.resolve()
stage = cache / 'source'
upstreams = list((Path(os.environ.get('CARGO_HOME', Path.home() / '.cargo')) / 'registry/src').glob('*/gpui-pre-windows-0.3.10'))
if len(upstreams) != 1:
    raise SystemExit('Expected the exact cached gpui-pre-windows 0.3.10 crate; run cargo fetch first')
original = upstreams[0] / 'build.rs'
text = original.read_text()
start = text.index('mod shader_compilation {')
end = text.rindex('\n#[cfg(all(target_os = "windows", not(debug_assertions)))]')
module = text[start:end]
registry_start = module.index('    /// Locate `binary`')
registry_end = module.index('    /// You can set the `GPUI_FXC_PATH`')
module = module[:registry_start] + module[registry_end:]
find_start = module.index('    fn find_fxc_compiler()')
find_end = module.index('    fn compile_shader_for_module(')
module = module[:find_start] + '''    fn find_fxc_compiler() -> String {
        let path = std::env::var("GPUI_FXC_PATH").expect("GPUI_FXC_PATH required for cross shader compilation");
        assert!(Path::new(&path).is_file(), "GPUI_FXC_PATH does not exist");
        path
    }

''' + module[find_end:]
patched = '''// Cross-build adapter: shader code and compile flags remain upstream's.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=GPUI_FXC_PATH");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("PROFILE").as_deref() == Ok("release") {
        shader_compilation::compile_shaders();
    }
}

''' + module

vendor = cache / 'gpui-pre-windows-0.3.10'
if not (vendor / 'build.rs').is_file() or (vendor / 'build.rs').read_text() != patched:
    if vendor.exists():
        shutil.rmtree(vendor)
    shutil.copytree(upstreams[0], vendor)
    (vendor / 'build.rs').write_text(patched)
patch = ''.join(difflib.unified_diff(text.splitlines(True), patched.splitlines(True), fromfile='gpui-pre-windows-0.3.10/build.rs', tofile='gpui-pre-windows-0.3.10/build.rs'))
(cache / 'gpui-windows-cross.patch').write_text(patch)

if stage.exists():
    shutil.rmtree(stage)
stage.mkdir(parents=True)
for name in ['Cargo.toml', 'Cargo.lock', 'build.rs', 'src', 'assets', 'tests', 'tools/windows-capra.ico']:
    source, destination = repo / name, stage / name
    destination.parent.mkdir(parents=True, exist_ok=True)
    if source.is_dir():
        shutil.copytree(source, destination, ignore=shutil.ignore_patterns('__pycache__', '*.pyc'))
    else:
        shutil.copy2(source, destination)
inputs = {str(p.relative_to(stage)): digest(p) for p in sorted(stage.rglob('*')) if p.is_file()}
# The changed lock belongs only to this snapshot. The shared lock is never updated.
with (stage / 'Cargo.toml').open('a') as manifest:
    manifest.write('\n[patch.crates-io]\ngpui-pre-windows = { path = ' + json.dumps(str(vendor)) + ' }\n')
provenance = {
    'sourceRepository': str(repo),
    'sourceCommit': subprocess.check_output(['git', '-C', str(repo), 'rev-parse', 'HEAD'], text=True).strip(),
    'dirtySource': bool(subprocess.check_output(['git', '-C', str(repo), 'status', '--porcelain'])),
    'sourceInputSha256': inputs,
    'originalGpuiBuildScriptSha256': digest(original),
    'patchedGpuiBuildScriptSha256': digest(vendor / 'build.rs'),
    'shaderPatchSha256': digest(cache / 'gpui-windows-cross.patch'),
    'description': 'GPUI build.rs uses the Windows target rather than Linux host to compile original HLSL via the SDK FXC under Wine; shaders and compiler flags unchanged.',
}
(cache / 'SOURCE-PROVENANCE.json').write_text(json.dumps(provenance, indent=2) + '\n')
print(stage)
