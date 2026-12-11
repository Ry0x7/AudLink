/**
 * AudLink Flagship Showcase — Three.js 3D Acoustic Stage, Scroll Choreography & Live Studio Console
 * Pure math helpers are exported at top-level so they can be verified deterministically in Node.
 */

const THREE_CDN_URL = "https://cdn.jsdelivr.net/npm/three@0.170.0/build/three.module.js";

// ============================================================================
// Pure Audio, DSP & Scroll Choreography Helpers (Node-verifiable)
// ============================================================================

const MIN_GAIN_DB = -96.0;
const MAX_GAIN_DB = 12.0;

/** Exact AudLink piecewise fader taper from src/ui/theme.rs (unity 0 dB = 0.80). */
const TAPER_KNOTS = [
  [MIN_GAIN_DB, 0.0],
  [-48.0, 0.15],
  [0.0, 0.8],
  [MAX_GAIN_DB, 1.0],
];

export function clamp(value, min, max) {
  return Math.min(max, Math.max(min, value));
}

export function smoothstep(edge0, edge1, x) {
  if (edge1 <= edge0) return x >= edge1 ? 1 : 0;
  const t = clamp((x - edge0) / (edge1 - edge0), 0, 1);
  return t * t * (3 - 2 * t);
}

export function gainDbToRatio(db) {
  if (!Number.isFinite(db) || db <= MIN_GAIN_DB) return 0;
  const clamped = Math.min(db, MAX_GAIN_DB);
  for (let i = 0; i < TAPER_KNOTS.length - 1; i++) {
    const [d0, r0] = TAPER_KNOTS[i];
    const [d1, r1] = TAPER_KNOTS[i + 1];
    if (clamped <= d1) {
      return r0 + ((clamped - d0) / (d1 - d0)) * (r1 - r0);
    }
  }
  return 1;
}

export function ratioToGainDb(ratio) {
  if (!Number.isFinite(ratio) || ratio <= 0) return MIN_GAIN_DB;
  const r = Math.min(ratio, 1);
  let raw = MAX_GAIN_DB;
  for (let i = 0; i < TAPER_KNOTS.length - 1; i++) {
    const [d0, r0] = TAPER_KNOTS[i];
    const [d1, r1] = TAPER_KNOTS[i + 1];
    if (r <= r1) {
      raw = d0 + ((r - r0) / (r1 - r0)) * (d1 - d0);
      break;
    }
  }
  return clamp(Math.round(raw * 10) / 10, MIN_GAIN_DB, MAX_GAIN_DB);
}

export function formatDb(db) {
  if (!Number.isFinite(db) || db <= MIN_GAIN_DB + 0.05) return "-inf dB";
  if (Math.abs(db) < 0.05) return "0.0 dB";
  return `${db > 0 ? "+" : ""}${db.toFixed(1)} dB`;
}

export function formatHz(hz) {
  if (!Number.isFinite(hz) || hz <= 0) return "20 Hz";
  return hz >= 1000 ? `${(hz / 1000).toFixed(1)} kHz` : `${Math.round(hz)} Hz`;
}

/**
 * Evaluates AudLink's 8-band studio EQ transfer curve in dB at frequency `freqHz`.
 * Band 0 acts as a 12 dB/oct HPF; Band 7 acts as a smooth high shelf; Bands 1..6 are peaking bells.
 */
export function evaluateEqCurveDb(freqHz, bands) {
  if (!Number.isFinite(freqHz) || freqHz <= 0) return 0;
  let total = 0;
  for (let i = 0; i < bands.length; i++) {
    const b = bands[i];
    const logRatio = Math.log2(freqHz / Math.max(10, b.freq));
    if (b.type === "hpf") {
      if (freqHz < b.freq * 1.4) {
        const octavesBelow = Math.log2(b.freq / freqHz);
        if (octavesBelow > -0.35) {
          total -= 12 * Math.max(0, octavesBelow + 0.12);
        }
      }
    } else if (b.type === "shelf") {
      const shelfMix = 1 / (1 + Math.exp(-3.4 * logRatio));
      total += b.gain * shelfMix;
    } else {
      const width = 1 / Math.max(0.35, b.q || 1.2);
      total += b.gain * Math.exp(-0.5 * Math.pow(logRatio / width, 2));
    }
  }
  return clamp(total, -18, 15);
}

/**
 * Physically-grounded binaural telemetry for azimuth angle (0 = front, +PI/2 = right, -PI/2 = left).
 */
export function computeSpatialMetrics(azimuthRad, distanceNorm = 0.78) {
  const dist = clamp(distanceNorm, 0.15, 1.0);
  // Normalize angle to [-PI, PI]
  const wrapped = Math.atan2(Math.sin(azimuthRad), Math.cos(azimuthRad));
  const azimuthDeg = Math.round((wrapped * 180) / Math.PI);
  const lateral = Math.sin(wrapped); // -1 (left) .. +1 (right)
  const absLateral = Math.abs(lateral);

  // Woodworth-inspired spherical head ITD up to ~650 microseconds at 90 degrees
  const theta = Math.asin(absLateral);
  const itdUs = Math.round(((theta + absLateral) / (Math.PI / 2 + 1)) * 650 * dist);

  // Far-ear ILD attenuation (0 to -9.5 dB) & head-shadow LPF (18 kHz down to 2.4 kHz)
  const ildDb = Number((-absLateral * 9.5 * dist).toFixed(1));
  const headShadowHz = Math.round(18000 - absLateral * dist * 15600);

  return {
    azimuthDeg,
    itdUs,
    ildDb,
    headShadowHz,
    lateral,
  };
}

/**
 * Maps normalized page scroll [0, 1] into smooth choreography weights for the 3 stage states:
 *   0.00 - 0.25 : Hero Horizon Spectrum
 *   0.25 - 0.60 : 360 Spatial Acoustic Radar & 8D Orbit
 *   0.60 - 1.00 : Calm Studio Horizon Finale
 */
export function computeStageWeights(scrollProgress) {
  const p = clamp(Number.isFinite(scrollProgress) ? scrollProgress : 0, 0, 1);
  const toSpatial = smoothstep(0.18, 0.32, p);
  const toFinale = smoothstep(0.56, 0.72, p);

  const hero = 1 - toSpatial;
  const spatial = toSpatial * (1 - toFinale);
  const finale = toFinale;

  let label = "01 · HORIZON SPECTRUM";
  if (spatial >= hero && spatial >= finale) {
    label = "02 · 360° SPATIAL ORBIT";
  } else if (finale > spatial) {
    label = "03 · STUDIO HORIZON";
  }

  return { hero, spatial, finale, label };
}

// ============================================================================
// Interactive Console Data & Voice Presets
// ============================================================================

const INITIAL_CHANNELS = [
  {
    id: "mic",
    name: "Mic · Focusrite",
    source: "Ch 1 (XLR) · 48V",
    badge: "XLR · DSP",
    icon: "mic",
    gainDb: -1.8,
    muted: false,
    solo: false,
    a1: true,
    b1: true,
    baseEnergy: 0.66,
    phase: 0.4,
  },
  {
    id: "spotify",
    name: "Spotify",
    source: "Spotify.exe · Virtual",
    badge: "Isolated",
    icon: "music",
    gainDb: -8.2,
    muted: false,
    solo: false,
    a1: true,
    b1: false,
    baseEnergy: 0.74,
    phase: 1.7,
  },
  {
    id: "discord",
    name: "Discord",
    source: "Discord.exe · Virtual",
    badge: "Echo-Free",
    icon: "chat",
    gainDb: -3.4,
    muted: false,
    solo: false,
    a1: true,
    b1: true,
    baseEnergy: 0.58,
    phase: 3.1,
  },
  {
    id: "brave",
    name: "Brave",
    source: "brave.exe · Virtual",
    badge: "Isolated",
    icon: "globe",
    gainDb: -10.5,
    muted: false,
    solo: false,
    a1: true,
    b1: true,
    baseEnergy: 0.44,
    phase: 4.4,
  },
  {
    id: "game",
    name: "Game",
    source: "cs2.exe · Virtual",
    badge: "Isolated",
    icon: "game",
    gainDb: -5.2,
    muted: false,
    solo: false,
    a1: true,
    b1: true,
    baseEnergy: 0.78,
    phase: 5.5,
  },
];

const CHANNEL_ICONS = {
  mic: `<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M12 2a3 3 0 0 0-3 3v7a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3Z"/><path d="M19 10v2a7 7 0 0 1-14 0v-2"/><line x1="12" y1="19" x2="12" y2="22"/></svg>`,
  music: `<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/></svg>`,
  chat: `<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M3 18v-6a9 9 0 0 1 18 0v6"/><path d="M21 19a2 2 0 0 1-2 2h-1a2 2 0 0 1-2-2v-3a2 2 0 0 1 2-2h3Z"/><path d="M3 19a2 2 0 0 0 2 2h1a2 2 0 0 0 2-2v-3a2 2 0 0 0-2-2H3Z"/></svg>`,
  globe: `<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><line x1="3" y1="12" x2="21" y2="12"/><path d="M12 3a14 14 0 0 1 0 18M12 3a14 14 0 0 0 0 18"/></svg>`,
  game: `<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><rect x="2" y="6" width="20" height="12" rx="4"/><line x1="6" y1="12" x2="10" y2="12"/><line x1="8" y1="10" x2="8" y2="14"/><circle cx="15.5" cy="10.5" r="1" fill="currentColor"/><circle cx="17.5" cy="13.5" r="1" fill="currentColor"/></svg>`,
};

const VOICE_PRESETS = {
  natural: [
    { id: "B1", type: "hpf", freq: 75, gain: 0, q: 1.0 },
    { id: "B2", type: "peak", freq: 140, gain: 0.5, q: 1.1 },
    { id: "B3", type: "peak", freq: 340, gain: -0.8, q: 1.4 },
    { id: "B4", type: "peak", freq: 950, gain: 0, q: 1.2 },
    { id: "B5", type: "peak", freq: 2400, gain: 0.8, q: 1.3 },
    { id: "B6", type: "peak", freq: 4800, gain: 0.6, q: 1.4 },
    { id: "B7", type: "peak", freq: 7800, gain: -0.4, q: 1.8 },
    { id: "B8", type: "shelf", freq: 11500, gain: 1.0, q: 0.9 },
  ],
  broadcast: [
    { id: "B1", type: "hpf", freq: 85, gain: 0, q: 1.0 },
    { id: "B2", type: "peak", freq: 130, gain: 2.6, q: 1.1 },
    { id: "B3", type: "peak", freq: 320, gain: -2.4, q: 1.5 },
    { id: "B4", type: "peak", freq: 850, gain: -0.6, q: 1.2 },
    { id: "B5", type: "peak", freq: 2800, gain: 2.5, q: 1.3 },
    { id: "B6", type: "peak", freq: 5400, gain: 1.8, q: 1.4 },
    { id: "B7", type: "peak", freq: 7600, gain: -1.6, q: 2.0 },
    { id: "B8", type: "shelf", freq: 11000, gain: 2.2, q: 0.9 },
  ],
  podcast: [
    { id: "B1", type: "hpf", freq: 70, gain: 0, q: 1.0 },
    { id: "B2", type: "peak", freq: 120, gain: 3.4, q: 1.0 },
    { id: "B3", type: "peak", freq: 280, gain: -1.2, q: 1.4 },
    { id: "B4", type: "peak", freq: 900, gain: 0.4, q: 1.2 },
    { id: "B5", type: "peak", freq: 2400, gain: 1.2, q: 1.3 },
    { id: "B6", type: "peak", freq: 5200, gain: 0.5, q: 1.5 },
    { id: "B7", type: "peak", freq: 7400, gain: -1.8, q: 2.0 },
    { id: "B8", type: "shelf", freq: 12000, gain: 0.6, q: 0.9 },
  ],
  crisp: [
    { id: "B1", type: "hpf", freq: 95, gain: 0, q: 1.0 },
    { id: "B2", type: "peak", freq: 160, gain: -0.8, q: 1.2 },
    { id: "B3", type: "peak", freq: 360, gain: -2.8, q: 1.4 },
    { id: "B4", type: "peak", freq: 1100, gain: 0.6, q: 1.2 },
    { id: "B5", type: "peak", freq: 3200, gain: 3.4, q: 1.2 },
    { id: "B6", type: "peak", freq: 6000, gain: 2.6, q: 1.3 },
    { id: "B7", type: "peak", freq: 8400, gain: -1.0, q: 2.1 },
    { id: "B8", type: "shelf", freq: 12500, gain: 3.0, q: 0.9 },
  ],
  quiet: [
    { id: "B1", type: "hpf", freq: 110, gain: 0, q: 1.0 },
    { id: "B2", type: "peak", freq: 180, gain: 1.0, q: 1.2 },
    { id: "B3", type: "peak", freq: 420, gain: -3.2, q: 1.6 },
    { id: "B4", type: "peak", freq: 1200, gain: -0.8, q: 1.3 },
    { id: "B5", type: "peak", freq: 2600, gain: 1.6, q: 1.3 },
    { id: "B6", type: "peak", freq: 5000, gain: 1.0, q: 1.4 },
    { id: "B7", type: "peak", freq: 7800, gain: -2.0, q: 2.0 },
    { id: "B8", type: "shelf", freq: 11500, gain: 0.5, q: 0.9 },
  ],
};

// ============================================================================
// Browser Bootstrapping (skipped cleanly when imported in Node for unit tests)
// ============================================================================

if (typeof document !== "undefined" && typeof window !== "undefined") {
  initShowcase();
}

function initShowcase() {
  const reducedMotionQuery = window.matchMedia("(prefers-reduced-motion: reduce)");
  const appState = {
    reducedMotion: reducedMotionQuery.matches,
    hidden: document.hidden,
    scrollTarget: 0,
    scrollCurrent: 0,
    mouseX: 0,
    mouseY: 0,
    activeTab: "mixer",
    hearing: "my-mix",
    output: "iem",
    masterEnergy: 0.62,
    channels: INITIAL_CHANNELS.map((ch) => ({
      ...ch,
      meterL: 0.25,
      meterR: 0.23,
      peakL: 0.3,
      peakR: 0.28,
    })),
    eqBands: VOICE_PRESETS.broadcast.map((b) => ({ ...b })),
    selectedBandIdx: 4,
    fftBins: new Float32Array(32).fill(0.24),
    spatial: {
      azimuth: 0.74, // radians (~+42 deg)
      distance: 0.72,
      orbitOn: true,
      speedHz: 0.45,
      roomPct: 34,
      crossfeedPct: 25,
    },
  };

  initNavigation();
  initScrollProgressAndReveals(appState);
  initInstallAndCopy();
  const consoleApi = initStudioConsole(appState);
  const stageApi = initAcousticStage(appState);

  // Unified animation clock: pauses strictly on tab hidden or prefers-reduced-motion
  let rafId = 0;
  let lastTime = performance.now();

  function renderFrame(now, isStaticPass = false) {
    const dt = isStaticPass ? 0.016 : Math.min(0.05, Math.max(0.001, (now - lastTime) / 1000));
    lastTime = now;

    // Smoothly damp scroll progress for cinematic 3D stage transitions
    if (isStaticPass) {
      appState.scrollCurrent = appState.scrollTarget;
    } else {
      appState.scrollCurrent += (appState.scrollTarget - appState.scrollCurrent) * Math.min(1, dt * 8);
    }

    const weights = computeStageWeights(appState.scrollCurrent);
    const stageLabelEl = document.getElementById("stage-state-label");
    if (stageLabelEl && stageLabelEl.textContent !== weights.label) {
      stageLabelEl.textContent = weights.label;
    }

    // Advance 8D spatial orbit when enabled and motion is allowed
    if (!isStaticPass && appState.spatial.orbitOn) {
      appState.spatial.azimuth = (appState.spatial.azimuth + dt * appState.spatial.speedHz * Math.PI * 2 * 0.25) % (Math.PI * 2);
    }

    consoleApi.tick(now / 1000, dt, isStaticPass);
    stageApi.render(now / 1000, dt, weights);
  }

  function loop(now) {
    if (appState.hidden || appState.reducedMotion) {
      rafId = 0;
      return;
    }
    renderFrame(now, false);
    rafId = window.requestAnimationFrame(loop);
  }

  function syncLoopState() {
    if (appState.hidden || appState.reducedMotion) {
      if (rafId) {
        window.cancelAnimationFrame(rafId);
        rafId = 0;
      }
      // Render one crisp static frame when reduced-motion is enabled and tab is visible
      if (!appState.hidden && appState.reducedMotion) {
        renderFrame(performance.now(), true);
      }
    } else if (!rafId) {
      lastTime = performance.now();
      rafId = window.requestAnimationFrame(loop);
    }
  }

  document.addEventListener("visibilitychange", () => {
    appState.hidden = document.hidden;
    syncLoopState();
  });

  const onReducedMotionChange = (ev) => {
    appState.reducedMotion = ev.matches;
    syncLoopState();
  };
  if (typeof reducedMotionQuery.addEventListener === "function") {
    reducedMotionQuery.addEventListener("change", onReducedMotionChange);
  }

  window.addEventListener(
    "pointermove",
    (ev) => {
      if (appState.reducedMotion) return;
      appState.mouseX = (ev.clientX / Math.max(1, window.innerWidth)) * 2 - 1;
      appState.mouseY = (ev.clientY / Math.max(1, window.innerHeight)) * 2 - 1;
    },
    { passive: true },
  );

  // Re-render single frame on scroll or console interactions when reduced-motion is active
  window.addEventListener(
    "scroll",
    () => {
      if (appState.reducedMotion && !appState.hidden) {
        renderFrame(performance.now(), true);
      }
    },
    { passive: true },
  );

  consoleApi.onUserInput(() => {
    if (appState.reducedMotion && !appState.hidden) {
      renderFrame(performance.now(), true);
    }
  });

  syncLoopState();
}

// ============================================================================
// Navigation, Scroll Progress & Reveals
// ============================================================================

function initNavigation() {
  const toggle = document.getElementById("nav-toggle");
  const mobileNav = document.getElementById("mobile-nav");
  if (!toggle || !mobileNav) return;

  const setOpen = (open) => {
    toggle.setAttribute("aria-expanded", String(open));
    mobileNav.hidden = !open;
  };

  toggle.addEventListener("click", () => {
    const isOpen = toggle.getAttribute("aria-expanded") === "true";
    setOpen(!isOpen);
  });

  mobileNav.querySelectorAll("a").forEach((link) => {
    link.addEventListener("click", () => setOpen(false));
  });

  document.addEventListener("keydown", (ev) => {
    if (ev.key === "Escape") setOpen(false);
  });
}

function initScrollProgressAndReveals(appState) {
  const progressBar = document.getElementById("scroll-progress");

  const updateScroll = () => {
    const maxScroll = Math.max(1, document.documentElement.scrollHeight - window.innerHeight);
    const p = clamp(window.scrollY / maxScroll, 0, 1);
    appState.scrollTarget = p;
    if (progressBar) {
      progressBar.style.transform = `scaleX(${p.toFixed(4)})`;
    }
  };

  updateScroll();
  window.addEventListener("scroll", updateScroll, { passive: true });
  window.addEventListener("resize", updateScroll, { passive: true });

  const reveals = Array.from(document.querySelectorAll(".reveal"));
  if (appState.reducedMotion || typeof IntersectionObserver === "undefined") {
    reveals.forEach((el) => el.classList.add("is-visible"));
    return;
  }

  const io = new IntersectionObserver(
    (entries) => {
      entries.forEach((entry) => {
        if (entry.isIntersecting) {
          entry.target.classList.add("is-visible");
          io.unobserve(entry.target);
        }
      });
    },
    { threshold: 0.08, rootMargin: "0px 0px -32px 0px" },
  );

  reveals.forEach((el) => io.observe(el));
}

function initInstallAndCopy() {
  const tabs = document.querySelectorAll("[data-install-tab]");
  const panels = {
    zip: document.getElementById("install-panel-zip"),
    ps: document.getElementById("install-panel-ps"),
  };

  tabs.forEach((tab) => {
    tab.addEventListener("click", () => {
      const target = tab.dataset.installTab;
      tabs.forEach((btn) => {
        const active = btn.dataset.installTab === target;
        btn.classList.toggle("is-active", active);
        btn.setAttribute("aria-selected", String(active));
      });
      Object.entries(panels).forEach(([key, panel]) => {
        if (!panel) return;
        const active = key === target;
        panel.hidden = !active;
        panel.classList.toggle("is-active", active);
      });
    });
  });

  document.querySelectorAll("[data-copy-target]").forEach((btn) => {
    btn.addEventListener("click", async () => {
      const codeEl = document.getElementById(btn.dataset.copyTarget);
      if (!codeEl) return;
      const text = codeEl.textContent || "";
      let copied = false;
      try {
        if (navigator.clipboard && navigator.clipboard.writeText) {
          await navigator.clipboard.writeText(text);
          copied = true;
        }
      } catch {
        copied = false;
      }
      if (!copied) {
        const ta = document.createElement("textarea");
        ta.value = text;
        ta.style.position = "fixed";
        ta.style.opacity = "0";
        document.body.appendChild(ta);
        ta.select();
        try {
          copied = document.execCommand("copy");
        } catch {
          copied = false;
        }
        document.body.removeChild(ta);
      }
      if (copied) {
        btn.textContent = "Copied";
        btn.classList.add("is-copied");
        window.setTimeout(() => {
          btn.textContent = "Copy";
          btn.classList.remove("is-copied");
        }, 1600);
      }
    });
  });
}

// ============================================================================
// Interactive Live AudLink Studio Console
// ============================================================================

function initStudioConsole(appState) {
  const frame = document.getElementById("console-frame");
  const mixerGrid = document.getElementById("mixer-grid");
  const layoutToggle = document.getElementById("layout-toggle");
  const eqCanvas = document.getElementById("eq-canvas");
  const radarCanvas = document.getElementById("radar-canvas");
  let userInputCallback = () => {};

  if (!frame || !mixerGrid) {
    return { tick() {}, onUserInput() {} };
  }

  // Theme Switcher (all 6 real AudLink themes)
  document.querySelectorAll("#theme-pills [data-theme]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const theme = btn.dataset.theme;
      frame.dataset.theme = theme;
      document.querySelectorAll("#theme-pills [data-theme]").forEach((b) => {
        const active = b.dataset.theme === theme;
        b.classList.toggle("is-active", active);
        b.setAttribute("aria-pressed", String(active));
      });
      userInputCallback();
    });
  });

  // View Tabs (Mixer | 8-Band EQ + FFT | Spatial & 8D Radar)
  const setConsoleTab = (tabId) => {
    appState.activeTab = tabId;
    document.querySelectorAll("[data-console-tab]").forEach((btn) => {
      const active = btn.dataset.consoleTab === tabId;
      btn.classList.toggle("is-active", active);
      btn.setAttribute("aria-selected", String(active));
    });
    ["mixer", "eq", "spatial"].forEach((id) => {
      const panel = document.getElementById(`panel-${id}`);
      if (!panel) return;
      const active = id === tabId;
      panel.hidden = !active;
      panel.classList.toggle("is-active", active);
    });
    if (layoutToggle) {
      layoutToggle.style.visibility = tabId === "mixer" ? "visible" : "hidden";
    }
    userInputCallback();
  };

  document.querySelectorAll("[data-console-tab]").forEach((btn) => {
    btn.addEventListener("click", () => setConsoleTab(btn.dataset.consoleTab));
  });

  // Quick jump button from #spatial spotlight section
  const openSpatialBtn = document.getElementById("open-spatial-console");
  if (openSpatialBtn) {
    openSpatialBtn.addEventListener("click", () => {
      setConsoleTab("spatial");
      const previewSection = document.getElementById("preview");
      if (previewSection) {
        previewSection.scrollIntoView({ behavior: appState.reducedMotion ? "auto" : "smooth" });
      }
    });
  }

  // Vertical | Horizontal Mixer Layout Toggle
  document.querySelectorAll("[data-layout-mode]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const mode = btn.dataset.layoutMode;
      frame.dataset.layout = mode;
      document.querySelectorAll("[data-layout-mode]").forEach((b) => {
        const active = b.dataset.layoutMode === mode;
        b.classList.toggle("is-active", active);
        b.setAttribute("aria-pressed", String(active));
      });
      syncAllChannelDom();
      userInputCallback();
    });
  });

  // Hearing & Output Switches
  const updateRouteSummary = () => {
    const summaryEl = document.getElementById("master-route-summary");
    if (!summaryEl) return;
    const outMap = { iem: "A1 · IEM", speakers: "A2 · SPEAKERS", both: "A1+A2 · DUAL" };
    const hearMap = { "my-mix": "MY MIX", stream: "STREAM", both: "MY MIX + STREAM" };
    summaryEl.textContent = `${outMap[appState.output]} · ${hearMap[appState.hearing]}`;
  };

  document.querySelectorAll("[data-hearing]").forEach((btn) => {
    btn.addEventListener("click", () => {
      appState.hearing = btn.dataset.hearing;
      document.querySelectorAll("[data-hearing]").forEach((b) => {
        const active = b.dataset.hearing === appState.hearing;
        b.classList.toggle("is-active", active);
        b.setAttribute("aria-pressed", String(active));
      });
      updateRouteSummary();
      userInputCallback();
    });
  });

  document.querySelectorAll("[data-output]").forEach((btn) => {
    btn.addEventListener("click", () => {
      appState.output = btn.dataset.output;
      document.querySelectorAll("[data-output]").forEach((b) => {
        const active = b.dataset.output === appState.output;
        b.classList.toggle("is-active", active);
        b.setAttribute("aria-pressed", String(active));
      });
      updateRouteSummary();
      userInputCallback();
    });
  });

  // Build Interactive Channel Strips
  const stripRefs = new Map();
  mixerGrid.innerHTML = "";
  appState.channels.forEach((ch) => {
    const el = document.createElement("div");
    el.className = "channel-strip";
    el.innerHTML = `
      <div class="channel-head">
        <span class="channel-icon" aria-hidden="true">${CHANNEL_ICONS[ch.icon] || ""}</span>
        <div class="channel-meta">
          <span class="channel-name">${ch.name}</span>
          <span class="channel-source mono">${ch.source}</span>
        </div>
      </div>
      <div class="channel-badge-row">
        <span class="iso-status mono"><span class="iso-status-dot"></span>${ch.badge}</span>
        <span class="channel-db mono tabular" data-role="db"></span>
      </div>
      <div class="fader-stage">
        <div
          class="fader-track-wrap"
          role="slider"
          tabindex="0"
          aria-label="${ch.name} volume fader"
          aria-valuemin="${MIN_GAIN_DB}"
          aria-valuemax="${MAX_GAIN_DB}"
          data-role="slider"
        >
          <div class="fader-track">
            <div class="fader-unity-tick" title="0.0 dB Unity"></div>
            <div class="fader-fill" data-role="fill"></div>
            <div class="fader-thumb" data-role="thumb"></div>
          </div>
        </div>
        <div class="stereo-meter" aria-hidden="true">
          <div class="meter-col">
            <div class="meter-bar" data-role="bar-l"></div>
            <div class="meter-peak" data-role="peak-l"></div>
          </div>
          <div class="meter-col">
            <div class="meter-bar" data-role="bar-r"></div>
            <div class="meter-peak" data-role="peak-r"></div>
          </div>
        </div>
      </div>
      <div class="channel-controls mono">
        <button type="button" class="ch-btn" data-action="mute" aria-label="Mute ${ch.name}" title="Mute">M</button>
        <button type="button" class="ch-btn" data-action="solo" aria-label="Solo ${ch.name}" title="Solo">S</button>
        <button type="button" class="ch-btn" data-action="a1" aria-label="Route ${ch.name} to A1 My Mix" title="A1 My Mix">A1</button>
        <button type="button" class="ch-btn" data-action="b1" aria-label="Route ${ch.name} to B1 Stream" title="B1 Stream">B1</button>
      </div>
    `;
    mixerGrid.appendChild(el);

    const refs = {
      root: el,
      db: el.querySelector('[data-role="db"]'),
      slider: el.querySelector('[data-role="slider"]'),
      fill: el.querySelector('[data-role="fill"]'),
      thumb: el.querySelector('[data-role="thumb"]'),
      barL: el.querySelector('[data-role="bar-l"]'),
      barR: el.querySelector('[data-role="bar-r"]'),
      peakL: el.querySelector('[data-role="peak-l"]'),
      peakR: el.querySelector('[data-role="peak-r"]'),
      btnMute: el.querySelector('[data-action="mute"]'),
      btnSolo: el.querySelector('[data-action="solo"]'),
      btnA1: el.querySelector('[data-action="a1"]'),
      btnB1: el.querySelector('[data-action="b1"]'),
    };
    stripRefs.set(ch.id, refs);

    // Pointer-driven draggable fader (vertical OR horizontal layout aware)
    const updateFromPointer = (ev) => {
      const rect = refs.slider.getBoundingClientRect();
      const isHoriz = frame.dataset.layout === "horizontal";
      const ratio = isHoriz
        ? clamp((ev.clientX - rect.left) / Math.max(1, rect.width), 0, 1)
        : clamp(1 - (ev.clientY - rect.top) / Math.max(1, rect.height), 0, 1);
      ch.gainDb = ratioToGainDb(ratio);
      syncChannelDom(ch);
      userInputCallback();
    };

    refs.slider.addEventListener("pointerdown", (ev) => {
      ev.preventDefault();
      refs.slider.setPointerCapture(ev.pointerId);
      updateFromPointer(ev);
    });
    refs.slider.addEventListener("pointermove", (ev) => {
      if (refs.slider.hasPointerCapture(ev.pointerId)) {
        updateFromPointer(ev);
      }
    });
    refs.slider.addEventListener("dblclick", () => {
      ch.gainDb = 0.0;
      syncChannelDom(ch);
      userInputCallback();
    });
    refs.slider.addEventListener("keydown", (ev) => {
      let delta = 0;
      if (ev.key === "ArrowUp" || ev.key === "ArrowRight") delta = 1.5;
      else if (ev.key === "ArrowDown" || ev.key === "ArrowLeft") delta = -1.5;
      else if (ev.key === "Home") {
        ch.gainDb = MIN_GAIN_DB;
        ev.preventDefault();
        syncChannelDom(ch);
        userInputCallback();
        return;
      } else if (ev.key === "End") {
        ch.gainDb = 0.0;
        ev.preventDefault();
        syncChannelDom(ch);
        userInputCallback();
        return;
      }
      if (delta !== 0) {
        ev.preventDefault();
        ch.gainDb = clamp(Math.round((ch.gainDb + delta) * 10) / 10, MIN_GAIN_DB, MAX_GAIN_DB);
        syncChannelDom(ch);
        userInputCallback();
      }
    });

    refs.btnMute.addEventListener("click", () => {
      ch.muted = !ch.muted;
      syncChannelDom(ch);
      userInputCallback();
    });
    refs.btnSolo.addEventListener("click", () => {
      ch.solo = !ch.solo;
      syncChannelDom(ch);
      userInputCallback();
    });
    refs.btnA1.addEventListener("click", () => {
      ch.a1 = !ch.a1;
      syncChannelDom(ch);
      userInputCallback();
    });
    refs.btnB1.addEventListener("click", () => {
      ch.b1 = !ch.b1;
      syncChannelDom(ch);
      userInputCallback();
    });
  });

  function syncChannelDom(ch) {
    const refs = stripRefs.get(ch.id);
    if (!refs) return;
    const ratio = gainDbToRatio(ch.gainDb);
    const pct = `${(ratio * 100).toFixed(1)}%`;
    const isHoriz = frame.dataset.layout === "horizontal";

    refs.db.textContent = formatDb(ch.gainDb);
    refs.slider.setAttribute("aria-valuenow", String(ch.gainDb));
    refs.slider.setAttribute("aria-valuetext", formatDb(ch.gainDb));
    refs.slider.setAttribute("aria-orientation", isHoriz ? "horizontal" : "vertical");

    if (isHoriz) {
      refs.fill.style.width = pct;
      refs.fill.style.height = "100%";
      refs.thumb.style.left = pct;
      refs.thumb.style.bottom = "auto";
    } else {
      refs.fill.style.height = pct;
      refs.fill.style.width = "100%";
      refs.thumb.style.bottom = pct;
      refs.thumb.style.left = "50%";
    }

    refs.root.classList.toggle("is-muted", ch.muted);
    refs.btnMute.classList.toggle("is-mute-on", ch.muted);
    refs.btnMute.setAttribute("aria-pressed", String(ch.muted));
    refs.btnSolo.classList.toggle("is-solo-on", ch.solo);
    refs.btnSolo.setAttribute("aria-pressed", String(ch.solo));
    refs.btnA1.classList.toggle("is-bus-on", ch.a1);
    refs.btnA1.setAttribute("aria-pressed", String(ch.a1));
    refs.btnB1.classList.toggle("is-bus-on", ch.b1);
    refs.btnB1.setAttribute("aria-pressed", String(ch.b1));
  }

  function syncAllChannelDom() {
    appState.channels.forEach(syncChannelDom);
  }
  syncAllChannelDom();
  updateRouteSummary();

  // EQ Presets & Interactive Canvas Dragging
  const eqBandReadout = document.getElementById("eq-band-readout");
  const updateEqReadout = () => {
    const band = appState.eqBands[appState.selectedBandIdx];
    if (!band || !eqBandReadout) return;
    const gainStr = band.type === "hpf" ? "12 dB/oct HPF" : formatDb(band.gain);
    eqBandReadout.textContent = `${band.id} · ${formatHz(band.freq)} · ${gainStr}`;
  };
  updateEqReadout();

  document.querySelectorAll("#eq-presets [data-preset]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const key = btn.dataset.preset;
      const preset = VOICE_PRESETS[key];
      if (!preset) return;
      appState.eqBands = preset.map((b) => ({ ...b }));
      document.querySelectorAll("#eq-presets [data-preset]").forEach((b) => {
        const active = b.dataset.preset === key;
        b.classList.toggle("is-active", active);
        b.setAttribute("aria-pressed", String(active));
      });
      updateEqReadout();
      userInputCallback();
    });
  });

  if (eqCanvas) {
    let draggingBand = -1;
    const logMin = Math.log10(20);
    const logMax = Math.log10(20000);

    const freqToX = (freq, w) => ((Math.log10(clamp(freq, 20, 20000)) - logMin) / (logMax - logMin)) * w;
    const xToFreq = (x, w) => Math.pow(10, logMin + clamp(x / Math.max(1, w), 0, 1) * (logMax - logMin));
    const gainToY = (db, h) => h * (0.5 - clamp(db, -14, 14) / 30);
    const yToGain = (y, h) => clamp((0.5 - y / Math.max(1, h)) * 30, -12, 12);

    eqCanvas.addEventListener("pointerdown", (ev) => {
      const rect = eqCanvas.getBoundingClientRect();
      const x = ev.clientX - rect.left;
      const y = ev.clientY - rect.top;
      let nearest = -1;
      let bestDist = 28;
      appState.eqBands.forEach((b, idx) => {
        const bx = freqToX(b.freq, rect.width);
        const by = b.type === "hpf" ? gainToY(0, rect.height) : gainToY(b.gain, rect.height);
        const d = Math.hypot(x - bx, y - by);
        if (d < bestDist) {
          bestDist = d;
          nearest = idx;
        }
      });
      if (nearest >= 0) {
        draggingBand = nearest;
        appState.selectedBandIdx = nearest;
        eqCanvas.setPointerCapture(ev.pointerId);
        updateEqReadout();
        userInputCallback();
      }
    });

    eqCanvas.addEventListener("pointermove", (ev) => {
      if (draggingBand < 0 || !eqCanvas.hasPointerCapture(ev.pointerId)) return;
      const rect = eqCanvas.getBoundingClientRect();
      const x = ev.clientX - rect.left;
      const y = ev.clientY - rect.top;
      const band = appState.eqBands[draggingBand];
      const minF = band.type === "hpf" ? 30 : 40;
      const maxF = band.type === "hpf" ? 260 : 18000;
      band.freq = clamp(Math.round(xToFreq(x, rect.width)), minF, maxF);
      if (band.type !== "hpf") {
        band.gain = Math.round(yToGain(y, rect.height) * 10) / 10;
      }
      updateEqReadout();
      userInputCallback();
    });

    eqCanvas.addEventListener("pointerup", () => {
      draggingBand = -1;
    });
  }

  // Spatial & 8D Controls + Draggable Radar
  const orbitToggle = document.getElementById("orbit-toggle");
  const speedSlider = document.getElementById("sp-speed");
  const roomSlider = document.getElementById("sp-room");
  const crossfeedSlider = document.getElementById("sp-crossfeed");

  const syncOrbitButton = () => {
    if (!orbitToggle) return;
    orbitToggle.textContent = `8D Orbit: ${appState.spatial.orbitOn ? "On" : "Off"}`;
    orbitToggle.setAttribute("aria-pressed", String(appState.spatial.orbitOn));
    orbitToggle.classList.toggle("btn-primary", appState.spatial.orbitOn);
    orbitToggle.classList.toggle("btn-secondary", !appState.spatial.orbitOn);
  };
  syncOrbitButton();

  if (orbitToggle) {
    orbitToggle.addEventListener("click", () => {
      appState.spatial.orbitOn = !appState.spatial.orbitOn;
      syncOrbitButton();
      userInputCallback();
    });
  }

  if (speedSlider) {
    speedSlider.addEventListener("input", () => {
      appState.spatial.speedHz = Number(speedSlider.value);
      const valEl = document.getElementById("sp-speed-val");
      if (valEl) valEl.textContent = `${appState.spatial.speedHz.toFixed(2)} Hz`;
      userInputCallback();
    });
  }
  if (roomSlider) {
    roomSlider.addEventListener("input", () => {
      appState.spatial.roomPct = Number(roomSlider.value);
      const valEl = document.getElementById("sp-room-val");
      if (valEl) valEl.textContent = `${appState.spatial.roomPct}%`;
      userInputCallback();
    });
  }
  if (crossfeedSlider) {
    crossfeedSlider.addEventListener("input", () => {
      appState.spatial.crossfeedPct = Number(crossfeedSlider.value);
      const valEl = document.getElementById("sp-crossfeed-val");
      if (valEl) valEl.textContent = `${appState.spatial.crossfeedPct}%`;
      userInputCallback();
    });
  }

  if (radarCanvas) {
    const updateRadarPointer = (ev) => {
      const rect = radarCanvas.getBoundingClientRect();
      const cx = rect.width * 0.5;
      const cy = rect.height * 0.5;
      const dx = ev.clientX - rect.left - cx;
      const dy = ev.clientY - rect.top - cy;
      const radius = Math.min(cx, cy) * 0.82;
      appState.spatial.azimuth = Math.atan2(dx, -dy);
      appState.spatial.distance = clamp(Math.hypot(dx, dy) / Math.max(1, radius), 0.18, 0.96);
      appState.spatial.orbitOn = false;
      syncOrbitButton();
      userInputCallback();
    };

    radarCanvas.addEventListener("pointerdown", (ev) => {
      ev.preventDefault();
      radarCanvas.setPointerCapture(ev.pointerId);
      updateRadarPointer(ev);
    });
    radarCanvas.addEventListener("pointermove", (ev) => {
      if (radarCanvas.hasPointerCapture(ev.pointerId)) {
        updateRadarPointer(ev);
      }
    });
  }

  // Helper: read current live console CSS tokens so canvases match all 6 themes instantaneously
  function readConsoleColors() {
    const cs = window.getComputedStyle(frame);
    return {
      inset: cs.getPropertyValue("--c-inset").trim() || "#121419",
      card: cs.getPropertyValue("--c-card").trim() || "#181A20",
      hairline: cs.getPropertyValue("--c-hairline").trim() || "rgba(255,255,255,0.08)",
      ink: cs.getPropertyValue("--c-ink").trim() || "#F5F6F8",
      ink2: cs.getPropertyValue("--c-ink2").trim() || "#9BA1AE",
      ink3: cs.getPropertyValue("--c-ink3").trim() || "#646B78",
      accent: cs.getPropertyValue("--c-accent").trim() || "#0A84FF",
      mint: cs.getPropertyValue("--c-mint").trim() || "#30D158",
    };
  }

  function drawEqCanvas(t) {
    if (!eqCanvas || appState.activeTab !== "eq") return;
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const rect = eqCanvas.getBoundingClientRect();
    if (rect.width < 10 || rect.height < 10) return;
    const w = Math.round(rect.width);
    const h = Math.round(rect.height);
    if (eqCanvas.width !== Math.round(w * dpr) || eqCanvas.height !== Math.round(h * dpr)) {
      eqCanvas.width = Math.round(w * dpr);
      eqCanvas.height = Math.round(h * dpr);
    }

    const ctx = eqCanvas.getContext("2d");
    if (!ctx) return;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

    const pal = readConsoleColors();
    ctx.fillStyle = pal.inset;
    ctx.fillRect(0, 0, w, h);

    const logMin = Math.log10(20);
    const logMax = Math.log10(20000);
    const freqToX = (f) => ((Math.log10(f) - logMin) / (logMax - logMin)) * w;
    const gainToY = (db) => h * (0.5 - clamp(db, -14, 14) / 30);

    // Precision logarithmic frequency & dB hairline grid
    ctx.strokeStyle = pal.hairline;
    ctx.lineWidth = 1;
    [50, 100, 200, 500, 1000, 2000, 5000, 10000].forEach((f) => {
      const x = Math.round(freqToX(f)) + 0.5;
      ctx.beginPath();
      ctx.moveTo(x, 0);
      ctx.lineTo(x, h);
      ctx.stroke();
    });
    [-12, -6, 0, 6, 12].forEach((db) => {
      const y = Math.round(gainToY(db)) + 0.5;
      ctx.beginPath();
      ctx.moveTo(0, y);
      ctx.lineTo(w, y);
      ctx.stroke();
    });

    // 32-band live FFT spectrum bars behind the curve
    const binW = w / appState.fftBins.length;
    ctx.fillStyle = pal.accent;
    for (let i = 0; i < appState.fftBins.length; i++) {
      const target =
        0.16 +
        0.52 *
          Math.exp(-Math.pow((i - 10) / 10, 2)) *
          (0.62 + 0.38 * Math.sin(t * (2.6 + i * 0.21) + i * 0.7)) *
          (0.55 + appState.masterEnergy * 0.75);
      appState.fftBins[i] += (clamp(target, 0.06, 0.92) - appState.fftBins[i]) * 0.18;
      const barH = appState.fftBins[i] * (h * 0.78);
      ctx.globalAlpha = 0.16;
      ctx.fillRect(i * binW + 2, h - barH, Math.max(2, binW - 4), barH);
    }
    ctx.globalAlpha = 1;

    // 8-band analytical transfer curve
    const steps = 160;
    ctx.beginPath();
    for (let i = 0; i <= steps; i++) {
      const x = (i / steps) * w;
      const freq = Math.pow(10, logMin + (i / steps) * (logMax - logMin));
      const db = evaluateEqCurveDb(freq, appState.eqBands);
      const y = gainToY(db);
      if (i === 0) ctx.moveTo(x, y);
      else ctx.lineTo(x, y);
    }
    ctx.strokeStyle = pal.accent;
    ctx.lineWidth = 2.25;
    ctx.stroke();

    // Subtle shaded area under curve to 0 dB line
    ctx.lineTo(w, gainToY(0));
    ctx.lineTo(0, gainToY(0));
    ctx.closePath();
    ctx.fillStyle = pal.accent;
    ctx.globalAlpha = 0.1;
    ctx.fill();
    ctx.globalAlpha = 1;

    // Frequency labels
    ctx.fillStyle = pal.ink3;
    ctx.font = '500 10px "JetBrains Mono", monospace';
    [
      [50, "50"],
      [100, "100"],
      [500, "500"],
      [1000, "1k"],
      [5000, "5k"],
      [10000, "10k"],
    ].forEach(([f, lbl]) => {
      ctx.fillText(lbl, freqToX(f) + 4, h - 8);
    });

    // Draggable control nodes
    appState.eqBands.forEach((b, idx) => {
      const x = freqToX(b.freq);
      const y = b.type === "hpf" ? gainToY(0) : gainToY(b.gain);
      const selected = idx === appState.selectedBandIdx;

      ctx.beginPath();
      ctx.arc(x, y, selected ? 8 : 6, 0, Math.PI * 2);
      ctx.fillStyle = selected ? pal.accent : pal.card;
      ctx.fill();
      ctx.lineWidth = 2;
      ctx.strokeStyle = selected ? "#FFFFFF" : pal.accent;
      ctx.stroke();

      ctx.fillStyle = pal.ink;
      ctx.font = '600 10px "JetBrains Mono", monospace';
      ctx.fillText(b.id, x - 7, y - 12);
    });
  }

  function drawRadarCanvas() {
    const metrics = computeSpatialMetrics(appState.spatial.azimuth, appState.spatial.distance);
    const elAz = document.getElementById("sp-azimuth");
    const elItd = document.getElementById("sp-itd");
    const elIld = document.getElementById("sp-ild");
    const elLpf = document.getElementById("sp-lpf");
    if (elAz) elAz.textContent = `${metrics.azimuthDeg > 0 ? "+" : ""}${metrics.azimuthDeg}°`;
    if (elItd) elItd.textContent = `${metrics.itdUs} µs`;
    if (elIld) elIld.textContent = `${metrics.ildDb.toFixed(1)} dB`;
    if (elLpf) elLpf.textContent = formatHz(metrics.headShadowHz);

    if (!radarCanvas || appState.activeTab !== "spatial") return;
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const rect = radarCanvas.getBoundingClientRect();
    if (rect.width < 10) return;
    const size = Math.round(rect.width);
    if (radarCanvas.width !== Math.round(size * dpr)) {
      radarCanvas.width = Math.round(size * dpr);
      radarCanvas.height = Math.round(size * dpr);
    }

    const ctx = radarCanvas.getContext("2d");
    if (!ctx) return;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

    const pal = readConsoleColors();
    const cx = size * 0.5;
    const cy = size * 0.5;
    const maxR = size * 0.41;

    ctx.clearRect(0, 0, size, size);

    // Concentric acoustic radar rings
    [0.34, 0.67, 1].forEach((mul, idx) => {
      ctx.beginPath();
      ctx.arc(cx, cy, maxR * mul, 0, Math.PI * 2);
      ctx.strokeStyle = idx === 1 ? pal.accent : pal.hairline;
      ctx.globalAlpha = idx === 1 ? 0.35 : 1;
      ctx.lineWidth = 1;
      ctx.stroke();
    });
    ctx.globalAlpha = 1;

    // Crosshairs
    ctx.strokeStyle = pal.hairline;
    ctx.beginPath();
    ctx.moveTo(cx - maxR - 8, cy);
    ctx.lineTo(cx + maxR + 8, cy);
    ctx.moveTo(cx, cy - maxR - 8);
    ctx.lineTo(cx, cy + maxR + 8);
    ctx.stroke();

    // Cardinal labels
    ctx.fillStyle = pal.ink3;
    ctx.font = '600 10px "JetBrains Mono", monospace';
    ctx.textAlign = "center";
    ctx.fillText("FRONT 0°", cx, cy - maxR - 12);
    ctx.fillText("BACK 180°", cx, cy + maxR + 18);
    ctx.fillText("L", cx - maxR - 14, cy + 3);
    ctx.fillText("R", cx + maxR + 14, cy + 3);

    // Source position
    const sx = cx + Math.sin(appState.spatial.azimuth) * maxR * appState.spatial.distance;
    const sy = cy - Math.cos(appState.spatial.azimuth) * maxR * appState.spatial.distance;

    // Acoustic vector tether
    ctx.beginPath();
    ctx.moveTo(cx, cy);
    ctx.lineTo(sx, sy);
    ctx.strokeStyle = pal.accent;
    ctx.globalAlpha = 0.55;
    ctx.lineWidth = 1.5;
    ctx.stroke();
    ctx.globalAlpha = 1;

    // Listener head center node
    ctx.beginPath();
    ctx.arc(cx, cy, 8, 0, Math.PI * 2);
    ctx.fillStyle = pal.card;
    ctx.fill();
    ctx.lineWidth = 2;
    ctx.strokeStyle = pal.ink;
    ctx.stroke();

    // Sound-source satellite with crisp ring
    ctx.beginPath();
    ctx.arc(sx, sy, 16, 0, Math.PI * 2);
    ctx.fillStyle = pal.accent;
    ctx.globalAlpha = 0.18;
    ctx.fill();
    ctx.globalAlpha = 1;

    ctx.beginPath();
    ctx.arc(sx, sy, 7, 0, Math.PI * 2);
    ctx.fillStyle = pal.accent;
    ctx.fill();
    ctx.beginPath();
    ctx.arc(sx, sy, 2.5, 0, Math.PI * 2);
    ctx.fillStyle = "#FFFFFF";
    ctx.fill();
  }

  // Live ballistic meter physics
  const masterBarL = document.getElementById("master-meter-l");
  const masterBarR = document.getElementById("master-meter-r");
  const masterDbEl = document.getElementById("master-db-readout");
  let masterL = 0.25;
  let masterR = 0.24;

  function tick(t, dt, isStaticPass) {
    const anySolo = appState.channels.some((c) => c.solo);
    const isHoriz = frame.dataset.layout === "horizontal";
    let sumL = 0;
    let sumR = 0;

    appState.channels.forEach((ch) => {
      const refs = stripRefs.get(ch.id);
      if (!refs) return;

      const gainRatio = gainDbToRatio(ch.gainDb);
      const busMatch =
        appState.hearing === "both"
          ? ch.a1 || ch.b1
          : appState.hearing === "my-mix"
            ? ch.a1
            : ch.b1;
      const audible = !ch.muted && busMatch && (!anySolo || ch.solo);

      // Authentic multi-harmonic speech / music envelope
      const wave =
        0.52 +
        0.26 * Math.sin(t * 2.8 + ch.phase) +
        0.14 * Math.sin(t * 6.4 + ch.phase * 1.9) +
        0.08 * Math.cos(t * 11.2 + ch.phase * 0.7);
      const stereoDrift = 0.04 * Math.sin(t * 4.1 + ch.phase);
      const targetL = audible ? clamp(ch.baseEnergy * gainRatio * (wave + stereoDrift) * 1.12, 0.01, 0.96) : 0.01;
      const targetR = audible ? clamp(ch.baseEnergy * gainRatio * (wave - stereoDrift) * 1.12, 0.01, 0.96) : 0.01;

      if (isStaticPass) {
        ch.meterL = targetL;
        ch.meterR = targetR;
        ch.peakL = targetL;
        ch.peakR = targetR;
      } else {
        const atk = Math.min(1, dt * 16);
        const rel = Math.min(1, dt * 5.2);
        ch.meterL += (targetL - ch.meterL) * (targetL > ch.meterL ? atk : rel);
        ch.meterR += (targetR - ch.meterR) * (targetR > ch.meterR ? atk : rel);
        ch.peakL = Math.max(ch.meterL, ch.peakL - dt * 0.24);
        ch.peakR = Math.max(ch.meterR, ch.peakR - dt * 0.24);
      }

      if (audible) {
        sumL += ch.meterL * ch.meterL;
        sumR += ch.meterR * ch.meterR;
      }

      if (appState.activeTab === "mixer") {
        if (isHoriz) {
          refs.barL.style.transform = `scaleX(${ch.meterL.toFixed(3)})`;
          refs.barR.style.transform = `scaleX(${ch.meterR.toFixed(3)})`;
          refs.peakL.style.left = `${(ch.peakL * 100).toFixed(1)}%`;
          refs.peakR.style.left = `${(ch.peakR * 100).toFixed(1)}%`;
          refs.peakL.style.bottom = "0";
          refs.peakR.style.bottom = "0";
        } else {
          refs.barL.style.transform = `scaleY(${ch.meterL.toFixed(3)})`;
          refs.barR.style.transform = `scaleY(${ch.meterR.toFixed(3)})`;
          refs.peakL.style.bottom = `${(ch.peakL * 100).toFixed(1)}%`;
          refs.peakR.style.bottom = `${(ch.peakR * 100).toFixed(1)}%`;
          refs.peakL.style.left = "0";
          refs.peakR.style.left = "0";
        }
      }
    });

    const targetMasterL = clamp(Math.sqrt(sumL) * 0.68, 0.02, 0.96);
    const targetMasterR = clamp(Math.sqrt(sumR) * 0.68, 0.02, 0.96);
    if (isStaticPass) {
      masterL = targetMasterL;
      masterR = targetMasterR;
    } else {
      masterL += (targetMasterL - masterL) * Math.min(1, dt * 10);
      masterR += (targetMasterR - masterR) * Math.min(1, dt * 10);
    }
    appState.masterEnergy = (masterL + masterR) * 0.5;

    if (masterBarL) masterBarL.style.width = `${(masterL * 100).toFixed(1)}%`;
    if (masterBarR) masterBarR.style.width = `${(masterR * 100).toFixed(1)}%`;
    if (masterDbEl) {
      const peakDb = -60 + appState.masterEnergy * 58;
      masterDbEl.textContent = peakDb <= -58 ? "-inf dBFS" : `${peakDb.toFixed(1)} dBFS`;
    }

    drawEqCanvas(t);
    drawRadarCanvas();
  }

  return {
    tick,
    onUserInput(cb) {
      userInputCallback = cb;
    },
  };
}

// ============================================================================
// Full-Viewport Interactive Three.js 3D Stage + Crisp 2D Canvas Fallback
// ============================================================================

function initAcousticStage(appState) {
  const canvas = document.getElementById("hero-canvas");
  if (!canvas) return { render() {} };

  let activeRenderer = null;

  // Boot Three.js asynchronously; fall back immediately & cleanly to 2D Canvas if unavailable
  const fallbackRenderer = createFallback2DStage(canvas, appState);
  activeRenderer = fallbackRenderer;

  loadThreeStage(canvas, appState)
    .then((threeStage) => {
      if (threeStage) {
        activeRenderer = threeStage;
        if (appState.reducedMotion && !appState.hidden) {
          activeRenderer.render(performance.now() / 1000, 0.016, computeStageWeights(appState.scrollCurrent));
        }
      }
    })
    .catch(() => {
      // Keep 2D Canvas fallback seamlessly without throwing console errors
    });

  return {
    render(t, dt, weights) {
      if (activeRenderer) {
        activeRenderer.render(t, dt, weights);
      }
    },
  };
}

async function loadThreeStage(canvas, appState) {
  // Check WebGL support cleanly before loading external ESM module
  const testCanvas = document.createElement("canvas");
  const hasWebGl = Boolean(testCanvas.getContext("webgl2") || testCanvas.getContext("webgl"));
  if (!hasWebGl) return null;

  let THREE;
  try {
    THREE = await import(THREE_CDN_URL);
  } catch {
    return null;
  }

  // Replace canvas element so WebGL context does not clash with 2D context obtained by fallback
  const glCanvas = document.createElement("canvas");
  glCanvas.id = canvas.id;
  glCanvas.className = canvas.className;
  glCanvas.setAttribute("aria-hidden", "true");
  canvas.replaceWith(glCanvas);

  let renderer;
  try {
    renderer = new THREE.WebGLRenderer({
      canvas: glCanvas,
      antialias: true,
      alpha: true,
      powerPreference: "high-performance",
    });
  } catch {
    glCanvas.replaceWith(canvas);
    return null;
  }

  renderer.setPixelRatio(Math.min(window.devicePixelRatio || 1, 2));
  renderer.setSize(window.innerWidth, window.innerHeight, false);
  renderer.setClearColor(0x090b10, 1);
  renderer.toneMapping = THREE.ACESFilmicToneMapping;
  renderer.toneMappingExposure = 1.1;

  const scene = new THREE.Scene();
  scene.fog = new THREE.FogExp2(0x090b10, 0.042);

  const camera = new THREE.PerspectiveCamera(42, window.innerWidth / Math.max(1, window.innerHeight), 0.1, 100);
  camera.position.set(0, 3.3, 13.8);

  // Subtle architectural lighting
  scene.add(new THREE.AmbientLight(0x9ba8c4, 0.55));
  const keyLight = new THREE.DirectionalLight(0xf5f8ff, 1.35);
  keyLight.position.set(6, 12, 9);
  scene.add(keyLight);

  const rimLight = new THREE.DirectionalLight(0x0a84ff, 0.9);
  rimLight.position.set(-8, 5, -6);
  scene.add(rimLight);

  const satelliteLight = new THREE.PointLight(0x0a84ff, 3.2, 14, 1.6);
  scene.add(satelliteLight);

  // Horizon Cut ground grid
  const gridHelper = new THREE.GridHelper(34, 34, 0x262c3a, 0x151924);
  gridHelper.position.y = -0.02;
  gridHelper.material.transparent = true;
  gridHelper.material.opacity = 0.55;
  scene.add(gridHelper);

  // Signature razor-sharp Horizon Cut hairline bar
  const cutBar = new THREE.Mesh(
    new THREE.BoxGeometry(16.5, 0.03, 0.06),
    new THREE.MeshBasicMaterial({ color: 0xf2f5fa, transparent: true, opacity: 0.22 }),
  );
  cutBar.position.set(0, 0, 0.45);
  scene.add(cutBar);

  // 31 Sculptural Horizon Cut spectrum columns + top specular caps + clipped reflections
  const BAR_COUNT = 31;
  const centerIdx = Math.floor(BAR_COUNT / 2);
  const columns = [];

  const bodyGeo = new THREE.BoxGeometry(0.32, 1.0, 0.32);
  bodyGeo.translate(0, 0.5, 0);
  const capGeo = new THREE.BoxGeometry(0.34, 0.06, 0.34);
  const reflGeo = new THREE.BoxGeometry(0.30, 0.24, 0.30);
  reflGeo.translate(0, -0.12, 0);

  const obsidianMat = new THREE.MeshStandardMaterial({
    color: 0x1a1f2c,
    roughness: 0.34,
    metalness: 0.55,
  });
  const focalMat = new THREE.MeshStandardMaterial({
    color: 0x0a84ff,
    emissive: 0x053a7a,
    emissiveIntensity: 0.7,
    roughness: 0.26,
    metalness: 0.35,
  });
  const capWhiteMat = new THREE.MeshBasicMaterial({ color: 0xe6ebf5, transparent: true, opacity: 0.85 });
  const capBlueMat = new THREE.MeshBasicMaterial({ color: 0x3da1ff });
  const reflMat = new THREE.MeshBasicMaterial({ color: 0xf2f5fa, transparent: true, opacity: 0.14 });
  const reflBlueMat = new THREE.MeshBasicMaterial({ color: 0x0a84ff, transparent: true, opacity: 0.34 });

  for (let i = 0; i < BAR_COUNT; i++) {
    const isCenter = i === centerIdx;
    const isNearCenter = Math.abs(i - centerIdx) <= 2;
    const group = new THREE.Group();

    const body = new THREE.Mesh(bodyGeo, isCenter ? focalMat : obsidianMat);
    const cap = new THREE.Mesh(capGeo, isCenter ? capBlueMat : capWhiteMat);
    group.add(body);
    group.add(cap);

    let refl = null;
    if (isNearCenter) {
      refl = new THREE.Mesh(reflGeo, isCenter ? reflBlueMat : reflMat);
      refl.position.y = -0.1;
      group.add(refl);
    }

    scene.add(group);
    columns.push({
      group,
      body,
      cap,
      refl,
      index: i,
      norm: (i - centerIdx) / centerIdx, // -1 .. +1
    });
  }

  // Concentric 360° Acoustic Radar Rings (State 2: Spatial & 8D)
  const radarGroup = new THREE.Group();
  radarGroup.position.y = 0.04;
  const radarMaterials = [];

  [2.4, 4.4, 6.4].forEach((radius, idx) => {
    const pts = [];
    const segs = 96;
    for (let s = 0; s < segs; s++) {
      const a = (s / segs) * Math.PI * 2;
      pts.push(new THREE.Vector3(Math.cos(a) * radius, 0, Math.sin(a) * radius));
    }
    const geo = new THREE.BufferGeometry().setFromPoints(pts);
    const mat = new THREE.LineBasicMaterial({
      color: idx === 1 ? 0x0a84ff : 0xffffff,
      transparent: true,
      opacity: 0,
    });
    radarMaterials.push({ mat, targetOpacity: idx === 1 ? 0.55 : 0.16 });
    radarGroup.add(new THREE.LineLoop(geo, mat));
  });

  // Listener center reference node
  const listenerMat = new THREE.MeshBasicMaterial({ color: 0xf5f6f8, transparent: true, opacity: 0 });
  const listenerCore = new THREE.Mesh(new THREE.SphereGeometry(0.18, 20, 20), listenerMat);
  listenerCore.position.y = 0.2;
  radarGroup.add(listenerCore);

  // Orbiting Apple Studio Blue Sound-Source Satellite
  const satGroup = new THREE.Group();
  const satCoreMat = new THREE.MeshBasicMaterial({ color: 0x0a84ff, transparent: true, opacity: 0 });
  const satCore = new THREE.Mesh(new THREE.SphereGeometry(0.24, 24, 24), satCoreMat);
  const satRingMat = new THREE.MeshBasicMaterial({
    color: 0x3da1ff,
    transparent: true,
    opacity: 0,
    side: THREE.DoubleSide,
  });
  const satRing = new THREE.Mesh(new THREE.RingGeometry(0.38, 0.44, 36), satRingMat);
  satRing.rotation.x = Math.PI / 2;
  satGroup.add(satCore);
  satGroup.add(satRing);
  radarGroup.add(satGroup);

  // Radial acoustic tether connecting listener to satellite
  const tetherGeo = new THREE.BufferGeometry().setFromPoints([
    new THREE.Vector3(0, 0.2, 0),
    new THREE.Vector3(4.4, 0.7, 0),
  ]);
  const tetherMat = new THREE.LineBasicMaterial({ color: 0x0a84ff, transparent: true, opacity: 0 });
  const tetherLine = new THREE.Line(tetherGeo, tetherMat);
  radarGroup.add(tetherLine);

  scene.add(radarGroup);

  const onResize = () => {
    const w = window.innerWidth;
    const h = Math.max(1, window.innerHeight);
    camera.aspect = w / h;
    camera.updateProjectionMatrix();
    renderer.setPixelRatio(Math.min(window.devicePixelRatio || 1, 2));
    renderer.setSize(w, h, false);
  };
  window.addEventListener("resize", onResize, { passive: true });

  const lookTarget = new THREE.Vector3(0, 1.1, 0);
  let smoothMouseX = 0;
  let smoothMouseY = 0;

  return {
    render(t, dt, weights) {
      smoothMouseX += (appState.mouseX - smoothMouseX) * Math.min(1, dt * 4);
      smoothMouseY += (appState.mouseY - smoothMouseY) * Math.min(1, dt * 4);

      const energy = 0.58 + appState.masterEnergy * 0.72;
      const orbitAngle = appState.spatial.orbitOn ? t * 0.62 : appState.spatial.azimuth;

      // Choreograph 31 spectrum columns between linear Horizon Cut, 360° Spatial Ring, and Calm Finale
      const ringRadius = 4.4;
      for (let i = 0; i < columns.length; i++) {
        const col = columns[i];
        const linearX = col.norm * 7.8;
        const linearZ = Math.abs(col.norm) * 0.5;

        const ringAngle = (i / BAR_COUNT) * Math.PI * 2;
        const ringX = Math.sin(ringAngle) * ringRadius;
        const ringZ = -Math.cos(ringAngle) * ringRadius;

        const finaleX = col.norm * 9.8;
        const finaleZ = -2.2 + Math.cos(col.norm * Math.PI * 0.5) * 0.8;

        const x = linearX * weights.hero + ringX * weights.spatial + finaleX * weights.finale;
        const z = linearZ * weights.hero + ringZ * weights.spatial + finaleZ * weights.finale;
        col.group.position.set(x, 0, z);

        // Authentic multi-harmonic envelope + proximity boost from orbiting satellite in Spatial state
        const bell = Math.exp(-col.norm * col.norm * 2.4);
        const harmonic =
          0.5 +
          0.28 * Math.sin(t * 2.2 + i * 0.48) +
          0.14 * Math.cos(t * 4.7 - i * 0.82) +
          0.08 * Math.sin(t * 7.3 + i * 0.35);

        const angDiff = Math.atan2(Math.sin(ringAngle - orbitAngle), Math.cos(ringAngle - orbitAngle));
        const satProximity = Math.exp(-angDiff * angDiff * 3.8);

        const heroH = (0.35 + 3.2 * bell * harmonic) * energy;
        const spatialH = (0.35 + 1.35 * harmonic + 1.9 * satProximity) * energy;
        const finaleH = 0.25 + 0.65 * bell * (0.65 + 0.35 * Math.sin(t * 0.9 + i * 0.3));

        const h = Math.max(0.18, heroH * weights.hero + spatialH * weights.spatial + finaleH * weights.finale);
        col.body.scale.y = h;
        col.cap.position.y = h + 0.04;
        if (col.refl) {
          col.refl.visible = weights.hero > 0.15;
          col.refl.scale.y = 0.4 + 0.6 * weights.hero;
        }
      }

      // Horizon cut bar visibility
      cutBar.material.opacity = 0.24 * weights.hero + 0.14 * weights.finale;

      // Concentric Radar + Orbiting Studio Blue Satellite visibility & 3D motion
      const spVis = weights.spatial;
      radarMaterials.forEach(({ mat, targetOpacity }) => {
        mat.opacity = targetOpacity * spVis;
      });
      listenerMat.opacity = 0.9 * spVis;
      satCoreMat.opacity = spVis;
      satRingMat.opacity = 0.65 * spVis;
      tetherMat.opacity = 0.5 * spVis;

      const satX = Math.sin(orbitAngle) * ringRadius;
      const satZ = -Math.cos(orbitAngle) * ringRadius;
      const satY = 1.15 + Math.sin(t * 1.4) * 0.35;
      satGroup.position.set(satX, satY, satZ);
      satelliteLight.position.set(satX, satY + 0.6, satZ);
      satelliteLight.intensity = 3.6 * spVis + 0.7 * weights.hero;

      const posAttr = tetherGeo.attributes.position;
      posAttr.setXYZ(1, satX, satY, satZ);
      posAttr.needsUpdate = true;

      // Choreographed architectural camera path + subtle mouse-tilt parallax
      const camX = smoothMouseX * 1.15;
      const camY =
        3.2 * weights.hero +
        9.4 * weights.spatial +
        4.6 * weights.finale -
        smoothMouseY * 0.55;
      const camZ = 13.8 * weights.hero + 10.6 * weights.spatial + 16.5 * weights.finale;

      camera.position.set(camX, camY, camZ);
      lookTarget.set(0, 1.15 * weights.hero + 0.2 * weights.spatial + 0.55 * weights.finale, 0);
      camera.lookAt(lookTarget);

      renderer.render(scene, camera);
    },
  };
}

/**
 * Crisp 2D Canvas graceful fallback when WebGL or CDN Three.js is unavailable.
 * Renders the exact same 3 scroll-choreographed states (Horizon Spectrum -> 360° Radar -> Studio Horizon).
 */
function createFallback2DStage(canvas, appState) {
  const ctx = canvas.getContext("2d");
  if (!ctx) return { render() {} };

  const resize = () => {
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    canvas.width = Math.round(window.innerWidth * dpr);
    canvas.height = Math.round(window.innerHeight * dpr);
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  };
  resize();
  window.addEventListener("resize", resize, { passive: true });

  const BAR_COUNT = 29;
  const centerIdx = Math.floor(BAR_COUNT / 2);

  return {
    render(t, _dt, weights) {
      const w = window.innerWidth;
      const h = window.innerHeight;
      ctx.fillStyle = "#090B10";
      ctx.fillRect(0, 0, w, h);

      const cx = w * 0.5 + appState.mouseX * 18;
      const horizonY = h * 0.62 + appState.mouseY * 10;

      // Subtle horizon cut line
      ctx.strokeStyle = `rgba(255,255,255,${(0.14 * (weights.hero + weights.finale * 0.6)).toFixed(3)})`;
      ctx.lineWidth = 1;
      ctx.beginPath();
      ctx.moveTo(w * 0.14, horizonY);
      ctx.lineTo(w * 0.86, horizonY);
      ctx.stroke();

      // Hero & Finale spectrum bars
      const linearAlpha = weights.hero + weights.finale * 0.45;
      if (linearAlpha > 0.02) {
        const span = Math.min(w * 0.68, 760);
        const step = span / BAR_COUNT;
        const barW = Math.max(4, step * 0.46);
        for (let i = 0; i < BAR_COUNT; i++) {
          const norm = (i - centerIdx) / centerIdx;
          const bell = Math.exp(-norm * norm * 2.4);
          const wave = 0.55 + 0.3 * Math.sin(t * 2.2 + i * 0.45) + 0.15 * Math.cos(t * 4.5 - i * 0.8);
          const amp = (weights.hero * 170 + weights.finale * 42) * bell * wave;
          const x = cx + norm * (span * 0.5) - barW * 0.5;
          ctx.fillStyle = i === centerIdx ? `rgba(10,132,255,${(0.85 * linearAlpha).toFixed(3)})` : `rgba(242,245,250,${(0.24 * linearAlpha).toFixed(3)})`;
          ctx.fillRect(x, horizonY - 4 - amp, barW, amp);
        }
      }

      // Spatial 360° concentric radar + orbiting satellite
      if (weights.spatial > 0.02) {
        const ry = h * 0.5;
        const maxR = Math.min(w, h) * 0.28;
        [0.4, 0.72, 1].forEach((m, idx) => {
          ctx.beginPath();
          ctx.arc(cx, ry, maxR * m, 0, Math.PI * 2);
          ctx.strokeStyle = idx === 1
            ? `rgba(10,132,255,${(0.45 * weights.spatial).toFixed(3)})`
            : `rgba(255,255,255,${(0.1 * weights.spatial).toFixed(3)})`;
          ctx.lineWidth = 1;
          ctx.stroke();
        });

        const angle = appState.spatial.orbitOn ? t * 0.62 : appState.spatial.azimuth;
        const sx = cx + Math.sin(angle) * maxR * 0.72;
        const sy = ry - Math.cos(angle) * maxR * 0.72;

        ctx.beginPath();
        ctx.moveTo(cx, ry);
        ctx.lineTo(sx, sy);
        ctx.strokeStyle = `rgba(10,132,255,${(0.42 * weights.spatial).toFixed(3)})`;
        ctx.stroke();

        ctx.beginPath();
        ctx.arc(sx, sy, 7, 0, Math.PI * 2);
        ctx.fillStyle = `rgba(10,132,255,${weights.spatial.toFixed(3)})`;
        ctx.fill();
      }
    },
  };
}
