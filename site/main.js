/**
 * Audiorist Flagship Showcase — Three.js 3D Acoustic Stage, Scroll Choreography & Live Studio Console
 * Pure math helpers are exported at top-level so they can be verified deterministically in Node.
 */

const THREE_CDN_URL = "https://cdn.jsdelivr.net/npm/three@0.170.0/build/three.module.js";

// ============================================================================
// Pure Audio, DSP & Scroll Choreography Helpers (Node-verifiable)
// ============================================================================

const MIN_GAIN_DB = -96.0;
const MAX_GAIN_DB = 12.0;

/** Exact Audiorist piecewise fader taper from src/ui/theme.rs (unity 0 dB = 0.80). */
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
 * Evaluates Audiorist's 8-band studio EQ transfer curve in dB at frequency `freqHz`.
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

/**
 * Resolves Wave Link matrix cell state cleanly (mirrors `MatrixCell::resolve` in src/ui/pages/matrix_mixer.rs).
 */
export function resolveMatrixCellState(routed, muted) {
  if (!routed) return "unrouted";
  return muted ? "muted" : "active";
}

/**
 * Formats recording elapsed seconds as zero-padded `MM:SS` for the Studio Dock WAV recorder.
 */
export function formatClockSec(totalSec) {
  const safe = Number.isFinite(totalSec) && totalSec > 0 ? Math.floor(totalSec) : 0;
  const mins = Math.floor(safe / 60);
  const secs = safe % 60;
  return `${String(mins).padStart(2, "0")}:${String(secs).padStart(2, "0")}`;
}

export const SUPPORT_SPONSORS_URL = "https://github.com/sponsors/Ry0x7";
export const SUPPORT_KOFI_URL = "https://ko-fi.com/ry0x7";
export const SUPPORT_POPUP_STORAGE_KEY = "audiorist.supportPopup.v1";
export const SUPPORT_POPUP_DELAY_MS = 25_000;
export const SUPPORT_POPUP_MIN_INTERACTION_MS = 8_000;
export const SUPPORT_POPUP_SNOOZE_MS = 7 * 24 * 60 * 60 * 1000;
export const SUPPORT_POPUP_THANKED_MS = 30 * 24 * 60 * 60 * 1000;

/**
 * Safely parses stored Ko-fi popup preference state from localStorage.
 */
export function parseSupportPopupState(raw) {
  const fallback = { dismissedForever: false, snoozedUntil: 0 };
  if (typeof raw !== "string" || !raw.trim()) return fallback;
  try {
    const parsed = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object") return fallback;
    const dismissedForever = parsed.dismissedForever === true;
    const snoozedUntil =
      typeof parsed.snoozedUntil === "number" &&
      Number.isFinite(parsed.snoozedUntil) &&
      parsed.snoozedUntil > 0
        ? parsed.snoozedUntil
        : 0;
    return { dismissedForever, snoozedUntil };
  } catch {
    return fallback;
  }
}

/**
 * Returns true only when neither permanent opt-out nor snooze/thanked cooldown is active.
 */
export function shouldShowSupportPopup(state, nowMs = Date.now()) {
  if (state?.dismissedForever === true) return false;
  if (
    typeof state?.snoozedUntil === "number" &&
    Number.isFinite(state.snoozedUntil) &&
    nowMs < state.snoozedUntil
  ) {
    return false;
  }
  return true;
}

/**
 * Computes the next support popup preference state after user action ("later" | "close" | "sponsors" | "kofi" | "never").
 */
export function applySupportPopupAction(_state, action, nowMs = Date.now()) {
  const safeNow = Number.isFinite(nowMs) ? nowMs : Date.now();
  if (action === "never") {
    return { dismissedForever: true, snoozedUntil: 0 };
  }
  if (action === "sponsors" || action === "kofi") {
    return { dismissedForever: false, snoozedUntil: safeNow + SUPPORT_POPUP_THANKED_MS };
  }
  return { dismissedForever: false, snoozedUntil: safeNow + SUPPORT_POPUP_SNOOZE_MS };
}

// ============================================================================
// Interactive Console Data & Voice Presets
// ============================================================================

const MATRIX_MIXES = [
  { id: "my", title: "My Mix", sub: "A1 · IEM / Headset", tag: "A1", muted: false },
  { id: "stream", title: "Stream Mix", sub: "B1 · OBS / Twitch", tag: "B1", muted: false },
  { id: "micfx", title: "MicFX", sub: "Custom · VB-Cable", tag: "C1", muted: false },
];

const INITIAL_CHANNELS = [
  {
    id: "mic",
    name: "Mic · Focusrite",
    source: "Ch 1 (XLR) · 48V",
    icon: "mic",
    dspActive: true,
    baseEnergy: 0.66,
    phase: 0.4,
    sends: {
      my: { routed: false, muted: false, gainDb: -6.0 },
      stream: { routed: true, muted: false, gainDb: -1.8 },
      micfx: { routed: true, muted: false, gainDb: 0.0 },
    },
  },
  {
    id: "spotify",
    name: "Spotify",
    source: "Spotify.exe · Process Loopback",
    icon: "music",
    dspActive: true,
    baseEnergy: 0.74,
    phase: 1.7,
    sends: {
      my: { routed: true, muted: false, gainDb: -8.2 },
      stream: { routed: true, muted: true, gainDb: -12.0 },
      micfx: { routed: false, muted: false, gainDb: 0.0 },
    },
  },
  {
    id: "discord",
    name: "Discord",
    source: "Discord.exe · Echo-Free",
    icon: "chat",
    dspActive: false,
    baseEnergy: 0.58,
    phase: 3.1,
    sends: {
      my: { routed: true, muted: false, gainDb: -3.4 },
      stream: { routed: true, muted: false, gainDb: -4.0 },
      micfx: { routed: false, muted: false, gainDb: 0.0 },
    },
  },
  {
    id: "brave",
    name: "Brave",
    source: "brave.exe · Isolated",
    icon: "globe",
    dspActive: false,
    baseEnergy: 0.44,
    phase: 4.4,
    sends: {
      my: { routed: true, muted: false, gainDb: -10.5 },
      stream: { routed: true, muted: false, gainDb: -10.5 },
      micfx: { routed: false, muted: false, gainDb: 0.0 },
    },
  },
  {
    id: "game",
    name: "Game",
    source: "cs2.exe · Process Loopback",
    icon: "game",
    dspActive: true,
    baseEnergy: 0.78,
    phase: 5.5,
    sends: {
      my: { routed: true, muted: false, gainDb: -5.2 },
      stream: { routed: true, muted: false, gainDb: -7.0 },
      micfx: { routed: false, muted: false, gainDb: 0.0 },
    },
  },
];

const POTATO_BUS_IDS = ["A1", "A2", "A3", "A4", "A5", "B1", "B2", "B3"];

const INITIAL_POTATO_STRIPS = [
  {
    id: "mic",
    kind: "hw",
    name: "Mic XLR",
    tag: "IN 1",
    source: "Focusrite Ch 1",
    gainDb: -1.5,
    muted: false,
    solo: false,
    baseEnergy: 0.68,
    phase: 0.4,
    hwBadges: ["Ch 1 XLR", "48V", "AEC"],
    buses: { A1: false, A2: false, A3: false, A4: false, A5: false, B1: true, B2: true, B3: false },
    quickFx: { rnnoise: true, eq: true, deesser: true, antifb: true, comp: true, spatial: false },
    appSessions: [],
  },
  {
    id: "aux",
    kind: "hw",
    name: "Aux Line",
    tag: "IN 2",
    source: "USB DAC Line In",
    gainDb: -6.0,
    muted: false,
    solo: false,
    baseEnergy: 0.42,
    phase: 1.3,
    hwBadges: ["Stereo", "20ms Jitter"],
    buses: { A1: true, A2: true, A3: false, A4: false, A5: false, B1: false, B2: false, B3: false },
    quickFx: { rnnoise: false, eq: true, deesser: false, antifb: false, comp: false, spatial: false },
    appSessions: [],
  },
  {
    id: "headset",
    kind: "hw",
    name: "Chat Mic",
    tag: "IN 3",
    source: "Unassigned / Spare",
    gainDb: -18.0,
    muted: true,
    solo: false,
    baseEnergy: 0.16,
    phase: 2.1,
    hwBadges: ["Standby"],
    buses: { A1: false, A2: false, A3: false, A4: false, A5: false, B1: false, B2: false, B3: false },
    quickFx: { rnnoise: true, eq: false, deesser: false, antifb: false, comp: true, spatial: false },
    appSessions: [],
  },
  {
    id: "vaio",
    kind: "virt",
    name: "VAIO Main",
    tag: "VAIO",
    source: "Games + Browser",
    gainDb: -4.5,
    muted: false,
    solo: false,
    baseEnergy: 0.76,
    phase: 3.1,
    buses: { A1: true, A2: true, A3: false, A4: false, A5: false, B1: true, B2: false, B3: false },
    quickFx: { rnnoise: false, eq: true, deesser: false, antifb: false, comp: false, spatial: true },
    appSessions: [
      { id: "cs2", name: "CS2", vol: 84, muted: false },
      { id: "brave", name: "Brave", vol: 66, muted: false },
    ],
  },
  {
    id: "vaio_aux",
    kind: "virt",
    name: "VAIO Aux",
    tag: "AUX",
    source: "Music Media",
    gainDb: -8.0,
    muted: false,
    solo: false,
    baseEnergy: 0.72,
    phase: 4.5,
    buses: { A1: true, A2: true, A3: false, A4: false, A5: false, B1: false, B2: false, B3: false },
    quickFx: { rnnoise: false, eq: true, deesser: false, antifb: false, comp: false, spatial: false },
    appSessions: [
      { id: "spotify", name: "Spotify", vol: 78, muted: false },
      { id: "tidal", name: "TIDAL", vol: 90, muted: false },
    ],
  },
  {
    id: "vaio3",
    kind: "virt",
    name: "VAIO 3",
    tag: "V3",
    source: "Voice Comms",
    gainDb: -2.2,
    muted: false,
    solo: false,
    baseEnergy: 0.56,
    phase: 5.5,
    buses: { A1: true, A2: false, A3: false, A4: false, A5: false, B1: true, B2: false, B3: true },
    quickFx: { rnnoise: false, eq: true, deesser: true, antifb: false, comp: true, spatial: false },
    appSessions: [
      { id: "discord", name: "Discord", vol: 92, muted: false },
    ],
  },
];

const INITIAL_POTATO_BUSES = [
  { id: "A1", dev: "IEM DAC", muted: false, level: 0.25 },
  { id: "A2", dev: "Speakers", muted: false, level: 0.2 },
  { id: "A3", dev: "HDMI", muted: false, level: 0.02 },
  { id: "A4", dev: "Aux Out", muted: false, level: 0.02 },
  { id: "A5", dev: "Spare", muted: true, level: 0.01 },
  { id: "B1", dev: "Stream", muted: false, level: 0.24 },
  { id: "B2", dev: "MicFX", muted: false, level: 0.18 },
  { id: "B3", dev: "VAIO 3", muted: false, level: 0.12 },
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
    workspace: "wavelink",
    potatoAppsDisplay: "inline",
    potatoDockOpen: true,
    dockFftStyle: "bars",
    dockBitDepth: "16",
    dockRecording: false,
    dockRecElapsedSec: 0,
    dockRecAccum: 0,
    selectedPotatoId: "mic",
    padEnergy: 0,
    hearing: "my-mix",
    output: "iem",
    masterEnergy: 0.62,
    matrixMixes: MATRIX_MIXES.map((m) => ({ ...m })),
    channels: INITIAL_CHANNELS.map((ch) => ({
      ...ch,
      sends: {
        my: { ...ch.sends.my },
        stream: { ...ch.sends.stream },
        micfx: { ...ch.sends.micfx },
      },
      meterL: 0.25,
      meterR: 0.23,
      peakL: 0.3,
      peakR: 0.28,
    })),
    potatoStrips: INITIAL_POTATO_STRIPS.map((s) => ({
      ...s,
      buses: { ...s.buses },
      quickFx: { ...s.quickFx },
      appSessions: s.appSessions.map((a) => ({ ...a })),
      meterL: 0.25,
      meterR: 0.24,
      peakL: 0.3,
      peakR: 0.29,
    })),
    potatoMasterBuses: INITIAL_POTATO_BUSES.map((b) => ({ ...b })),
    eqBands: VOICE_PRESETS.broadcast.map((b) => ({ ...b })),
    selectedBandIdx: 4,
    fftBins: new Float32Array(32).fill(0.24),
    dockFftBins: new Float32Array(32).fill(0.22),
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
  initSupportPopup(appState);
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

function initSupportPopup(appState) {
  const popup = document.getElementById("support-popup");
  if (!popup) return;

  const navSupportBtn = document.getElementById("nav-support-btn");
  const btnClose = document.getElementById("support-popup-close");
  const btnLater = document.getElementById("support-popup-later");
  const btnNever = document.getElementById("support-popup-never");
  const btnSponsors = document.getElementById("support-popup-sponsors");
  const btnKofi = document.getElementById("support-popup-kofi");
  const consoleFrame = document.getElementById("console-frame");
  const installSection = document.getElementById("install");
  const sponsorSection = document.getElementById("sponsor");

  const readState = () => {
    try {
      return parseSupportPopupState(window.localStorage.getItem(SUPPORT_POPUP_STORAGE_KEY));
    } catch {
      return { dismissedForever: false, snoozedUntil: 0 };
    }
  };

  const writeState = (nextState) => {
    try {
      window.localStorage.setItem(SUPPORT_POPUP_STORAGE_KEY, JSON.stringify(nextState));
    } catch {
      // Ignore storage quota or private browsing errors
    }
  };

  let previewMode = false;
  try {
    previewMode = new URLSearchParams(window.location.search).get("previewSupportPopup") === "1";
  } catch {
    previewMode = false;
  }

  let currentState = readState();
  let timerId = 0;
  let shown = false;
  let closedThisSession = false;
  let engaged = false;
  let sponsorVisible = false;
  let accumulatedVisibleMs = 0;
  let visibleStartMs = document.hidden ? null : performance.now();
  let sponsorObserver = null;

  const clearPendingTimer = () => {
    if (timerId) {
      window.clearTimeout(timerId);
      timerId = 0;
    }
  };

  const cleanupEngagementWatchers = () => {
    window.removeEventListener("scroll", onEngageScroll);
    if (consoleFrame) {
      consoleFrame.removeEventListener("pointerdown", markEngaged);
      consoleFrame.removeEventListener("keydown", markEngaged);
    }
    if (installSection) {
      installSection.removeEventListener("pointerdown", markEngaged);
    }
    if (sponsorObserver) {
      sponsorObserver.disconnect();
      sponsorObserver = null;
    }
  };

  const syncAriaExpanded = (expanded) => {
    if (navSupportBtn) {
      navSupportBtn.setAttribute("aria-expanded", String(expanded));
    }
  };

  const openPopup = ({ force = false, immediate = false } = {}) => {
    if (!force && (shown || closedThisSession)) return;
    shown = true;
    clearPendingTimer();
    cleanupEngagementWatchers();
    popup.hidden = false;
    syncAriaExpanded(true);
    if (immediate || previewMode || appState.reducedMotion) {
      popup.classList.add("is-open");
    } else {
      window.requestAnimationFrame(() => {
        popup.classList.add("is-open");
      });
    }
  };

  const hidePopupWithoutSaving = () => {
    popup.classList.remove("is-open");
    popup.hidden = true;
    syncAriaExpanded(false);
  };

  const dismissPopup = (action) => {
    clearPendingTimer();
    cleanupEngagementWatchers();
    closedThisSession = true;
    currentState = applySupportPopupAction(currentState, action, Date.now());
    writeState(currentState);
    hidePopupWithoutSaving();
  };

  const targetDelayMs = () =>
    engaged ? SUPPORT_POPUP_MIN_INTERACTION_MS : SUPPORT_POPUP_DELAY_MS;

  const currentVisibleElapsedMs = () =>
    accumulatedVisibleMs + (visibleStartMs !== null ? performance.now() - visibleStartMs : 0);

  const scheduleIfEligible = () => {
    if (shown || closedThisSession || document.hidden) return;
    clearPendingTimer();
    const remaining = targetDelayMs() - currentVisibleElapsedMs();
    if (remaining <= 0) {
      if (!sponsorVisible) {
        openPopup();
      }
      return;
    }
    timerId = window.setTimeout(() => {
      timerId = 0;
      scheduleIfEligible();
    }, Math.ceil(remaining));
  };

  function markEngaged() {
    if (engaged || shown || closedThisSession) return;
    engaged = true;
    scheduleIfEligible();
  }

  function onEngageScroll() {
    const maxScroll = document.documentElement.scrollHeight - window.innerHeight;
    if (maxScroll > 0 && window.scrollY / maxScroll >= 0.35) {
      markEngaged();
    }
  }

  if (btnClose) btnClose.addEventListener("click", () => dismissPopup("close"));
  if (btnLater) btnLater.addEventListener("click", () => dismissPopup("later"));
  if (btnNever) btnNever.addEventListener("click", () => dismissPopup("never"));
  if (btnSponsors) btnSponsors.addEventListener("click", () => dismissPopup("sponsors"));
  if (btnKofi) btnKofi.addEventListener("click", () => dismissPopup("kofi"));

  if (navSupportBtn) {
    navSupportBtn.addEventListener("click", (ev) => {
      ev.preventDefault();
      if (!popup.hidden) {
        hidePopupWithoutSaving();
      } else {
        openPopup({ force: true, immediate: appState.reducedMotion });
      }
    });
  }

  document.addEventListener("keydown", (ev) => {
    if (ev.key === "Escape" && !popup.hidden) {
      dismissPopup("close");
    }
  });

  if (previewMode) {
    openPopup({ force: true, immediate: true });
    return;
  }

  if (!shouldShowSupportPopup(currentState, Date.now())) {
    return;
  }

  window.addEventListener("scroll", onEngageScroll, { passive: true });
  if (consoleFrame) {
    consoleFrame.addEventListener("pointerdown", markEngaged, { once: true, passive: true });
    consoleFrame.addEventListener("keydown", markEngaged, { once: true, passive: true });
  }
  if (installSection) {
    installSection.addEventListener("pointerdown", markEngaged, { once: true, passive: true });
  }

  if (sponsorSection && typeof IntersectionObserver !== "undefined") {
    sponsorObserver = new IntersectionObserver(
      (entries) => {
        sponsorVisible = entries.some((entry) => entry.isIntersecting);
        if (!sponsorVisible) {
          scheduleIfEligible();
        }
      },
      { threshold: 0.1 },
    );
    sponsorObserver.observe(sponsorSection);
  }

  document.addEventListener("visibilitychange", () => {
    if (shown || closedThisSession) return;
    if (document.hidden) {
      if (visibleStartMs !== null) {
        accumulatedVisibleMs += performance.now() - visibleStartMs;
        visibleStartMs = null;
      }
      clearPendingTimer();
    } else {
      visibleStartMs = performance.now();
      scheduleIfEligible();
    }
  });

  scheduleIfEligible();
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
    setup: document.getElementById("install-panel-setup"),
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
// Interactive Live Audiorist Studio Console
// ============================================================================

function initStudioConsole(appState) {
  const frame = document.getElementById("console-frame");
  const matrixGrid = document.getElementById("matrix-grid");
  const potatoDesk = document.getElementById("potato-desk");
  const workspaceToggle = document.getElementById("workspace-toggle");
  const potatoBarControls = document.getElementById("potato-bar-controls");
  const potatoDock = document.getElementById("potato-studio-dock");
  const potatoDockToggle = document.getElementById("potato-dock-toggle");
  const eqCanvas = document.getElementById("eq-canvas");
  const dockFftCanvas = document.getElementById("dock-fft-canvas");
  const radarCanvas = document.getElementById("radar-canvas");
  let userInputCallback = () => {};

  if (!frame || !matrixGrid || !potatoDesk) {
    return { tick() {}, onUserInput() {} };
  }

  // Theme Switcher (8 curated Audiorist themes)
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
  const syncTopBarControls = () => {
    const isMixer = appState.activeTab === "mixer";
    const isPotato = appState.workspace === "potato";
    if (workspaceToggle) {
      workspaceToggle.style.visibility = isMixer ? "visible" : "hidden";
    }
    if (potatoBarControls) {
      potatoBarControls.hidden = !(isMixer && isPotato);
    }
  };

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
    syncTopBarControls();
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

  // Dual-Workspace Switch (Wave Link Matrix | Voicemeeter Potato)
  const setWorkspace = (mode) => {
    appState.workspace = mode;
    frame.dataset.workspace = mode;
    document.querySelectorAll("[data-workspace-mode]").forEach((b) => {
      const active = b.dataset.workspaceMode === mode;
      b.classList.toggle("is-active", active);
      b.setAttribute("aria-pressed", String(active));
    });
    const wlEl = document.getElementById("workspace-wavelink");
    const potEl = document.getElementById("workspace-potato");
    if (wlEl) wlEl.hidden = mode !== "wavelink";
    if (potEl) potEl.hidden = mode !== "potato";
    syncTopBarControls();
    updateRouteSummary();
    userInputCallback();
  };

  document.querySelectorAll("[data-workspace-mode]").forEach((btn) => {
    btn.addEventListener("click", () => setWorkspace(btn.dataset.workspaceMode));
  });

  // Potato Apps Display Toggle (Inline | Compact) & Dock Collapse Toggle
  document.querySelectorAll("[data-potato-apps]").forEach((btn) => {
    btn.addEventListener("click", () => {
      appState.potatoAppsDisplay = btn.dataset.potatoApps;
      document.querySelectorAll("[data-potato-apps]").forEach((b) => {
        const active = b.dataset.potatoApps === appState.potatoAppsDisplay;
        b.classList.toggle("is-active", active);
        b.setAttribute("aria-pressed", String(active));
      });
      renderPotatoDesk();
      userInputCallback();
    });
  });

  if (potatoDockToggle && potatoDock) {
    potatoDockToggle.addEventListener("click", () => {
      appState.potatoDockOpen = !appState.potatoDockOpen;
      potatoDock.hidden = !appState.potatoDockOpen;
      potatoDockToggle.classList.toggle("is-active", appState.potatoDockOpen);
      potatoDockToggle.setAttribute("aria-pressed", String(appState.potatoDockOpen));
      userInputCallback();
    });
  }

  // Hearing & Output Switches
  const updateRouteSummary = () => {
    const summaryEl = document.getElementById("master-route-summary");
    if (!summaryEl) return;
    const wsLabel = appState.workspace === "potato" ? "POTATO" : "WAVE LINK";
    const outMap = { iem: "A1 · IEM", speakers: "A2 · SPEAKERS", both: "A1+A2 · DUAL" };
    const hearMap = { "my-mix": "MY MIX", stream: "STREAM", both: "MY MIX + STREAM" };
    summaryEl.textContent = `${wsLabel} · ${outMap[appState.output]} · ${hearMap[appState.hearing]}`;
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

  // ==========================================================================
  // Workspace 1: Wave Link Routing Matrix (Channels x Mixes + Capsule Faders)
  // ==========================================================================
  const matrixCellRefs = new Map();

  function renderWaveLinkMatrix() {
    matrixCellRefs.clear();
    matrixGrid.innerHTML = "";

    const headerRow = document.createElement("div");
    headerRow.className = "matrix-header-row";
    headerRow.innerHTML = `<div class="matrix-corner mono"><span>CHANNELS (5)</span><span>CAPSULE SEND</span></div>`;

    appState.matrixMixes.forEach((mix) => {
      const head = document.createElement("div");
      head.className = "matrix-mix-head";
      head.innerHTML = `
        <div>
          <span class="matrix-mix-title">${mix.title}</span>
          <span class="matrix-mix-sub mono">${mix.sub}</span>
        </div>
        <div class="tile-actions-left">
          <span class="matrix-mix-tag mono">${mix.tag}</span>
          <button type="button" class="matrix-mix-mute-btn mono ${mix.muted ? "is-on" : ""}" aria-label="Mute ${mix.title}" aria-pressed="${mix.muted}">M</button>
        </div>
      `;
      head.querySelector(".matrix-mix-mute-btn").addEventListener("click", () => {
        mix.muted = !mix.muted;
        renderWaveLinkMatrix();
        userInputCallback();
      });
      headerRow.appendChild(head);
    });
    matrixGrid.appendChild(headerRow);

    appState.channels.forEach((ch) => {
      const row = document.createElement("div");
      row.className = "matrix-row";

      const chCell = document.createElement("div");
      chCell.className = "matrix-ch-cell";
      chCell.innerHTML = `
        <span class="channel-icon" aria-hidden="true">${CHANNEL_ICONS[ch.icon] || ""}</span>
        <div class="channel-meta">
          <span class="channel-name">${ch.name}</span>
          <span class="channel-source mono">${ch.source}</span>
        </div>
        <span class="iso-status-dot" title="${ch.dspActive ? "DSP chain active" : "Direct clean pass"}" style="opacity: ${ch.dspActive ? 1 : 0.3}"></span>
      `;
      row.appendChild(chCell);

      appState.matrixMixes.forEach((mix) => {
        const send = ch.sends[mix.id];
        const cellState = resolveMatrixCellState(send.routed, send.muted);
        const tile = document.createElement("div");
        const key = `${ch.id}:${mix.id}`;

        if (cellState === "unrouted") {
          tile.className = "matrix-tile is-unrouted";
          tile.setAttribute("role", "button");
          tile.setAttribute("tabindex", "0");
          tile.setAttribute("aria-label", `Route ${ch.name} to ${mix.title}`);
          tile.innerHTML = `<span class="matrix-route-cue mono">+ Route to ${mix.title}</span>`;
          const routeNow = () => {
            send.routed = true;
            send.muted = false;
            renderWaveLinkMatrix();
            userInputCallback();
          };
          tile.addEventListener("click", routeNow);
          tile.addEventListener("keydown", (ev) => {
            if (ev.key === "Enter" || ev.key === " ") {
              ev.preventDefault();
              routeNow();
            }
          });
        } else {
          const ratio = gainDbToRatio(send.gainDb);
          const pct = `${(ratio * 100).toFixed(1)}%`;
          tile.className = `matrix-tile${cellState === "muted" ? " is-muted" : ""}`;
          tile.innerHTML = `
            <div class="matrix-tile-top">
              <div class="tile-actions-left">
                <button type="button" class="tile-mute-btn mono ${send.muted ? "is-on" : ""}" aria-label="Mute ${ch.name} in ${mix.title}" aria-pressed="${send.muted}">M</button>
                <button type="button" class="tile-unroute-btn mono" aria-label="Unroute ${ch.name} from ${mix.title}" title="Unroute">Off</button>
              </div>
              <span class="tile-db mono tabular" data-role="db">${formatDb(send.gainDb)}</span>
            </div>
            <div
              class="capsule-track"
              role="slider"
              tabindex="0"
              aria-label="${ch.name} ${mix.title} gain"
              aria-valuemin="${MIN_GAIN_DB}"
              aria-valuemax="${MAX_GAIN_DB}"
              aria-valuenow="${send.gainDb}"
              aria-valuetext="${formatDb(send.gainDb)}"
            >
              <div class="capsule-meter" data-role="meter"></div>
              <div class="capsule-fill" data-role="fill" style="width:${pct}"></div>
              <div class="capsule-unity" title="0.0 dB Unity"></div>
              <div class="capsule-thumb" data-role="thumb" style="left:${pct}"></div>
            </div>
          `;

          const refs = {
            db: tile.querySelector('[data-role="db"]'),
            track: tile.querySelector(".capsule-track"),
            meter: tile.querySelector('[data-role="meter"]'),
            fill: tile.querySelector('[data-role="fill"]'),
            thumb: tile.querySelector('[data-role="thumb"]'),
          };
          matrixCellRefs.set(key, refs);

          const syncTileSlider = () => {
            const r = gainDbToRatio(send.gainDb);
            const p = `${(r * 100).toFixed(1)}%`;
            refs.db.textContent = formatDb(send.gainDb);
            refs.fill.style.width = p;
            refs.thumb.style.left = p;
            refs.track.setAttribute("aria-valuenow", String(send.gainDb));
            refs.track.setAttribute("aria-valuetext", formatDb(send.gainDb));
          };

          const updateFromPointer = (ev) => {
            const rect = refs.track.getBoundingClientRect();
            const r = clamp((ev.clientX - rect.left) / Math.max(1, rect.width), 0, 1);
            send.gainDb = ratioToGainDb(r);
            syncTileSlider();
            userInputCallback();
          };

          refs.track.addEventListener("pointerdown", (ev) => {
            ev.preventDefault();
            refs.track.setPointerCapture(ev.pointerId);
            updateFromPointer(ev);
          });
          refs.track.addEventListener("pointermove", (ev) => {
            if (refs.track.hasPointerCapture(ev.pointerId)) {
              updateFromPointer(ev);
            }
          });
          refs.track.addEventListener("dblclick", () => {
            send.gainDb = 0.0;
            syncTileSlider();
            userInputCallback();
          });
          refs.track.addEventListener("keydown", (ev) => {
            let delta = 0;
            if (ev.key === "ArrowUp" || ev.key === "ArrowRight") delta = 1.5;
            else if (ev.key === "ArrowDown" || ev.key === "ArrowLeft") delta = -1.5;
            else if (ev.key === "Home") {
              ev.preventDefault();
              send.gainDb = MIN_GAIN_DB;
              syncTileSlider();
              userInputCallback();
              return;
            } else if (ev.key === "End") {
              ev.preventDefault();
              send.gainDb = 0.0;
              syncTileSlider();
              userInputCallback();
              return;
            }
            if (delta !== 0) {
              ev.preventDefault();
              send.gainDb = clamp(Math.round((send.gainDb + delta) * 10) / 10, MIN_GAIN_DB, MAX_GAIN_DB);
              syncTileSlider();
              userInputCallback();
            }
          });

          tile.querySelector(".tile-mute-btn").addEventListener("click", () => {
            send.muted = !send.muted;
            renderWaveLinkMatrix();
            userInputCallback();
          });
          tile.querySelector(".tile-unroute-btn").addEventListener("click", () => {
            send.routed = false;
            renderWaveLinkMatrix();
            userInputCallback();
          });
        }
        row.appendChild(tile);
      });

      matrixGrid.appendChild(row);
    });
  }

  // ==========================================================================
  // Workspace 2: 1-Screen Voicemeeter Potato Console + Master Rack + Dock
  // ==========================================================================
  const potatoStripRefs = new Map();
  const potatoMasterRefs = new Map();

  function syncDockQuickFx() {
    const strip = appState.potatoStrips.find((s) => s.id === appState.selectedPotatoId) || appState.potatoStrips[0];
    const lbl = document.getElementById("dock-strip-label");
    if (lbl && strip) lbl.textContent = strip.name;
    document.querySelectorAll("#dock-quickfx [data-qfx]").forEach((btn) => {
      const key = btn.dataset.qfx;
      const on = Boolean(strip && strip.quickFx && strip.quickFx[key]);
      btn.classList.toggle("is-on", on);
      btn.setAttribute("aria-pressed", String(on));
    });
  }

  function renderPotatoDesk() {
    potatoStripRefs.clear();
    potatoMasterRefs.clear();
    potatoDesk.innerHTML = "";

    const stripsGrid = document.createElement("div");
    stripsGrid.className = "potato-strips-grid";

    appState.potatoStrips.forEach((strip, idx) => {
      if (idx === 3) {
        const sep = document.createElement("div");
        sep.className = "potato-section-divider";
        sep.setAttribute("aria-hidden", "true");
        stripsGrid.appendChild(sep);
      }

      const el = document.createElement("div");
      const isSelected = strip.id === appState.selectedPotatoId;
      el.className = `potato-strip${isSelected ? " is-selected" : ""}${strip.muted ? " is-muted" : ""}`;

      let upperHtml = "";
      if (strip.kind === "hw") {
        const chips = strip.hwBadges
          .map((b) => `<span class="potato-hw-chip${b === "Standby" ? "" : " is-on"}">${b}</span>`)
          .join("");
        upperHtml = `<div class="potato-upper-bay"><div class="potato-hw-badges mono">${chips}</div></div>`;
      } else if (appState.potatoAppsDisplay === "compact") {
        const activeCount = strip.appSessions.filter((a) => !a.muted).length;
        upperHtml = `
          <div class="potato-upper-bay">
            <div class="potato-apps-pill mono">
              <span>Apps (${strip.appSessions.length})</span>
              <strong>${activeCount} live</strong>
            </div>
          </div>
        `;
      } else {
        const rowsHtml = strip.appSessions
          .map(
            (app, appIdx) => `
              <div class="potato-app-row mono">
                <span class="potato-app-name" title="${app.name}">${app.name}</span>
                <input type="range" class="potato-app-vol" min="0" max="100" value="${app.vol}" data-app-idx="${appIdx}" aria-label="${app.name} session volume" />
                <button type="button" class="potato-app-mute${app.muted ? " is-on" : ""}" data-app-mute="${appIdx}" aria-label="Mute ${app.name}" aria-pressed="${app.muted}">M</button>
              </div>
            `,
          )
          .join("");
        upperHtml = `<div class="potato-upper-bay"><div class="potato-apps-list">${rowsHtml}</div></div>`;
      }

      const busHtml = POTATO_BUS_IDS.map(
        (b) =>
          `<button type="button" class="potato-bus-btn mono${strip.buses[b] ? " is-on" : ""}" data-bus="${b}" aria-pressed="${strip.buses[b]}">${b}</button>`,
      ).join("");

      const ratio = gainDbToRatio(strip.gainDb);
      const pct = `${(ratio * 100).toFixed(1)}%`;

      el.innerHTML = `
        <div class="potato-strip-head">
          <div class="potato-strip-title-row">
            <span class="potato-strip-name">${strip.name}</span>
            <span class="potato-strip-tag mono">${strip.tag}</span>
          </div>
          <span class="potato-strip-source mono">${strip.source}</span>
        </div>
        ${upperHtml}
        <div class="potato-bus-grid">${busHtml}</div>
        <div class="fader-stage potato-fader-stage">
          <div
            class="fader-track-wrap"
            role="slider"
            tabindex="0"
            aria-label="${strip.name} fader"
            aria-valuemin="${MIN_GAIN_DB}"
            aria-valuemax="${MAX_GAIN_DB}"
            aria-valuenow="${strip.gainDb}"
            aria-valuetext="${formatDb(strip.gainDb)}"
            data-role="slider"
          >
            <div class="fader-track">
              <div class="fader-unity-tick" title="0.0 dB Unity"></div>
              <div class="fader-fill" data-role="fill" style="height:${pct}"></div>
              <div class="fader-thumb" data-role="thumb" style="bottom:${pct}"></div>
            </div>
          </div>
          <div class="stereo-meter" aria-hidden="true">
            <div class="meter-col"><div class="meter-bar" data-role="bar-l"></div></div>
            <div class="meter-col"><div class="meter-bar" data-role="bar-r"></div></div>
          </div>
        </div>
        <div class="potato-strip-db mono tabular" data-role="db">${formatDb(strip.gainDb)}</div>
        <div class="potato-footer-btns mono">
          <button type="button" class="ch-btn${strip.muted ? " is-mute-on" : ""}" data-action="mute" aria-pressed="${strip.muted}">M</button>
          <button type="button" class="ch-btn${strip.solo ? " is-solo-on" : ""}" data-action="solo" aria-pressed="${strip.solo}">S</button>
        </div>
      `;

      const refs = {
        root: el,
        db: el.querySelector('[data-role="db"]'),
        slider: el.querySelector('[data-role="slider"]'),
        fill: el.querySelector('[data-role="fill"]'),
        thumb: el.querySelector('[data-role="thumb"]'),
        barL: el.querySelector('[data-role="bar-l"]'),
        barR: el.querySelector('[data-role="bar-r"]'),
      };
      potatoStripRefs.set(strip.id, refs);

      const syncStripFader = () => {
        const r = gainDbToRatio(strip.gainDb);
        const p = `${(r * 100).toFixed(1)}%`;
        refs.db.textContent = formatDb(strip.gainDb);
        refs.fill.style.height = p;
        refs.thumb.style.bottom = p;
        refs.slider.setAttribute("aria-valuenow", String(strip.gainDb));
        refs.slider.setAttribute("aria-valuetext", formatDb(strip.gainDb));
      };

      const selectStrip = () => {
        if (appState.selectedPotatoId !== strip.id) {
          appState.selectedPotatoId = strip.id;
          document.querySelectorAll(".potato-strip").forEach((card, i) => {
            const targetStrip = appState.potatoStrips[i];
            if (targetStrip) card.classList.toggle("is-selected", targetStrip.id === strip.id);
          });
          syncDockQuickFx();
        }
      };

      el.addEventListener("pointerdown", () => selectStrip());

      const updateFaderFromPointer = (ev) => {
        const rect = refs.slider.getBoundingClientRect();
        const r = clamp(1 - (ev.clientY - rect.top) / Math.max(1, rect.height), 0, 1);
        strip.gainDb = ratioToGainDb(r);
        syncStripFader();
        userInputCallback();
      };

      refs.slider.addEventListener("pointerdown", (ev) => {
        ev.preventDefault();
        selectStrip();
        refs.slider.setPointerCapture(ev.pointerId);
        updateFaderFromPointer(ev);
      });
      refs.slider.addEventListener("pointermove", (ev) => {
        if (refs.slider.hasPointerCapture(ev.pointerId)) {
          updateFaderFromPointer(ev);
        }
      });
      refs.slider.addEventListener("dblclick", () => {
        strip.gainDb = 0.0;
        syncStripFader();
        userInputCallback();
      });
      refs.slider.addEventListener("keydown", (ev) => {
        let delta = 0;
        if (ev.key === "ArrowUp" || ev.key === "ArrowRight") delta = 1.5;
        else if (ev.key === "ArrowDown" || ev.key === "ArrowLeft") delta = -1.5;
        else if (ev.key === "Home") {
          ev.preventDefault();
          strip.gainDb = MIN_GAIN_DB;
          syncStripFader();
          userInputCallback();
          return;
        } else if (ev.key === "End") {
          ev.preventDefault();
          strip.gainDb = 0.0;
          syncStripFader();
          userInputCallback();
          return;
        }
        if (delta !== 0) {
          ev.preventDefault();
          strip.gainDb = clamp(Math.round((strip.gainDb + delta) * 10) / 10, MIN_GAIN_DB, MAX_GAIN_DB);
          syncStripFader();
          userInputCallback();
        }
      });

      el.querySelectorAll("[data-bus]").forEach((btn) => {
        btn.addEventListener("click", (ev) => {
          ev.stopPropagation();
          const b = btn.dataset.bus;
          strip.buses[b] = !strip.buses[b];
          btn.classList.toggle("is-on", strip.buses[b]);
          btn.setAttribute("aria-pressed", String(strip.buses[b]));
          userInputCallback();
        });
      });

      el.querySelector('[data-action="mute"]').addEventListener("click", (ev) => {
        ev.stopPropagation();
        strip.muted = !strip.muted;
        el.classList.toggle("is-muted", strip.muted);
        ev.currentTarget.classList.toggle("is-mute-on", strip.muted);
        ev.currentTarget.setAttribute("aria-pressed", String(strip.muted));
        userInputCallback();
      });

      el.querySelector('[data-action="solo"]').addEventListener("click", (ev) => {
        ev.stopPropagation();
        strip.solo = !strip.solo;
        ev.currentTarget.classList.toggle("is-solo-on", strip.solo);
        ev.currentTarget.setAttribute("aria-pressed", String(strip.solo));
        userInputCallback();
      });

      el.querySelectorAll("[data-app-idx]").forEach((rng) => {
        rng.addEventListener("input", () => {
          const idxApp = Number(rng.dataset.appIdx);
          if (strip.appSessions[idxApp]) {
            strip.appSessions[idxApp].vol = Number(rng.value);
            userInputCallback();
          }
        });
      });

      el.querySelectorAll("[data-app-mute]").forEach((btn) => {
        btn.addEventListener("click", (ev) => {
          ev.stopPropagation();
          const idxApp = Number(btn.dataset.appMute);
          const sess = strip.appSessions[idxApp];
          if (sess) {
            sess.muted = !sess.muted;
            btn.classList.toggle("is-on", sess.muted);
            btn.setAttribute("aria-pressed", String(sess.muted));
            userInputCallback();
          }
        });
      });

      stripsGrid.appendChild(el);
    });

    // Right Master Rack (HARDWARE OUT A1-A5 + 8-Bus Master Faders)
    const masterRack = document.createElement("aside");
    masterRack.className = "potato-master-rack";
    masterRack.innerHTML = `<span class="rack-eyebrow mono">HARDWARE OUT (A1&ndash;A5)</span>`;

    const hwGrid = document.createElement("div");
    hwGrid.className = "potato-hw-out-grid mono";
    appState.potatoMasterBuses.slice(0, 5).forEach((bus) => {
      const slot = document.createElement("div");
      slot.className = "potato-hw-slot";
      slot.innerHTML = `<strong>${bus.id}</strong><span>${bus.dev}</span>`;
      hwGrid.appendChild(slot);
    });
    masterRack.appendChild(hwGrid);

    const busLabel = document.createElement("span");
    busLabel.className = "rack-eyebrow mono";
    busLabel.textContent = "MASTER SECTION (A1–A5 · B1–B3)";
    masterRack.appendChild(busLabel);

    const busRow = document.createElement("div");
    busRow.className = "potato-master-buses";
    appState.potatoMasterBuses.forEach((bus) => {
      const col = document.createElement("div");
      col.className = "potato-master-bus";
      col.innerHTML = `
        <div class="master-bus-meter" aria-hidden="true"><div class="master-bus-fill" data-role="bus-fill"></div></div>
        <button type="button" class="master-bus-btn mono${bus.muted ? " is-muted" : ""}" aria-label="Mute bus ${bus.id}" aria-pressed="${bus.muted}">${bus.id}</button>
      `;
      const fill = col.querySelector('[data-role="bus-fill"]');
      potatoMasterRefs.set(bus.id, fill);
      col.querySelector(".master-bus-btn").addEventListener("click", (ev) => {
        bus.muted = !bus.muted;
        ev.currentTarget.classList.toggle("is-muted", bus.muted);
        ev.currentTarget.setAttribute("aria-pressed", String(bus.muted));
        userInputCallback();
      });
      busRow.appendChild(col);
    });
    masterRack.appendChild(busRow);

    potatoDesk.appendChild(stripsGrid);
    potatoDesk.appendChild(masterRack);
    syncDockQuickFx();
  }

  // Wire Potato Bottom Studio Dock controls
  document.querySelectorAll("[data-dock-fft]").forEach((btn) => {
    btn.addEventListener("click", () => {
      appState.dockFftStyle = btn.dataset.dockFft;
      document.querySelectorAll("[data-dock-fft]").forEach((b) => {
        const active = b.dataset.dockFft === appState.dockFftStyle;
        b.classList.toggle("is-active", active);
        b.setAttribute("aria-pressed", String(active));
      });
      userInputCallback();
    });
  });

  document.querySelectorAll("#dock-quickfx [data-qfx]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const strip = appState.potatoStrips.find((s) => s.id === appState.selectedPotatoId);
      if (!strip) return;
      const key = btn.dataset.qfx;
      strip.quickFx[key] = !strip.quickFx[key];
      syncDockQuickFx();
      userInputCallback();
    });
  });

  document.querySelectorAll("#dock-pad-grid [data-pad]").forEach((btn) => {
    btn.addEventListener("click", () => {
      appState.padEnergy = 0.45;
      btn.classList.add("is-playing");
      window.setTimeout(() => btn.classList.remove("is-playing"), 320);
      userInputCallback();
    });
  });

  const recBtn = document.getElementById("dock-rec-btn");
  const recLabel = document.getElementById("dock-rec-label");
  const recClock = document.getElementById("dock-rec-clock");
  const recMeta = document.getElementById("dock-rec-meta");
  const syncRecMeta = () => {
    if (!recMeta) return;
    const depthTxt = appState.dockBitDepth === "32f" ? "32-bit float" : `${appState.dockBitDepth}-bit PCM`;
    recMeta.textContent = `Stream Mix · ${depthTxt} · Lock-free rtrb`;
  };

  document.querySelectorAll("[data-bit-depth]").forEach((btn) => {
    btn.addEventListener("click", () => {
      appState.dockBitDepth = btn.dataset.bitDepth;
      document.querySelectorAll("[data-bit-depth]").forEach((b) => {
        const active = b.dataset.bitDepth === appState.dockBitDepth;
        b.classList.toggle("is-active", active);
        b.setAttribute("aria-pressed", String(active));
      });
      syncRecMeta();
      userInputCallback();
    });
  });

  if (recBtn) {
    recBtn.addEventListener("click", () => {
      appState.dockRecording = !appState.dockRecording;
      if (!appState.dockRecording) {
        appState.dockRecElapsedSec = 0;
        appState.dockRecAccum = 0;
        if (recClock) recClock.textContent = "00:00";
      }
      recBtn.classList.toggle("is-recording", appState.dockRecording);
      recBtn.setAttribute("aria-pressed", String(appState.dockRecording));
      if (recLabel) recLabel.textContent = appState.dockRecording ? "Stop" : "Record";
      userInputCallback();
    });
  }

  renderWaveLinkMatrix();
  renderPotatoDesk();
  syncTopBarControls();
  syncRecMeta();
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

  function drawDockFftCanvas(t) {
    if (!dockFftCanvas || appState.activeTab !== "mixer" || appState.workspace !== "potato" || !appState.potatoDockOpen) {
      return;
    }
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const rect = dockFftCanvas.getBoundingClientRect();
    if (rect.width < 10 || rect.height < 10) return;
    const w = Math.round(rect.width);
    const h = Math.round(rect.height);
    if (dockFftCanvas.width !== Math.round(w * dpr) || dockFftCanvas.height !== Math.round(h * dpr)) {
      dockFftCanvas.width = Math.round(w * dpr);
      dockFftCanvas.height = Math.round(h * dpr);
    }

    const ctx = dockFftCanvas.getContext("2d");
    if (!ctx) return;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

    const pal = readConsoleColors();
    ctx.fillStyle = pal.inset;
    ctx.fillRect(0, 0, w, h);

    const bins = appState.dockFftBins;
    const n = bins.length;
    for (let i = 0; i < n; i++) {
      const target =
        0.14 +
        0.58 *
          Math.exp(-Math.pow((i - 9) / 9, 2)) *
          (0.6 + 0.4 * Math.sin(t * (2.4 + i * 0.19) + i * 0.6)) *
          (0.5 + appState.masterEnergy * 0.78);
      bins[i] += (clamp(target, 0.05, 0.94) - bins[i]) * 0.22;
    }

    if (appState.dockFftStyle === "curve") {
      ctx.beginPath();
      for (let i = 0; i < n; i++) {
        const x = (i / (n - 1)) * w;
        const y = h - bins[i] * (h * 0.86) - 4;
        if (i === 0) ctx.moveTo(x, y);
        else ctx.lineTo(x, y);
      }
      ctx.strokeStyle = pal.accent;
      ctx.lineWidth = 2;
      ctx.stroke();
      ctx.lineTo(w, h);
      ctx.lineTo(0, h);
      ctx.closePath();
      ctx.fillStyle = pal.accent;
      ctx.globalAlpha = 0.2;
      ctx.fill();
      ctx.globalAlpha = 1;
    } else if (appState.dockFftStyle === "mirror") {
      const bw = w / n;
      const mid = h * 0.5;
      ctx.fillStyle = pal.accent;
      for (let i = 0; i < n; i++) {
        const halfH = bins[i] * (h * 0.44);
        ctx.globalAlpha = 0.78;
        ctx.fillRect(i * bw + 1.5, mid - halfH, Math.max(2, bw - 3), halfH * 2);
      }
      ctx.globalAlpha = 1;
    } else {
      const bw = w / n;
      for (let i = 0; i < n; i++) {
        const barH = bins[i] * (h * 0.84);
        ctx.fillStyle = pal.accent;
        ctx.globalAlpha = 0.82;
        ctx.fillRect(i * bw + 1.5, h - barH, Math.max(2, bw - 3), barH);
        ctx.fillStyle = pal.mint;
        ctx.globalAlpha = 0.95;
        ctx.fillRect(i * bw + 1.5, Math.max(2, h - barH - 2), Math.max(2, bw - 3), 2);
      }
      ctx.globalAlpha = 1;
    }
  }

  // Live ballistic meter physics
  const masterBarL = document.getElementById("master-meter-l");
  const masterBarR = document.getElementById("master-meter-r");
  const masterDbEl = document.getElementById("master-db-readout");
  let masterL = 0.25;
  let masterR = 0.24;

  function tick(t, dt, isStaticPass) {
    let sumL = 0;
    let sumR = 0;

    if (appState.padEnergy > 0) {
      appState.padEnergy = Math.max(0, appState.padEnergy - dt * 1.6);
    }

    if (appState.dockRecording && !isStaticPass) {
      appState.dockRecAccum += dt;
      if (appState.dockRecAccum >= 1) {
        const inc = Math.floor(appState.dockRecAccum);
        appState.dockRecAccum -= inc;
        appState.dockRecElapsedSec += inc;
        if (recClock) recClock.textContent = formatClockSec(appState.dockRecElapsedSec);
      }
    }

    if (appState.workspace === "wavelink") {
      const hearMixId = appState.hearing === "stream" ? "stream" : "my";
      appState.channels.forEach((ch) => {
        const wave =
          0.52 +
          0.26 * Math.sin(t * 2.8 + ch.phase) +
          0.14 * Math.sin(t * 6.4 + ch.phase * 1.9) +
          0.08 * Math.cos(t * 11.2 + ch.phase * 0.7);
        const send = ch.sends[hearMixId];
        const audible =
          appState.hearing === "both"
            ? (ch.sends.my.routed && !ch.sends.my.muted) || (ch.sends.stream.routed && !ch.sends.stream.muted)
            : send && send.routed && !send.muted;
        const activeRatio = gainDbToRatio(send ? send.gainDb : -6.0);
        const target = audible ? clamp(ch.baseEnergy * activeRatio * wave * 1.12, 0.01, 0.96) : 0.01;
        ch.meterL = isStaticPass ? target : ch.meterL + (target - ch.meterL) * Math.min(1, dt * 12);
        ch.meterR = ch.meterL;
        if (audible) {
          sumL += ch.meterL * ch.meterL;
          sumR += ch.meterL * ch.meterL;
        }

        if (appState.activeTab === "mixer") {
          appState.matrixMixes.forEach((mix) => {
            const refs = matrixCellRefs.get(`${ch.id}:${mix.id}`);
            if (!refs) return;
            const s = ch.sends[mix.id];
            const cellOn = s.routed && !s.muted && !mix.muted;
            const cellRatio = gainDbToRatio(s.gainDb);
            const cellMeter = cellOn ? clamp(ch.baseEnergy * cellRatio * wave * 1.1, 0.01, 0.96) : 0.01;
            refs.meter.style.transform = `scaleX(${cellMeter.toFixed(3)})`;
          });
        }
      });
    } else {
      const anySolo = appState.potatoStrips.some((s) => s.solo);
      const busAccum = {};
      POTATO_BUS_IDS.forEach((b) => {
        busAccum[b] = 0;
      });

      appState.potatoStrips.forEach((strip) => {
        const gainRatio = gainDbToRatio(strip.gainDb);
        const appActive =
          strip.kind === "hw" || strip.appSessions.some((a) => !a.muted && a.vol > 0);
        const audible = !strip.muted && appActive && (!anySolo || strip.solo);
        const wave =
          0.52 +
          0.26 * Math.sin(t * 2.8 + strip.phase) +
          0.14 * Math.sin(t * 6.4 + strip.phase * 1.9) +
          0.08 * Math.cos(t * 11.2 + strip.phase * 0.7);
        const drift = 0.04 * Math.sin(t * 4.1 + strip.phase);
        const targetL = audible ? clamp(strip.baseEnergy * gainRatio * (wave + drift) * 1.12, 0.01, 0.96) : 0.01;
        const targetR = audible ? clamp(strip.baseEnergy * gainRatio * (wave - drift) * 1.12, 0.01, 0.96) : 0.01;

        if (isStaticPass) {
          strip.meterL = targetL;
          strip.meterR = targetR;
        } else {
          const atk = Math.min(1, dt * 16);
          const rel = Math.min(1, dt * 5.2);
          strip.meterL += (targetL - strip.meterL) * (targetL > strip.meterL ? atk : rel);
          strip.meterR += (targetR - strip.meterR) * (targetR > strip.meterR ? atk : rel);
        }

        if (audible) {
          const energy = (strip.meterL + strip.meterR) * 0.5;
          POTATO_BUS_IDS.forEach((b) => {
            if (strip.buses[b]) busAccum[b] += energy * energy;
          });
          const hearMatch =
            appState.hearing === "both"
              ? strip.buses.A1 || strip.buses.B1
              : appState.hearing === "my-mix"
                ? strip.buses.A1
                : strip.buses.B1;
          if (hearMatch) {
            sumL += strip.meterL * strip.meterL;
            sumR += strip.meterR * strip.meterR;
          }
        }

        const refs = potatoStripRefs.get(strip.id);
        if (refs && appState.activeTab === "mixer") {
          refs.barL.style.transform = `scaleY(${strip.meterL.toFixed(3)})`;
          refs.barR.style.transform = `scaleY(${strip.meterR.toFixed(3)})`;
        }
      });

      appState.potatoMasterBuses.forEach((bus) => {
        const target = bus.muted ? 0.01 : clamp(Math.sqrt(busAccum[bus.id]) * 0.72, 0.02, 0.96);
        bus.level = isStaticPass ? target : bus.level + (target - bus.level) * Math.min(1, dt * 12);
        const fill = potatoMasterRefs.get(bus.id);
        if (fill && appState.activeTab === "mixer") {
          fill.style.transform = `scaleY(${bus.level.toFixed(3)})`;
        }
      });
    }

    const targetMasterL = clamp(Math.sqrt(sumL) * 0.68 + appState.padEnergy, 0.02, 0.96);
    const targetMasterR = clamp(Math.sqrt(sumR) * 0.68 + appState.padEnergy, 0.02, 0.96);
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

    drawDockFftCanvas(t);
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
