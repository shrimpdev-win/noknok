"use strict";

(() => {
  const $ = id => document.getElementById(id);
  const send = (action, fields = {}) => window.ipc.postMessage(JSON.stringify({ action, ...fields }));
  const languages = ["en", "ko", "ja", "zh"];
  const phases = ["verify", "install", "options"];
  const errorMap = new Map([
    ["integrity", "errIntegrity"],
    ["extract", "errExtract"],
    ["install", "errInstall"],
    ["conflict", "errConflict"],
    ["newer", "errNewer"],
    ["options", "errOptions"],
    ["launch", "errLaunch"],
    ["busy", "errBusy"],
    ["missing", "errIntegrity"],
    ["invalidArgs", "errInstall"],
  ]);

  const reduced = matchMedia("(prefers-reduced-motion: reduce)");
  let locale = normalizeLocale(navigator.language);
  let strings = null;
  let licenseText = "";
  let licensePromise = null;
  let screen = "start";
  let phase = "verify";
  let failure = "install";
  let canRetryOptions = false;
  let upgrading = false;
  let upgraded = false;
  let launching = false;
  let pathInvalid = false;
  let appVersion = "0.2.1";
  let installedVersion = "";
  let paused = reduced.matches;
  let pendingInit = null;

  function normalizeLocale(code) {
    const base = String(code || "").slice(0, 2).toLowerCase();
    return languages.includes(base) ? base : "en";
  }

  const text = key => {
    if (!strings || !strings[key]) return "";
    return strings[key][languages.indexOf(locale)] || strings[key][0] || "";
  };

  const checked = id => $(id).getAttribute("aria-checked") === "true";
  const setChecked = (id, on) => $(id).setAttribute("aria-checked", String(Boolean(on)));

  function formatVersion(v) {
    const clean = String(v || "").trim().replace(/^v/i, "");
    return clean ? "v" + clean : "";
  }

  function label(id, key) {
    const val = text(key);
    $(id).title = val;
    $(id).setAttribute("aria-label", val);
  }

  /* Smooth pointer parallax on the Studio Aperture stage (disabled when paused or reduced-motion). */
  let raf = 0;
  let px = 0, py = 0, tx = 0, ty = 0;
  const hero = $("heroParallax");
  function tickParallax() {
    px += (tx - px) * 0.1;
    py += (ty - py) * 0.1;
    if (Math.abs(tx - px) < 0.05) px = tx;
    if (Math.abs(ty - py) < 0.05) py = ty;
    const active = Math.abs(px) > 0.05 || Math.abs(py) > 0.05 || Math.abs(tx) > 0.05 || Math.abs(ty) > 0.05;
    hero.style.setProperty("--px", px.toFixed(2) + "px");
    hero.style.setProperty("--py", py.toFixed(2) + "px");
    hero.style.setProperty("--ps", active ? "1.05" : "1");
    raf = (px === tx && py === ty) ? 0 : requestAnimationFrame(tickParallax);
  }
  function setParallax(nx, ny) {
    if (paused || reduced.matches) return;
    tx = nx * -6;
    ty = ny * -3.5;
    if (!raf) raf = requestAnimationFrame(tickParallax);
  }
  function updateMotion() {
    document.body.classList.toggle("paused", paused);
    if (paused) {
      cancelAnimationFrame(raf);
      raf = 0;
      tx = 0; ty = 0; px = 0; py = 0;
      hero.style.setProperty("--px", "0px");
      hero.style.setProperty("--py", "0px");
      hero.style.setProperty("--ps", "1");
    }
    if (strings) label("motion", paused ? "playMotion" : "pauseMotion");
  }

  function updateHud() {
    const mood = document.body.dataset.mood || "ready";
    const map = { ready: "hudReady", busy: "hudBusy", done: "hudDone", error: "hudError" };
    $("hudStatusText").textContent = text(map[mood] || "hudReady");
  }

  function updateProgress() {
    const index = Math.max(0, phases.indexOf(phase));
    const stepText = text("step").replace("{n}", String(index + 1));
    $("step").textContent = stepText;
    $("stageTitle").textContent = text(phase);
    $("bar").setAttribute("aria-valuenow", String(index + 1));
    $("bar").setAttribute("aria-valuetext", stepText + " · " + text(phase));
    const bars = Array.from($("bar").children);
    const labels = Array.from(document.querySelector(".steps").children);
    for (let i = 0; i < bars.length; i++) {
      bars[i].classList.toggle("reached", i < index);
      bars[i].classList.toggle("current", i === index);
      if (labels[i]) labels[i].classList.toggle("current", i === index);
    }
  }

  function formatError() {
    const key = errorMap.get(failure) || "errInstall";
    return text(key)
      .replace("{from}", formatVersion(installedVersion))
      .replace("{to}", formatVersion(appVersion));
  }

  function translate() {
    if (!strings) return;
    document.documentElement.lang = locale;
    document.title = text("title");
    for (const node of document.querySelectorAll("[data-i18n]")) {
      node.textContent = text(node.dataset.i18n);
    }
    for (const node of $("languages").children) {
      node.setAttribute("aria-pressed", String(node.lang === locale));
    }
    $("languages").setAttribute("aria-label", text("language"));
    label("close", screen === "license" ? "back" : "close");
    label("motion", paused ? "playMotion" : "pauseMotion");
    $("path").setAttribute("aria-label", text("location"));
    $("path").title = text("location") + " · " + $("path").value;
    $("pathHint").hidden = !pathInvalid;
    $("pathHint").textContent = pathInvalid ? text("pathInvalid") : "";
    $("installLabel").textContent = text(upgrading ? "upgradeButton" : "installButton");
    $("finishTitle").textContent = text(upgraded ? "upgraded" : "done");
    $("finishBody").textContent = text(upgraded ? "completeUpgraded" : "complete");
    $("reason").textContent = formatError();
    const retryBtn = $("retry");
    retryBtn.hidden = failure === "newer";
    retryBtn.textContent = text(
      failure === "options" || canRetryOptions ? "retryOptions" : "retry"
    );
    updateHud();
    updateProgress();
  }

  function show(next, focusAction = true) {
    screen = next;
    document.body.dataset.screen = next;
    document.body.dataset.mood =
      next === "progress" ? "busy"
      : next === "done" ? "done"
      : next === "error" ? "error"
      : "ready";
    for (const panel of document.querySelectorAll("main > section")) {
      panel.hidden = panel.id !== next;
    }
    $("close").disabled = next === "progress";
    $("retry").disabled = $("launch").disabled = launching;
    translate();
    if (!focusAction) return;
    const focusTarget =
      next === "start" ? "install"
      : next === "progress" ? "stageTitle"
      : next === "done" ? "launch"
      : next === "error" ? (failure === "newer" ? "cancel" : "retry")
      : "terms";
    const el = $(focusTarget);
    if (el && !el.hidden) el.focus({ preventScroll: true });
  }

  function ensureLicenseLoaded() {
    if (licenseText) {
      $("terms").textContent = licenseText;
      return Promise.resolve();
    }
    if (!licensePromise) {
      licensePromise = fetch("/LICENSE")
        .then(r => (r.ok ? r.text() : ""))
        .then(body => {
          licenseText = body || "GNU General Public License v3.0 (GPL-3.0-only)";
          $("terms").textContent = licenseText;
        })
        .catch(() => {
          licenseText = "GNU General Public License v3.0 (GPL-3.0-only)";
          $("terms").textContent = licenseText;
        });
    }
    return licensePromise;
  }

  function close() {
    if (screen === "progress") return;
    if (screen === "license") {
      show("start");
      $("licenseButton").focus();
    } else {
      send("close");
    }
  }

  function startInstall() {
    if (screen !== "start" && screen !== "error") return;
    pathInvalid = false;
    phase = "verify";
    show("progress");
    send("install", {
      autostart: checked("autostart"),
      desktop_shortcut: checked("desktop"),
    });
  }

  function launchApp() {
    if (launching || (screen !== "done" && screen !== "error")) return;
    launching = true;
    $("launch").disabled = $("retry").disabled = true;
    send("launch");
  }

  function retry() {
    if (screen !== "error" || launching || failure === "newer") return;
    if (failure === "launch") return launchApp();
    if (failure === "options" || canRetryOptions) {
      phase = "options";
      show("progress");
      send("retry_options");
      return;
    }
    startInstall();
  }

  function applyInit(msg) {
    if (msg.translations) strings = msg.translations;
    if (msg.license) {
      licenseText = msg.license;
      $("terms").textContent = licenseText;
    }
    if (!strings) {
      pendingInit = msg;
      return;
    }
    appVersion = String(msg.version || "0.2.1");
    installedVersion = String(msg.installedVersion || "").trim();
    upgrading = Boolean(msg.upgrading || installedVersion);
    const badge = (upgrading && installedVersion
      ? formatVersion(installedVersion) + " → "
      : "") + formatVersion(appVersion);
    $("version").textContent = $("version").title = badge;
    $("upgradeBanner").hidden = !upgrading;
    $("path").value = msg.path || "C:\\Program Files\\Noknok";
    const allowBrowse = msg.canBrowse !== undefined ? Boolean(msg.canBrowse) : !upgrading;
    $("browse").hidden = !allowBrowse;
    pathInvalid = false;
    setChecked("autostart", Boolean(msg.autostart));
    setChecked("desktop", Boolean(msg.desktopShortcut));
    if (msg.language) locale = normalizeLocale(msg.language);
    launching = false;
    canRetryOptions = false;
    document.querySelector("main").hidden = false;
    if (msg.newerInstalled) {
      failure = "newer";
      show("error", false);
    } else {
      show("start", false);
    }
  }

  window.setupUpdate = msg => {
    if (!msg) return;
    switch (msg.event) {
      case "init":
        applyInit(msg);
        break;
      case "path":
        if (typeof msg.path === "string" && msg.path) {
          $("path").value = msg.path;
        }
        pathInvalid = msg.valid === false;
        translate();
        break;
      case "progress":
        if (!strings || !phases.includes(msg.stage)) return;
        phase = msg.stage;
        if (screen !== "progress") show("progress");
        else updateProgress();
        break;
      case "done":
        if (!strings) return;
        upgraded = Boolean(msg.upgraded);
        launching = false;
        canRetryOptions = false;
        show("done");
        break;
      case "error":
        if (!strings) return;
        failure = errorMap.has(msg.code) ? msg.code : "install";
        canRetryOptions = Boolean(msg.canRetryOptions || failure === "options");
        launching = false;
        show("error");
        break;
    }
  };

  for (const btn of $("languages").children) {
    btn.addEventListener("click", () => {
      locale = normalizeLocale(btn.lang);
      translate();
    });
  }
  for (const sw of document.querySelectorAll('[role="switch"]')) {
    sw.addEventListener("click", () => setChecked(sw.id, !checked(sw.id)));
  }
  for (const region of document.querySelectorAll("[data-drag]")) {
    region.addEventListener("mousedown", e => {
      if (e.button === 0 && !e.target.closest("button, input")) send("drag");
    });
  }
  document.addEventListener("keydown", e => {
    if (e.key === "Escape" && !e.repeat) close();
  });

  $("browse").addEventListener("click", () => {
    if (screen === "start" && !upgrading) send("browse");
  });
  $("licenseButton").addEventListener("click", () => {
    ensureLicenseLoaded();
    show("license");
  });
  for (const id of ["close", "exit", "back", "cancel"]) {
    $(id).addEventListener("click", close);
  }
  $("install").addEventListener("click", startInstall);
  $("launch").addEventListener("click", launchApp);
  $("retry").addEventListener("click", retry);
  $("motion").addEventListener("click", () => {
    paused = !paused;
    updateMotion();
  });
  reduced.addEventListener("change", () => {
    paused = reduced.matches;
    updateMotion();
  });
  window.addEventListener("pointermove", e => {
    setParallax(2 * e.clientX / Math.max(innerWidth, 1) - 1, 2 * e.clientY / Math.max(innerHeight, 1) - 1);
  });
  document.documentElement.addEventListener("pointerleave", () => setParallax(0, 0));

  updateMotion();
  fetch("/translations.json")
    .then(r => (r.ok ? r.json() : null))
    .then(data => {
      if (data) strings = data;
      if (pendingInit) {
        const queued = pendingInit;
        pendingInit = null;
        applyInit(queued);
      }
      send("ready");
    })
    .catch(() => {
      send("ready");
    });
})();
