# Packs the portable build of Procon Bridge from a release build:
#   target\release\bundle\portable\Procon-Bridge-<version>-portable.zip
# holding procon-bridge.exe, LICENSE and README.txt. The exe already carries the firmware images (src-tauri\build.rs
# embeds them), so nothing else is needed.
# It packs; it installs nothing. Build first:  npm run tauri build   (or: npm run tauri build -- --no-bundle)
# Run it with:  npm run portable
# Works in Windows PowerShell 5.1 and in PowerShell 7 (pwsh).
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem

$root = Split-Path -Parent $PSScriptRoot
$release = Join-Path $root 'target\release'
$exe = Join-Path $release 'procon-bridge.exe'
$license = Join-Path (Split-Path -Parent $root) 'LICENSE'
$version = (Get-Content -Raw (Join-Path $root 'src-tauri\tauri.conf.json') | ConvertFrom-Json).version
if (-not $version) { throw 'No version in src-tauri\tauri.conf.json.' }

foreach ($f in $exe, $license) {
    if (-not (Test-Path -LiteralPath $f -PathType Leaf)) {
        throw "Missing $f. Run 'npm run tauri build' first."
    }
}
# A real Windows executable starts with 'MZ' and is far larger than a placeholder.
$head = New-Object byte[] 2
$fs = [IO.File]::OpenRead($exe)
try { [void]$fs.Read($head, 0, 2) } finally { $fs.Dispose() }
if ((Get-Item -LiteralPath $exe).Length -lt 1048576 -or $head[0] -ne 0x4D -or $head[1] -ne 0x5A) {
    throw "$exe is not a real executable. Run 'npm run tauri build' first."
}

$readme = @"
Procon Bridge $version (portable)
=================================

Procon Bridge reads a PlayStation-style controller (SCUF Omega receiver in PS5 mode, DualSense, DualSense Edge,
DualShock 4) and streams it over USB serial to an ESP32 board that pairs with a Nintendo Switch 2 as a Pro
Controller. It needs Windows 10 or 11 and the WebView2 runtime (part of Windows 11 and of current Windows 10;
if the window stays empty, install the "Evergreen Bootstrapper" from Microsoft).

Use
---
1. Unzip this folder anywhere you can write to, and run procon-bridge.exe. No administrator rights are needed.
2. Windows SmartScreen may say "Windows protected your PC" because the file is not code signed. Click
   "More info", then "Run anyway".
3. Plug in the controller and the ESP32. A board without the bridge firmware shows a banner: open the Firmware
   section and click "Flash bundled firmware". The firmware images are inside procon-bridge.exe.
4. To pair with a Switch 2: open HOME > Controllers > Change Grip/Order on the console, click "Pair" in the
   app, then press L + R on the controller.

Close and quit
--------------
The close button hides the window to the system tray and the bridge keeps running. Quit from the tray icon.

Remove
------
Quit the app from the tray icon. If you turned on "Launch on Windows startup", turn it off first (Settings, top
right), then delete this folder. The app keeps its settings in %APPDATA%\dev.proconbridge.app and its logs in
%LOCALAPPDATA%\dev.proconbridge.app\logs; delete those by hand if you want them gone too.

Licence
-------
GNU General Public License, version 3: see LICENSE. Source and documentation:
https://github.com/NoxLoveYa/esp32-procon-bridge
"@ -replace "`r?`n", "`r`n"

$outDir = Join-Path $release 'bundle\portable'
$zipPath = Join-Path $outDir "Procon-Bridge-$version-portable.zip"
New-Item -ItemType Directory -Force -Path $outDir | Out-Null
if (Test-Path -LiteralPath $zipPath) { Remove-Item -LiteralPath $zipPath -Force }

# Entry names with forward slashes (what unzip tools expect), written by hand: Windows PowerShell's Compress-Archive
# writes backslashes.
$zip = [IO.Compression.ZipFile]::Open($zipPath, [IO.Compression.ZipArchiveMode]::Create)
try {
    foreach ($e in @(@($exe, 'procon-bridge.exe'), @($license, 'LICENSE'))) {
        [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $e[0], $e[1], [IO.Compression.CompressionLevel]::Optimal)
    }
    $entry = $zip.CreateEntry('README.txt', [IO.Compression.CompressionLevel]::Optimal)
    $w = New-Object IO.StreamWriter($entry.Open(), (New-Object Text.UTF8Encoding($false)))
    try { $w.Write($readme) } finally { $w.Dispose() }
} finally {
    $zip.Dispose()
}

Get-Item -LiteralPath $zipPath | ForEach-Object { "{0}  {1:N0} bytes" -f $_.FullName, $_.Length }
