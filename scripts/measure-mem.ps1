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
$p = Start-Process (Join-Path $root 'target\debug\noknok.exe') -PassThru
Start-Sleep 6; "idle:      " + (Measure-Noknok $p.Id)
[K]::Chord(0x46); Start-Sleep 4; "recording: " + (Measure-Noknok $p.Id)
[K]::Chord(0x46); Start-Sleep 6; "after:     " + (Measure-Noknok $p.Id)
$cpu0 = (Get-Process -Id $p.Id).TotalProcessorTime; Start-Sleep 5; $cpu1 = (Get-Process -Id $p.Id).TotalProcessorTime
"idle app CPU over 5s: {0:N0} ms" -f ($cpu1 - $cpu0).TotalMilliseconds
Stop-Process -Id $p.Id -Force
