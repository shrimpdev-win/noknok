# Wrap the compiled Tauri NSIS installer inside Noknok's Modern Custom WebView2 Setup Builder.
# Run after `npm run build` (`tauri build`). The public Windows setup is always the custom WebView2 UI.
[CmdletBinding()]
param(
    [string]$NsisPath
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$root = Split-Path -Parent $PSScriptRoot
$config = Get-Content -LiteralPath "$root\src-tauri\tauri.conf.json" -Raw -Encoding UTF8 | ConvertFrom-Json
$version = [string]$config.version
$name = [string]$config.productName
$expectedDesc = "$name Setup"
$setupFileName = "${name}_${version}_x64-setup.exe"

function Resolve-SetupPath {
    if ($NsisPath) {
        return (Resolve-Path -LiteralPath $NsisPath).Path
    }
    $candidates = @(
        "$root\target\release\bundle\nsis\$setupFileName",
        "$root\src-tauri\target\release\bundle\nsis\$setupFileName"
    )
    foreach ($cand in $candidates) {
        if (Test-Path -LiteralPath $cand -PathType Leaf) {
            return $cand
        }
    }
    return $candidates[0]
}

function Assert-RawNsisPe([string]$File) {
    if (-not (Test-Path -LiteralPath $File -PathType Leaf)) {
        throw "NSIS payload not found: $File"
    }
    $bytes = [System.IO.File]::ReadAllBytes($File)
    if ($bytes.Length -lt 1024 -or $bytes[0] -ne 0x4D -or $bytes[1] -ne 0x5A) {
        throw "Invalid PE header in NSIS payload: $File"
    }
    $found = $false
    for ($off = 512; $off + 20 -le $bytes.Length; $off += 512) {
        if ($bytes[$off + 4] -eq 0xEF -and $bytes[$off + 5] -eq 0xBE -and
            $bytes[$off + 6] -eq 0xAD -and $bytes[$off + 7] -eq 0xDE -and
            [Text.Encoding]::ASCII.GetString($bytes, $off + 8, 12) -ceq 'NullsoftInst') {
            $found = $true
            break
        }
    }
    if (-not $found) {
        throw "Refusing to wrap non-NSIS binary (missing 512-byte-aligned NullsoftInst signature): $File"
    }
}

function Assert-Product([string]$File, [string]$Description) {
    if (-not (Test-Path -LiteralPath $File -PathType Leaf)) {
        throw "Setup executable not found: $File"
    }
    $info = (Get-Item -LiteralPath $File).VersionInfo
    if ($info.ProductName -cne $name -or $info.ProductVersion -cne $version -or $info.FileDescription -cne $Description) {
        throw "Unexpected PE metadata in $File (ProductName='$($info.ProductName)', ProductVersion='$($info.ProductVersion)', FileDescription='$($info.FileDescription)'; expected '$name' '$version' '$Description')"
    }
}

$manifest = "$root\installer\Cargo.toml"
if (-not (Select-String -LiteralPath $manifest -SimpleMatch ('version = "' + $version + '"') -Quiet)) {
    throw "installer/Cargo.toml version does not match tauri.conf.json ($version)."
}

$setup = Resolve-SetupPath
$payloadDir = "$root\installer\payload"
$payload = "$payloadDir\$setupFileName"

if (-not (Test-Path -LiteralPath $setup -PathType Leaf)) {
    throw "Base Tauri NSIS installer not found at $setup. Run 'npx tauri build' first."
}

$setupInfo = (Get-Item -LiteralPath $setup).VersionInfo
if ($setupInfo.FileDescription -cne $expectedDesc) {
    Assert-RawNsisPe $setup
    New-Item -ItemType Directory -Path $payloadDir -Force | Out-Null
    Copy-Item -LiteralPath $setup -Destination $payload -Force
} elseif (-not (Test-Path -LiteralPath $payload -PathType Leaf)) {
    throw "$setup is already wrapped as '$expectedDesc' and no cached raw NSIS exists at $payload. Re-run 'npx tauri build' first."
}

Assert-RawNsisPe $payload
$payloadHash = (Get-FileHash -LiteralPath $payload -Algorithm SHA256).Hash.ToLowerInvariant()

$previousPayload = $env:NOKNOK_NSIS_PAYLOAD
try {
    $env:NOKNOK_NSIS_PAYLOAD = $payload
    & cargo build --locked --release --manifest-path $manifest --target-dir "$root\installer\target"
    if ($LASTEXITCODE -ne 0) {
        throw "Custom setup build failed with exit code $LASTEXITCODE"
    }
} finally {
    $env:NOKNOK_NSIS_PAYLOAD = $previousPayload
}

$launcher = "$root\installer\target\release\noknok-setup.exe"
Assert-Product $launcher $expectedDesc

$launcherAscii = [Text.Encoding]::ASCII.GetString([System.IO.File]::ReadAllBytes($launcher))
if (-not $launcherAscii.Contains($payloadHash)) {
    throw "Built setup executable is missing the expected lowercase SHA-256 payload digest ($payloadHash)."
}
if (-not $launcherAscii.Contains('requireAdministrator') -or -not $launcherAscii.Contains('PerMonitorV2')) {
    throw "Built setup executable is missing required perMachine elevation/DPI manifest attributes (requireAdministrator + PerMonitorV2)."
}

# Atomic same-directory replacement of the public setup executable
$stagingTarget = "$setup.tmp.$PID"
try {
    Copy-Item -LiteralPath $launcher -Destination $stagingTarget -Force
    $stagedHash = (Get-FileHash -LiteralPath $stagingTarget -Algorithm SHA256).Hash
    $launcherHash = (Get-FileHash -LiteralPath $launcher -Algorithm SHA256).Hash
    if ($stagedHash -cne $launcherHash) {
        throw "Staging hash mismatch while replacing $setup."
    }
    Move-Item -LiteralPath $stagingTarget -Destination $setup -Force
} finally {
    if (Test-Path -LiteralPath $stagingTarget -PathType Leaf) {
        Remove-Item -LiteralPath $stagingTarget -Force -ErrorAction SilentlyContinue
    }
}

Assert-Product $setup $expectedDesc
$finalItem = Get-Item -LiteralPath $setup
Write-Output ("Modern Custom WebView2 Setup ready: {0} ({1:N0} bytes | Payload SHA-256: {2})" -f $finalItem.FullName, $finalItem.Length, $payloadHash)
