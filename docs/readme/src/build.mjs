// Draws the README pictures in docs/readme/ (light and dark).
// Each picture is a small SVG page that headless Chrome renders to PNG,
// then Pillow cuts it down to a few print colours so the files stay small.
// Run: node docs/readme/src/build.mjs          (all)
//      node docs/readme/src/build.mjs banner   (one)
import { writeFileSync, mkdirSync, statSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { tmpdir } from "node:os";

const here = dirname(fileURLToPath(import.meta.url));
const out = resolve(here, "..");
const work = join(tmpdir(), "fude-readme");
mkdirSync(work, { recursive: true });
const chrome = "C:/Program Files/Google/Chrome/Application/chrome.exe";

// Two inks and paper, like a riso print. The dark version turns the paper to night blue.
const THEMES = {
  light: { bg: "#f4e9d8", ink: "#24344f", blue: "#2b4a78", red: "#e5533f", snow: "#fdf8f0", soft: "#646c79",
           blend: "multiply", grain: "0 0 0 0 0.35  0 0 0 0 0.27  0 0 0 0 0.18  0 0 0 0.10 0" },
  dark:  { bg: "#141b2d", ink: "#f4e9d8", blue: "#5d82bd", red: "#e5533f", snow: "#f4e9d8", soft: "#afa9a3",
           blend: "normal", grain: "0 0 0 0 0.96  0 0 0 0 0.91  0 0 0 0 0.85  0 0 0 0.07 0" },
};

const FONTS = `<link rel="preconnect" href="https://fonts.gstatic.com" crossorigin>
<link href="https://fonts.googleapis.com/css2?family=Klee+One:wght@400;600&family=Zen+Maru+Gothic:wght@500;700&display=block" rel="stylesheet">`;

const defs = (T) => `
<filter id="rough" x="-5%" y="-5%" width="110%" height="110%">
  <feTurbulence type="fractalNoise" baseFrequency="0.03" numOctaves="2" seed="7" result="w"/>
  <feDisplacementMap in="SourceGraphic" in2="w" scale="5" xChannelSelector="R" yChannelSelector="G" result="d"/>
  <feTurbulence type="fractalNoise" baseFrequency="0.9" numOctaves="1" seed="2" result="g"/>
  <feColorMatrix in="g" type="matrix" values="0 0 0 0 0  0 0 0 0 0  0 0 0 0 0  0 0 0 -1.5 1.72" result="gm"/>
  <feComposite in="d" in2="gm" operator="in"/>
</filter>
<filter id="wobble" x="-5%" y="-5%" width="110%" height="110%">
  <feTurbulence type="fractalNoise" baseFrequency="0.03" numOctaves="2" seed="4" result="w"/>
  <feDisplacementMap in="SourceGraphic" in2="w" scale="3" xChannelSelector="R" yChannelSelector="G"/>
</filter>
<filter id="paper" x="0" y="0" width="100%" height="100%">
  <feTurbulence type="fractalNoise" baseFrequency="0.65" numOctaves="3" seed="11" result="n"/>
  <feColorMatrix in="n" type="matrix" values="${T.grain}"/>
</filter>
<pattern id="dotsB" width="8" height="8" patternUnits="userSpaceOnUse">
  <circle cx="4" cy="4" r="1.6" fill="${T.blue}"/>
</pattern>
<pattern id="dotsR" width="9" height="9" patternUnits="userSpaceOnUse">
  <circle cx="4.5" cy="4.5" r="1.7" fill="${T.red}"/>
</pattern>`;

const page = (T, w, h, body, transparent = false) => `<!doctype html><html><head><meta charset="utf-8">${FONTS}
<style>
html,body{margin:0;padding:0;background:${transparent ? "transparent" : T.bg};}
body{width:${w}px;height:${h}px;overflow:hidden}
svg text{font-family:"Klee One",serif;fill:${T.ink}}
svg .kick{font-family:"Zen Maru Gothic",sans-serif;font-weight:700;letter-spacing:.16em;fill:${T.red}}
svg .soft{fill:${T.soft}}
.ink{mix-blend-mode:${T.blend}}
</style></head><body><svg width="${w}" height="${h}" viewBox="0 0 ${w} ${h}" xmlns="http://www.w3.org/2000/svg">
<defs>${defs(T)}</defs>
${transparent ? "" : `<rect width="${w}" height="${h}" fill="${T.bg}"/>`}
${body}
${transparent ? "" : `<rect width="${w}" height="${h}" filter="url(#paper)"/>`}
</svg></body></html>`;

// ---------- pieces ----------
let uid = 0;

// Tapered stroke along a cubic curve: width follows pen pressure p(t).
function stroke(p0, c1, c2, p1, wmax, press, col) {
  const L = [], R = [];
  const N = 60;
  const at = (t) => {
    const u = 1 - t;
    return [
      u * u * u * p0[0] + 3 * u * u * t * c1[0] + 3 * u * t * t * c2[0] + t * t * t * p1[0],
      u * u * u * p0[1] + 3 * u * u * t * c1[1] + 3 * u * t * t * c2[1] + t * t * t * p1[1],
    ];
  };
  for (let i = 0; i <= N; i++) {
    const t = i / N;
    const a = at(Math.max(0, t - 0.005)), b = at(Math.min(1, t + 0.005));
    let nx = -(b[1] - a[1]), ny = b[0] - a[0];
    const l = Math.hypot(nx, ny) || 1;
    nx /= l; ny /= l;
    const [x, y] = at(t);
    const w = (wmax / 2) * press(t);
    L.push(`${(x + nx * w).toFixed(1)} ${(y + ny * w).toFixed(1)}`);
    R.push(`${(x - nx * w).toFixed(1)} ${(y - ny * w).toFixed(1)}`);
  }
  return `<path fill="${col}" d="M${L.join(" L")} L${R.reverse().join(" L")} Z"/>`;
}
const swell = (t) => Math.max(0.06, Math.sin(Math.PI * Math.pow(t, 0.8)) * (0.55 + 0.45 * t));

const fuji = (T, cx, top, base, half) => {
  const id = `fj${uid++}`;
  const m = `M${cx - half} ${base} C${cx - half * 0.7} ${base - 18} ${cx - half * 0.32} ${top + 120} ${cx - 40} ${top + 24}
    L${cx - 20} ${top + 6} Q${cx} ${top + 2} ${cx + 20} ${top + 6} L${cx + 40} ${top + 24} C${cx + half * 0.32} ${top + 120} ${cx + half * 0.7} ${base - 18} ${cx + half} ${base} Z`;
  return `<g>
  <clipPath id="${id}"><path d="${m}"/></clipPath>
  <path fill="${T.blue}" d="${m}"/>
  <path clip-path="url(#${id})" fill="${T.snow}" d="M${cx - 90} ${top - 20} L${cx + 90} ${top - 20} L${cx + 90} ${top + 52}
    L${cx + 52} ${top + 62} L${cx + 36} ${top + 48} L${cx + 20} ${top + 72} L${cx + 4} ${top + 52} L${cx - 14} ${top + 74} L${cx - 30} ${top + 52} L${cx - 48} ${top + 66} L${cx - 90} ${top + 54} Z"/>
  <g stroke="${T.bg}" stroke-width="3" stroke-linecap="round" fill="none" opacity=".5">
    <path d="M${cx - 20} ${top + 90} Q${cx - half * 0.17} ${(top + base) / 2 + 10} ${cx - half * 0.4} ${base - 40}"/>
    <path d="M${cx + 24} ${top + 94} Q${cx + half * 0.2} ${(top + base) / 2 + 20} ${cx + half * 0.47} ${base - 30}"/>
  </g>
  <path d="${m}" fill="none" stroke="${T.blue}" stroke-width="4" stroke-linejoin="round"/></g>`;
};

const sun = (T, cx, cy, r) => {
  const id = `sn${uid++}`;
  return `<g><clipPath id="${id}"><circle cx="${cx}" cy="${cy}" r="${r}"/></clipPath>
  <circle cx="${cx}" cy="${cy}" r="${r}" fill="${T.red}"/>
  <g fill="${T.bg}" clip-path="url(#${id})">
    <rect x="${cx - r}" y="${cy + r * 0.12}" width="${2 * r}" height="${r * 0.12}"/>
    <rect x="${cx - r}" y="${cy + r * 0.38}" width="${2 * r}" height="${r * 0.09}"/>
    <rect x="${cx - r}" y="${cy + r * 0.6}" width="${2 * r}" height="${r * 0.06}"/>
  </g></g>`;
};

const band = (w, y, amp, period, col, depth, phase = 0) => {
  let d = `M${-period} ${y}`;
  for (let x = -period; x <= w + period; x += period) {
    d += ` Q${x + period / 4 + phase} ${y - amp} ${x + period / 2 + phase} ${y} T${x + period + phase} ${y}`;
  }
  d += ` L${w + period} ${y + depth} L${-period} ${y + depth} Z`;
  return `<path fill="${col}" d="${d}"/>`;
};
const arcs = (w, y, period, col) => {
  let s = "";
  for (let x = period / 2; x < w; x += period) s += `<path d="M${x - period * 0.32} ${y} Q${x} ${y - 14} ${x + period * 0.32} ${y}"/>`;
  return `<g fill="none" stroke="${col}" stroke-width="4" stroke-linecap="round">${s}</g>`;
};
const waves = (T, w, y) => `<g filter="url(#rough)">
  ${band(w, y, 12, 190, T.blue, 80, 0)}
  ${band(w, y + 30, 9, 150, T.red, 60, 40)}
  ${arcs(w, y + 56, 120, T.bg)}
</g>`;

// A calligraphy brush, tip at (0,0), handle pointing up and to the right.
const brush = (T, x, y, rot) => `<g transform="translate(${x} ${y}) rotate(${rot})">
  <path d="M0 0 C-9 -18 -14 -40 -12 -62 L12 -62 C14 -40 9 -18 0 0 Z" fill="${T.ink}"/>
  <rect x="-13" y="-80" width="26" height="20" rx="3" fill="${T.red}"/>
  <rect x="-10" y="-300" width="20" height="222" rx="6" fill="${T.blue}"/>
  <g stroke="${T.bg}" stroke-width="3" opacity=".7"><path d="M-10 -150 H10"/><path d="M-10 -230 H10"/></g>
  <path d="M0 -300 q -14 -18 -4 -30" fill="none" stroke="${T.ink}" stroke-width="3" stroke-linecap="round"/>
</g>`;

// Name stamp, red square with 筆 cut out.
const hanko = (T, x, y, s, rot = -4) => `<g transform="translate(${x} ${y}) rotate(${rot})">
  <rect x="${-s / 2}" y="${-s / 2}" width="${s}" height="${s}" rx="${s * 0.08}" fill="${T.red}"/>
  <rect x="${-s / 2 + 6}" y="${-s / 2 + 6}" width="${s - 12}" height="${s - 12}" rx="${s * 0.05}" fill="none" stroke="${T.bg}" stroke-width="3"/>
  <text x="0" y="${s * 0.3}" text-anchor="middle" font-size="${s * 0.72}" font-weight="600" style="fill:${T.bg}">筆</text>
</g>`;

const frame = (T, w, h) => `<rect x="22" y="22" width="${w - 44}" height="${h - 44}" rx="16" fill="none" stroke="${T.ink}" stroke-width="4" filter="url(#wobble)"/>`;

// ---------- pictures ----------
const P = {};

P.banner = (T) => {
  const W = 1600, H = 400;
  return page(T, W, H, `
  <g class="ink" filter="url(#rough)">
    ${sun(T, 1390, 150, 88)}
    ${fuji(T, 1260, 120, 340, 240)}
    ${stroke([700, 262], [800, 196], [880, 300], [985, 232], 24, swell, T.ink)}
    <g transform="translate(985 232) scale(.62)">${brush(T, 0, 0, 36)}</g>
  </g>
  ${waves(T, W, 330)}
  <text class="kick" x="92" y="104" font-size="22">A PAINTING APP FOR PEN TABLETS</text>
  <text x="84" y="236" font-size="150" font-weight="600">fude</text>
  ${hanko(T, 470, 180, 78)}
  <text class="soft" x="92" y="292" font-size="30">Starts in 25 ms. One 11 MB file.</text>
  `);
};

P.compare = (T) => {
  const W = 1600, H = 700;
  const rows = [
    ["Window on screen", "after launch", 25, "25 ms", 4600, "4.6 s"],
    ["Memory", "empty canvas", 164, "164 MB", 505, "505 MB"],
    ["Size on disk", "everything installed", 11, "11 MB", 575, "575 MB"],
  ];
  const X0 = 560, BW = 820;
  let body = "";
  rows.forEach(([lab, sub, a, as, b, bs], i) => {
    const y = 236 + i * 128;
    const wa = Math.max(10, (a / b) * BW);
    body += `
    <text x="92" y="${y + 30}" font-size="34" font-weight="600">${lab}</text>
    <text class="soft" x="92" y="${y + 66}" font-size="22">${sub}</text>
    <g filter="url(#rough)">
      <rect x="${X0}" y="${y}" width="${wa}" height="36" rx="5" fill="${T.red}"/>
      <rect x="${X0}" y="${y + 48}" width="${BW}" height="36" rx="5" fill="url(#dotsB)"/>
      <rect x="${X0}" y="${y + 48}" width="${BW}" height="36" rx="5" fill="none" stroke="${T.blue}" stroke-width="3"/>
    </g>
    <text x="${X0 + wa + 16}" y="${y + 28}" font-size="28" font-weight="600" style="fill:${T.red}">${as}</text>
    <text x="${X0 + BW + 16}" y="${y + 76}" font-size="28">${bs}</text>`;
  });
  return page(T, W, H, `
  ${frame(T, W, H)}
  <text class="kick" x="92" y="104" font-size="22">MEASURED ON THE SAME PC</text>
  <text x="90" y="172" font-size="56" font-weight="600">fude next to Krita 5.3.5</text>
  <g transform="translate(1150 150)">
    <rect x="0" y="-22" width="30" height="24" rx="4" fill="${T.red}" filter="url(#rough)"/>
    <text x="42" y="0" font-size="26">fude</text>
    <rect x="130" y="-22" width="30" height="24" rx="4" fill="url(#dotsB)" stroke="${T.blue}" stroke-width="3"/>
    <text x="172" y="0" font-size="26">Krita</text>
  </g>
  ${body}
  <text class="soft" x="92" y="${H - 52}" font-size="22">Windows 11, RTX 4080, release builds, warm start. Shorter is better.</text>
  `);
};

P.features = (T) => {
  const W = 1600, H = 920;
  const icon = {
    brush: () => `${stroke([-100, 40], [-50, -40], [10, 60], [60, -10], 28, swell, T.red)}<g transform="translate(60 -10) scale(.36)">${brush(T, 0, 0, 36)}</g>`,
    tablet: () => `<rect x="-95" y="-48" width="170" height="112" rx="14" fill="${T.blue}"/>
      <rect x="-72" y="-28" width="124" height="72" rx="6" fill="${T.bg}" opacity=".9"/>
      ${stroke([-60, 30], [-30, -20], [0, 40], [30, 0], 12, swell, T.red)}
      <g transform="translate(46 10) rotate(35)"><rect x="-7" y="-120" width="14" height="100" rx="7" fill="${T.ink}"/><path d="M-7 -20 L0 0 L7 -20 Z" fill="${T.ink}"/></g>`,
    layers: () => [2, 1, 0].map((i) => `<path transform="translate(0 ${i * -26})" d="M0 -30 L90 6 L0 42 L-90 6 Z" fill="${i === 1 ? T.red : i === 2 ? T.blue : "url(#dotsB)"}" stroke="${T.blue}" stroke-width="3" stroke-linejoin="round"/>`).join(""),
    psd: () => `<path d="M-60 -70 H30 L64 -36 V70 H-60 Z" fill="${T.bg}" stroke="${T.ink}" stroke-width="4" stroke-linejoin="round"/>
      <path d="M30 -70 V-36 H64" fill="none" stroke="${T.ink}" stroke-width="4" stroke-linejoin="round"/>
      <rect x="-80" y="-4" width="100" height="44" rx="6" fill="${T.red}"/>
      <text x="-30" y="28" text-anchor="middle" font-size="28" font-weight="600" style="fill:${T.bg}">PSD</text>
      <g fill="${T.blue}"><rect x="-44" y="-50" width="56" height="8" rx="3"/><rect x="-44" y="-30" width="76" height="8" rx="3"/><rect x="30" y="2" width="22" height="8" rx="3"/><rect x="30" y="22" width="22" height="8" rx="3"/></g>`,
    select: () => `<path d="M-70 -20 C-80 -70 30 -80 70 -40 C100 -10 60 50 0 50 C-50 50 -40 20 -20 10" fill="none" stroke="${T.ink}" stroke-width="4" stroke-dasharray="12 9" stroke-linecap="round"/>
      <path d="M-30 -30 L30 -42 L40 20 L-24 28 Z" fill="${T.red}" opacity=".9"/>
      <g fill="${T.bg}" stroke="${T.blue}" stroke-width="3">${[[-30, -30], [30, -42], [40, 20], [-24, 28]].map(([x, y]) => `<rect x="${x - 7}" y="${y - 7}" width="14" height="14"/>`).join("")}</g>`,
    moon: () => `<path d="M10 -70 A70 70 0 1 0 70 30 A56 56 0 1 1 10 -70 Z" fill="${T.blue}"/>
      <text x="40" y="-24" font-size="40" font-weight="600" style="fill:${T.red}">z</text>
      <text x="74" y="-56" font-size="28" font-weight="600" style="fill:${T.red}">z</text>`,
  };
  const tiles = [
    ["brush", "Pressure and tilt", "14 brushes, from pencil to", "watercolour and smudge."],
    ["tablet", "Your pen tablet", "Wintab and Windows Ink with", "the full pressure range."],
    ["layers", "Layers and masks", "Groups, clipping masks and", "14 blend modes."],
    ["psd", "PSD in and out", "Layered files with groups,", "masks and blend modes."],
    ["select", "Select and transform", "Lasso, magic wand, warp,", "perspective and text."],
    ["moon", "Quiet when idle", "0 % CPU while you think,", "a recovery copy while you work."],
  ];
  let body = "";
  tiles.forEach(([ic, t, l1, l2], i) => {
    const x = 92 + (i % 3) * 490, y = 236 + Math.floor(i / 3) * 320;
    body += `
    <g class="ink" filter="url(#rough)" transform="translate(${x + 110} ${y + 70})">${icon[ic]()}</g>
    <text x="${x}" y="${y + 190}" font-size="38" font-weight="600">${t}</text>
    <text class="soft" x="${x}" y="${y + 230}" font-size="24">${l1}</text>
    <text class="soft" x="${x}" y="${y + 262}" font-size="24">${l2}</text>`;
  });
  return page(T, W, H, `
  ${frame(T, W, H)}
  <text class="kick" x="92" y="104" font-size="22">WHAT'S INSIDE</text>
  <text x="90" y="172" font-size="56" font-weight="600">Made for drawing with a pen</text>
  ${body}`);
};

P.download = (T) => {
  const W = 620, H = 150;
  return page(T, W, H, `
  <g filter="url(#rough)">
    <rect x="8" y="8" width="${W - 16}" height="${H - 16}" rx="22" fill="${T.red}"/>
  </g>
  <g transform="translate(78 75)" stroke="${T.bg === "#141b2d" ? "#f4e9d8" : "#f4e9d8"}" stroke-width="7" stroke-linecap="round" stroke-linejoin="round" fill="none">
    <path d="M0 -32 V14"/><path d="M-18 -4 L0 14 L18 -4"/><path d="M-26 30 H26"/>
  </g>
  <text x="130" y="74" font-size="46" font-weight="600" style="fill:#f4e9d8">Download fude</text>
  <text x="132" y="116" font-size="26" style="fill:#f4e9d8;opacity:.9">Windows 10 and 11, one 11 MB file</text>
  `, true);
};

// ---------- render ----------
const only = process.argv[2];
const quant = `
import sys, json
from PIL import Image
src, dst, pal = sys.argv[1], sys.argv[2], json.loads(sys.argv[3])
im = Image.open(src)
if not pal:
    q = im.quantize(32, method=Image.Quantize.FASTOCTREE, dither=Image.Dither.NONE)
else:
    h = lambda c: [int(c[i:i+2], 16) for i in (1, 3, 5)]
    bg = h(pal[0]); cols = [bg]
    for k in (0.94, 0.97, 1.03, 1.06):
        cols.append([min(255, round(v * k)) for v in bg])
    cols.append([round(v * v / 255) for v in bg])
    for i, c in enumerate(pal[1:]):
        c = h(c)
        for a in ((0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 1.0) if i == 0 else (0.5, 0.75, 1.0)):
            cols.append([round(b + (v - b) * a) for b, v in zip(bg, c)])
    flat = [v for c in cols for v in c]
    pi = Image.new("P", (1, 1)); pi.putpalette(flat + flat[:3] * (256 - len(cols)))
    q = im.convert("RGB").quantize(palette=pi, dither=Image.Dither.NONE)
q.save(dst, optimize=True)
`;
const quantPy = join(work, "quant.py");
writeFileSync(quantPy, quant);

const jobs = [
  ["banner", 1600, 400, ["light", "dark"], 16],
  ["compare", 1600, 700, ["light", "dark"], 16],
  ["features", 1600, 920, ["light", "dark"], 16],
  ["download", 620, 150, ["light"], 24],
];
for (const [name, w, h, themes] of jobs) {
  if (only && only !== name) continue;
  for (const th of themes) {
    const T = THEMES[th];
    const html = join(work, `${name}-${th}.html`);
    const raw = join(work, `${name}-${th}.png`);
    writeFileSync(html, P[name](T));
    const args = ["--headless=new", "--disable-gpu", "--hide-scrollbars", "--force-device-scale-factor=1",
      "--allow-file-access-from-files", "--virtual-time-budget=8000", `--window-size=${w},${h}`, `--screenshot=${raw}`];
    if (name === "download") args.push("--default-background-color=00000000");
    execFileSync(chrome, [...args, pathToFileURL(html).href], { stdio: "ignore" });
    const dst = join(out, themes.length > 1 ? `${name}-${th}.png` : `${name}.png`);
    const pal = name === "download" ? [] : [T.bg, T.ink, T.blue, T.red, T.snow];
    execFileSync("python", ["-I", quantPy, raw, dst, JSON.stringify(pal)]);
    console.log(`${dst}  ${(statSync(dst).size / 1024).toFixed(0)} KB`);
  }
}
