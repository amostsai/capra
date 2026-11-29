[CmdletBinding()]
param([Parameter(Mandatory)][string]$Package)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$Package = (Resolve-Path $Package).Path
$Dumpbin = (Get-Command dumpbin.exe -ErrorAction Stop).Source
$OriginalPath = $env:PATH
# Exclude developer SDK and installed media tools: they must not hide missing package DLLs.
$env:PATH = "$Package;$Package\gstreamer\bin;$env:WINDIR\System32;$env:WINDIR"
$env:GST_PLUGIN_SYSTEM_PATH_1_0 = "$Package\gstreamer\lib\gstreamer-1.0"
$env:GST_PLUGIN_PATH_1_0 = ''
$env:GST_PLUGIN_SCANNER = "$Package\gstreamer\libexec\gstreamer-1.0\gst-plugin-scanner.exe"
$Scratch = Join-Path ([IO.Path]::GetTempPath()) ("capra-Windows-測試 " + [guid]::NewGuid())
New-Item -ItemType Directory $Scratch | Out-Null
$env:GST_REGISTRY_1_0 = "$Scratch\registry.bin"
function Run-Native([string]$Program, [string[]]$Arguments) {
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Program failed ($LASTEXITCODE)" }
}
try {
    foreach ($File in @('capra.exe', 'ffmpeg.exe', 'ffprobe.exe', 'gstreamer-1.0-0.dll', 'vcruntime140.dll', 'capra.ico')) {
        if (!(Test-Path "$Package\$File")) { throw "Missing package file $File" }
    }
    if (!(Test-Path $env:GST_PLUGIN_SCANNER)) { throw 'GStreamer external plugin scanner missing' }
    # Import-table validation catches startup-loader failures before invoking the application.
    $Pending = [Collections.Generic.Queue[string]]::new()
    $Visited = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    $Pending.Enqueue("$Package\capra.exe")
    while ($Pending.Count) {
        $File = $Pending.Dequeue()
        if (!$Visited.Add($File)) { continue }
        $Imports = & $Dumpbin /nologo /dependents $File
        if ($LASTEXITCODE -ne 0) { throw "dumpbin failed: $File" }
        foreach ($Line in $Imports) {
            if ($Line -notmatch '^\s+([\w.\-]+\.dll)\s*$') { continue }
            $Name = $Matches[1]
            if ($Name -match '^(api-ms-|ext-ms-)') { continue }
            $Local = Join-Path $Package $Name
            if (Test-Path $Local) { $Pending.Enqueue($Local); continue }
            if (!(Test-Path "$env:WINDIR\System32\$Name")) { throw "Missing imported DLL $Name required by $File" }
        }
    }
    $Inspect = "$Package\gstreamer\bin\gst-inspect-1.0.exe"
    foreach ($Plugin in @('d3d11screencapturesrc', 'wasapi2src', 'matroskamux', 'x264enc', 'avenc_aac', 'aacparse', 'appsrc', 'identity', 'taginject', 'videoconvert', 'audioconvert')) {
        Run-Native -Program $Inspect -Arguments @($Plugin)
    }
    Run-Native -Program "$Package\ffmpeg.exe" -Arguments @('-version')
    Run-Native -Program "$Package\ffprobe.exe" -Arguments @('-version')
    # A real packaged GStreamer encode verifies plugins, codecs, paths and independent mux pads.
    $Mkv = "$Scratch\雙音軌 test.mkv"
    Run-Native -Program "$Package\gstreamer\bin\gst-launch-1.0.exe" -Arguments @(
        '-e', 'matroskamux', 'name=mux', '!', 'filesink', "location=$($Mkv.Replace('\', '/'))",
        'videotestsrc', 'num-buffers=60', '!', 'video/x-raw,width=320,height=240,framerate=30/1', '!', 'videoconvert', '!', 'x264enc', 'speed-preset=ultrafast', 'tune=zerolatency', '!', 'queue', '!', 'mux.video_0',
        'audiotestsrc', 'freq=440', 'samplesperbuffer=4800', 'num-buffers=20', '!', 'audio/x-raw,rate=48000', '!', 'audioconvert', '!', 'avenc_aac', '!', 'aacparse', '!', 'taginject', 'tags=title=DesktopAudio', '!', 'queue', '!', 'mux.audio_0',
        'audiotestsrc', 'freq=880', 'samplesperbuffer=4800', 'num-buffers=20', '!', 'audio/x-raw,rate=48000', '!', 'audioconvert', '!', 'avenc_aac', '!', 'aacparse', '!', 'taginject', 'tags=title=Microphone', '!', 'queue', '!', 'mux.audio_1'
    )
    $Mp4 = "$Scratch\雙音軌 test.mp4"
    Run-Native -Program "$Package\ffmpeg.exe" -Arguments @('-v', 'error', '-n', '-i', $Mkv, '-map', '0', '-c', 'copy', '-metadata:s:a:0', 'title=Desktop Audio', '-metadata:s:a:0', 'handler_name=Desktop Audio', '-metadata:s:a:1', 'title=Microphone', '-metadata:s:a:1', 'handler_name=Microphone', $Mp4)
    foreach ($Media in @($Mkv, $Mp4)) {
        $Json = & "$Package\ffprobe.exe" -v error -count_packets -show_streams -of json $Media
        if ($LASTEXITCODE -ne 0) { throw "ffprobe failed: $Media" }
        $Streams = ($Json | ConvertFrom-Json).streams
        $Audio = @($Streams | Where-Object codec_type -eq 'audio')
        if ($Audio.Count -ne 2) { throw "Expected two separate audio streams: $Media" }
        foreach ($Stream in $Audio) {
            if ([int]$Stream.nb_read_packets -lt 10) { throw "Audio stream lacks packet data: $Media" }
        }
        for ($Track = 0; $Track -lt 2; $Track++) {
            $Pcm = "$Scratch\track-$Track.f32"
            Run-Native -Program "$Package\ffmpeg.exe" -Arguments @('-v', 'error', '-y', '-i', $Media, '-map', "0:a:$Track", '-t', '1', '-ar', '48000', '-ac', '1', '-f', 'f32le', $Pcm)
            $Bytes = [IO.File]::ReadAllBytes($Pcm)
            $Samples = [int]($Bytes.Length / 4)
            if ($Samples -lt 24000) { throw "Decoded audio too short: $Media, track $Track" }
            $Magnitudes = @()
            foreach ($Frequency in @(440, 880)) {
                $Real = 0.0; $Imaginary = 0.0
                for ($Index = 0; $Index -lt $Samples; $Index++) {
                    $Sample = [BitConverter]::ToSingle($Bytes, $Index * 4)
                    $Phase = 2.0 * [Math]::PI * $Frequency * $Index / 48000.0
                    $Real += $Sample * [Math]::Cos($Phase)
                    $Imaginary += $Sample * [Math]::Sin($Phase)
                }
                $Magnitudes += [Math]::Sqrt($Real * $Real + $Imaginary * $Imaginary) / $Samples
            }
            if ($Magnitudes[$Track] -lt 0.05 -or $Magnitudes[1 - $Track] -gt $Magnitudes[$Track] * 0.05) {
                throw "Audio missing or cross-contaminated: $Media, track $Track, amplitudes $Magnitudes"
            }
        }
        Run-Native -Program "$Package\ffmpeg.exe" -Arguments @('-v', 'error', '-i', $Media, '-map', '0', '-f', 'null', '-')
    }
    @{
        testedUtc = (Get-Date).ToUniversalTime().ToString('o')
        os = [Environment]::OSVersion.VersionString
        checks = @('recursive capra import tables', 'required GStreamer plugins', 'FFmpeg and FFprobe startup', 'real synthetic dual-audio MKV encode and MP4 remux/decode', '440Hz and 880Hz track separation below 5% leakage', 'Unicode and space output path')
        windows11InteractiveAcceptance = 'not exercised by this script'
    } | ConvertTo-Json | Set-Content "$Package\PACKAGE-CHECKS.json" -Encoding utf8
} finally {
    $env:PATH = $OriginalPath
    Remove-Item $Scratch -Recurse -Force
}
