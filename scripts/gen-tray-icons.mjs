// Generates the monochrome tray / menu-bar glyphs of the EnvKit mark from the brand SVG
// (brand/envkit-light.svg), for Settings → General → Tray icon → Monochrome (desktop/src/tray.rs).
//
//   desktop/icons/tray/white-{16,20,24,32}.png   Windows dark taskbar, Linux
//   desktop/icons/tray/black-{16,20,24,32}.png   Windows light taskbar (near-black, #1c1c1c)
//   desktop/icons/tray/template-36.png           macOS template image (black + alpha, 18 pt @2x)
//
// 16/20/24/32 px are the notification-area icon sizes at 100/125/150/200 % scaling, so the
// shell never resamples the glyph. Every path of the mark gets one colour (the "K"'s mint
// chevron too). The mark is fitted by its own outline (not the SVG's viewBox margins) and
// placed on whole pixels so its horizontal bars stay as sharp as the size allows.
//
// `node scripts/gen-tray-icons.mjs` writes the PNGs; `--preview <file.png>` also writes a
// 6x-enlarged sheet of every glyph on a dark and a light taskbar colour (for PRs and docs).
// Pure Node, no dependencies.
import fs from 'fs';
import path from 'path';
import zlib from 'zlib';
import { fileURLToPath } from 'url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const SVG_SRC = path.join(root, 'brand', 'envkit-light.svg');
const OUT_DIR = path.join(root, 'desktop', 'icons', 'tray');

const SIZES = [16, 20, 24, 32];
const TEMPLATE_SIZE = 36;
const SS = 8; // supersampling per axis (64 samples a pixel: small glyphs need it)
const WHITE = [0xff, 0xff, 0xff];
const BLACK = [0x1c, 0x1c, 0x1c];
const TEMPLATE = [0x00, 0x00, 0x00];

/* ----------------------------------------------------- SVG path parsing */

// Absolute M/L/Q/Z only (what the brand SVG uses); quadratic curves are flattened.
function parsePath(d) {
  const tokens = d.match(/[MLQZ]|-?\d*\.?\d+(?:e-?\d+)?/gi) || [];
  const subpaths = [];
  let cur = null;
  let start = null;
  let cx = 0;
  let cy = 0;
  let i = 0;
  const read = () => parseFloat(tokens[i++]);
  while (i < tokens.length) {
    const t = tokens[i++];
    if (t === 'M') {
      cx = read();
      cy = read();
      start = [cx, cy];
      cur = [[cx, cy]];
      subpaths.push(cur);
    } else if (t === 'L') {
      cx = read();
      cy = read();
      cur.push([cx, cy]);
    } else if (t === 'Q') {
      const qx = read();
      const qy = read();
      const ex = read();
      const ey = read();
      for (let s = 1; s <= 24; s++) {
        const u = s / 24;
        const iu = 1 - u;
        cur.push([iu * iu * cx + 2 * iu * u * qx + u * u * ex, iu * iu * cy + 2 * iu * u * qy + u * u * ey]);
      }
      cx = ex;
      cy = ey;
    } else if (t === 'Z' || t === 'z') {
      if (start) cur.push([start[0], start[1]]);
    }
  }
  return subpaths;
}

// The mark's paths, each a list of closed polylines (paths 0-2 are the bars, 3 the chevron).
function markPaths() {
  const svg = fs.readFileSync(SVG_SRC, 'utf8');
  const paths = [];
  const re = /<path\b[^>]*?\bd\s*=\s*"([^"]+)"/gi;
  let m;
  while ((m = re.exec(svg))) paths.push(parsePath(m[1]));
  if (paths.length < 4) throw new Error(`expected the mark's 4 paths (3 bars + chevron) in ${SVG_SRC}`);
  return paths;
}

/* ----------------------------------------------- scanline polygon fill */

// Coverage (0..1) of the union of `polys` (nonzero winding) on an S×S canvas.
function coverage(polys, S) {
  const R = S * SS;
  const hi = new Uint8Array(R * R);
  const edges = [];
  for (const poly of polys) {
    for (let k = 0; k < poly.length - 1; k++) {
      const [x0, y0] = poly[k];
      const [x1, y1] = poly[k + 1];
      if (y0 !== y1) edges.push([x0, y0, x1, y1]);
    }
  }
  for (let y = 0; y < R; y++) {
    const sy = y + 0.5;
    const xs = [];
    for (const [x0, y0, x1, y1] of edges) {
      if (sy < Math.min(y0, y1) || sy >= Math.max(y0, y1)) continue;
      xs.push({ x: x0 + ((sy - y0) / (y1 - y0)) * (x1 - x0), dir: y1 > y0 ? 1 : -1 });
    }
    xs.sort((a, b) => a.x - b.x);
    let wind = 0;
    for (let k = 0; k < xs.length - 1; k++) {
      wind += xs[k].dir;
      if (wind === 0) continue;
      const from = Math.max(0, Math.ceil(xs[k].x - 0.5));
      const to = Math.min(R - 1, Math.floor(xs[k + 1].x - 0.5));
      for (let x = from; x <= to; x++) hi[y * R + x] = 1;
    }
  }
  const out = new Float32Array(S * S);
  for (let y = 0; y < S; y++) {
    for (let x = 0; x < S; x++) {
      let sum = 0;
      for (let dy = 0; dy < SS; dy++) for (let dx = 0; dx < SS; dx++) sum += hi[(y * SS + dy) * R + x * SS + dx];
      out[y * S + x] = sum / (SS * SS);
    }
  }
  return out;
}

// The mark fitted into S×S by its own outline: full width less a 1 px gutter on each side
// from 24 px up (Windows' own glyphs keep one), centred on whole pixels. Then hinted: the top
// and bottom edges of the three bars (paths 0-2) land on pixel boundaries, with at least one
// pixel per bar and per gap, and every y in between is mapped linearly between those edges,
// so the bars are solid rows instead of grey half-pixels.
function glyphAlpha(paths, S) {
  const polys = paths.flat();
  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  for (const p of polys) {
    for (const [x, y] of p) {
      minX = Math.min(minX, x);
      maxX = Math.max(maxX, x);
      minY = Math.min(minY, y);
      maxY = Math.max(maxY, y);
    }
  }
  const gutter = S >= 24 ? 1 : 0;
  const box = S - 2 * gutter;
  const scale = Math.min(box / (maxX - minX), box / (maxY - minY));
  const w = (maxX - minX) * scale;
  const h = (maxY - minY) * scale;
  const offX = Math.round((S - w) / 2);
  const offY = Math.round((S - h) / 2);
  const sy = (y) => (y - minY) * scale + offY;

  // Hint keys: each bar's top and bottom, in source units, and where they snap to.
  const keys = [];
  for (const bar of paths.slice(0, 3)) {
    const ys = bar.flat().map((pt) => pt[1]);
    keys.push(Math.min(...ys), Math.max(...ys));
  }
  keys.sort((a, b) => a - b);
  const snapped = [];
  for (const k of keys) {
    let v = Math.round(sy(k));
    if (snapped.length && v < snapped[snapped.length - 1] + 1) v = snapped[snapped.length - 1] + 1;
    snapped.push(v);
  }
  const hint = (y) => {
    if (y <= keys[0]) return snapped[0] + (y - keys[0]) * scale;
    for (let i = 1; i < keys.length; i++) {
      if (y <= keys[i]) return snapped[i - 1] + ((y - keys[i - 1]) / (keys[i] - keys[i - 1])) * (snapped[i] - snapped[i - 1]);
    }
    return snapped[snapped.length - 1] + (y - keys[keys.length - 1]) * scale;
  };
  const placed = polys.map((p) => p.map(([x, y]) => [((x - minX) * scale + offX) * SS, hint(y) * SS]));
  return coverage(placed, S);
}

function rgba(alpha, S, [r, g, b]) {
  const px = Buffer.alloc(S * S * 4, 0);
  for (let i = 0; i < S * S; i++) {
    if (alpha[i] <= 0) continue;
    px[i * 4] = r;
    px[i * 4 + 1] = g;
    px[i * 4 + 2] = b;
    px[i * 4 + 3] = Math.round(Math.min(1, alpha[i]) * 255);
  }
  return px;
}

/* ----------------------------------------------------------- PNG encoder */

function crc32(buf) {
  let c = ~0;
  for (let i = 0; i < buf.length; i++) {
    c ^= buf[i];
    for (let k = 0; k < 8; k++) c = (c >>> 1) ^ (0xedb88320 & -(c & 1));
  }
  return ~c >>> 0;
}

function chunk(type, data) {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length, 0);
  const body = Buffer.concat([Buffer.from(type, 'ascii'), data]);
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(body), 0);
  return Buffer.concat([len, body, crc]);
}

function encodePng(px, W, H = W) {
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(W, 0);
  ihdr.writeUInt32BE(H, 4);
  ihdr[8] = 8;
  ihdr[9] = 6; // RGBA
  const raw = Buffer.alloc(H * (W * 4 + 1));
  for (let y = 0; y < H; y++) px.copy(raw, y * (W * 4 + 1) + 1, y * W * 4, (y + 1) * W * 4);
  return Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    chunk('IHDR', ihdr),
    chunk('IDAT', zlib.deflateSync(raw, { level: 9 })),
    chunk('IEND', Buffer.alloc(0)),
  ]);
}

/* --------------------------------------------------------------- preview */

// Every glyph enlarged `Z`x (nearest neighbour, so the real pixels show) on the Windows 11
// dark (#202020) and light (#eeeeee) taskbar colours: two rows, white glyphs on dark, black
// on light.
function preview(alphas) {
  const Z = 6;
  const pad = 12;
  const cell = 32 * Z + pad;
  const W = pad + SIZES.length * cell;
  const rowH = 32 * Z + 2 * pad;
  const H = 2 * rowH;
  const px = Buffer.alloc(W * H * 4);
  const rows = [
    { bg: [0x20, 0x20, 0x20], fg: WHITE },
    { bg: [0xee, 0xee, 0xee], fg: BLACK },
  ];
  rows.forEach(({ bg, fg }, r) => {
    for (let y = r * rowH; y < (r + 1) * rowH; y++) {
      for (let x = 0; x < W; x++) px.set([...bg, 255], (y * W + x) * 4);
    }
    SIZES.forEach((S, c) => {
      const a = alphas.get(S);
      const ox = pad + c * cell + ((32 - S) * Z) / 2;
      const oy = r * rowH + pad + ((32 - S) * Z) / 2;
      for (let y = 0; y < S * Z; y++) {
        for (let x = 0; x < S * Z; x++) {
          const k = a[Math.floor(y / Z) * S + Math.floor(x / Z)];
          const o = ((oy + y) * W + ox + x) * 4;
          for (let ch = 0; ch < 3; ch++) px[o + ch] = Math.round(bg[ch] + (fg[ch] - bg[ch]) * k);
        }
      }
    });
  });
  return encodePng(px, W, H);
}

/* ------------------------------------------------------------------ main */

const paths = markPaths();
fs.mkdirSync(OUT_DIR, { recursive: true });
const alphas = new Map();
for (const S of SIZES) {
  const a = glyphAlpha(paths, S);
  alphas.set(S, a);
  fs.writeFileSync(path.join(OUT_DIR, `white-${S}.png`), encodePng(rgba(a, S, WHITE), S));
  fs.writeFileSync(path.join(OUT_DIR, `black-${S}.png`), encodePng(rgba(a, S, BLACK), S));
}
const t = glyphAlpha(paths, TEMPLATE_SIZE);
fs.writeFileSync(path.join(OUT_DIR, `template-${TEMPLATE_SIZE}.png`), encodePng(rgba(t, TEMPLATE_SIZE, TEMPLATE), TEMPLATE_SIZE));
console.log(`[tray-icons] wrote ${SIZES.length * 2 + 1} glyphs to ${path.relative(root, OUT_DIR)}`);

const pi = process.argv.indexOf('--preview');
if (pi > 0 && process.argv[pi + 1]) {
  const file = path.resolve(process.argv[pi + 1]);
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, preview(alphas));
  console.log(`[tray-icons] preview ${path.relative(root, file)}`);
}
