# Private memory (MB) of noknok + its WebView2 processes: idle, recording, after stop.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
Add-Type @'
using System; using System.Runtime.InteropServices;
public static class K { [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
  public static void Chord(byte key) { keybd_event(0x11,0,0,UIntPtr.Zero); keybd_event(0x10,0,0,UIntPtr.Zero); keybd_event(key,0,0,UIntPtr.Zero);
    keybd_event(key,0,2,UIntPtr.Zero); keybd_event(0x10,0,2,UIntPtr.Zero); keybd_event(0x11,0,2,UIntPtr.Zero); } }
'@
function Measure-Noknok([int]$appPid) {
  $procs = @(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | Where-Object { $_.CommandLine -match 'noknok' })
  $web = 0; $renderers = 0
  foreach ($c in $procs) { $p = Get-Process -Id $c.ProcessId -ErrorAction SilentlyContinue; if ($p) { $web += $p.PrivateMemorySize64 }; if ($c.CommandLine -match '--type=renderer') { $renderers++ } }
  $app = (Get-Process -Id $appPid).PrivateMemorySize64
  "app={0}MB webview={1}MB procs={2} renderers={3}" -f [int]($app/1MB), [int]($web/1MB), $procs.Count, $renderers
}
Get-Process noknok -ErrorAction SilentlyContinue | Stop-Process -Force

# The full-monitor hotkey is unassigned by default, so bind Ctrl+Shift+F for this run only
# (start/stop full-monitor recording) and restore the user's settings afterwards.
$cfgDir = Join-Path $env:APPDATA 'win.shrimpdev.noknok'; New-Item -ItemType Directory -Force $cfgDir | Out-Null
$cfg = Join-Path $cfgDir 'settings.json'
$hadCfg = Test-Path $cfg
$backup = if ($hadCfg) { [IO.File]::ReadAllBytes($cfg) } else { $null }
$out = Join-Path $root 'output\mem'
New-Item -ItemType Directory -Force $out | Out-Null
$p = $null
try {
  $s = if ($hadCfg) { Get-Content -Raw -Encoding utf8 $cfg | ConvertFrom-Json } else { [pscustomobject]@{} }
  $s | Add-Member -Force NoteProperty saveDir $out
  $s | Add-Member -Force NoteProperty countdown $false
  $s | Add-Member -Force NoteProperty hotkeys ([pscustomobject]@{
    select = 'Alt+Shift+R'
    previous = ''
    fullscreen = 'Ctrl+Shift+F'
    pause = 'Alt+Shift+P'
  })
  [IO.File]::WriteAllText($cfg, ($s | ConvertTo-Json -Depth 6), (New-Object Text.UTF8Encoding $false))

  $p = Start-Process (Join-Path $root 'target\debug\noknok.exe') -PassThru
  Start-Sleep 6; "idle:      " + (Measure-Noknok $p.Id)
  [K]::Chord(0x46); Start-Sleep 4; "recording: " + (Measure-Noknok $p.Id)   # Ctrl+Shift+F: start
  [K]::Chord(0x46); Start-Sleep 6; "after:     " + (Measure-Noknok $p.Id)   # Ctrl+Shift+F: stop
  $cpu0 = (Get-Process -Id $p.Id).TotalProcessorTime; Start-Sleep 5; $cpu1 = (Get-Process -Id $p.Id).TotalProcessorTime
  "idle app CPU over 5s: {0:N0} ms" -f ($cpu1 - $cpu0).TotalMilliseconds
} finally {
  if ($p) { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue }
  if ($hadCfg) {
    [IO.File]::WriteAllBytes($cfg, $backup)
  } elseif (Test-Path $cfg) {
    Remove-Item -Force $cfg -ErrorAction SilentlyContinue
  }
}
