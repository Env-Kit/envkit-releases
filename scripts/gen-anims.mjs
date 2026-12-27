#!/usr/bin/env node
/**
 * Writes EnvKit's own Lottie animations to ui/src/assets/anim/*.json.
 *
 * Hand-built from simple shapes + trim paths so they stay tiny, carry the brand colours and have no
 * licence strings attached. Colours that must follow the theme are NOT baked in: the layer gets a
 * class (`cl`, which lottie-web writes onto the SVG <g>) and globals.css (`.ek-anim .ak-*`) paints it
 * from the theme tokens. Run: `node scripts/gen-anims.mjs` (output is deterministic).
 */
import { mkdirSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const OUT = join(dirname(fileURLToPath(import.meta.url)), '..', 'ui', 'src', 'assets', 'anim');
const FR = 60;
const SIZE = 100;

// ── colours (0–1 rgba) ────────────────────────────────────────────────────────
const hex = (h, a = 1) => [1, 3, 5].map((i) => +(parseInt(h.slice(i, i + 2), 16) / 255).toFixed(3)).concat(a);
const MINT = hex('#2dd4aa');
const TEAL = hex('#0d9488');
const WHITE = hex('#ffffff');
const GREY = hex('#8595a6'); // replaced by the theme through a class where it matters
const AMBER = hex('#f59e0b');
const PINK = hex('#f472b6');
const RED = hex('#ef4444');

// ── property helpers ──────────────────────────────────────────────────────────
const st = (k) => ({ a: 0, k });
const EASE_OUT = { i: [0.2, 1], o: [0.3, 0] };
const EASE_IN_OUT = { i: [0.6, 1], o: [0.4, 0] };
/** Animated property: frames = [[t, value], …]; value is a number or an array. */
function anim(frames, ease = EASE_OUT) {
  return {
    a: 1,
    k: frames.map(([t, v], idx) => {
      const s = Array.isArray(v) ? v : [v];
      const kf = { t, s };
      if (idx < frames.length - 1) {
        const n = s.length;
        kf.i = { x: Array(n).fill(ease.i[0]), y: Array(n).fill(ease.i[1]) };
        kf.o = { x: Array(n).fill(ease.o[0]), y: Array(n).fill(ease.o[1]) };
      }
      return kf;
    }),
  };
}

const tr = (o = {}) => ({
  ty: 'tr',
  p: o.p ?? st([0, 0]),
  a: o.a ?? st([0, 0]),
  s: o.s ?? st([100, 100]),
  r: o.r ?? st(0),
  o: o.o ?? st(100),
  sk: st(0),
  sa: st(0),
});
const group = (it, t) => ({ ty: 'gr', it: [...it, tr(t)] });
const ellipse = (w, h = w, p = [0, 0]) => ({ ty: 'el', d: 1, s: st([w, h]), p: st(p) });
const rect = (w, h, r = 0, p = [0, 0]) => ({ ty: 'rc', d: 1, s: st([w, h]), p: st(p), r: st(r) });
/** Straight polyline through points (no curves). */
const poly = (pts, closed = false) => ({
  ty: 'sh',
  d: 1,
  ks: st({ i: pts.map(() => [0, 0]), o: pts.map(() => [0, 0]), v: pts, c: closed }),
});
const fill = (c, o = st(100)) => ({ ty: 'fl', c: st(c), o, r: 1 });
const stroke = (c, w, o = st(100)) => ({ ty: 'st', c: st(c), o, w: st(w), lc: 2, lj: 2, ml: 4 });
/** Linear gradient fill from `a` (top-left) to `b` (bottom-right). */
const gradFill = (a, b, r = 40) => ({
  ty: 'gf',
  o: st(100),
  r: 1,
  s: st([-r, -r]),
  e: st([r, r]),
  t: 1,
  g: { p: 2, k: st([0, a[0], a[1], a[2], 1, b[0], b[1], b[2]]) },
});
const trimIn = (t0, t1, ease = EASE_OUT) => ({ ty: 'tm', s: st(0), e: anim([[t0, 0], [t1, 100]], ease), o: st(0), m: 1 });

function layer(ind, nm, shapes, op, ks = {}, extra = {}) {
  return {
    ddd: 0,
    ind,
    ty: 4,
    nm,
    sr: 1,
    ks: {
      o: ks.o ?? st(100),
      r: ks.r ?? st(0),
      p: ks.p ?? st([SIZE / 2, SIZE / 2, 0]),
      a: ks.a ?? st([0, 0, 0]),
      s: ks.s ?? st([100, 100, 100]),
    },
    ao: 0,
    shapes,
    ip: 0,
    op,
    st: 0,
    bm: 0,
    ...extra,
  };
}
const comp = (nm, op, layers) => ({ v: '5.7.0', fr: FR, ip: 0, op, w: SIZE, h: SIZE, nm, ddd: 0, assets: [], layers });
/** Pop-in scale with a small overshoot. */
const popIn = (t0, t1) =>
  anim([
    [t0, [0, 0, 100]],
    [t0 + (t1 - t0) * 0.7, [108, 108, 100]],
    [t1, [100, 100, 100]],
  ]);

// ── the animations ────────────────────────────────────────────────────────────
const ANIMS = {};

// Success: a mint→teal disc pops in, then a white check draws itself. Brand colours on purpose,
// the same in both themes (white on the gradient reads on light and dark).
{
  const op = 48;
  ANIMS.success = comp('success', op, [
    layer(1, 'check', [group([poly([[-17, 1], [-5, 13], [18, -12]]), trimIn(12, 34), stroke(WHITE, 8)])], op),
    layer(2, 'disc', [group([ellipse(84), gradFill(MINT, TEAL)])], op, { s: popIn(0, 16) }),
  ]);
}

// Failure: a danger disc pops in with a small shake, a cross draws in two strokes.
{
  const op = 48;
  const shake = anim(
    [
      [16, [50, 50, 0]],
      [20, [46, 50, 0]],
      [24, [54, 50, 0]],
      [28, [48, 50, 0]],
      [32, [50, 50, 0]],
    ],
    EASE_IN_OUT,
  );
  ANIMS.failure = comp('failure', op, [
    layer(
      1,
      'cross',
      [
        group([poly([[-13, -13], [13, 13]]), trimIn(10, 22), stroke(WHITE, 8)]),
        group([poly([[13, -13], [-13, 13]]), trimIn(16, 28), stroke(WHITE, 8)]),
      ],
      op,
      { p: shake },
      { cl: 'ak-stroke-bg' },
    ),
    layer(2, 'disc', [group([ellipse(84), fill(RED)])], op, { s: popIn(0, 16), p: shake }, { cl: 'ak-fill-danger' }),
  ]);
}

// Warning: a rounded triangle pops in, the "!" draws down and its dot pops.
{
  const op = 48;
  ANIMS.warning = comp('warning', op, [
    layer(
      1,
      'mark',
      [
        group([poly([[0, -12], [0, 6]]), trimIn(12, 26), stroke(WHITE, 8)]),
        group([ellipse(8), fill(WHITE)], { p: st([0, 20]), s: anim([[24, [0, 0]], [32, [120, 120]], [36, [100, 100]]]) }),
      ],
      op,
      { p: st([50, 54, 0]) },
      { cl: 'ak-mark-bg' },
    ),
    layer(
      2,
      'triangle',
      [group([poly([[0, -36], [40, 34], [-40, 34]], true), { ty: 'rd', nm: 'round', r: st(10) }, fill(AMBER), stroke(AMBER, 8)])],
      op,
      { s: popIn(0, 16), p: st([50, 54, 0]) },
      { cl: 'ak-fill-warning' },
    ),
  ]);
}

// Connected: two nodes pop in, the link between them draws, a pulse travels across, both end filled.
{
  const op = 60;
  const node = (x, t0, cls) =>
    layer(cls === 'a' ? 3 : 4, `node-${cls}`, [group([ellipse(22), fill(MINT, anim([[34, 0], [44, 100]])), stroke(TEAL, 6)])], op, {
      p: st([x, 50, 0]),
      s: popIn(t0, t0 + 12),
    }, { cl: 'ak-node' });
  ANIMS.connected = comp('connected', op, [
    layer(
      1,
      'pulse',
      [group([ellipse(10), fill(MINT)], { p: anim([[22, [-23, 0]], [38, [23, 0]]], EASE_IN_OUT), o: anim([[22, 0], [26, 100], [34, 100], [38, 0]]) })],
      op,
    ),
    layer(2, 'link', [group([poly([[-23, 0], [23, 0]]), trimIn(10, 24), stroke(TEAL, 6)])], op, {}, { cl: 'ak-stroke-primary' }),
    node(16, 0, 'a'),
    node(84, 6, 'b'),
  ]);
}

// Empty: a closed box (theme ink) settles in, then its flaps swing open once. Neutral, never brand.
{
  const op = 54;
  const box = layer(
    3,
    'box',
    [
      group([poly([[-28, -8], [28, -8], [28, 26], [-28, 26]], true), { ty: 'rd', nm: 'round', r: st(3) }, stroke(GREY, 5)]),
      group([poly([[-10, 4], [10, 4]]), stroke(GREY, 5)]),
    ],
    op,
    { p: anim([[0, [50, 40, 0]], [18, [50, 56, 0]], [24, [50, 54, 0]]]), o: anim([[0, 0], [10, 100]]) },
    { cl: 'ak-stroke-ink' },
  );
  const flap = (ind, side) =>
    layer(
      ind,
      `flap-${side}`,
      [group([poly([[0, 0], [side * 24, 0]]), stroke(GREY, 5)])],
      op,
      {
        p: anim([[0, [50 + side * 28, 32, 0]], [18, [50 + side * 28, 48, 0]], [24, [50 + side * 28, 46, 0]]]),
        // Closed (folded inward over the top) → swung open, up and outward.
        r: anim([[18, side * -180], [40, side * -28], [48, side * -36]], EASE_IN_OUT),
        o: anim([[0, 0], [10, 100]]),
      },
      { cl: 'ak-stroke-ink' },
    );
  ANIMS.empty = comp('empty', op, [flap(1, -1), flap(2, 1), box]);
}

// Celebrate: a short confetti burst from the centre, once. Ends empty (decoration only).
{
  const op = 54;
  const colours = [MINT, TEAL, AMBER, PINK, MINT, TEAL, AMBER, PINK, MINT, TEAL, AMBER, PINK, MINT, TEAL];
  const layers = colours.map((c, i) => {
    const n = colours.length;
    const ang = (i / n) * Math.PI * 2 + (i % 2 ? 0.18 : -0.1);
    const dist = 30 + ((i * 7) % 4) * 4;
    const x = +(Math.cos(ang) * dist).toFixed(1);
    const y = +(Math.sin(ang) * dist).toFixed(1);
    const shape = i % 3 === 0 ? ellipse(6) : rect(5, 9, 1);
    return layer(
      i + 1,
      `bit-${i}`,
      [group([shape, fill(c)])],
      op,
      {
        p: anim([[0, [50, 50, 0]], [26, [50 + x, 50 + y, 0]], [op - 4, [50 + x, 50 + y + 12, 0]]]),
        r: anim([[0, 0], [op - 4, (i % 2 ? 1 : -1) * 220]], { i: [0.4, 1], o: [0.2, 0] }),
        o: anim([[0, 0], [3, 100], [30, 100], [op - 4, 0]]),
        s: anim([[0, [40, 40, 100]], [12, [100, 100, 100]]]),
      },
    );
  });
  ANIMS.celebrate = comp('celebrate', op, layers);
}

mkdirSync(OUT, { recursive: true });
for (const [name, data] of Object.entries(ANIMS)) {
  const file = join(OUT, `${name}.json`);
  const json = JSON.stringify(data);
  writeFileSync(file, `${json}\n`);
  console.log(`${name}.json ${json.length} B`);
}
