# Fetch bundled yt-dlp.exe + ffmpeg.exe for Windows into vendor\windows\.
# Run before `cargo tauri build` so the installer can carry them.
$ErrorActionPreference = "Stop"

$root = Split-Path -Parent $PSScriptRoot
$dir = Join-Path $root "vendor\windows"
New-Item -ItemType Directory -Force -Path $dir | Out-Null

$ytdlp = "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe"
Write-Host "→ $ytdlp"
Invoke-WebRequest -Uri $ytdlp -OutFile (Join-Path $dir "yt-dlp.exe")

# ffmpeg: BtbN's essentials build (release, Windows, gpl)
$ffUrl = "https://github.com/BtbN/FFmpeg-Builds/releases/latest/download/ffmpeg-master-latest-win64-gpl.zip"
Write-Host "→ $ffUrl"
$tmp = Join-Path $env:TEMP ("mixtape-ff-" + [System.Guid]::NewGuid())
New-Item -ItemType Directory -Force -Path $tmp | Out-Null
$zip = Join-Path $tmp "ffmpeg.zip"
Invoke-WebRequest -Uri $ffUrl -OutFile $zip
Expand-Archive -Path $zip -DestinationPath $tmp -Force
$found = Get-ChildItem -Path $tmp -Recurse -Filter "ffmpeg.exe" | Select-Object -First 1
Copy-Item $found.FullName -Destination (Join-Path $dir "ffmpeg.exe") -Force
Remove-Item -Recurse -Force $tmp

Write-Host "✓ vendored:"
Get-ChildItem $dir | Format-Table Name, Length
