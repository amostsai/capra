#!/usr/bin/env python3
"""Run packaged Windows media tools under Wine; never substitutes for Windows 11."""
import argparse
import array
import math
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('package', type=Path)
    parser.add_argument('--cache', type=Path, default=Path.home() / '.cache/capra/windows')
    args = parser.parse_args()
    package, cache = args.package.resolve(), args.cache.resolve()
    wine = cache / 'wine/usr/lib/x86_64-linux-gnu/wine/wine'
    env = os.environ.copy()
    env.update(WINEPREFIX=str(cache / 'wine-prefix'), WINEDEBUG='-all')
    def win(path):
        return 'Z:' + str(path).replace('/', chr(92))
    def run(program, *arguments, timeout=120):
        result = subprocess.run([str(wine), str(program), *map(str, arguments)], env=env,
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=timeout)
        if result.returncode:
            raise RuntimeError(f'{program.name}: {result.returncode}\n{result.stderr.decode(errors="replace")}')
        return result.stdout
    # List all non-bundled imports, independently of the developer SDK PATH.
    local = {p.name.lower() for p in package.rglob('*.dll')}
    system = set()
    binaries = [package / 'capra.exe', *package.glob('*.dll'),
                * (package / 'gstreamer/lib/gstreamer-1.0').glob('*.dll'),
                package / 'gstreamer/libexec/gstreamer-1.0/gst-plugin-scanner.exe']
    for binary in binaries:
        imports = subprocess.check_output(['objdump', '-p', str(binary)], text=True)
        for name in re.findall(r'DLL Name:\s*(\S+)', imports):
            if name.lower() not in local:
                system.add(name.lower())
    with tempfile.TemporaryDirectory(prefix='capra-Wine-測試 ') as tmp:
        scratch = Path(tmp)
        env.update(WINEPATH=win(package) + ';' + win(package / 'gstreamer/bin'),
                   GST_PLUGIN_SYSTEM_PATH_1_0=win(package / 'gstreamer/lib/gstreamer-1.0'),
                   GST_PLUGIN_PATH_1_0='',
                   GST_PLUGIN_SCANNER=win(package / 'gstreamer/libexec/gstreamer-1.0/gst-plugin-scanner.exe'),
                   GST_REGISTRY_1_0=win(scratch / 'registry.bin'))
        inspect = package / 'gstreamer/bin/gst-inspect-1.0.exe'
        for plugin in ['d3d11screencapturesrc', 'wasapi2src', 'matroskamux', 'x264enc',
                       'voaacenc', 'aacparse', 'appsrc', 'identity', 'taginject', 'audiomixer']:
            run(inspect, plugin)
            print('PLUGIN_OK', plugin, flush=True)
        for exe in ('ffmpeg.exe', 'ffprobe.exe'):
            run(package / exe, '-version')
        mkv, mp4 = scratch / '雙音軌 test.mkv', scratch / '雙音軌 test.mp4'
        pipeline = ['-e', 'matroskamux', 'name=mux', '!', 'filesink', f'location={win(mkv).replace(chr(92), chr(47))}',
                    'videotestsrc', 'num-buffers=60', '!', 'video/x-raw,width=320,height=240,framerate=30/1',
                    '!', 'videoconvert', '!', 'x264enc', 'tune=zerolatency', 'speed-preset=ultrafast',
                    '!', 'h264parse', '!', 'queue', '!', 'mux.video_0']
        for index, freq in enumerate((440, 880)):
            pipeline += ['audiotestsrc', f'freq={freq}', 'samplesperbuffer=4800', 'num-buffers=20',
                         '!', 'audio/x-raw,rate=48000', '!', 'audioconvert', '!', 'voaacenc',
                         '!', 'aacparse', '!', 'queue', '!', f'mux.audio_{index}']
        run(package / 'gstreamer/bin/gst-launch-1.0.exe', *pipeline)
        run(package / 'ffmpeg.exe', '-v', 'error', '-n', '-i', win(mkv), '-map', '0', '-c', 'copy',
            '-metadata:s:a:0', 'handler_name=Desktop Audio', '-metadata:s:a:1', 'handler_name=Microphone', win(mp4))
        for media in (mkv, mp4):
            data = json.loads(run(package / 'ffprobe.exe', '-v', 'error', '-count_packets', '-show_streams', '-of', 'json', win(media)))
            audio = [s for s in data['streams'] if s['codec_type'] == 'audio']
            assert len(audio) == 2 and all(int(s['nb_read_packets']) > 10 for s in audio)
            for track in range(2):
                pcm = run(package / 'ffmpeg.exe', '-nostdin', '-v', 'error', '-i', win(media),
                          '-map', f'0:a:{track}', '-t', '1', '-ac', '1', '-ar', '48000', '-f', 'f32le', '-')
                samples = array.array('f', pcm)
                assert len(samples) >= 24000
                amplitudes = []
                for freq in (440, 880):
                    real = sum(value * math.cos(2 * math.pi * freq * i / 48000) for i, value in enumerate(samples))
                    imag = sum(value * math.sin(2 * math.pi * freq * i / 48000) for i, value in enumerate(samples))
                    amplitudes.append(math.hypot(real, imag) / len(samples))
                assert amplitudes[track] > .05 and amplitudes[1-track] < amplitudes[track] * .05, amplitudes
            run(package / 'ffmpeg.exe', '-nostdin', '-v', 'error', '-xerror', '-i', win(media), '-map', '0', '-f', 'null', '-')
        report = {'testedUtc': datetime.now(timezone.utc).isoformat(), 'host': 'Wine 10 on Ubuntu Linux',
                  'checks': ['Windows packaged plugins load', 'Windows FFmpeg/FFprobe start',
                             'GStreamer dual-AAC MKV encode, MP4 remux, all streams decode',
                             '440/880 Hz audio separation below 5% leakage', 'Chinese and space paths'],
                  'nonBundledImports': sorted(system),
                  'windows11InteractiveAcceptance': 'not tested',
                  'note': 'Import names are an audit inventory; Wine loading does not prove Windows 11 recording.'}
        (package / 'PACKAGE-CHECKS.json').write_text(json.dumps(report, indent=2))
        print('WINE_MEDIA_CHECKS_PASS', flush=True)


if __name__ == '__main__':
    main()
