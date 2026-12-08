# End-to-end smoke test of the real app: hotkey record -> stop -> saved file.
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\e2e-smoke.ps1 -Format gif|webp|mp4 [-Seconds 4] [-Profile debug|release] [-Mode fullscreen|region]
param(
  [ValidateSet('gif','webp','mp4')][string]$Format = 'gif',
  [int]$Seconds = 4,
  [ValidateSet('debug','release')][string]$Profile = 'debug',
  [ValidateSet('fullscreen','region')][string]$Mode = 'fullscreen'
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
$exe = Join-Path $root "target\$Profile\noknok.exe"
$out = Join-Path $root "output\e2e"
New-Item -ItemType Directory -Force $out | Out-Null

Add-Type @'
using System; using System.Runtime.InteropServices; using System.Text;
public static class W {
  [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool GetWindowDisplayAffinity(IntPtr h, out uint a);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern int GetWindowLong(IntPtr h, int i);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
  [StructLayout(LayoutKind.Sequential, CharSet=CharSet.Unicode)]
  public struct MONITORINFOEX {
    public int cbSize;
    public RECT rcMonitor;
    public RECT rcWork;
    public uint dwFlags;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst=32)] public string szDevice;
  }
  [DllImport("user32.dll")] public static extern IntPtr MonitorFromPoint(POINT pt, uint flags);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern bool GetMonitorInfo(IntPtr hMonitor, ref MONITORINFOEX lpmi);
  public static string[] PrimaryMonitor() {
    var pt = new POINT { X = 0, Y = 0 };
    var h = MonitorFromPoint(pt, 1);
    var mi = new MONITORINFOEX();
    mi.cbSize = Marshal.SizeOf(typeof(MONITORINFOEX));
    if (!GetMonitorInfo(h, ref mi)) return null;
    return new string[] {
      mi.szDevice,
      mi.rcMonitor.Left.ToString(),
      mi.rcMonitor.Top.ToString(),
      (mi.rcMonitor.Right - mi.rcMonitor.Left).ToString(),
      (mi.rcMonitor.Bottom - mi.rcMonitor.Top).ToString()
    };
  }
  public static void Chord(byte key) {
    keybd_event(0x11,0,0,UIntPtr.Zero); keybd_event(0x10,0,0,UIntPtr.Zero); keybd_event(key,0,0,UIntPtr.Zero);
    keybd_event(key,0,2,UIntPtr.Zero); keybd_event(0x10,0,2,UIntPtr.Zero); keybd_event(0x11,0,2,UIntPtr.Zero);
  }
  public static string Windows(uint pid) {
    var sb = new StringBuilder();
    EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p);
      if (p == pid && IsWindowVisible(h)) { uint a; GetWindowDisplayAffinity(h, out a); var t = new StringBuilder(256); GetWindowText(h, t, 256);
        int ex = GetWindowLong(h, -20);
        sb.AppendFormat("  hwnd={0} title='{1}' affinity=0x{2:X} noactivate={3}\n", h, t, a, (ex & 0x08000000) != 0); }
      return true; }, IntPtr.Zero);
    return sb.ToString();
  }
}
'@

# settings: save into output\e2e, requested format, no audio
$cfgDir = Join-Path $env:APPDATA 'win.shrimpdev.noknok'; New-Item -ItemType Directory -Force $cfgDir | Out-Null
$cfg = Join-Path $cfgDir 'settings.json'
$hadCfg = Test-Path $cfg
$backup = if ($hadCfg) { [IO.File]::ReadAllBytes($cfg) } else { $null }
$p = $null
$failures = New-Object System.Collections.Generic.List[string]
try {
  $s = if ($hadCfg) { Get-Content -Raw -Encoding utf8 $cfg | ConvertFrom-Json } else { [pscustomobject]@{} }
  $s | Add-Member -Force NoteProperty format $Format
  $s | Add-Member -Force NoteProperty saveDir $out
  $s | Add-Member -Force NoteProperty mic $false
  $s | Add-Member -Force NoteProperty systemAudio $false
  $s | Add-Member -Force NoteProperty countdown $false
  $s | Add-Member -Force NoteProperty hotkeys ([pscustomobject]@{
    select = 'Ctrl+Shift+R'
    previous = 'Ctrl+Shift+E'
    fullscreen = 'Ctrl+Shift+F'
    pause = 'Ctrl+Shift+P'
  })
  if ($Mode -eq 'region') {
    $pm = [W]::PrimaryMonitor()
    if (-not $pm -or -not $pm[0]) {
      throw 'PrimaryMonitor() lookup failed for region mode'
    }
    $monX = [int]$pm[1]; $monY = [int]$pm[2]; $monW = [int]$pm[3]; $monH = [int]$pm[4]
    $regW = [Math]::Min(320, [Math]::Max(64, $monW - 32))
    $regH = [Math]::Min(240, [Math]::Max(64, $monH - 32))
    $s | Add-Member -Force NoteProperty previous ([pscustomobject]@{
      kind = 'region'
      monitorId = $pm[0]
      rect = [pscustomobject]@{ x = ($monX + 16); y = ($monY + 16); w = $regW; h = $regH }
    })
  }
  [IO.File]::WriteAllText($cfg, ($s | ConvertTo-Json -Depth 6), (New-Object Text.UTF8Encoding $false))

  # Localized recording overlay titles matching src-tauri/src/i18n.rs MESSAGES (ko/en/ja/zh).
  $hudTitlePattern = "title='(\uB179\uB179 \u00B7 \uB179\uD654 \uC911|Noknok \u00B7 Recording|Noknok \u00B7 \u9332\u753B\u4E2D|Noknok \u00B7 \u6B63\u5728\u5F55\u5236)'"
  $frameTitlePattern = "title='(\uB179\uB179 \u00B7 \uB179\uD654 \uC601\uC5ED|Noknok \u00B7 Recording area|Noknok \u00B7 \u9332\u753B\u7BC4\u56F2|Noknok \u00B7 \u5F55\u5236\u533A\u57DF)'"

  Get-Process noknok -ErrorAction SilentlyContinue | Stop-Process -Force
  $before = @(Get-ChildItem $out -File | Select-Object -ExpandProperty FullName)
  $fg0 = [W]::GetForegroundWindow()
  $fg0Valid = ($fg0 -ne [IntPtr]::Zero)
  if (-not $fg0Valid) {
    $failures.Add('foreground window handle is 0 before launch (active foreground window required)')
  }
  $p = Start-Process $exe -PassThru
  Start-Sleep -Seconds 5
  "idle windows:"; [W]::Windows([uint32]$p.Id)
  $fgIdle = [W]::GetForegroundWindow()
  $keptLaunch = ($fg0Valid -and ($fg0 -eq $fgIdle))
  if ($fg0Valid -and -not $keptLaunch) {
    $failures.Add("foreground not kept after launch (before=$fg0 idle=$fgIdle)")
  }
  $hotkeyVk = if ($Mode -eq 'region') { [byte]0x45 } else { [byte]0x46 }   # Ctrl+Shift+E / Ctrl+Shift+F
  [W]::Chord($hotkeyVk)
  Start-Sleep -Seconds $Seconds
  $recWindows = [W]::Windows([uint32]$p.Id)
  "recording windows:"; $recWindows
  $recLines = @($recWindows -split "`r?`n" | Where-Object { $_.Trim() })
  if ($recLines.Count -eq 0) {
    $failures.Add('no visible recording windows')
  } else {
    foreach ($line in $recLines) {
      if ($line -notmatch 'affinity=0x11\b') {
        $failures.Add("affinity != 0x11 ($($line.Trim()))")
      }
      if ($line -notmatch 'noactivate=True\b') {
        $failures.Add("noactivate != True ($($line.Trim()))")
      }
    }
    $hudLines = @($recLines | Where-Object { $_ -match $hudTitlePattern })
    $frameLines = @($recLines | Where-Object { $_ -match $frameTitlePattern })
    "recording overlays: mode=$Mode hud=$($hudLines.Count) frame=$($frameLines.Count)"
    if ($hudLines.Count -eq 0) {
      $failures.Add('recording HUD window did not appear')
    }
    if ($Mode -eq 'region' -and $frameLines.Count -eq 0) {
      $failures.Add('recording frame window did not appear in region mode')
    }
  }
  $fg1 = [W]::GetForegroundWindow()
  [W]::Chord($hotkeyVk)   # stop
  $t0 = Get-Date; $new = $null
  while (((Get-Date) - $t0).TotalSeconds -lt 60) {
    $new = Get-ChildItem $out -File | Where-Object { $before -notcontains $_.FullName -and -not $_.Name.StartsWith('.') -and $_.Extension -eq ".$Format" }
    if ($new) { break }; Start-Sleep -Milliseconds 300
  }
  $saveSec = ((Get-Date) - $t0).TotalSeconds
  Start-Sleep -Seconds 2
  $fg2 = [W]::GetForegroundWindow()
  $afterWindows = [W]::Windows([uint32]$p.Id)
  "after-stop windows:"; $afterWindows
  $afterLines = @($afterWindows -split "`r?`n" | Where-Object { $_.Trim() })
  $leakedHud = @($afterLines | Where-Object { $_ -match $hudTitlePattern })
  $leakedFrame = @($afterLines | Where-Object { $_ -match $frameTitlePattern })
  if ($leakedHud.Count -gt 0 -or $leakedFrame.Count -gt 0) {
    $failures.Add("recording overlays still visible after stop (hud=$($leakedHud.Count) frame=$($leakedFrame.Count))")
  }
  $keptRecording = ($fg0Valid -and ($fg0 -eq $fg1))
  $keptAfterStop = ($fg0Valid -and ($fg0 -eq $fg2))
  $kept = ($keptLaunch -and $keptRecording -and $keptAfterStop)
  "foreground: before=$fg0 idle=$fgIdle recording=$fg1 afterStop=$fg2 keptLaunch=$keptLaunch keptRecording=$keptRecording keptAfterStop=$keptAfterStop kept=$kept"
  if ($fg0Valid -and -not $keptRecording) {
    $failures.Add("foreground not kept during recording (before=$fg0 recording=$fg1)")
  }
  if ($fg0Valid -and -not $keptAfterStop) {
    $failures.Add("foreground not kept after stop (before=$fg0 afterStop=$fg2)")
  }
  $mem = [int]((Get-Process -Id $p.Id).WorkingSet64/1MB)
  $web = (Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | Where-Object { $_.CommandLine -like '*noknok*' -or $_.CommandLine -like '*Noknok*' } | ForEach-Object { (Get-Process -Id $_.ProcessId -ErrorAction SilentlyContinue).WorkingSet64 } | Measure-Object -Sum).Sum
  "memory: app=${mem}MB webview=$([int]($web/1MB))MB"
  Stop-Process -Id $p.Id -Force
  $p.WaitForExit(3000) | Out-Null
  $savedFile = @($new | Select-Object -First 1)[0]
  if ($savedFile) {
    "SAVED $($savedFile.Name) bytes=$($savedFile.Length) in ${saveSec}s"
    if ($savedFile.Length -le 0) {
      $failures.Add("saved file size is 0 ($($savedFile.Name))")
    } else {
      $hdr = New-Object byte[] 12
      $fs = [IO.File]::OpenRead($savedFile.FullName)
      try {
        $read = $fs.Read($hdr, 0, $hdr.Length)
      } finally {
        $fs.Dispose()
      }
      $ascii = [Text.Encoding]::ASCII.GetString($hdr, 0, $read)
      $magicOk = switch ($Format) {
        'gif'  { $read -ge 4  -and $ascii.Substring(0, 4) -eq 'GIF8' }
        'webp' { $read -ge 12 -and $ascii.Substring(0, 4) -eq 'RIFF' -and $ascii.Substring(8, 4) -eq 'WEBP' }
        'mp4'  { $read -ge 8  -and $ascii.Substring(4, 4) -eq 'ftyp' }
      }
      if (-not $magicOk) {
        $hex = if ($read -gt 0) { ($hdr[0..($read - 1)] | ForEach-Object { '{0:X2}' -f $_ }) -join ' ' } else { '<empty>' }
        $failures.Add("unexpected magic bytes for $Format ($($savedFile.Name)): $hex")
      }
    }
  } else {
    "NOT SAVED within 60s"
    $failures.Add('NOT SAVED within 60s')
  }
} finally {
  if ($p -and -not $p.HasExited) {
    Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
    $p.WaitForExit(3000) | Out-Null
  }
  if ($hadCfg) {
    [IO.File]::WriteAllBytes($cfg, $backup)
  } elseif (Test-Path $cfg) {
    Remove-Item -Force $cfg -ErrorAction SilentlyContinue
  }
}
if ($failures.Count -gt 0) {
  [Console]::Error.WriteLine('E2E SMOKE FAILED: ' + ($failures -join '; '))
  exit 1
}
