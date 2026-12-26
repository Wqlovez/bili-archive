@echo off
rem Local dev helper: load MSVC x64 environment, then start Vite + Tauri dev.
call "C:\BuildTools\VS2022\Common7\Tools\VsDevCmd.bat" -arch=x64 -host_arch=x64 >nul
if errorlevel 1 exit /b 1
set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"
cd /d "%~dp0.."
call npm run tauri dev -- %*
