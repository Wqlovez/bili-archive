@echo off
rem Local build helper: enter the MSVC x64 developer environment, then run cargo in src-tauri.
call "C:\BuildTools\VS2022\Common7\Tools\VsDevCmd.bat" -arch=x64 -host_arch=x64 >nul
if errorlevel 1 exit /b 1
set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"
cd /d "%~dp0..\src-tauri"
cargo %*
