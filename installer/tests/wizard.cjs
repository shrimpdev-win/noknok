"use strict";

// Zero-dependency automated visual, layout, contrast (WCAG AA >= 4.5:1), and IPC QA harness
// for the Noknok Modern Custom WebView2 Setup wizard using Chrome/Edge --remote-debugging-pipe.

const assert = require("node:assert/strict");
const { spawn } = require("node:child_process");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");

const repoRoot = path.resolve(__dirname, "..", "..");
const installerDir = path.join(repoRoot, "installer");

function parseShotsDir() {
  const args = process.argv.slice(2);
  for (let i = 0; i < args.length; i++) {
    if (args[i] === "--shots-dir" && args[i + 1]) return path.resolve(args[i + 1]);
    if (args[i].startsWith("--shots-dir=")) return path.resolve(args[i].slice("--shots-dir=".length));
  }
  return null;
}

function findBrowser() {
  const candidates = [
    process.env.NOKNOK_QA_BROWSER,
    "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe",
    "C:\\Program Files\\Microsoft\\Edge\\Application\\msedge.exe",
    "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe",
  ].filter(Boolean);
  for (const p of candidates) {
    if (fs.existsSync(p)) return p;
  }
  throw new Error("Microsoft Edge or Google Chrome not found for visual QA.");
}

function loadAssets() {
  const license =
    fs.readFileSync(path.join(repoRoot, "LICENSE"), "utf8") +
    "\n\n" +
    fs.readFileSync(path.join(repoRoot, "THIRD_PARTY_LICENSES.txt"), "utf8");
  return new Map([
    ["/wizard.html", { mime: "text/html; charset=utf-8", body: fs.readFileSync(path.join(installerDir, "src", "wizard.html")) }],
    ["/wizard.css", { mime: "text/css; charset=utf-8", body: fs.readFileSync(path.join(installerDir, "src", "wizard.css")) }],
    ["/wizard.js", { mime: "text/javascript; charset=utf-8", body: fs.readFileSync(path.join(installerDir, "src", "wizard.js")) }],
    ["/translations.json", { mime: "application/json; charset=utf-8", body: fs.readFileSync(path.join(installerDir, "src", "translations.json")) }],
    ["/hero-dark.webp", { mime: "image/webp", body: fs.readFileSync(path.join(installerDir, "assets", "hero-dark.webp")) }],
    ["/hero-light.webp", { mime: "image/webp", body: fs.readFileSync(path.join(installerDir, "assets", "hero-light.webp")) }],
    ["/app-mark.png", { mime: "image/png", body: fs.readFileSync(path.join(repoRoot, "src-tauri", "icons", "128x128@2x.png")) }],
    ["/LICENSE", { mime: "text/plain; charset=utf-8", body: Buffer.from(license, "utf8") }],
  ]);
}

class PipeCdpClient {
  constructor(browserPath, profileDir) {
    this.nextId = 1;
    this.pending = new Map();
    this.listeners = new Map();
    this.rxBuf = Buffer.alloc(0);
    this.proc = spawn(
      browserPath,
      [
        "--headless=new",
        "--disable-gpu",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-background-networking",
        "--disable-extensions",
        "--force-color-profile=srgb",
        `--user-data-dir=${profileDir}`,
        "--remote-debugging-pipe",
        "about:blank",
      ],
      {
        stdio: ["ignore", "pipe", "pipe", "pipe", "pipe"],
        windowsHide: true,
      }
    );
    this.tx = this.proc.stdio[3];
    this.rx = this.proc.stdio[4];
    this.rx.on("data", chunk => this.onData(chunk));
    this.proc.on("exit", () => {
      for (const { reject } of this.pending.values()) {
        reject(new Error("Browser exited before CDP reply."));
      }
      this.pending.clear();
    });
  }

  onData(chunk) {
    this.rxBuf = Buffer.concat([this.rxBuf, chunk]);
    while (true) {
      const nul = this.rxBuf.indexOf(0);
      if (nul === -1) break;
      const raw = this.rxBuf.subarray(0, nul).toString("utf8");
      this.rxBuf = this.rxBuf.subarray(nul + 1);
      if (!raw.trim()) continue;
      const msg = JSON.parse(raw);
      if (msg.id && this.pending.has(msg.id)) {
        const { resolve, reject } = this.pending.get(msg.id);
        this.pending.delete(msg.id);
        if (msg.error) reject(new Error(`CDP ${msg.error.code}: ${msg.error.message}`));
        else resolve(msg.result);
      } else if (msg.method) {
        const list = this.listeners.get(msg.method) || [];
        for (const fn of list) fn(msg.params, msg.sessionId);
      }
    }
  }

  on(method, fn) {
    if (!this.listeners.has(method)) this.listeners.set(method, []);
    this.listeners.get(method).push(fn);
  }

  send(method, params = {}, sessionId = undefined) {
    const id = this.nextId++;
    const payload = sessionId ? { id, method, params, sessionId } : { id, method, params };
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      this.tx.write(JSON.stringify(payload) + "\0");
    });
  }

  async close() {
    try {
      await this.send("Browser.close");
    } catch {}
    await new Promise(resolve => {
      const timer = setTimeout(() => {
        try { this.proc.kill(); } catch {}
        resolve();
      }, 3000);
      this.proc.once("exit", () => {
        clearTimeout(timer);
        resolve();
      });
    });
  }
}

const AUDIT_PAGE_FN = `function auditDom(theme, stateName, lang) {
  const issues = [];
  const rect = el => el.getBoundingClientRect();

  function parseRgba(str) {
    if (!str || str === "transparent") return [0, 0, 0, 0];
    const m = str.match(/rgba?\\(\\s*([\\d.]+)[,\\s]+([\\d.]+)[,\\s]+([\\d.]+)(?:[,\\s/]+([\\d.]+%?))?\\s*\\)/i);
    if (!m) return null;
    let a = 1;
    if (m[4] !== undefined) {
      a = m[4].endsWith("%") ? parseFloat(m[4]) / 100 : parseFloat(m[4]);
    }
    return [parseFloat(m[1]), parseFloat(m[2]), parseFloat(m[3]), a];
  }

  function composite(fg, bg) {
    const a = fg[3];
    return [
      fg[0] * a + bg[0] * (1 - a),
      fg[1] * a + bg[1] * (1 - a),
      fg[2] * a + bg[2] * (1 - a),
      1,
    ];
  }

  function effectiveBg(el) {
    const chain = [];
    let cur = el;
    while (cur && cur.nodeType === 1) {
      const bg = parseRgba(getComputedStyle(cur).backgroundColor);
      if (bg && bg[3] > 0) chain.push(bg);
      cur = cur.parentElement;
    }
    // Base fallback matches Noknok Studio Aperture stage backdrop when inside #stage, else theme surface.
    let color = el.closest("#stage")
      ? (theme === "dark" ? [20, 19, 18, 1] : [235, 230, 220, 1])
      : (theme === "dark" ? [29, 28, 26, 1] : [255, 255, 255, 1]);
    for (let i = chain.length - 1; i >= 0; i--) {
      color = composite(chain[i], color);
    }
    return color;
  }

  function luminance(rgb) {
    const c = rgb.slice(0, 3).map(v => {
      const s = v / 255;
      return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
    });
    return 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
  }

  function contrastRatio(fg, bg) {
    const eff = composite(fg, bg);
    const l1 = luminance(eff);
    const l2 = luminance(bg);
    const hi = Math.max(l1, l2);
    const lo = Math.min(l1, l2);
    return (hi + 0.05) / (lo + 0.05);
  }

  const tag = theme + "/" + lang + "/" + stateName;
  const visible = [
    ...document.querySelectorAll(
      "#stage, header, #languages, #languages button, #close, #hudStatus, .hud-specs, #motion, main, main > section, h1, .ver-pill, .subtitle, #upgradeBanner, .option-card, #location, #path, #browse, #pathHint, .primary, .quiet, #step, #stageTitle, #bar, .steps, #finishBody, #reason, #terms"
    ),
  ].filter(el => el.checkVisibility && el.checkVisibility());

  for (const el of [document.documentElement, document.body, ...visible]) {
    const r = rect(el);
    if (
      r.width < 1 ||
      r.height < 1 ||
      r.left < -1.5 ||
      r.top < -1.5 ||
      r.right > window.innerWidth + 1.5 ||
      r.bottom > window.innerHeight + 1.5
    ) {
      issues.push({ tag, kind: "clip", target: el.id || el.className || el.nodeName, rect: [r.left, r.top, r.right, r.bottom], vw: window.innerWidth, vh: window.innerHeight });
    }
    if (el.id !== "path" && el.scrollWidth > el.clientWidth + 1.5) {
      issues.push({ tag, kind: "overflow-x", target: el.id || el.className || el.nodeName, sw: el.scrollWidth, cw: el.clientWidth });
    }
    if (el.id !== "terms" && el.scrollHeight > el.clientHeight + 1.5) {
      issues.push({ tag, kind: "overflow-y", target: el.id || el.className || el.nodeName, sh: el.scrollHeight, ch: el.clientHeight });
    }
  }

  // Overlap and hit-target check on interactive controls
  const interactives = visible.filter(el => el.matches("button, #path"));
  for (let i = 0; i < interactives.length; i++) {
    const a = interactives[i];
    const ra = rect(a);
    const cx = ra.left + ra.width / 2;
    const cy = ra.top + ra.height / 2;
    const hit = document.elementFromPoint(cx, cy);
    if (!a.contains(hit)) {
      issues.push({ tag, kind: "obscured", target: a.id || a.lang, hit: hit ? (hit.id || hit.className || hit.nodeName) : null });
    }
    for (let j = i + 1; j < interactives.length; j++) {
      const b = interactives[j];
      if (a.contains(b) || b.contains(a)) continue;
      const rb = rect(b);
      if (ra.left < rb.right - 0.5 && ra.right > rb.left + 0.5 && ra.top < rb.bottom - 0.5 && ra.bottom > rb.top + 0.5) {
        issues.push({ tag, kind: "overlap", a: a.id || a.lang, b: b.id || b.lang });
      }
    }
  }

  // Verify every visible image decoded cleanly
  for (const img of document.querySelectorAll("img")) {
    if (img.checkVisibility && img.checkVisibility()) {
      if (!img.complete || img.naturalWidth === 0) {
        issues.push({ tag, kind: "broken-image", src: img.getAttribute("src") });
      }
    }
  }

  // Verify Studio Aperture live SVG structure when not on license screen
  if (stateName !== "license") {
    const svg = document.getElementById("apertureSvg");
    const brackets = svg ? svg.querySelectorAll(".vf-brackets path").length : 0;
    const bars = svg ? svg.querySelectorAll(".fps-bars .bar").length : 0;
    const rings = svg ? svg.querySelectorAll(".aperture-rings circle").length : 0;
    if (!svg || brackets !== 4 || bars !== 10 || rings !== 3) {
      issues.push({ tag, kind: "aperture-svg", brackets, bars, rings });
    }
  }

  // WCAG AA >= 4.5:1 contrast check on visible text elements
  const textEls = visible.filter(el =>
    el.matches("h1, .ver-pill, .subtitle, #upgradeBanner, .opt-label, #path, #browse, #pathHint, .primary, .quiet, #step, #stageTitle, .steps span, #finishBody, #reason, #terms, #languages button, #hudStatusText, .hud-specs")
  );
  let minContrast = 21;
  for (const el of textEls) {
    if (!el.textContent.trim() && el.id !== "path") continue;
    const cs = getComputedStyle(el);
    if (parseFloat(cs.opacity) < 0.9) continue;
    const fg = parseRgba(cs.color);
    if (!fg) continue;
    const bg = effectiveBg(el);
    const ratio = contrastRatio(fg, bg);
    if (ratio < minContrast) minContrast = ratio;
    if (ratio < 4.5) {
      issues.push({ tag, kind: "contrast", target: el.id || el.className || el.lang, ratio: Number(ratio.toFixed(2)), fg, bg });
    }
  }

  if (stateName === "license") {
    const terms = document.getElementById("terms");
    if (!terms || terms.clientHeight < 140 || !terms.textContent.includes("GNU GENERAL PUBLIC LICENSE")) {
      issues.push({ tag, kind: "license-incomplete", height: terms ? terms.clientHeight : 0 });
    }
  }

  return { issues, minContrast: Number(minContrast.toFixed(2)) };
}`;

async function main() {
  const shotsDir = parseShotsDir();
  if (shotsDir) fs.mkdirSync(shotsDir, { recursive: true });
  const browserPath = findBrowser();
  const assets = loadAssets();
  const profileDir = fs.mkdtempSync(path.join(os.tmpdir(), "noknok-wizard-qa-"));
  const cdp = new PipeCdpClient(browserPath, profileDir);

  const allIssues = [];
  const consoleErrors = [];
  let totalChecks = 0;
  let globalMinContrast = 21;

  try {
    const { targetInfos } = await cdp.send("Target.getTargets");
    const pageTarget = targetInfos.find(t => t.type === "page") || (await cdp.send("Target.createTarget", { url: "about:blank" }));
    const { sessionId } = await cdp.send("Target.attachToTarget", { targetId: pageTarget.targetId, flatten: true });

    await cdp.send("Page.enable", {}, sessionId);
    await cdp.send("Runtime.enable", {}, sessionId);
    await cdp.send("Network.enable", {}, sessionId);
    await cdp.send("Fetch.enable", { patterns: [{ urlPattern: "*" }] }, sessionId);

    cdp.on("Runtime.consoleAPICalled", params => {
      if (params.type === "error") {
        consoleErrors.push(params.args.map(a => a.value || a.description || "").join(" "));
      }
    });
    cdp.on("Runtime.exceptionThrown", params => {
      consoleErrors.push(params.exceptionDetails.text || "uncaught exception");
    });

    cdp.on("Fetch.requestPaused", async (params, sid) => {
      try {
        const u = new URL(params.request.url);
        if (u.protocol === "https:" && u.hostname === "noknoksetup.localhost" && assets.has(u.pathname)) {
          const item = assets.get(u.pathname);
          await cdp.send(
            "Fetch.fulfillRequest",
            {
              requestId: params.requestId,
              responseCode: 200,
              responseHeaders: [
                { name: "Content-Type", value: item.mime },
                { name: "X-Content-Type-Options", value: "nosniff" },
                { name: "Cache-Control", value: "no-store" },
              ],
              body: item.body.toString("base64"),
            },
            sid
          );
          return;
        }
        allIssues.push({ kind: "unexpected-request", url: params.request.url });
        await cdp.send("Fetch.failRequest", { requestId: params.requestId, errorReason: "BlockedByClient" }, sid);
      } catch {}
    });

    await cdp.send(
      "Page.addScriptToEvaluateOnNewDocument",
      {
        source: `
          window.__sent = [];
          window.ipc = { postMessage: v => window.__sent.push(JSON.parse(v)) };
        `,
      },
      sessionId
    );

    const evalJs = async expr => {
      const res = await cdp.send("Runtime.evaluate", { expression: expr, returnByValue: true, awaitPromise: true }, sessionId);
      if (res.exceptionDetails) throw new Error(res.exceptionDetails.text || "eval error");
      return res.result.value;
    };

    const waitReady = async () => {
      for (let i = 0; i < 60; i++) {
        const ok = await evalJs(`window.__sent.some(m => m.action === "ready")`);
        if (ok) return;
        await new Promise(r => setTimeout(r, 50));
      }
      throw new Error("Timed out waiting for wizard ready IPC message.");
    };

    const capture = async filename => {
      if (!shotsDir) return;
      const { data } = await cdp.send("Page.captureScreenshot", { format: "png" }, sessionId);
      fs.writeFileSync(path.join(shotsDir, filename), Buffer.from(data, "base64"));
    };

    const keyShots = new Set([
      "ko-dark-new",
      "ko-light-new",
      "ko-dark-upgrade",
      "ko-light-done",
    ]);

    for (const theme of ["dark", "light"]) {
      await cdp.send(
        "Emulation.setEmulatedMedia",
        {
          features: [
            { name: "prefers-color-scheme", value: theme },
            { name: "prefers-reduced-motion", value: "reduce" },
          ],
        },
        sessionId
      );

      for (const [vw, vh] of [
        [420, 520],
        [420, 452],
      ]) {
        await cdp.send(
          "Emulation.setDeviceMetricsOverride",
          { width: vw, height: vh, deviceScaleFactor: 2, mobile: false },
          sessionId
        );

        await cdp.send("Page.navigate", { url: "https://noknoksetup.localhost/wizard.html" }, sessionId);
        await waitReady();
        await evalJs(`window.__audit = ${AUDIT_PAGE_FN};`);

        for (const lang of ["ko", "en", "ja", "zh"]) {
          const checkState = async stateName => {
            await new Promise(r => setTimeout(r, 20));
            const res = await evalJs(`window.__audit(${JSON.stringify(theme)}, ${JSON.stringify(stateName)}, ${JSON.stringify(lang)})`);
            totalChecks++;
            if (res.minContrast < globalMinContrast) globalMinContrast = res.minContrast;
            for (const iss of res.issues) allIssues.push({ vw, vh, ...iss });
            if (vw === 420 && vh === 520) {
              const shotKey = `${lang}-${theme}-${stateName}`;
              if (keyShots.has(shotKey)) {
                // Capture showcase screenshot with default live-motion UI (pause icon visible, no synthetic focus ring)
                await evalJs(`document.body.classList.remove("paused"); if (document.activeElement && document.activeElement !== document.body) document.activeElement.blur();`);
                await capture(`${shotKey}.png`);
                await evalJs(`document.body.classList.add("paused")`);
              }
            }
          };

          // 1. ready-new (fresh defaults: autostart=false, desktop=false, browse enabled)
          await evalJs(`window.setupUpdate(${JSON.stringify({
            event: "init",
            version: "0.2.1",
            installedVersion: null,
            upgrading: false,
            newerInstalled: false,
            path: "C:\\Program Files\\Noknok",
            canBrowse: true,
            autostart: false,
            desktopShortcut: false,
            language: lang,
            dark: theme === "dark",
          })})`);
          assert.equal(await evalJs(`document.getElementById("autostart").getAttribute("aria-checked")`), "false");
          assert.equal(await evalJs(`document.getElementById("desktop").getAttribute("aria-checked")`), "false");
          assert.equal(await evalJs(`document.getElementById("browse").hidden`), false);
          await checkState("new");

          // Verify browse IPC and path update/error handling
          await evalJs(`document.getElementById("browse").click()`);
          assert.deepEqual(await evalJs(`window.__sent.at(-1)`), { action: "browse" });
          await evalJs(`window.setupUpdate({ event: "path", path: "C:\\\\Program Files\\\\Noknok", valid: false })`);
          assert.equal(await evalJs(`document.getElementById("pathHint").hidden`), false);
          await evalJs(`window.setupUpdate({ event: "path", path: "D:\\\\Apps\\\\Noknok", valid: true })`);
          assert.equal(await evalJs(`document.getElementById("pathHint").hidden`), true);
          assert.equal(await evalJs(`document.getElementById("path").value`), "D:\\Apps\\Noknok");

          // 2. ready-upgrade (preserves existing choices, hides browse, shows v0.1.5 -> v0.2.1 + keep banner)
          await evalJs(`window.setupUpdate(${JSON.stringify({
            event: "init",
            version: "0.2.1",
            installedVersion: "0.1.5",
            upgrading: true,
            newerInstalled: false,
            path: "C:\\Program Files\\Noknok",
            canBrowse: false,
            autostart: true,
            desktopShortcut: true,
            language: lang,
            dark: theme === "dark",
          })})`);
          assert.equal(await evalJs(`document.getElementById("autostart").getAttribute("aria-checked")`), "true");
          assert.equal(await evalJs(`document.getElementById("desktop").getAttribute("aria-checked")`), "true");
          assert.equal(await evalJs(`document.getElementById("upgradeBanner").hidden`), false);
          assert.equal(await evalJs(`document.getElementById("browse").hidden`), true);
          assert.equal(await evalJs(`document.getElementById("version").textContent`), "v0.1.5 → v0.2.1");
          await checkState("upgrade");

          // 3. license modal (fetches /LICENSE offline)
          await evalJs(`document.getElementById("licenseButton").click()`);
          for (let i = 0; i < 20; i++) {
            const loaded = await evalJs(`document.getElementById("terms").textContent.includes("GNU GENERAL PUBLIC LICENSE")`);
            if (loaded) break;
            await new Promise(r => setTimeout(r, 25));
          }
          await checkState("license");
          await evalJs(`document.getElementById("back").click()`);

          // 4. busy (verify -> install -> options)
          await evalJs(`document.getElementById("install").click()`);
          const lastInstall = await evalJs(`window.__sent.at(-1)`);
          assert.deepEqual(lastInstall, { action: "install", autostart: true, desktop_shortcut: true });
          await evalJs(`window.setupUpdate({ event: "progress", stage: "install" })`);
          await checkState("busy");

          // 5. error-options + retry_options IPC check
          await evalJs(`window.setupUpdate({ event: "error", code: "options", canRetryOptions: true })`);
          await checkState("error-options");
          await evalJs(`document.getElementById("retry").click()`);
          assert.deepEqual(await evalJs(`window.__sent.at(-1)`), { action: "retry_options" });

          // 6. done
          await evalJs(`window.setupUpdate({ event: "done", upgraded: false })`);
          await checkState("done");

          // Verify downgrade block hides retry button
          await evalJs(`window.setupUpdate({ event: "error", code: "newer", canRetryOptions: false })`);
          assert.equal(await evalJs(`document.getElementById("retry").hidden`), true);
        }
      }
    }

    const summary = {
      ok: allIssues.length === 0 && consoleErrors.length === 0,
      checks: totalChecks,
      minContrast: globalMinContrast,
      consoleErrorCount: consoleErrors.length,
      issueCount: allIssues.length,
      consoleErrors: consoleErrors.slice(0, 8),
      issues: allIssues.slice(0, 12),
    };
    console.log(JSON.stringify(summary, null, 2));
    assert.equal(consoleErrors.length, 0, "Console/CSP errors detected");
    assert.equal(allIssues.length, 0, "Visual/layout/contrast QA issues detected");
  } finally {
    await cdp.close();
    for (let i = 0; i < 20; i++) {
      try {
        fs.rmSync(profileDir, { recursive: true, force: true });
        break;
      } catch {
        await new Promise(r => setTimeout(r, 100));
      }
    }
  }
}

main().catch(err => {
  console.error(err);
  process.exitCode = 1;
});
