#!/usr/bin/env python3
"""Bundle a staged MSVC cross-build; does not claim native Windows verification."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import zipfile
import xml.etree.ElementTree as ET
from datetime import datetime, timezone


def sha(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def main():
    repo = Path(__file__).resolve().parents[1]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--cache', type=Path, default=Path.home() / '.cache/capra/windows')
    parser.add_argument('--output', type=Path, default=repo / 'dist/windows')
    parser.add_argument('--seal', action='store_true', help='Archive an already checked package and include its checksums')
    args = parser.parse_args()
    cache, output = args.cache.resolve(), args.output.resolve()
    if args.seal:
        stage = output / 'capra-windows-x64'
        if not (stage / 'PACKAGE-CHECKS.json').is_file():
            raise SystemExit('Run package checks before sealing')
        sums = ''.join(f'{sha(p)}  {p.relative_to(stage).as_posix()}\n' for p in sorted(stage.rglob('*')) if p.is_file() and p.name != 'SHA256SUMS')
        (stage / 'SHA256SUMS').write_text(sums)
        archive = output / 'capra-windows-x64.zip'
        with zipfile.ZipFile(archive, 'w', zipfile.ZIP_DEFLATED, compresslevel=6, strict_timestamps=False) as zipped:
            for path in sorted(stage.rglob('*')):
                if path.is_file():
                    zipped.write(path, path.relative_to(output))
        (output / 'capra-windows-x64.zip.sha256').write_text(f'{sha(archive)}  {archive.name}\n')
        print(archive)
        return
    lock = json.loads((repo / 'tools/windows-dependencies.json').read_text())
    for entry in (lock['runtime'], lock['development'], lock['ffmpeg']):
        archive = cache / entry['url'].rsplit('/', 1)[1]
        if sha(archive) != entry['sha256']:
            raise SystemExit(f'Unverified dependency: {archive}')
    provenance = json.loads((cache / 'SOURCE-PROVENANCE.json').read_text())
    for name, expected in provenance['sourceInputSha256'].items():
        if sha(repo / name) != expected:
            raise SystemExit(f'Cross-build snapshot differs from current source: {name}')
    binary = cache / 'target/x86_64-pc-windows-msvc/release/capra.exe'
    if binary.read_bytes()[:2] != b'MZ':
        raise SystemExit('Not a PE executable')
    output.mkdir(parents=True, exist_ok=True)
    stage = output / 'capra-windows-x64'
    if stage.exists():
        shutil.rmtree(stage)
    stage.mkdir()
    shutil.copy2(binary, stage / 'capra.exe')
    runtime = cache / 'runtime/PFiles64/gstreamer/1.0/msvc_x86_64'
    sdk = cache / 'development/PFiles64/gstreamer/1.0/msvc_x86_64'
    shutil.copytree(runtime, stage / 'gstreamer')
    # The optional Python bridge needs a separate Python installation and is unused.
    (stage / 'gstreamer/lib/gstreamer-1.0/gstpython.dll').unlink(missing_ok=True)
    for dll in (runtime / 'bin').glob('*.dll'):
        shutil.copy2(dll, stage / dll.name)
    shutil.copytree(sdk / 'share/licenses', stage / 'gstreamer/share/licenses', dirs_exist_ok=True)
    crt = cache / 'vc-crt-14.44.35211'
    crt_info = json.loads((crt / 'PROVENANCE.json').read_text())
    if sha(cache / 'VC_redist.x64.exe') != crt_info['redist']['sha256']:
        raise SystemExit('Unverified Microsoft redistributable')
    for name, expected in crt_info['fileHashes'].items():
        dll = crt / name
        if sha(dll) != expected:
            raise SystemExit(f'Unverified CRT: {name}')
        shutil.copy2(dll, stage / dll.name)
    licenses = stage / 'licenses'
    licenses.mkdir()
    notices = licenses / 'Microsoft-VC-redistributable'
    notices.mkdir()
    for payload in ET.parse(cache / 'vcredist-ux/0').getroot().iter():
        if payload.tag.endswith('Payload') and payload.attrib.get('FilePath', '').endswith('.rtf'):
            destination = notices.joinpath(*payload.attrib['FilePath'].replace(chr(92), '/').split('/'))
            destination.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(cache / 'vcredist-ux' / payload.attrib['SourcePath'], destination)
    (licenses / 'Microsoft-VC-redistributable/PROVENANCE.json').write_text(json.dumps(crt_info, indent=2))
    ffdir = licenses / 'ffmpeg'
    ffdir.mkdir()
    with zipfile.ZipFile(cache / lock['ffmpeg']['url'].rsplit('/', 1)[1]) as archive:
        for member in archive.infolist():
            path = Path(member.filename)
            if member.is_dir():
                continue
            if path.name in ('ffmpeg.exe', 'ffprobe.exe'):
                (stage / path.name).write_bytes(archive.read(member))
            elif 'bin' not in path.parts:
                destination = ffdir.joinpath(*path.parts[1:])
                destination.parent.mkdir(parents=True, exist_ok=True)
                destination.write_bytes(archive.read(member))
    for source, name in [('windows-capra.ico', 'capra.ico'), ('windows-launch.cmd', 'capra.cmd'), ('windows-shortcut.ps1', 'Create desktop shortcut.ps1'), ('windows-dependencies.json', 'DEPENDENCIES.json')]:
        shutil.copy2(repo / 'tools' / source, stage / name)
    shutil.copy2(repo / 'docs/windows-build.md', stage / 'README.md')
    shutil.copy2(repo / 'docs/studio-guide.md', stage / 'studio-guide.md')
    for note in (repo / 'docs').glob('validation-*.md'):
        shutil.copy2(note, stage / note.name)
    shutil.copy2(cache / 'SOURCE-PROVENANCE.json', stage / 'SOURCE-PROVENANCE.json')
    shutil.copy2(cache / 'gpui-windows-cross.patch', stage / 'gpui-windows-cross.patch')
    env = os.environ.copy()
    env['PATH'] = str(Path.home() / '.cache/capra/toolchains/1.95.0/bin') + os.pathsep + env['PATH']
    metadata = json.loads(subprocess.check_output(['cargo', 'metadata', '--offline', '--format-version', '1', '--filter-platform', 'x86_64-pc-windows-msvc'], cwd=cache / 'source', env=env))
    resolved = {node['id'] for node in metadata['resolve']['nodes']}
    crates = []
    for package in metadata['packages']:
        if package['id'] not in resolved or package['name'] == 'capra':
            continue
        crates.append({key: package[key] for key in ('name', 'version', 'license', 'repository')})
        root = Path(package['manifest_path']).parent
        for notice in root.iterdir():
            if notice.is_file() and notice.name.upper().startswith(('LICENSE', 'LICENCE', 'COPYING', 'NOTICE', 'COPYRIGHT')):
                destination = licenses / 'rust' / (package['name'] + '-' + package['version'])
                destination.mkdir(parents=True, exist_ok=True)
                shutil.copy2(notice, destination / notice.name)
    (licenses / 'Rust-dependencies.json').write_text(json.dumps(crates, indent=2))
    (stage / 'BUILD-INFO.json').write_text(json.dumps({
        'builtUtc': datetime.now(timezone.utc).isoformat(),
        'version': next(p['version'] for p in metadata['packages'] if p['name'] == 'capra'),
        'target': 'x86_64-pc-windows-msvc', 'buildHost': 'Ubuntu Linux cross-build',
        'sourceCommit': provenance['sourceCommit'], 'dirtySource': provenance['dirtySource'],
        'validation': 'Cross-build only. See PACKAGE-CHECKS.json if present. Native Windows 11 desktop acceptance pending.',
        'exeSha256': sha(binary),
    }, indent=2))
    # Checksum/archive happen separately after runtime checks, so the report is covered too.
    print(stage)


if __name__ == '__main__':
    main()
