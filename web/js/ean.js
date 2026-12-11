// Lecture de secours des EAN-13, quand zxing ne lit rien.
//
// zxing exige une marge claire de part et d'autre du code (la « zone de silence »). Certains éditeurs
// impriment le code sur l'illustration, avec une marge trop étroite : les barres sont nettes mais zxing
// refuse le code. Ici aucune marge n'est demandée. Pour éviter les fausses lectures, il faut la clé de
// contrôle, un préfixe de livre (978, 979) et les gardes à la bonne largeur ; le scanner exige en plus
// la même lecture sur deux images.

// Largeurs (en modules) des 4 barres et espaces de chaque chiffre, jeu L ; le jeu G est le même à
// l'envers, le jeu R (moitié droite) a les mêmes largeurs que L.
const L = ['3211', '2221', '2122', '1411', '1132', '1231', '1114', '1312', '1213', '3112'].map((s) => [...s].map(Number));
const G = L.map((w) => [...w].reverse());
// Parité des six chiffres de gauche selon le premier chiffre.
const PARITY = ['LLLLLL', 'LLGLGG', 'LLGGLG', 'LLGGGL', 'LGLLGG', 'LGGLLG', 'LGGGLL', 'LGLGLG', 'LGLGGL', 'LGGLGL'];

/** Le code EAN-13 lu dans une image en niveaux de gris (barres verticales), ou null. */
export function decodeEan13(gray, w, h) {
  // Tranches horizontales qui se chevauchent : la moyenne des lignes d'une tranche efface la texture
  // d'une illustration sous les barres.
  const sh = Math.max(4, Math.round(h / 14));
  for (let y0 = 0; y0 + sh <= h; y0 += Math.max(2, sh >> 1)) {
    const profile = new Float32Array(w);
    for (let y = y0; y < y0 + sh; y++) {
      const row = y * w;
      for (let x = 0; x < w; x++) profile[x] += gray[row + x];
    }
    const runs = toRuns(profile, w);
    // Code tenu à l'envers : la même suite lue de droite à gauche (qui doit aussi commencer par une barre).
    const rev = runs.slice().reverse();
    if (runs.length % 2 === 0) rev.unshift(0);
    const code = decodeRuns(runs) ?? decodeRuns(rev);
    if (code) return code;
  }
  return null;
}

/** Niveaux de gris d'un ImageData (luminance). */
export function toGray(img) {
  const { data, width, height } = img;
  const g = new Uint8Array(width * height);
  for (let i = 0, j = 0; j < g.length; i += 4, j++) g[j] = (data[i] * 77 + data[i + 1] * 150 + data[i + 2] * 29) >> 8;
  return g;
}

/** Largeurs des zones sombres et claires d'un profil, mesurées entre ses bords (pics de la pente, au dixième de pixel
 *  près) : un espace fin entre deux barres épaisses et floues reste un bord montant puis descendant, même quand il ne
 *  repasse pas sous un seuil. La première zone est sombre. */
function toRuns(p, w) {
  // Pente sur un profil légèrement lissé (1-2-1) : le grain du papier ne fait pas de bords.
  const q = new Float32Array(w);
  for (let x = 1; x < w - 1; x++) q[x] = p[x - 1] + 2 * p[x] + p[x + 1];
  q[0] = q[1]; q[w - 1] = q[w - 2];
  const d = new Float32Array(w);
  for (let x = 1; x < w - 1; x++) d[x] = (q[x + 1] - q[x - 1]) / 4;
  let lo = Infinity, hi = -Infinity;
  for (let x = 0; x < w; x++) { if (p[x] < lo) lo = p[x]; if (p[x] > hi) hi = p[x]; }
  const min = (hi - lo) * 0.06; // pente minimale d'un bord : en dessous, c'est du bruit
  const edges = []; // [position, +1 montant (vers le clair) | -1 descendant]
  for (let x = 2; x < w - 2; x++) {
    const v = d[x];
    if (Math.abs(v) < min) continue;
    if (v > 0 ? v >= d[x - 1] && v > d[x + 1] : v <= d[x - 1] && v < d[x + 1]) {
      // Sommet de la parabole passant par les trois points.
      const den = d[x - 1] - 2 * v + d[x + 1];
      const pos = x + (den ? (0.5 * (d[x - 1] - d[x + 1])) / den : 0);
      const sign = v > 0 ? 1 : -1;
      const last = edges[edges.length - 1];
      // Deux bords du même sens de suite : on garde le plus marqué.
      if (last && last[1] === sign) { if (Math.abs(v) > last[2]) edges[edges.length - 1] = [pos, sign, Math.abs(v)]; }
      else edges.push([pos, sign, Math.abs(v)]);
    }
  }
  let k = edges.findIndex((e) => e[1] < 0);
  if (k < 0) return [];
  const runs = [];
  for (; k + 1 < edges.length; k++) runs.push(edges[k + 1][0] - edges[k][0]);
  return runs;
}

/** Cherche un EAN-13 dans une suite de largeurs alternées commençant par une zone sombre (indices pairs = barres). */
function decodeRuns(runs) {
  for (let i = 0; i + 59 <= runs.length; i += 2) {
    const code = decodeAt(runs, i);
    if (code) return code;
  }
  return null;
}

// Pour chaque motif : distances entre bords de même sens (barre + espace voisins), insensibles au flou qui
// amincit les barres fines, et largeur totale des barres pour départager 1/7 et 2/8 (mêmes distances).
const shape = (w, barsAt) => ({ e1: w[0] + w[1], e2: w[1] + w[2], e3: w[2] + w[3], bars: w[barsAt] + w[barsAt + 2] });
const LEFT = [...L.map((w, v) => ['L', v, shape(w, 1)]), ...G.map((w, v) => ['G', v, shape(w, 1)])];
const RIGHT = L.map((w, v) => ['R', v, shape(w, 0)]);

function decodeAt(runs, i) {
  let total = 0;
  for (let k = 0; k < 59; k++) total += runs[i + k];
  const m = total / 95;
  if (m < 1.2) return null;
  // Gardes : début (barre, espace, barre), milieu (5 zones), fin (3 zones), toutes d'un module ; mesurées par paires.
  const pair = (k) => runs[i + k] + runs[i + k + 1];
  for (const k of [0, 1, 27, 28, 29, 30, 56, 57]) if (pair(k) < 1.3 * m || pair(k) > 2.8 * m) return null;
  // Le flou et le seuil épaississent les barres (ou les espaces) d'une même quantité : on la mesure sur les gardes,
  // dont barres et espaces font tous un module, et on la retire avant de comparer les largeurs de barres.
  const gb = [0, 2, 28, 30, 56, 58].reduce((a, k) => a + runs[i + k], 0) / 6;
  const gs = [1, 27, 29, 31, 57].reduce((a, k) => a + runs[i + k], 0) / 5;
  const fix = (gb - gs) / 2;
  const digits = [];
  let parity = '';
  for (let d = 0; d < 12; d++) {
    const at = i + (d < 6 ? 3 + 4 * d : 32 + 4 * (d - 6));
    const barFirst = d >= 6;
    const w = runs.slice(at, at + 4).map((x, j) => x + ((j % 2 === 0) === barFirst ? -fix : fix));
    const s = w[0] + w[1] + w[2] + w[3];
    if (s < 5 * m || s > 9 * m) return null;
    const k = 7 / s;
    const got = shape(w.map((x) => x * k), d < 6 ? 1 : 0);
    // D'abord la forme (distances entre bords) ; 1/7 et 2/8 ont la même : la largeur des barres les départage.
    const err = (p) => Math.abs(got.e1 - p.e1) + Math.abs(got.e2 - p.e2) + Math.abs(got.e3 - p.e3);
    const cands = (d < 6 ? LEFT : RIGHT).map(([name, v, p]) => ({ name, v, p, e: err(p) })).sort((x, y) => x.e - y.e);
    const top = cands[0];
    const same = (c) => c.p.e1 === top.p.e1 && c.p.e2 === top.p.e2 && c.p.e3 === top.p.e3;
    const other = cands.find((c) => !same(c));
    // Chiffre trop incertain, ou trop proche d'une autre forme : on abandonne.
    if (top.e > 1.5 || other.e - top.e < 0.25) return null;
    const twins = cands.filter(same).sort((x, y) => Math.abs(got.bars - x.p.bars) - Math.abs(got.bars - y.p.bars));
    if (twins.length > 1 && Math.abs(got.bars - twins[1].p.bars) - Math.abs(got.bars - twins[0].p.bars) < 0.3) return null;
    const best = [twins[0].name, twins[0].v];
    digits.push(best[1]);
    if (d < 6) parity += best[0];
  }
  const first = PARITY.indexOf(parity);
  if (first < 0) return null;
  const all = [first, ...digits];
  const check = (10 - (all.slice(0, 12).reduce((a, v, k) => a + v * (k % 2 ? 3 : 1), 0) % 10)) % 10;
  if (check !== all[12]) return null;
  const code = all.join('');
  return /^97[89]/.test(code) ? code : null;
}
