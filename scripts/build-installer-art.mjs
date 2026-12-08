import { readFile, writeFile, mkdir, rm } from 'node:fs/promises';
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { existsSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const execFileAsync = promisify(execFile);
const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const tauriDir = path.join(root, 'src-tauri');
const winDir = path.join(tauriDir, 'windows');
const iconsDir = path.join(tauriDir, 'icons');
const tmpDir = path.join(root, 'output', '_installer-art-tmp');

const pkg = JSON.parse(await readFile(path.join(root, 'package.json'), 'utf8'));
const appVersion = `v${pkg.version}`;

function findBrowser() {
  const candidates = [
    'C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe',
    'C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe',
    'C:\\Program Files\\Microsoft\\Edge\\Application\\msedge.exe',
  ];
  for (const p of candidates) {
    if (existsSync(p)) return p;
  }
  throw new Error('Headless Chromium (Chrome or Edge) not found.');
}

async function renderToPng(browser, htmlPath, pngPath, width, height, scale) {
  const args = [
    '--headless=new',
    '--disable-gpu',
    '--hide-scrollbars',
    '--force-color-profile=srgb',
    '--default-background-color=ffffffff',
    `--force-device-scale-factor=${scale}`,
    `--window-size=${width},${height}`,
    `--screenshot=${pngPath}`,
    `file:///${htmlPath.replace(/\\/g, '/')}`,
  ];
  await execFileAsync(browser, args, { windowsHide: true, timeout: 30000 });
}

async function convertPngsToBmpAndRebuildIco(jobs, appIconPng, outIco) {
  const psScript = `
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing

function Convert-PngToBmp24([string]$src, [string]$dst, [int]$expectedW, [int]$expectedH) {
  $img = [System.Drawing.Image]::FromFile($src)
  try {
    $bmp = New-Object System.Drawing.Bitmap($expectedW, $expectedH, [System.Drawing.Imaging.PixelFormat]::Format24bppRgb)
    try {
      $g = [System.Drawing.Graphics]::FromImage($bmp)
      try {
        $g.Clear([System.Drawing.Color]::White)
        $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
        $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::HighQuality
        $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
        $g.DrawImage($img, 0, 0, $expectedW, $expectedH)
      } finally { $g.Dispose() }
      $bmp.Save($dst, [System.Drawing.Imaging.ImageFormat]::Bmp)
    } finally { $bmp.Dispose() }
  } finally { $img.Dispose() }
}

function Resize-Rgba([System.Drawing.Image]$src, [int]$size) {
  $bmp = New-Object System.Drawing.Bitmap($size, $size, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  try {
    $g.Clear([System.Drawing.Color]::Transparent)
    $g.CompositingQuality = [System.Drawing.Drawing2D.CompositingQuality]::HighQuality
    $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::HighQuality
    $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
    $g.DrawImage($src, 0, 0, $size, $size)
  } finally { $g.Dispose() }
  return $bmp
}

function Encode-Dib32([System.Drawing.Bitmap]$bmp) {
  $w = $bmp.Width
  $h = $bmp.Height
  $rect = New-Object System.Drawing.Rectangle(0, 0, $w, $h)
  $data = $bmp.LockBits($rect, [System.Drawing.Imaging.ImageLockMode]::ReadOnly, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
  try {
    $raw = New-Object byte[] ($w * $h * 4)
    [System.Runtime.InteropServices.Marshal]::Copy($data.Scan0, $raw, 0, $raw.Length)
  } finally { $bmp.UnlockBits($data) }

  $xorSize = $w * $h * 4
  $andStride = [int]([Math]::Ceiling($w / 32.0) * 4)
  $andSize = $andStride * $h
  $ms = New-Object System.IO.MemoryStream
  $bw = New-Object System.IO.BinaryWriter($ms)
  # BITMAPINFOHEADER (40 bytes)
  $bw.Write([uint32]40)
  $bw.Write([int32]$w)
  $bw.Write([int32]($h * 2)) # XOR + AND height
  $bw.Write([uint16]1)
  $bw.Write([uint16]32)
  $bw.Write([uint32]0)
  $bw.Write([uint32]($xorSize + $andSize))
  $bw.Write([int32]0)
  $bw.Write([int32]0)
  $bw.Write([uint32]0)
  $bw.Write([uint32]0)
  # XOR pixels (bottom-up BGRA)
  for ($y = $h - 1; $y -ge 0; $y--) {
    $rowOff = $y * $w * 4
    $bw.Write($raw, $rowOff, $w * 4)
  }
  # AND mask (bottom-up 1bpp, 1 = transparent)
  $andBuf = New-Object byte[] $andSize
  for ($y = 0; $y -lt $h; $y++) {
    $srcY = $h - 1 - $y
    for ($x = 0; $x -lt $w; $x++) {
      $alpha = $raw[($srcY * $w + $x) * 4 + 3]
      if ($alpha -lt 16) {
        $byteIdx = $y * $andStride + [int]([Math]::Floor($x / 8))
        $bitMask = 1 -shl (7 - ($x % 8))
        $andBuf[$byteIdx] = $andBuf[$byteIdx] -bor $bitMask
      }
    }
  }
  $bw.Write($andBuf)
  $bw.Flush()
  $arr = $ms.ToArray()
  return ,$arr
}

function Encode-Png([System.Drawing.Bitmap]$bmp) {
  $ms = New-Object System.IO.MemoryStream
  $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
  $arr = $ms.ToArray()
  return ,$arr
}

function Build-StandardIco([string]$srcPng, [string]$dstIco) {
  $src = [System.Drawing.Image]::FromFile($srcPng)
  try {
    # Standard Windows ICO: 16..128 as classic 32-bit BGRA BMP/DIB, 256 as PNG
    $sizes = @(16, 24, 32, 48, 64, 128, 256)
    $entries = New-Object System.Collections.Generic.List[object]
    foreach ($s in $sizes) {
      $resized = Resize-Rgba $src $s
      try {
        [byte[]]$bytes = if ($s -ge 256) { Encode-Png $resized } else { Encode-Dib32 $resized }
        if ($bytes.Length -lt 512) { throw "ICO frame $s too small: $($bytes.Length)" }
        $entries.Add([pscustomobject]@{ Size = $s; Bytes = $bytes })
      } finally { $resized.Dispose() }
    }
    $fs = [System.IO.File]::Open($dstIco, [System.IO.FileMode]::Create, [System.IO.FileAccess]::Write)
    $bw = New-Object System.IO.BinaryWriter($fs)
    try {
      $bw.Write([uint16]0)
      $bw.Write([uint16]1)
      $bw.Write([uint16]$entries.Count)
      $offset = 6 + 16 * $entries.Count
      foreach ($e in $entries) {
        [byte[]]$buf = $e.Bytes
        $dim = if ($e.Size -ge 256) { [byte]0 } else { [byte]$e.Size }
        $bw.Write($dim)
        $bw.Write($dim)
        $bw.Write([byte]0)
        $bw.Write([byte]0)
        $bw.Write([uint16]1)
        $bw.Write([uint16]32)
        $bw.Write([uint32]$buf.Length)
        $bw.Write([uint32]$offset)
        $offset += $buf.Length
      }
      foreach ($e in $entries) {
        [byte[]]$buf = $e.Bytes
        $bw.Write($buf)
      }
    } finally {
      $bw.Dispose()
      $fs.Dispose()
    }
  } finally { $src.Dispose() }
}

${jobs.map(j => `Convert-PngToBmp24 '${j.png}' '${j.bmp}' ${j.outW} ${j.outH}`).join('\n')}
Build-StandardIco '${appIconPng}' '${outIco}'
Write-Output 'BMP_AND_ICO_OK'
`;
  const psPath = path.join(tmpDir, 'convert.ps1');
  await writeFile(psPath, psScript, 'utf8');
  const { stdout } = await execFileAsync('powershell.exe', [
    '-NoProfile',
    '-ExecutionPolicy',
    'Bypass',
    '-File',
    psPath,
  ], { windowsHide: true, timeout: 30000 });
  if (!stdout.includes('BMP_AND_ICO_OK')) {
    throw new Error(`Unexpected converter output: ${stdout}`);
  }
}

const iconB64 = (await readFile(path.join(iconsDir, 'app-icon.png'))).toString('base64');
const iconUri = `data:image/png;base64,${iconB64}`;

const sharedCss = `
  * { box-sizing: border-box; margin: 0; padding: 0; }
  html, body {
    width: 100%; height: 100%; overflow: hidden;
    font-family: "Segoe UI Variable Display", "Segoe UI", "Malgun Gothic", sans-serif;
    -webkit-font-smoothing: antialiased;
    color: #1F1E1C;
  }
  .accent-bars { display: flex; gap: 5px; align-items: center; }
  .accent-bars span { height: 4px; border-radius: 99px; display: block; }
  .b-rec { width: 22px; background: #DC3C35; }
  .b-loc { width: 14px; background: #246741; }
  .b-aud { width: 14px; background: #2E6F95; }
`;

function sidebarInnerHtml() {
  return `
    <div class="sidebar">
      <div class="bg-glow-1"></div>
      <div class="bg-glow-2"></div>
      <div class="top">
        <div class="brand-row">
          <div class="wordmark">Noknok</div>
          <span class="ver">${appVersion}</span>
        </div>
        <div class="accent-bars">
          <span class="b-rec"></span>
          <span class="b-loc"></span>
          <span class="b-aud"></span>
        </div>
      </div>

      <div class="icon-stage">
        <div class="icon-tile">
          <img src="${iconUri}" alt="Noknok">
        </div>
      </div>

      <div class="preview-card">
        <div class="pill-head">
          <span class="rec-dot"></span>
          <span class="timer">00:18</span>
          <span class="res">60 fps</span>
        </div>
        <div class="divider"></div>
        <div class="trim-row">
          <div class="trim-track">
            <div class="trim-active">
              <span class="handle l"></span>
              <span class="handle r"></span>
            </div>
          </div>
          <div class="trim-meta">
            <span>Trim</span>
            <span>0.01s</span>
          </div>
        </div>
        <div class="tags">
          <span>GIF · WebP · MP4</span>
          <span class="ok">Local</span>
        </div>
      </div>
    </div>
  `;
}

const sidebarCss = `
  .sidebar {
    position: relative; width: 164px; height: 100%;
    padding: 18px 13px 15px;
    background: linear-gradient(165deg, #FAF8F4 0%, #F2EEE6 58%, #EAE4DA 100%);
    display: flex; flex-direction: column; justify-content: space-between;
    overflow: hidden;
  }
  .bg-glow-1 {
    position: absolute; width: 150px; height: 150px; border-radius: 50%;
    top: -48px; right: -44px;
    background: radial-gradient(circle, rgba(220,60,53,0.14) 0%, rgba(220,60,53,0) 72%);
  }
  .bg-glow-2 {
    position: absolute; width: 160px; height: 160px; border-radius: 50%;
    bottom: -52px; left: -46px;
    background: radial-gradient(circle, rgba(46,111,149,0.12) 0%, rgba(46,111,149,0) 72%);
  }
  .top { position: relative; z-index: 1; }
  .brand-row { display: flex; align-items: baseline; justify-content: space-between; margin-bottom: 7px; }
  .wordmark { font-size: 23px; font-weight: 800; letter-spacing: -0.8px; line-height: 1; color: #1F1E1C; }
  .ver {
    font-size: 9px; font-weight: 700; color: #645F58;
    background: rgba(31,30,28,0.06); border: 1px solid rgba(31,30,28,0.08);
    padding: 2px 5.5px; border-radius: 99px;
  }
  .icon-stage {
    position: relative; z-index: 1;
    display: flex; align-items: center; justify-content: center;
    padding: 4px 0;
  }
  .icon-tile {
    width: 90px; height: 90px; border-radius: 22px;
    background: #FFFFFF;
    border: 1px solid rgba(31,30,28,0.07);
    box-shadow: 0 10px 22px rgba(31,30,28,0.12), 0 2px 6px rgba(31,30,28,0.06);
    display: flex; align-items: center; justify-content: center;
  }
  .icon-tile img { width: 70px; height: 70px; display: block; }
  .preview-card {
    position: relative; z-index: 1;
    background: #FFFFFF;
    border: 1px solid #DDD7CE;
    border-radius: 13px;
    padding: 10px 10px 9px;
    box-shadow: 0 6px 16px rgba(31,30,28,0.08);
  }
  .pill-head { display: flex; align-items: center; gap: 6px; }
  .rec-dot { width: 7px; height: 7px; border-radius: 50%; background: #DC3C35; flex: none; }
  .timer { font-size: 12px; font-weight: 700; font-variant-numeric: tabular-nums; color: #1F1E1C; }
  .res {
    margin-left: auto;
    font-size: 8.5px; font-weight: 700; color: #645F58;
    background: #F4F1EC; padding: 1.5px 5px; border-radius: 99px;
  }
  .divider { height: 1px; background: #ECE8E1; margin: 7px 0; }
  .trim-row { display: flex; flex-direction: column; gap: 4px; margin-bottom: 8px; }
  .trim-track {
    position: relative; height: 14px; border-radius: 5px;
    background: #F0ECE5; overflow: hidden;
  }
  .trim-active {
    position: absolute; top: 0; bottom: 0; left: 16%; right: 20%;
    background: rgba(220,60,53,0.15);
    border-top: 2px solid #DC3C35;
    border-bottom: 2px solid #DC3C35;
  }
  .handle {
    position: absolute; top: -2px; bottom: -2px; width: 4px;
    background: #DC3C35; border-radius: 2px;
  }
  .handle.l { left: -2px; }
  .handle.r { right: -2px; }
  .trim-meta {
    display: flex; justify-content: space-between;
    font-size: 8px; font-weight: 700; color: #7C756C;
    letter-spacing: 0.2px;
  }
  .tags { display: flex; justify-content: space-between; align-items: center; font-size: 8px; font-weight: 700; color: #645F58; }
  .tags .ok {
    color: #246741; background: #E4EFE7; padding: 1.5px 5px; border-radius: 99px;
  }
`;

const templates = [
  {
    name: 'installer-sidebar',
    viewW: 164,
    viewH: 314,
    scale: 2,
    outW: 328,
    outH: 628,
    html: `<!doctype html><html><head><meta charset="utf-8"><style>${sharedCss}${sidebarCss}</style></head><body>${sidebarInnerHtml()}</body></html>`,
  },
  {
    name: 'installer-header',
    viewW: 150,
    viewH: 57,
    scale: 2,
    outW: 300,
    outH: 114,
    html: `<!doctype html><html><head><meta charset="utf-8"><style>
      ${sharedCss}
      body { background: #FFFFFF; display: flex; align-items: center; justify-content: flex-end; padding: 0 10px 0 8px; gap: 8px; }
      .meta { display: flex; flex-direction: column; align-items: flex-end; gap: 4px; }
      .name { font-size: 18px; font-weight: 800; letter-spacing: -0.6px; line-height: 1; color: #1F1E1C; }
      .accent-bars { gap: 3px; }
      .accent-bars span { height: 3px; }
      .b-rec { width: 15px; } .b-loc { width: 9px; } .b-aud { width: 9px; }
      img { width: 39px; height: 39px; display: block; border-radius: 9px; }
    </style></head><body>
      <div class="meta">
        <div class="name">Noknok</div>
        <div class="accent-bars"><span class="b-rec"></span><span class="b-loc"></span><span class="b-aud"></span></div>
      </div>
      <img src="${iconUri}" alt="Noknok">
    </body></html>`,
  },
  {
    name: 'wix-dialog',
    viewW: 493,
    viewH: 312,
    scale: 1,
    outW: 493,
    outH: 312,
    html: `<!doctype html><html><head><meta charset="utf-8"><style>
      ${sharedCss}${sidebarCss}
      body { background: #FFFFFF; display: flex; }
      .sidebar { border-right: 1px solid #E5DFD6; flex: none; }
      .content-blank { flex: 1; background: #FFFFFF; }
    </style></head><body>${sidebarInnerHtml()}<div class="content-blank"></div></body></html>`,
  },
  {
    name: 'wix-banner',
    viewW: 493,
    viewH: 58,
    scale: 1,
    outW: 493,
    outH: 58,
    html: `<!doctype html><html><head><meta charset="utf-8"><style>
      ${sharedCss}
      body {
        background: #FFFFFF;
        border-bottom: 1px solid #E2DDD5;
        display: flex; align-items: center; justify-content: flex-end;
        padding: 0 12px; gap: 9px;
      }
      .meta { display: flex; flex-direction: column; align-items: flex-end; gap: 4px; }
      .name { font-size: 18px; font-weight: 800; letter-spacing: -0.5px; line-height: 1; color: #1F1E1C; }
      .accent-bars { gap: 3px; }
      .accent-bars span { height: 3px; }
      .b-rec { width: 15px; } .b-loc { width: 9px; } .b-aud { width: 9px; }
      img { width: 38px; height: 38px; display: block; border-radius: 9px; }
    </style></head><body>
      <div class="meta">
        <div class="name">Noknok</div>
        <div class="accent-bars"><span class="b-rec"></span><span class="b-loc"></span><span class="b-aud"></span></div>
      </div>
      <img src="${iconUri}" alt="Noknok">
    </body></html>`,
  },
];

await mkdir(winDir, { recursive: true });
await mkdir(tmpDir, { recursive: true });

try {
  const browser = findBrowser();
  const jobs = [];
  for (const t of templates) {
    const htmlPath = path.join(tmpDir, `${t.name}.html`);
    const pngPath = path.join(tmpDir, `${t.name}.png`);
    const bmpPath = path.join(winDir, `${t.name}.bmp`);
    await writeFile(htmlPath, t.html, 'utf8');
    await renderToPng(browser, htmlPath, pngPath, t.viewW, t.viewH, t.scale);
    jobs.push({ name: t.name, png: pngPath, bmp: bmpPath, outW: t.outW, outH: t.outH });
  }
  await convertPngsToBmpAndRebuildIco(
    jobs,
    path.join(iconsDir, 'app-icon.png'),
    path.join(iconsDir, 'icon.ico'),
  );
  for (const j of jobs) {
    console.log(`Generated ${path.relative(root, j.bmp)} (${j.outW}x${j.outH} 24-bit BMP)`);
  }
  console.log('Rebuilt src-tauri/icons/icon.ico (16/24/32/48/64/128 BMP + 256 PNG)');
} finally {
  await rm(tmpDir, { recursive: true, force: true });
}
