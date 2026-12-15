import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const scriptDir = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(scriptDir, "..");

const readRepoFile = (relPath) =>
  fs.readFileSync(path.join(repoRoot, relPath), "utf8");

// ============================================================================
// 1. GitHub Pages Workflow Regression Checks
// ============================================================================

const pagesYml = readRepoFile(".github/workflows/pages.yml");
const jobsIdx = pagesYml.search(/^jobs:\s*$/m);
assert.ok(jobsIdx !== -1, "pages.yml must declare a jobs block");

const jobsSection = pagesYml.slice(jobsIdx);
const buildMatch = jobsSection.match(/^  build:\s*\r?\n([\s\S]*?)(?=^  deploy:\s*\r?\n)/m);
const deployMatch = jobsSection.match(/^  deploy:\s*\r?\n([\s\S]*)$/m);

assert.ok(buildMatch, "pages.yml must define a separate 'build' job before 'deploy'");
assert.ok(deployMatch, "pages.yml must define a 'deploy' job");

const buildBlock = buildMatch[1];
const deployBlock = deployMatch[1];

assert.match(deployBlock, /^\s*needs:\s*build\b/m, "deploy job must depend on build via 'needs: build'");
assert.match(buildBlock, /uses:\s*actions\/checkout@v7\b/, "build job must use actions/checkout@v7");
assert.match(buildBlock, /run:\s*node\s+scripts\/verify-site\.mjs\b/, "build job must run node scripts/verify-site.mjs");
assert.match(buildBlock, /uses:\s*actions\/configure-pages@v6\b/, "build job must use actions/configure-pages@v6");
assert.match(buildBlock, /uses:\s*actions\/upload-pages-artifact@v5\b/, "build job must use actions/upload-pages-artifact@v5");
assert.match(buildBlock, /\bpath:\s*site\b/, "upload-pages-artifact must upload 'site'");
assert.match(buildBlock, /\binclude-hidden-files:\s*true\b/, "upload-pages-artifact must preserve dotfiles like .nojekyll");
assert.doesNotMatch(buildBlock, /actions\/deploy-pages/, "build job must not call deploy-pages");

assert.match(deployBlock, /uses:\s*actions\/deploy-pages@v5\b/, "deploy job must use actions/deploy-pages@v5");
assert.doesNotMatch(deployBlock, /actions\/upload-pages-artifact/, "deploy job must not upload a duplicate pages artifact");

assert.doesNotMatch(
  pagesYml,
  /actions\/(?:checkout|configure-pages|upload-pages-artifact|deploy-pages)@v[34]\b/,
  "pages.yml must not use deprecated v3/v4 Pages or checkout actions",
);

assert.ok(fs.existsSync(path.join(repoRoot, "site/.nojekyll")), "site/.nojekyll must exist");

// ============================================================================
// 2. Pure JS Helpers & Ko-fi Popup State Machine Assertions
// ============================================================================

const mainJsPath = path.join(repoRoot, "site/main.js");
const mainJsUrl = pathToFileURL(mainJsPath).href;
const {
  clamp,
  smoothstep,
  gainDbToRatio,
  ratioToGainDb,
  formatDb,
  formatHz,
  evaluateEqCurveDb,
  computeSpatialMetrics,
  computeStageWeights,
  resolveMatrixCellState,
  formatClockSec,
  SUPPORT_SPONSORS_URL,
  SUPPORT_KOFI_URL,
  SUPPORT_POPUP_STORAGE_KEY,
  SUPPORT_POPUP_DELAY_MS,
  SUPPORT_POPUP_MIN_INTERACTION_MS,
  SUPPORT_POPUP_SNOOZE_MS,
  SUPPORT_POPUP_THANKED_MS,
  parseSupportPopupState,
  shouldShowSupportPopup,
  applySupportPopupAction,
} = await import(mainJsUrl);

assert.equal(clamp(5, 0, 10), 5);
assert.equal(clamp(-2, 0, 10), 0);
assert.equal(clamp(15, 0, 10), 10);
assert.equal(smoothstep(0, 1, 0), 0);
assert.equal(smoothstep(0, 1, 1), 1);
assert.ok(Math.abs(gainDbToRatio(-96) - 0) < 1e-6);
assert.ok(Math.abs(gainDbToRatio(-48) - 0.15) < 1e-6);
assert.ok(Math.abs(gainDbToRatio(0) - 0.8) < 1e-6);
assert.ok(Math.abs(gainDbToRatio(12) - 1.0) < 1e-6);
assert.equal(ratioToGainDb(0), -96);
assert.equal(ratioToGainDb(0.8), 0);
assert.equal(ratioToGainDb(1.0), 12);
assert.equal(formatDb(-96), "-inf dB");
assert.equal(formatDb(0), "0.0 dB");
assert.equal(formatDb(2.5), "+2.5 dB");
assert.equal(formatHz(480), "480 Hz");
assert.equal(formatHz(2800), "2.8 kHz");

const curve = evaluateEqCurveDb(50, [{ type: "hpf", freq: 100, gain: 0, q: 1 }]);
assert.ok(curve < 0 && Number.isFinite(curve));

const sp = computeSpatialMetrics(Math.PI / 2, 1.0);
assert.equal(sp.azimuthDeg, 90);
assert.ok(sp.itdUs > 500 && sp.ildDb < -5);

assert.equal(computeStageWeights(0).hero, 1);
assert.ok(computeStageWeights(0.45).spatial > 0.9);
assert.ok(computeStageWeights(0.95).finale > 0.9);

assert.equal(resolveMatrixCellState(false, false), "unrouted");
assert.equal(resolveMatrixCellState(false, true), "unrouted");
assert.equal(resolveMatrixCellState(true, true), "muted");
assert.equal(resolveMatrixCellState(true, false), "active");

assert.equal(formatClockSec(0), "00:00");
assert.equal(formatClockSec(65), "01:05");
assert.equal(formatClockSec(-5), "00:00");
assert.equal(formatClockSec(Number.NaN), "00:00");

// Dual Support Popup unit tests (GitHub Sponsors + Ko-fi)
assert.equal(SUPPORT_SPONSORS_URL, "https://github.com/sponsors/Ry0x7");
assert.equal(SUPPORT_KOFI_URL, "https://ko-fi.com/ry0x7");
assert.equal(SUPPORT_POPUP_STORAGE_KEY, "audiorist.supportPopup.v1");
assert.equal(SUPPORT_POPUP_DELAY_MS, 25_000);
assert.equal(SUPPORT_POPUP_MIN_INTERACTION_MS, 8_000);
assert.equal(SUPPORT_POPUP_SNOOZE_MS, 7 * 24 * 60 * 60 * 1000);
assert.equal(SUPPORT_POPUP_THANKED_MS, 30 * 24 * 60 * 60 * 1000);

assert.deepEqual(parseSupportPopupState(null), { dismissedForever: false, snoozedUntil: 0 });
assert.deepEqual(parseSupportPopupState(""), { dismissedForever: false, snoozedUntil: 0 });
assert.deepEqual(parseSupportPopupState("{not valid json"), { dismissedForever: false, snoozedUntil: 0 });
assert.deepEqual(parseSupportPopupState("null"), { dismissedForever: false, snoozedUntil: 0 });
assert.deepEqual(
  parseSupportPopupState(JSON.stringify({ dismissedForever: true, snoozedUntil: "bad" })),
  { dismissedForever: true, snoozedUntil: 0 },
);
assert.deepEqual(
  parseSupportPopupState(JSON.stringify({ dismissedForever: "true", snoozedUntil: -42 })),
  { dismissedForever: false, snoozedUntil: 0 },
);
assert.deepEqual(
  parseSupportPopupState(JSON.stringify({ dismissedForever: false, snoozedUntil: 1_700_000_000_000 })),
  { dismissedForever: false, snoozedUntil: 1_700_000_000_000 },
);

const now = 1_700_000_000_000;
const initialState = parseSupportPopupState(null);
assert.equal(shouldShowSupportPopup(initialState, now), true);

const snoozedLater = applySupportPopupAction(initialState, "later", now);
assert.deepEqual(snoozedLater, {
  dismissedForever: false,
  snoozedUntil: now + SUPPORT_POPUP_SNOOZE_MS,
});
assert.equal(shouldShowSupportPopup(snoozedLater, now + 1), false);
assert.equal(shouldShowSupportPopup(snoozedLater, now + SUPPORT_POPUP_SNOOZE_MS - 1), false);
assert.equal(shouldShowSupportPopup(snoozedLater, now + SUPPORT_POPUP_SNOOZE_MS), true);

const snoozedClose = applySupportPopupAction(initialState, "close", now);
assert.deepEqual(snoozedClose, snoozedLater);

const thankedState = applySupportPopupAction(initialState, "kofi", now);
assert.deepEqual(thankedState, {
  dismissedForever: false,
  snoozedUntil: now + SUPPORT_POPUP_THANKED_MS,
});
assert.equal(shouldShowSupportPopup(thankedState, now + SUPPORT_POPUP_SNOOZE_MS), false);
assert.equal(shouldShowSupportPopup(thankedState, now + SUPPORT_POPUP_THANKED_MS - 1), false);
assert.equal(shouldShowSupportPopup(thankedState, now + SUPPORT_POPUP_THANKED_MS), true);

const thankedSponsors = applySupportPopupAction(initialState, "sponsors", now);
assert.deepEqual(thankedSponsors, {
  dismissedForever: false,
  snoozedUntil: now + SUPPORT_POPUP_THANKED_MS,
});
assert.equal(shouldShowSupportPopup(thankedSponsors, now + SUPPORT_POPUP_SNOOZE_MS), false);
assert.equal(shouldShowSupportPopup(thankedSponsors, now + SUPPORT_POPUP_THANKED_MS - 1), false);
assert.equal(shouldShowSupportPopup(thankedSponsors, now + SUPPORT_POPUP_THANKED_MS), true);

const neverState = applySupportPopupAction(initialState, "never", now);
assert.deepEqual(neverState, { dismissedForever: true, snoozedUntil: 0 });
assert.equal(shouldShowSupportPopup(neverState, now), false);
assert.equal(shouldShowSupportPopup(neverState, now + 365 * 24 * 60 * 60 * 1000 * 10), false);

// ============================================================================
// 3. HTML, CSS & Performance Guardrail Checks
// ============================================================================

const cargoToml = readRepoFile("Cargo.toml");
const cargoVersionMatch = cargoToml.match(/^version\s*=\s*"([^"]+)"/m);
assert.ok(cargoVersionMatch, "Cargo.toml must declare package version");
const cargoVersion = cargoVersionMatch[1];
const escapedVersion = cargoVersion.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
const versionTag = `v${cargoVersion}`;
const versionTagRegex = new RegExp(`\\bv${escapedVersion}\\b`);

const indexHtml = readRepoFile("site/index.html");
const stylesCss = readRepoFile("site/styles.css");
const mainJsText = fs.readFileSync(mainJsPath, "utf8");

assert.doesNotMatch(mainJsText, /\bsetInterval\s*\(/, "site/main.js must not use polling setInterval");

const versionPillMatch = indexHtml.match(/<span class="version-pill mono">([^<]+)<\/span>/);
assert.ok(versionPillMatch, "site/index.html must contain .version-pill");
assert.equal(
  versionPillMatch[1].trim(),
  versionTag,
  `site/index.html .version-pill must match Cargo.toml version (${versionTag})`,
);

assert.match(
  indexHtml,
  new RegExp(
    `releases/download/${versionTag.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}/Audiorist-Setup-${escapedVersion}-x64\\.exe`,
  ),
  `site/index.html must reference Audiorist-Setup-${cargoVersion}-x64.exe`,
);
assert.match(
  indexHtml,
  new RegExp(
    `releases/download/${versionTag.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}/Audiorist-${escapedVersion}-win64-portable\\.zip`,
  ),
  `site/index.html must reference Audiorist-${cargoVersion}-win64-portable.zip`,
);
assert.match(
  indexHtml,
  new RegExp(
    `releases/download/${versionTag.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}/SHA256SUMS\\.txt`,
  ),
  `site/index.html must reference ${versionTag}/SHA256SUMS.txt`,
);
assert.match(
  indexHtml,
  new RegExp(
    `releases/download/${versionTag.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}/audiorist\\.exe`,
  ),
  `site/index.html must reference ${versionTag}/audiorist.exe`,
);

const navActionsMatch = indexHtml.match(/<div class="nav-actions">([\s\S]*?)<\/div>\s*<\/div>/);
assert.ok(navActionsMatch, "site/index.html must contain .nav-actions");
const navSupportTag = navActionsMatch[1].match(/<a[^>]*id="nav-support-btn"[^>]*>/);
assert.ok(navSupportTag, ".nav-actions must contain #nav-support-btn");
assert.match(navSupportTag[0], /href="#sponsor"/);
assert.match(navSupportTag[0], /aria-controls="support-popup"/);

const mobileNavMatch = indexHtml.match(/<div class="mobile-nav" id="mobile-nav" hidden>([\s\S]*?)<\/div>\s*<\/header>/);
assert.ok(mobileNavMatch, "site/index.html must contain #mobile-nav");
assert.match(
  mobileNavMatch[1],
  /href="https:\/\/github\.com\/sponsors\/Ry0x7"/,
  "#mobile-nav must include GitHub Sponsors link",
);
assert.match(
  mobileNavMatch[1],
  /href="https:\/\/ko-fi\.com\/ry0x7"/,
  "#mobile-nav must include a link to https://ko-fi.com/ry0x7",
);

const popupTagMatch = indexHtml.match(/<aside\b[^>]*id="support-popup"[^>]*>/);
assert.ok(popupTagMatch, "site/index.html must contain #support-popup");
assert.match(popupTagMatch[0], /\bhidden\b/, "#support-popup must be hidden by default");

const popupBlockMatch = indexHtml.match(/<aside\b[^>]*id="support-popup"[\s\S]*?<\/aside>/);
assert.ok(popupBlockMatch, "site/index.html must contain complete #support-popup block");
const popupBlock = popupBlockMatch[0];
assert.match(popupBlock, versionTagRegex, `#support-popup must display Audiorist version (${versionTag})`);
assert.match(popupBlock, /id="support-popup-sponsors"/);
assert.match(popupBlock, /href="https:\/\/github\.com\/sponsors\/Ry0x7"/);
assert.match(popupBlock, /id="support-popup-kofi"/);
assert.match(popupBlock, /href="https:\/\/ko-fi\.com\/ry0x7"/);
assert.match(popupBlock, /id="support-popup-later"/);
assert.match(popupBlock, /id="support-popup-never"/);
assert.match(popupBlock, /id="support-popup-close"/);

const ogCardPath = path.join(repoRoot, "site/assets/og-card.png");
assert.ok(fs.existsSync(ogCardPath), "site/assets/og-card.png must exist");
const ogCard = fs.readFileSync(ogCardPath);
assert.equal(ogCard.readUInt32BE(16), 1200, "site/assets/og-card.png must be 1200 px wide");
assert.equal(ogCard.readUInt32BE(20), 630, "site/assets/og-card.png must be 630 px tall");
for (const tag of [
  /<meta\s+property="og:image"\s+content="https:\/\/[^"]+\/assets\/og-card\.png"/,
  /<meta\s+property="og:image:width"\s+content="1200"/,
  /<meta\s+property="og:image:height"\s+content="630"/,
  /<meta\s+name="twitter:card"\s+content="summary_large_image"/,
  /<meta\s+name="twitter:image"\s+content="https:\/\/[^"]+\/assets\/og-card\.png"/,
]) {
  assert.match(indexHtml, tag, `site/index.html must contain ${tag}`);
}

const innoIss = readRepoFile("installer/AudioristSetup.iss");
assert.match(
  innoIss,
  new RegExp(`#define\\s+MyAppVersion\\s+"${escapedVersion}"`),
  `installer/AudioristSetup.iss must define MyAppVersion "${cargoVersion}"`,
);

const installPs1 = readRepoFile("installer/install-audiorist.ps1");
assert.match(
  installPs1,
  new RegExp(`DisplayVersion\\s+-Value\\s+'${escapedVersion}'`),
  `installer/install-audiorist.ps1 must set DisplayVersion '${cargoVersion}'`,
);

const installerReadme = readRepoFile("installer/README.md");
assert.match(
  installerReadme,
  new RegExp(`Audiorist-Setup-${escapedVersion}-x64\\.exe`),
  `installer/README.md must reference Audiorist-Setup-${cargoVersion}-x64.exe`,
);

const rootReadme = readRepoFile("README.md");
assert.match(
  rootReadme,
  new RegExp(`badge/release-v${escapedVersion}-`),
  `README.md release badge must match ${versionTag}`,
);
assert.match(
  rootReadme,
  new RegExp(`releases/download/v${escapedVersion}/Audiorist-Setup-${escapedVersion}-x64\\.exe`),
  `README.md must reference Audiorist-Setup-${cargoVersion}-x64.exe`,
);
assert.match(
  rootReadme,
  new RegExp(`releases/download/v${escapedVersion}/Audiorist-${escapedVersion}-win64-portable\\.zip`),
  `README.md must reference Audiorist-${cargoVersion}-win64-portable.zip`,
);

const fundingYml = readRepoFile(".github/FUNDING.yml");
assert.match(fundingYml, /github:\s*\[?\s*Ry0x7\s*\]?/i, ".github/FUNDING.yml must include github: [Ry0x7]");
assert.match(fundingYml, /ko_fi:\s*ry0x7\b/i, ".github/FUNDING.yml must include ko_fi: ry0x7");

assert.match(stylesCss, /\.btn-support\s*\{/, "styles.css must style .btn-support");
assert.match(stylesCss, /\.support-popup\s*\{/, "styles.css must style .support-popup");
assert.match(stylesCss, /\.support-popup\[hidden\]\s*\{/, "styles.css must define .support-popup[hidden]");

const mobile600Match = stylesCss.match(/@media\s*\(max-width:\s*600px\)\s*\{([\s\S]*?)\n\}/);
assert.ok(mobile600Match, "styles.css must contain @media (max-width: 600px)");
assert.match(mobile600Match[1], /\.support-popup\s*\{/, "mobile 600px breakpoint must style .support-popup");
assert.match(mobile600Match[1], /\.btn-support-label\s*\{/, "mobile 600px breakpoint must collapse .btn-support-label");
assert.match(mobile600Match[1], /\.nav-actions\s*\{/, "mobile 600px breakpoint must compact .nav-actions so .nav-toggle stays inside 390px");

const reducedMotionMatch = stylesCss.match(/@media\s*\(prefers-reduced-motion:\s*reduce\)\s*\{([\s\S]*)$/);
assert.ok(reducedMotionMatch, "styles.css must contain prefers-reduced-motion rule");
assert.match(reducedMotionMatch[1], /\.support-popup/, "prefers-reduced-motion must cover .support-popup");

// ============================================================================
// 4. Public Docs Link & Repo Hygiene Checks
// ============================================================================

const docs = [
  "README.md",
  "ROADMAP.md",
  "docs/ARCHITECTURE.md",
  "CONTRIBUTING.md",
  "SECURITY.md",
  "installer/README.md",
];
const missingLinks = [];
for (const doc of docs) {
  const fullDoc = path.join(repoRoot, doc);
  const dir = path.dirname(fullDoc);
  const text = fs.readFileSync(fullDoc, "utf8");
  assert.doesNotMatch(
    text,
    /HANDOFF\.md|docs\/REA_/,
    `${doc} must not link to git-ignored HANDOFF.md or REA docs`,
  );
  const re =
    /\[[^\]]+\]\((\.[^)]+|docs\/[^)]+|installer\/[^)]+|drivers\/[^)]+|LICENSE|ROADMAP\.md|README\.md|CONTRIBUTING\.md|SECURITY\.md)\)/g;
  let m;
  while ((m = re.exec(text)) !== null) {
    const rel = m[1].split("#")[0];
    const resolved = path.resolve(dir, rel);
    if (!fs.existsSync(resolved)) {
      missingLinks.push({ doc, target: m[1], resolved });
    }
  }
}
assert.equal(
  missingLinks.length,
  0,
  `Broken relative doc links found: ${JSON.stringify(missingLinks, null, 2)}`,
);

console.log("VERIFY_SITE_ALL_CHECKS_PASSED");
