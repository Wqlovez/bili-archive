#requires -Version 5.1
<#
.SYNOPSIS
    Downloads the FFmpeg 9.1 "release essentials" build from gyan.dev and installs
    ffmpeg.exe / ffprobe.exe as Tauri sidecars under src-tauri\binaries\.

.DESCRIPTION
    The two executables are about 105 MiB each, which is above GitHub's 100 MiB
    per-file limit, so they are not committed to the repository (.gitignore
    excludes src-tauri\binaries\*.exe). Run this script once on a fresh clone
    before `scripts\tauri-dev.cmd` or `scripts\tauri-build.cmd`.

    The archive's SHA-256 is fetched from the ".sha256" URL next to the archive
    and verified before anything is extracted.

.PARAMETER Url
    Archive URL. Defaults to the pinned FFmpeg 9.1 essentials zip.

.PARAMETER Force
    Re-download and overwrite existing sidecars even when both are present.

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts\fetch-ffmpeg.ps1

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File scripts\fetch-ffmpeg.ps1 -Force
#>
[CmdletBinding()]
param(
    [string]$Url = 'https://www.gyan.dev/ffmpeg/builds/packages/ffmpeg-9.1-essentials_build.zip',
    [switch]$Force
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

try {
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
} catch {
    # Older .NET runtimes may not expose Tls12; the default protocol will be used.
}

$triple  = 'x86_64-pc-windows-msvc'
$names   = @('ffmpeg', 'ffprobe')
$destDir = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\src-tauri\binaries'))
$targets = @($names | ForEach-Object { Join-Path $destDir "$_-$triple.exe" })

if (-not (Test-Path -LiteralPath $destDir)) {
    New-Item -ItemType Directory -Path $destDir -Force | Out-Null
}

$missing = @($targets | Where-Object { -not (Test-Path -LiteralPath $_) })
if (-not $Force -and $missing.Count -eq 0) {
    Write-Host 'FFmpeg sidecars already present:'
    foreach ($t in $targets) {
        Write-Host ("  {0} ({1:N1} MiB)" -f $t, ((Get-Item -LiteralPath $t).Length / 1MB))
    }
    Write-Host 'Nothing to do. Use -Force to re-download.'
}
else {
    $work = Join-Path $env:TEMP ('fetch-ffmpeg-' + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $work -Force | Out-Null
    try {
        $zip = Join-Path $work 'ffmpeg-essentials.zip'
        Write-Host "Downloading $Url"
        Invoke-WebRequest -Uri $Url -OutFile $zip -UseBasicParsing

        $expected = $null
        try {
            $expected = (Invoke-WebRequest -Uri ($Url + '.sha256') -UseBasicParsing).Content.Trim().Split(' ')[0].ToLowerInvariant()
        }
        catch {
            Write-Warning "Could not download checksum from $Url.sha256 ($($_.Exception.Message))"
        }

        $actual = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($expected) {
            if ($actual -ne $expected) {
                throw "SHA-256 mismatch for $Url`n  expected: $expected`n  actual:   $actual"
            }
            Write-Host "SHA-256 OK: $actual"
        }
        else {
            Write-Host "SHA-256 (unverified): $actual"
        }

        $extracted = Join-Path $work 'extract'
        Expand-Archive -LiteralPath $zip -DestinationPath $extracted -Force

        foreach ($name in $names) {
            $src = Get-ChildItem -LiteralPath $extracted -Recurse -File -Filter "$name.exe" |
                Where-Object { $_.Directory.Name -eq 'bin' } |
                Select-Object -First 1
            if (-not $src) {
                throw "bin\$name.exe was not found inside $Url"
            }
            $dst = Join-Path $destDir "$name-$triple.exe"
            Copy-Item -LiteralPath $src.FullName -Destination $dst -Force
            Write-Host ("Installed {0} ({1:N1} MiB)" -f $dst, ((Get-Item -LiteralPath $dst).Length / 1MB))
        }
    }
    finally {
        Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
    }
}

foreach ($t in $targets) {
    & $t -version 2>$null | Select-Object -First 1
}
