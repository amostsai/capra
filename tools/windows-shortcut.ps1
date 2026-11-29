$ErrorActionPreference = 'Stop'
$Shell = New-Object -ComObject WScript.Shell
$Shortcut = $Shell.CreateShortcut((Join-Path ([Environment]::GetFolderPath('Desktop')) 'capra.lnk'))
$Shortcut.TargetPath = "$env:WINDIR\System32\cmd.exe"
$Shortcut.Arguments = '/c ""' + (Join-Path $PSScriptRoot 'capra.cmd') + '""'
$Shortcut.WorkingDirectory = $PSScriptRoot
$Shortcut.IconLocation = (Join-Path $PSScriptRoot 'capra.ico')
$Shortcut.WindowStyle = 7
$Shortcut.Save()
Write-Host 'Created capra desktop shortcut.'
