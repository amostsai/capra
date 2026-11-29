@echo off
setlocal
set "PATH=%~dp0;%~dp0gstreamer\bin;%PATH%"
set "GST_PLUGIN_SYSTEM_PATH_1_0=%~dp0gstreamer\lib\gstreamer-1.0"
set "GST_PLUGIN_PATH_1_0="
set "GST_PLUGIN_SCANNER=%~dp0gstreamer\libexec\gstreamer-1.0\gst-plugin-scanner.exe"
if not exist "%LOCALAPPDATA%\capra" mkdir "%LOCALAPPDATA%\capra"
set "GST_REGISTRY_1_0=%LOCALAPPDATA%\capra\gstreamer-1.26-x64.bin"
"%~dp0capra.exe" %*
exit /b %ERRORLEVEL%
