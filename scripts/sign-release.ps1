# Authenticode signing wrapper for Noknok Windows binaries and installers.
# Supports Tauri bundle.windows.signCommand (-File <path>) and batch signing of target\release\bundle.
#
# Environment variables:
#   NOKNOK_SIGN_THUMBPRINT     Certificate SHA-1 thumbprint in Windows Cert Store / HSM / EV token
#   NOKNOK_SIGN_STORE          Optional cert store name (default: My)
#   NOKNOK_SIGN_MACHINE_STORE  Set to '1' to use LocalMachine store (/sm) instead of CurrentUser
#   NOKNOK_SIGN_PFX            Path to a .pfx/.p12 code-signing certificate file
#   NOKNOK_SIGN_PASSWORD       Optional password for NOKNOK_SIGN_PFX (never passed via CLI /p or printed)
#   NOKNOK_TIMESTAMP_URL       RFC 3161 timestamp server URL (default: http://timestamp.digicert.com)
#   SIGNTOOL_PATH              Optional explicit path to signtool.exe
#
# Examples:
#   # Batch sign + verify current-version installers (*_<version>_*) in target\release\bundle
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\sign-release.ps1
#
#   # Batch sign + verify ALL versions in target\release\bundle
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\sign-release.ps1 -AllVersions
#
#   # Single-file mode (Tauri signCommand compatible)
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\sign-release.ps1 -File "path\to\noknok.exe"
#
#   # Verify existing current-version signatures and RFC 3161 timestamps only (/pa /tw)
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\sign-release.ps1 -VerifyOnly

param(
  [string]$File,
  [string]$BundleDir,
  [string]$TimestampUrl = $(if ($env:NOKNOK_TIMESTAMP_URL) { $env:NOKNOK_TIMESTAMP_URL } else { 'http://timestamp.digicert.com' }),
  [string]$SignToolPath,
  [switch]$AllVersions,
  [switch]$SkipVerify,
  [switch]$VerifyOnly
)

$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)

function Get-CurrentAppVersion([string]$Root) {
  $confPath = Join-Path $Root 'src-tauri\tauri.conf.json'
  if (-not (Test-Path -LiteralPath $confPath -PathType Leaf)) {
    throw "tauri.conf.json not found: $confPath"
  }
  $conf = Get-Content -LiteralPath $confPath -Raw -Encoding UTF8 | ConvertFrom-Json
  if (-not $conf.version -or -not ($conf.version -is [string]) -or -not $conf.version.Trim()) {
    throw "Invalid or missing 'version' field in: $confPath"
  }
  return $conf.version.Trim()
}

function Find-SignTool([string]$ExplicitPath) {
  foreach ($candidate in @($ExplicitPath, $env:SIGNTOOL_PATH)) {
    if ($candidate) {
      if (Test-Path -LiteralPath $candidate -PathType Leaf) {
        return (Resolve-Path -LiteralPath $candidate).Path
      }
      throw "Configured signtool.exe was not found: $candidate"
    }
  }

  $cmd = Get-Command signtool.exe -ErrorAction SilentlyContinue
  if ($cmd -and $cmd.Source -and (Test-Path -LiteralPath $cmd.Source -PathType Leaf)) {
    return $cmd.Source
  }

  $kitRoots = @()
  if (${env:ProgramFiles(x86)}) {
    $kitRoots += (Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin')
  }
  if ($env:ProgramFiles) {
    $kitRoots += (Join-Path $env:ProgramFiles 'Windows Kits\10\bin')
  }

  $found = New-Object System.Collections.Generic.List[object]
  foreach ($kitRoot in ($kitRoots | Select-Object -Unique)) {
    if (-not (Test-Path -LiteralPath $kitRoot -PathType Container)) { continue }
    foreach ($arch in @('x64', 'arm64', 'x86')) {
      $archRank = switch ($arch) { 'x64' { 0 } 'arm64' { 1 } default { 2 } }
      $direct = Join-Path $kitRoot "$arch\signtool.exe"
      if (Test-Path -LiteralPath $direct -PathType Leaf) {
        $found.Add([pscustomobject]@{
          Version  = [version]'0.0.0.0'
          ArchRank = $archRank
          Path     = $direct
        })
      }
      Get-ChildItem -LiteralPath $kitRoot -Directory -ErrorAction SilentlyContinue | ForEach-Object {
        $parsed = $null
        if ([version]::TryParse($_.Name, [ref]$parsed)) {
          $exe = Join-Path $_.FullName "$arch\signtool.exe"
          if (Test-Path -LiteralPath $exe -PathType Leaf) {
            $found.Add([pscustomobject]@{
              Version  = $parsed
              ArchRank = $archRank
              Path     = $exe
            })
          }
        }
      }
    }
  }

  $best = $found | Sort-Object -Property @{ Expression = 'Version'; Descending = $true }, @{ Expression = 'ArchRank'; Descending = $false } | Select-Object -First 1
  if ($best) {
    return $best.Path
  }

  throw 'signtool.exe was not found. Install the Windows 10/11 SDK (Windows SDK Signing Tools for Desktop Apps) or set SIGNTOOL_PATH / -SignToolPath.'
}

function Get-SigningConfig {
  $rawThumbprint = if ($env:NOKNOK_SIGN_THUMBPRINT) { $env:NOKNOK_SIGN_THUMBPRINT.Trim() } else { '' }
  $pfxPath = if ($env:NOKNOK_SIGN_PFX) { $env:NOKNOK_SIGN_PFX.Trim() } else { '' }

  if ($rawThumbprint -and $pfxPath) {
    throw 'Both NOKNOK_SIGN_THUMBPRINT and NOKNOK_SIGN_PFX are set. Configure only one signing source.'
  }

  if (-not $rawThumbprint -and -not $pfxPath) {
    [Console]::Error.WriteLine('ERROR: No Authenticode certificate configured.')
    [Console]::Error.WriteLine('Set one of the following before running scripts\sign-release.ps1:')
    [Console]::Error.WriteLine('  1) Certificate store / HSM / EV token:')
    [Console]::Error.WriteLine('     $env:NOKNOK_SIGN_THUMBPRINT = "<40-hex SHA-1 thumbprint>"')
    [Console]::Error.WriteLine('     (optional: $env:NOKNOK_SIGN_STORE = "My", $env:NOKNOK_SIGN_MACHINE_STORE = "1")')
    [Console]::Error.WriteLine('  2) PFX file (imported ephemerally into Cert:\CurrentUser\My via SecureString):')
    [Console]::Error.WriteLine('     $env:NOKNOK_SIGN_PFX = "C:\path\to\codesign.pfx"')
    [Console]::Error.WriteLine('     $env:NOKNOK_SIGN_PASSWORD = "<password>"')
    [Console]::Error.WriteLine('Optional timestamp server override (default: http://timestamp.digicert.com):')
    [Console]::Error.WriteLine('     $env:NOKNOK_TIMESTAMP_URL = "http://timestamp.sectigo.com"')
    exit 1
  }

  if ($rawThumbprint) {
    $cleanThumb = ($rawThumbprint -replace '[\s\-:]', '').ToUpperInvariant()
    if ($cleanThumb -notmatch '^[0-9A-F]{40}$') {
      throw 'NOKNOK_SIGN_THUMBPRINT must be a 40-character hexadecimal SHA-1 certificate thumbprint.'
    }
    return [pscustomobject]@{
      Mode         = 'thumbprint'
      Thumbprint   = $cleanThumb
      StoreName    = if ($env:NOKNOK_SIGN_STORE) { $env:NOKNOK_SIGN_STORE.Trim() } else { '' }
      MachineStore = ($env:NOKNOK_SIGN_MACHINE_STORE -eq '1')
    }
  }

  if (-not (Test-Path -LiteralPath $pfxPath -PathType Leaf)) {
    throw "NOKNOK_SIGN_PFX file does not exist: $pfxPath"
  }
  return [pscustomobject]@{
    Mode        = 'pfx'
    PfxPath     = (Resolve-Path -LiteralPath $pfxPath).Path
    PfxPassword = $env:NOKNOK_SIGN_PASSWORD
  }
}

function ConvertTo-SecureStringPlain([string]$Plain) {
  $sec = New-Object System.Security.SecureString
  foreach ($ch in $Plain.ToCharArray()) {
    $sec.AppendChar($ch)
  }
  $sec.MakeReadOnly()
  return $sec
}

function Enter-SigningContext([object]$Config) {
  if ($null -eq $Config -or $Config.Mode -ne 'pfx') {
    return [pscustomobject]@{
      SignConfig           = $Config
      EphemeralThumbprints = @()
    }
  }

  $existingThumbs = @(
    Get-ChildItem -Path 'Cert:\CurrentUser\My' -ErrorAction SilentlyContinue |
      Select-Object -ExpandProperty Thumbprint
  )

  $importParams = @{
    FilePath          = $Config.PfxPath
    CertStoreLocation = 'Cert:\CurrentUser\My'
  }
  if ($null -ne $Config.PfxPassword -and $Config.PfxPassword.Length -gt 0) {
    $importParams['Password'] = ConvertTo-SecureStringPlain $Config.PfxPassword
  }

  $imported = @(Import-PfxCertificate @importParams)
  if ($imported.Count -eq 0) {
    throw "Failed to import any certificate from PFX: $($Config.PfxPath)"
  }

  $ephemeral = @(
    $imported |
      Where-Object { $_.Thumbprint -and ($_.Thumbprint -notin $existingThumbs) } |
      Select-Object -ExpandProperty Thumbprint -Unique
  )

  $signingCert = $imported | Where-Object {
    $_.HasPrivateKey -and (
      $_.EnhancedKeyUsageList | Where-Object { $_.ObjectId -eq '1.3.6.1.5.5.7.3.3' }
    )
  } | Select-Object -First 1
  if (-not $signingCert) {
    $signingCert = $imported | Where-Object { $_.HasPrivateKey } | Select-Object -First 1
  }
  if (-not $signingCert) {
    foreach ($thumb in $ephemeral) {
      $certPath = "Cert:\CurrentUser\My\$thumb"
      if (Test-Path -LiteralPath $certPath) {
        Remove-Item -LiteralPath $certPath -Force -DeleteKey -ErrorAction SilentlyContinue
      }
    }
    throw "No certificate with a private key was found in PFX: $($Config.PfxPath)"
  }

  return [pscustomobject]@{
    SignConfig = [pscustomobject]@{
      Mode         = 'pfx-ephemeral-store'
      Thumbprint   = $signingCert.Thumbprint
      StoreName    = 'My'
      MachineStore = $false
    }
    EphemeralThumbprints = $ephemeral
  }
}

function Exit-SigningContext([object]$Context) {
  if ($null -eq $Context -or -not $Context.EphemeralThumbprints) {
    return
  }
  foreach ($thumb in $Context.EphemeralThumbprints) {
    $certPath = "Cert:\CurrentUser\My\$thumb"
    if (Test-Path -LiteralPath $certPath) {
      Remove-Item -LiteralPath $certPath -Force -DeleteKey -ErrorAction SilentlyContinue
    }
  }
}

function Invoke-SignFile([string]$SignTool, [object]$Config, [string]$TargetPath, [string]$TsUrl) {
  $args = New-Object System.Collections.Generic.List[string]
  $args.Add('sign')
  $args.Add('/fd')
  $args.Add('SHA256')
  $args.Add('/td')
  $args.Add('SHA256')
  $args.Add('/tr')
  $args.Add($TsUrl)
  $args.Add('/d')
  $args.Add('Noknok')
  $args.Add('/sha1')
  $args.Add($Config.Thumbprint)
  if ($Config.MachineStore) {
    $args.Add('/sm')
  }
  if ($Config.StoreName) {
    $args.Add('/s')
    $args.Add($Config.StoreName)
  }
  $args.Add($TargetPath)

  Write-Host "[sign] $TargetPath (mode=$($Config.Mode), digest=SHA256, rfc3161=$TsUrl)"
  & $SignTool @args
  if ($LASTEXITCODE -ne 0) {
    throw "signtool sign failed (exit=$LASTEXITCODE) for: $TargetPath"
  }
}

function Invoke-VerifyFile([string]$SignTool, [string]$TargetPath) {
  Write-Host "[verify] $TargetPath"
  & $SignTool verify /pa /tw $TargetPath
  if ($LASTEXITCODE -ne 0) {
    throw "signtool verify /pa /tw failed (exit=$LASTEXITCODE) for: $TargetPath"
  }
}

$signtool = Find-SignTool $SignToolPath
Write-Host "Using signtool: $signtool"

if (-not $VerifyOnly) {
  if (-not $TimestampUrl -or ($TimestampUrl -notmatch '^https?://')) {
    throw "Invalid RFC 3161 timestamp URL: $TimestampUrl"
  }
  $config = Get-SigningConfig
} else {
  $config = $null
}

$targets = New-Object System.Collections.Generic.List[string]
if ($File) {
  if (-not (Test-Path -LiteralPath $File -PathType Leaf)) {
    throw "Target file does not exist: $File"
  }
  $targets.Add((Resolve-Path -LiteralPath $File).Path)
} else {
  $dir = if ($BundleDir) { $BundleDir } else { Join-Path $repoRoot 'target\release\bundle' }
  if (-not (Test-Path -LiteralPath $dir -PathType Container)) {
    throw "Bundle directory not found: $dir (run 'npx tauri build' first, or pass -File / -BundleDir)"
  }
  $items = Get-ChildItem -LiteralPath $dir -Recurse -File | Where-Object {
    $_.Extension -in @('.exe', '.msi')
  }
  $currentVersion = $null
  if (-not $AllVersions) {
    $currentVersion = Get-CurrentAppVersion $repoRoot
    $versionPattern = "(?i)_$([regex]::Escape($currentVersion))_"
    Write-Host "Filtering bundle artifacts to current version: $currentVersion (*_${currentVersion}_*)"
    $items = $items | Where-Object { $_.Name -match $versionPattern }
  }
  $items = $items | Sort-Object -Property FullName
  foreach ($item in $items) {
    $targets.Add($item.FullName)
  }
  if ($targets.Count -eq 0) {
    if (-not $AllVersions) {
      throw "No .exe or .msi installers matching version $currentVersion (*_${currentVersion}_*) found under: $dir (pass -AllVersions to include older bundles)"
    }
    throw "No .exe or .msi installers found under: $dir"
  }
}

$signingContext = $null
try {
  if (-not $VerifyOnly) {
    $signingContext = Enter-SigningContext $config
  }
  foreach ($target in $targets) {
    if (-not $VerifyOnly) {
      Invoke-SignFile -SignTool $signtool -Config $signingContext.SignConfig -TargetPath $target -TsUrl $TimestampUrl
    }
    if (-not $SkipVerify) {
      Invoke-VerifyFile -SignTool $signtool -TargetPath $target
    }
  }
} finally {
  Exit-SigningContext $signingContext
}

$verb = if ($VerifyOnly) { 'Verified' } elseif ($SkipVerify) { 'Signed' } else { 'Signed and verified' }
Write-Host "$verb $($targets.Count) file(s) successfully."
