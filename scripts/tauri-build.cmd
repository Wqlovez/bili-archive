@echo off
rem Local release helper: MSVC x64 environment + Tauri release build (NSIS installer).
call "C:\BuildTools\VS2022\Common7\Tools\VsDevCmd.bat" -arch=x64 -host_arch=x64 >nul
if errorlevel 1 exit /b 1
set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"
cd /d "%~dp0.."
call npm run tauri build -- %*
