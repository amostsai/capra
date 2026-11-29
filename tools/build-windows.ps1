[CmdletBinding()]
param(
    [string]$Cache = "$env:LOCALAPPDATA\capra-build-cache",
    [string]$Output = "$PSScriptRoot\..\dist\windows",
    [switch]$SkipBuild
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$Repo = (Resolve-Path "$PSScriptRoot\..").Path
$Lock = Get-Content "$PSScriptRoot\windows-dependencies.json" -Raw | ConvertFrom-Json
New-Item -ItemType Directory -Force $Cache, $Output | Out-Null
$Cache = (Resolve-Path $Cache).Path
$Output = (Resolve-Path $Output).Path

function Download-Verified($Entry) {
    $File = Join-Path $Cache ([Uri]$Entry.url).Segments[-1]
    if (!(Test-Path $File)) { Invoke-WebRequest $Entry.url -OutFile $File }
    if ((Get-FileHash $File -Algorithm SHA256).Hash -ne $Entry.sha256) {
        throw "SHA256 mismatch: $File. Delete the damaged cache entry and retry."
    }
    return $File
}
function Run-Native([string]$Program, [string[]]$Arguments) {
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Program failed with exit code $LASTEXITCODE" }
}

# Administrative extraction avoids system-wide installer changes and keeps SDKs isolated.
$Sdk = Join-Path $Cache "gstreamer-$($Lock.gstreamerVersion)"
foreach ($Kind in @('runtime', 'development')) {
    $Msi = Download-Verified $Lock.$Kind
    $Extract = Join-Path $Cache "$Kind-$($Lock.gstreamerVersion)"
    if (!(Test-Path "$Extract\complete")) {
        New-Item -ItemType Directory -Force $Extract | Out-Null
        $Process = Start-Process msiexec.exe -Wait -PassThru -ArgumentList @('/a', "`"$Msi`"", '/qn', "TARGETDIR=`"$Extract`"", '/L*v', "`"$Extract\extract.log`"")
        if ($Process.ExitCode -notin @(0, 3010)) { throw "MSI extraction failed ($($Process.ExitCode)); see $Extract\extract.log" }
        New-Item -ItemType File "$Extract\complete" -Force | Out-Null
    }
    $Marker = if ($Kind -eq 'runtime') { 'gstreamer-1.0-0.dll' } else { 'gstreamer-1.0.pc' }
    $Found = @(Get-ChildItem $Extract -Filter $Marker -Recurse)
    if ($Found.Count -ne 1) { throw "Expected one $Marker in $Extract" }
    $Install = if ($Kind -eq 'runtime') { $Found[0].Directory.Parent.FullName } else { $Found[0].Directory.Parent.Parent.FullName }
    if ($Kind -eq 'runtime') { $RuntimeInstall = $Install }
    New-Item -ItemType Directory -Force $Sdk | Out-Null
    Copy-Item "$Install\*" $Sdk -Recurse -Force
}
$FfmpegZip = Download-Verified $Lock.ffmpeg
$FfmpegDir = Join-Path $Cache "ffmpeg-$($Lock.ffmpeg.sha256.Substring(0,12))"
if (!(Test-Path $FfmpegDir)) { Expand-Archive $FfmpegZip $FfmpegDir }
$Ffmpeg = @(Get-ChildItem $FfmpegDir -Filter ffmpeg.exe -Recurse)
if ($Ffmpeg.Count -ne 1) { throw 'Cannot locate ffmpeg.exe in verified archive' }

$env:GSTREAMER_1_0_ROOT_MSVC_X86_64 = "$Sdk\"
$env:PKG_CONFIG_PATH = "$Sdk\lib\pkgconfig"
$env:PATH = "$Sdk\bin;$($Ffmpeg[0].Directory.FullName);$env:PATH"
if (!(Get-Command cl.exe -ErrorAction SilentlyContinue)) { throw 'Run from an x64 Visual Studio 2022 Developer PowerShell (cl.exe missing)' }
if (!(Get-Command pkg-config.exe -ErrorAction SilentlyContinue)) { throw 'GStreamer SDK pkg-config.exe missing' }
Push-Location $Repo
try {
    if (!$SkipBuild) {
        Run-Native -Program cargo -Arguments @('test', '--locked', '--no-default-features', '--lib', '--target', 'x86_64-pc-windows-msvc')
        Run-Native -Program cargo -Arguments @('build', '--locked', '--release', '--target', 'x86_64-pc-windows-msvc')
    }
    $Exe = "$Repo\target\x86_64-pc-windows-msvc\release\capra.exe"
    if (!(Test-Path $Exe)) { throw "Build output absent: $Exe" }
    $Stage = Join-Path $Output 'capra-windows-x64'
    if (Test-Path $Stage) { Remove-Item $Stage -Recurse -Force }
    New-Item -ItemType Directory -Force "$Stage\gstreamer", "$Stage\licenses\ffmpeg" | Out-Null
    Copy-Item $Exe "$Stage\capra.exe"
    # Include the complete SDK runtime layout: plugins depend on DLLs and data outside bin.
    foreach ($Directory in @('bin', 'lib', 'libexec', 'share', 'etc')) {
        if (Test-Path "$RuntimeInstall\$Directory") { Copy-Item "$RuntimeInstall\$Directory" "$Stage\gstreamer\$Directory" -Recurse }
    }
    # capra does not load Python-authored plugins; omit their optional bridge.
    Remove-Item "$Stage\gstreamer\lib\gstreamer-1.0\gstpython.dll" -Force -ErrorAction SilentlyContinue
    if (!(Test-Path "$Sdk\share\licenses")) { throw 'GStreamer SDK third-party license notices missing' }
    Copy-Item "$Sdk\share\licenses" "$Stage\gstreamer\share\licenses" -Recurse -Force
    Copy-Item "$Sdk\bin\*.dll" $Stage -Force
    Copy-Item "$($Ffmpeg[0].Directory.FullName)\ffmpeg.exe", "$($Ffmpeg[0].Directory.FullName)\ffprobe.exe" $Stage
    Copy-Item "$($Ffmpeg[0].Directory.Parent.FullName)\*" "$Stage\licenses\ffmpeg" -Recurse -Exclude bin
    Copy-Item "$PSScriptRoot\windows-capra.ico" "$Stage\capra.ico"
    Copy-Item "$PSScriptRoot\windows-launch.cmd" "$Stage\capra.cmd"
    Copy-Item "$PSScriptRoot\windows-shortcut.ps1" "$Stage\Create desktop shortcut.ps1"
    Copy-Item "$Repo\docs\windows-build.md" "$Stage\README.md"
    Copy-Item "$PSScriptRoot\windows-dependencies.json" "$Stage\DEPENDENCIES.json"
    # Microsoft permits redistribution of the release CRT files with applications.
    $CrtRoot = $env:VCToolsRedistDir
    if (!$CrtRoot) { throw 'VCToolsRedistDir missing; cannot bundle required VC runtime' }
    $Crt = @(Get-ChildItem "$CrtRoot\x64" -Directory -Filter 'Microsoft.VC*.CRT' | Sort-Object Name -Descending)
    if (!$Crt.Count) { throw "Release x64 CRT not found under $CrtRoot" }
    Copy-Item "$($Crt[0].FullName)\*.dll" $Stage -Force
    $RedistLicense = Join-Path $env:VSINSTALLDIR 'Licenses'
    $VsNotices = @(Get-ChildItem $RedistLicense -Recurse -File -ErrorAction SilentlyContinue)
    if (!$VsNotices.Count) { throw "Visual Studio license directory missing or empty: $RedistLicense" }
    Copy-Item $RedistLicense "$Stage\licenses\Microsoft-Visual-Studio" -Recurse
    $Metadata = (& cargo metadata --locked --format-version 1 --filter-platform x86_64-pc-windows-msvc | ConvertFrom-Json)
    if ($LASTEXITCODE -ne 0) { throw 'Cannot collect Cargo dependency licensing metadata' }
    $Resolved = @($Metadata.resolve.nodes.id)
    $Crates = @($Metadata.packages | Where-Object { $_.id -in $Resolved -and $_.name -ne 'capra' })
    $Crates | Select-Object name, version, license, repository | ConvertTo-Json | Set-Content "$Stage\licenses\Rust-dependencies.json" -Encoding utf8
    foreach ($Crate in $Crates) {
        $CrateRoot = Split-Path $Crate.manifest_path
        $Notices = @(Get-ChildItem $CrateRoot -File | Where-Object { $_.Name -match '^(LICENSE|LICENCE|COPYING|NOTICE|COPYRIGHT)' })
        if ($Notices.Count) {
            $NoticeDir = "$Stage\licenses\rust\$($Crate.name)-$($Crate.version)"
            New-Item -ItemType Directory -Force $NoticeDir | Out-Null
            $Notices | Copy-Item -Destination $NoticeDir
        }
    }
    if (Test-Path "$Repo\LICENSE") { Copy-Item "$Repo\LICENSE" "$Stage\licenses\capra-LICENSE" }
    & "$PSScriptRoot\test-windows-package.ps1" -Package $Stage
    if (!$?) { throw 'Windows package checks failed' }
    $Commit = (& git rev-parse HEAD).Trim()
    @{
        sourceCommit = $Commit
        dirtySource = [bool](& git status --porcelain)
        target = 'x86_64-pc-windows-msvc'
        buildHost = [Environment]::OSVersion.VersionString
        rust = (& rustc --version)
        builtUtc = (Get-Date).ToUniversalTime().ToString('o')
        validation = 'Native DLL/plugin and synthetic multitrack checks passed; interactive Windows 11 acceptance remains separate.'
    } | ConvertTo-Json | Set-Content "$Stage\BUILD-INFO.json" -Encoding utf8
    Get-ChildItem $Stage -Recurse -File | Sort-Object FullName | ForEach-Object {
        "$((Get-FileHash $_.FullName -Algorithm SHA256).Hash.ToLower())  $([IO.Path]::GetRelativePath($Stage, $_.FullName).Replace('\','/'))"
    } | Set-Content "$Stage\SHA256SUMS" -Encoding ascii
    $Zip = Join-Path $Output 'capra-windows-x64.zip'
    if (Test-Path $Zip) { Remove-Item $Zip }
    # Some upstream license archives use epoch timestamps; ZIP starts in 1980.
    Get-ChildItem $Stage -Recurse -File | Where-Object { $_.LastWriteTime.Year -lt 1980 } | ForEach-Object { $_.LastWriteTime = [datetime]'1980-01-01' }
    Compress-Archive -Path $Stage -DestinationPath $Zip -CompressionLevel Optimal
    "$((Get-FileHash $Zip -Algorithm SHA256).Hash.ToLower())  $([IO.Path]::GetFileName($Zip))" | Set-Content "$Zip.sha256" -Encoding ascii
    Write-Host "Native package verified: $Zip"
} finally { Pop-Location }
