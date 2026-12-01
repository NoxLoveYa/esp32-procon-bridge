<#
.SYNOPSIS
  Stage the ESP32 firmware images so the app embeds them (src-tauri/build.rs) and the
  firmware-flash crate can flash them.

.DESCRIPTION
  Copies bootloader.bin, partitions.bin and firmware.bin from a PlatformIO build folder or the CI
  artifact `esp32dev-firmware` into app/src-tauri/firmware/ and writes manifest.json next to them:
  version (FW_VERSION of firmware/src/main.c), git short sha, chip, flash size, and per image the
  file, offset and sha256.

  Offsets are fixed by the layout of the firmware (see crates/firmware-flash/src/layout.rs):
  bootloader 0x1000, partition table 0x8000, app = the `factory` row of firmware/partitions.csv.
  The script fails when partitions.csv no longer matches the layout the flash crate protects
  (nvs at 0x9000 size 0x6000, factory at 0x10000), or when an image fails a basic check.

.PARAMETER From
  Folder holding the three .bin files. Default: firmware/.pio/build/esp32dev.

.PARAMETER To
  Output folder. Default: app/src-tauri/firmware.

.EXAMPLE
  pwsh scripts/stage-firmware.ps1 -From ..\firmware\.pio\build\esp32dev
#>
[CmdletBinding()]
param(
    [string]$From,
    [string]$To
)

$ErrorActionPreference = 'Stop'

$appDir = Split-Path -Parent $PSScriptRoot
$repoRoot = Split-Path -Parent $appDir
if (-not $From) { $From = Join-Path $repoRoot 'firmware\.pio\build\esp32dev' }
if (-not $To) { $To = Join-Path $appDir 'src-tauri\firmware' }

function Resolve-Full([string]$path) {
    $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($path)
}
$From = Resolve-Full $From
$To = Resolve-Full $To

function Fail([string]$message) {
    [Console]::Error.WriteLine("stage-firmware: $message")
    exit 1
}

# --- fixed layout (keep in step with crates/firmware-flash/src/layout.rs) -----------------------
$BootloaderOffset = 0x1000
$PartitionTableOffset = 0x8000
$ExpectedNvs = @{ Offset = 0x9000; Size = 0x6000 }
$ExpectedFactoryOffset = 0x10000

# --- firmware version ---------------------------------------------------------------------------
$mainC = Join-Path $repoRoot 'firmware\src\main.c'
if (-not (Test-Path -LiteralPath $mainC)) { Fail "cannot find $mainC" }
$versionMatch = Select-String -LiteralPath $mainC -Pattern '^\s*#define\s+FW_VERSION\s+"([^"]+)"' | Select-Object -First 1
if (-not $versionMatch) { Fail "FW_VERSION not found in $mainC" }
$version = $versionMatch.Matches[0].Groups[1].Value

# --- partitions.csv -----------------------------------------------------------------------------
$csvPath = Join-Path $repoRoot 'firmware\partitions.csv'
if (-not (Test-Path -LiteralPath $csvPath)) { Fail "cannot find $csvPath" }
$partitions = @{}
foreach ($line in Get-Content -LiteralPath $csvPath) {
    $trimmed = $line.Trim()
    if ($trimmed -eq '' -or $trimmed.StartsWith('#')) { continue }
    $cols = $trimmed.Split(',') | ForEach-Object { $_.Trim() }
    if ($cols.Count -lt 5) { continue }
    $partitions[$cols[0]] = @{ Offset = [Convert]::ToInt32($cols[3], 16); Size = [Convert]::ToInt32($cols[4], 16) }
}
foreach ($name in 'nvs', 'factory') {
    if (-not $partitions.ContainsKey($name)) { Fail "partitions.csv has no '$name' row" }
}
$nvs = $partitions['nvs']
$factory = $partitions['factory']
if ($nvs.Offset -ne $ExpectedNvs.Offset -or $nvs.Size -ne $ExpectedNvs.Size) {
    $text = "partitions.csv puts nvs at 0x{0:X} (size 0x{1:X}); the flash crate protects 0x{2:X} (size 0x{3:X}), so the pairing would not be safe. Update crates/firmware-flash/src/layout.rs and this script together." -f $nvs.Offset, $nvs.Size, $ExpectedNvs.Offset, $ExpectedNvs.Size
    Fail $text
}
if ($factory.Offset -ne $ExpectedFactoryOffset) {
    $text = "partitions.csv puts factory at 0x{0:X}, the flash layout fixes it at 0x{1:X}. Update crates/firmware-flash/src/layout.rs and this script together." -f $factory.Offset, $ExpectedFactoryOffset
    Fail $text
}

# --- images -------------------------------------------------------------------------------------
$files = [ordered]@{
    'bootloader.bin' = $BootloaderOffset
    'partitions.bin' = $PartitionTableOffset
    'firmware.bin'   = $factory.Offset
}
foreach ($name in $files.Keys) {
    $path = Join-Path $From $name
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { Fail "missing $path (build with 'pio run -e esp32dev' or download the esp32dev-firmware artifact)" }
}

function Read-Head([string]$path, [int]$count) {
    $bytes = [System.IO.File]::ReadAllBytes($path)
    if ($bytes.Length -lt $count) { Fail "$path is too short ($($bytes.Length) bytes)" }
    , $bytes
}
$boot = Read-Head (Join-Path $From 'bootloader.bin') 2
if ($boot[0] -ne 0xE9) { Fail 'bootloader.bin does not start with 0xE9' }
if ($boot.Length -gt ($PartitionTableOffset - $BootloaderOffset)) { Fail 'bootloader.bin does not fit before the partition table' }
$table = Read-Head (Join-Path $From 'partitions.bin') 2
if ($table[0] -ne 0xAA -or $table[1] -ne 0x50) { Fail 'partitions.bin is not a partition table' }
$app = Read-Head (Join-Path $From 'firmware.bin') 2
if ($app[0] -ne 0xE9) { Fail 'firmware.bin does not start with 0xE9' }
if ($app.Length -gt $factory.Size) {
    $text = "firmware.bin is {0} bytes, the factory partition holds {1}" -f $app.Length, $factory.Size
    Fail $text
}

# --- git short sha ------------------------------------------------------------------------------
$git = 'unknown'
$gitCmd = Get-Command git -ErrorAction SilentlyContinue
if ($gitCmd) {
    $sha = & git -C $repoRoot rev-parse --short HEAD 2>$null
    if ($LASTEXITCODE -eq 0 -and $sha) {
        $git = "$sha".Trim()
        $dirty = & git -C $repoRoot status --porcelain -- firmware 2>$null
        if ($dirty) { $git += '-dirty' }
    }
}

# --- write --------------------------------------------------------------------------------------
New-Item -ItemType Directory -Force -Path $To | Out-Null
$segments = @()
foreach ($name in $files.Keys) {
    $source = Join-Path $From $name
    $target = Join-Path $To $name
    if ((Resolve-Full $source) -ne (Resolve-Full $target)) { Copy-Item -LiteralPath $source -Destination $target -Force }
    $hash = (Get-FileHash -LiteralPath $target -Algorithm SHA256).Hash.ToLowerInvariant()
    $segments += [ordered]@{ file = $name; offset = [int]$files[$name]; sha256 = $hash }
}
$manifest = [ordered]@{
    version    = $version
    git        = $git
    chip       = 'esp32'
    flash_size = '4MB'
    segments   = $segments
}
$json = ($manifest | ConvertTo-Json -Depth 5) + "`n"
$manifestPath = Join-Path $To 'manifest.json'
[System.IO.File]::WriteAllText($manifestPath, $json, (New-Object System.Text.UTF8Encoding($false)))

Write-Host "Staged firmware $version ($git) into $To"
foreach ($segment in $segments) {
    Write-Host ("  {0,-15} 0x{1:X5}  {2}" -f $segment.file, $segment.offset, $segment.sha256)
}
Write-Host "Wrote $manifestPath"
