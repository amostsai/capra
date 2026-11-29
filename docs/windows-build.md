# Windows 11 x64 build and portable package

The supported Windows target is `x86_64-pc-windows-msvc`. A cross-compiled PE file or a checked-in workflow is not evidence that recording works on Windows 11. `BUILD-INFO.json` records the build host and source revision; `PACKAGE-CHECKS.json` records the checks actually executed. Interactive acceptance below must be recorded separately.

## Build on Windows

Install Visual Studio 2022 Build Tools with **Desktop development with C++**, the x64 MSVC compiler, Windows SDK and CMake. Install Rust **1.95.0** and target `x86_64-pc-windows-msvc`. Use an x64 Developer PowerShell; ordinary PowerShell does not expose the compiler and redistribution directories. PowerShell 7 is recommended.

From the repository root:

```powershell
rustup toolchain install 1.95.0 --profile minimal --target x86_64-pc-windows-msvc
rustup override set 1.95.0
./tools/build-windows.ps1
```

The script downloads and SHA256-verifies the exact entries in `tools/windows-dependencies.json`:

| Dependency | Build |
| --- | --- |
| GStreamer runtime and development SDK | 1.26.11, MSVC x86_64, official MSI packages |
| FFmpeg and FFprobe | BtbN 8.1.3-34-ga35157abb9, `autobuild-2026-11-07-12-47`, win64 GPL |
| VC release CRT | From the active Visual Studio installation; actual DLL hashes are in the package |

MSIs are administratively extracted to `%LOCALAPPDATA%\capra-build-cache`; this does not install GStreamer system-wide. Set `-Cache` and `-Output` to use other directories. Downloads and installed SDK files are not trusted without matching the pinned manifest. `-SkipBuild` packages an existing release executable but still performs package checks; it must only be used with a known matching build.

The build runs native library tests, builds the GUI release executable, and packages the GStreamer DLLs, plugins, scanner and data files, FFmpeg/FFprobe, the custom capra icon, shortcut creator and notices. GStreamer DLLs and VC CRT DLLs are placed next to `capra.exe` so the Windows process loader can find them before Rust initialization. The complete plugin tree remains in `gstreamer\lib\gstreamer-1.0`.

Package verification checks recursive DLL imports, the required screen/audio/encoder/mux plugins, a real synthetic video with two AAC tracks in MKV, an MP4 remux preserving both tracks, decodeability and Chinese/space paths. These checks do not activate a display capture, microphone or application loopback session. Source-level functional tests and interactive acceptance remain necessary.

Output: `dist\windows\capra-windows-x64.zip`, its `.sha256`, and an unpacked staging directory. Each file has a hash in the included `SHA256SUMS`. The package is unsigned. The manual `.github/workflows/windows.yml` runs the same native procedure on Windows Server 2022; a successful run proves the recorded checks on that host, and requires a separate Windows 11 desktop test. The workflow does not publish a release. No workflow run has been requested merely by adding the file.

## Run the portable application

Extract the complete ZIP to a writable folder and double-click **capra.cmd**. Keep the entire directory together. The launcher sets private GStreamer paths and a per-user registry cache; it does not modify global PATH. Do not copy out just `capra.exe`. If desired, run **Create desktop shortcut.ps1** from PowerShell to create a capra shortcut with the custom logo. Moving the extracted folder requires recreating that shortcut.

Settings use `%APPDATA%\capra`; recordings default to the user's Videos folder. Normal user rights suffice. For application audio capture, Windows 11 provides process loopback; hardware, drivers and actual audio sessions still affect availability.

## Windows 11 acceptance record

On a Windows 11 x64 desktop, record the OS build, GPU, audio devices, package SHA256 and source commit, then test:

- GUI start, custom icon/shortcut and real primary-monitor desktop capture. The current Windows source captures monitor index 0; window and secondary-monitor selection are not implemented.
- Start/stop, immediate close during stop, cancel source selection, EOS completion and MKV recovery after forced termination.
- Desktop and microphone with distinct signals, track names/order, mute/no-sound/source-disabled cases, MP4 conversion and retention preferences.
- Include/exclude two applications, child processes, restarts and new streams; verify excluded signals are absent, local playback stays audible and route failures stop safely.
- Clicks/keyboard hints, all drawing tools, click-through/Escape, fade/undo/clear and persistent masks; inspect decoded video pixels while moving/resizing masks.
- Chinese and space paths, pre-existing output names, low disk space, negative monitor coordinates and mixed DPI.
- A continuous one-hour real capture with both audio tracks, effects and synchronization measurements.

Mark each result with actual observations. A passing synthetic check does not substitute for any of these desktop tests.

## Dependency licenses and sources

GStreamer packages retain their bundled notices under `gstreamer\share`; FFmpeg's complete accompanying non-binary files are copied under `licenses\ffmpeg`. The package also contains the Visual Studio license from the build machine and the exact dependency URL/hash manifest. Do not discard these files when repackaging.

Official GStreamer sources and licenses: <https://gstreamer.freedesktop.org/src/> and <https://gstreamer.freedesktop.org/documentation/frequently-asked-questions/licensing.html>. The pinned FFmpeg build provenance and scripts are at <https://github.com/BtbN/FFmpeg-Builds/releases/tag/autobuild-2026-11-07-12-47> and <https://github.com/BtbN/FFmpeg-Builds>. FFmpeg source is <https://github.com/FFmpeg/FFmpeg/commit/a35157abb9>. Preserve applicable GPL/LGPL notices and provide corresponding source for redistributed GPL/LGPL components according to their licenses; a binary dependency manifest alone is not corresponding source. This repository currently has no top-level project license; no license for capra itself is invented by the packager.

## Linux cross-build status

Version 0.2.0 was cross-built successfully using user-local Clang/LLD, cargo-xwin, the official Rust Windows standard library and the exact GStreamer SDK, without changing host packages. Cross-building can reveal source/link errors and produce an actual PE, but this Linux host has no Windows 11 VM. A private Wine 10 runtime is used for shader compilation and packaged media-tool checks. Any such executable must remain explicitly unverified for desktop recording until the Windows acceptance above has run.

The cross-build uses `tools/cross-build-windows.sh` with a user-local cache. `tools/windows-gpui-cross.py` snapshots the source and patches only the isolated GPUI build script: it compiles upstream HLSL for the Windows target using SDK FXC under Wine. No global Cargo registry files change. The source hashes and exact build-script patch are included with the package.

`python3 tools/package-windows-cross.py` bundles the staged executable and verified dependencies. `python3 tools/test-windows-cross.py dist/windows/capra-windows-x64` exercises the packaged Windows media tools under Wine, records non-bundled imports, and writes `PACKAGE-CHECKS.json` only on success. These results are explicitly labeled Wine; no desktop/WASAPI acceptance is inferred. The cross package carries Microsoft VC redistributable 14.44.35211 release DLLs extracted from the official, SHA256-verified redistributable and its multilingual license notices.

The optional GStreamer Python plugin bridge is omitted because capra does not use Python plugins. Wine GUI startup is not validated: the local Wine 10 runtime lacks the Windows system ICU forwarder `icuuc.dll` ([Microsoft ICU documentation](https://learn.microsoft.com/en-us/windows/win32/intl/international-components-for-unicode--icu-)). This is recorded separately from passing packaged media-tool checks; no system DLL is copied from unofficial sources.

Version 0.2.0 verification: the Windows PE library ran 49 passing core tests under Wine 10; separate file/IPC contracts passed 2 tests and track-metadata conversion passed 1 test. Packaged media-tool checks also passed under Wine. These observations do not verify WASAPI capture, desktop overlays, GPU capture or Windows 11 GUI behavior.

## 0.2.2 stop correction

The updated candidate is `dist/windows-0.2.2/capra-windows-x64.zip`; the earlier package in `dist/windows` remains available for comparison. Extract to a new folder and close the old application before launching the new `capra.cmd`.

This candidate removes force-live from the Windows audio mixers, dispatches source EOS independently, freezes the recording timer when stopping, and primes audio track names before the streamable MKV header. It also includes 0.2.1 default Playback Mix with preserved original tracks. See [validation notes](validation-0.2.2.md). Native Windows 11 desktop/audio acceptance is still required.

## 0.2.3 completion status correction

The updated candidate is `dist/windows-0.2.3/capra-windows-x64.zip`. Extract to a new folder and exit the previous application before running `capra.cmd`. The completion polling now retries transient unavailable GPUI window contexts instead of permanently exiting. Actual capture/finalization/conversion must still finish before settings unlock. See [validation notes](validation-0.2.3.md) for native VM evidence and remaining audio limitations.

## 0.2.4 Windows 11 x64

Package: `dist/windows-0.2.4/capra-windows-x64.zip`. Extract the entire archive to a new folder, exit the older version, and run `capra.cmd`. Keep `capra.exe`, the DLLs, `gstreamer/` and the bundled FFmpeg tools together.

Version 0.2.4 shows its version in the sidebar and window title, rejects delayed Starting/Recording status messages after Stop, and writes nonblocking local lifecycle diagnostics under `%APPDATA%\capra\diagnostics`. It retains the existing default Playback Mix plus original audio stems and the MKV retention preference. The encoder remains H.264 (x264); hardware H.265 has not been added.

See [Windows 0.2.4 validation](validation-0.2.4-windows.md) for the checks actually completed. Native Windows 11 desktop/WASAPI testing for this exact build is separate from Wine media-tool and PE tests.


## 0.2.5 Windows stop deadlock correction

Use `dist/windows-0.2.5/capra-windows-x64.zip`, extract completely into a new folder, and launch `capra.cmd` after exiting the old version. The D3D11 stop path now sends ordered EOS at the downstream peer through an idle pad probe, avoiding the capture source's blocked EOS/state-lock path. Pipeline shutdown waits at most five seconds and is not retried by the guard destructor. A failed shutdown retains MKV, skips conversion/deletion, and reports an error; restart Capra before another capture if native cleanup is still pending. Native input feedback stops when stopping the recording. See [0.2.5 validation and limitations](validation-0.2.5-windows.md).


## 0.2.6 Windows delayed-frame correction

Use `dist/windows-0.2.6/capra-windows-x64.zip`. Extract the entire package to a Windows local disk and run `capra.cmd`. Windows capture now uses `videorate drop-only=true`: 30/60 FPS is the maximum rate; sparse frames retain their actual timestamps instead of creating large batches of duplicates before the overlay and encoder. This prevents delayed captures from amplifying processing lag and holding the video EOS path. The bounded shutdown and MKV retention safeguards from 0.2.5 remain. See [0.2.6 validation](validation-0.2.6-windows.md).
