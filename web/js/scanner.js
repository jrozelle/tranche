// Caméra et lecture des codes-barres EAN-13.
// Safari sur iPhone n'a pas l'API BarcodeDetector activée : on utilise alors zxing-wasm (copie locale, marche hors ligne).

import { decodeEan13, toGray } from './ean.js?v=29';

let detector = null;
const pick = (codes) => codes.find((c) => /^\d{8,13}$/.test(c.rawValue))?.rawValue ?? null;

async function getDetector() {
  if (detector) return detector;
  const formats = ['ean_13', 'ean_8', 'upc_a'];
  if ('BarcodeDetector' in window) {
    try {
      const supported = await window.BarcodeDetector.getSupportedFormats();
      if (supported.includes('ean_13')) return (detector = new window.BarcodeDetector({ formats }));
    } catch {
      /* repli sur zxing */
    }
  }
  const api = window.BarcodeDetectionAPI;
  api.prepareZXingModule({
    overrides: { locateFile: (path, prefix) => (path.endsWith('.wasm') ? '/vendor/zxing_reader.wasm' : prefix + path) },
  });
  return (detector = new api.BarcodeDetector({ formats }));
}

export class Scanner {
  constructor(video, onCode) {
    this.video = video;
    this.onCode = onCode;
    this.stream = null;
    this.running = false;
    this.paused = false;
    this.last = { code: null, at: 0 };
    this.torch = false;
    this.maybe = null;
    this.diag = { t0: Date.now(), n: { h: 0, v: 0, f: 0 }, ms: { h: 0, v: 0, f: 0, fb: 0 }, band: null };
  }

  async start() {
    if (this.running) return;
    this.running = true;
    // Chaque démarrage a son numéro : une boucle d'un démarrage précédent (rappel d'image encore en attente) s'arrête
    // d'elle-même au lieu de tourner à côté de la nouvelle.
    const gen = (this.gen = (this.gen ?? 0) + 1);
    const alive = () => this.running && this.gen === gen;
    // Nouveau démarrage (retour au scanner) : le dernier livre lu peut être relu tout de suite.
    this.last = { code: null, at: 0 };
    const det = await getDetector();
    const native = !(det instanceof (window.BarcodeDetectionAPI?.BarcodeDetector ?? class {}));
    const stream = await navigator.mediaDevices.getUserMedia({
      audio: false,
      // 1080p : des barres plus larges en pixels, donc une lecture qui tolère mieux le flou.
      video: { facingMode: { ideal: 'environment' }, width: { ideal: 1920 }, height: { ideal: 1080 } },
    });
    // Scanner quitté pendant que la caméra démarrait : on la rend tout de suite.
    if (!alive()) return stream.getTracks().forEach((t) => t.stop());
    this.stream = stream;
    this.video.srcObject = this.stream;
    this.video.setAttribute('playsinline', '');
    this.video.muted = true;
    await this.video.play();
    await this.tuneCamera();
    this.report('début');
    // Un canvas par bande (horizontale, verticale) : pas de réallocation d'une image à l'autre.
    const bands = [0, 1].map(() => {
      const canvas = document.createElement('canvas');
      return { canvas, ctx: canvas.getContext('2d', { willReadFrequently: true }) };
    });
    const whole = (() => {
      const canvas = document.createElement('canvas');
      return { canvas, ctx: canvas.getContext('2d', { willReadFrequently: true }) };
    })();
    let n = 0;
    const next = () => {
      if (!alive()) return;
      // Une lecture par nouvelle image de la caméra, sans attente fixe entre deux.
      if (this.video.requestVideoFrameCallback) this.video.requestVideoFrameCallback(() => loop());
      else setTimeout(loop, 40);
    };
    const loop = async () => {
      if (!alive()) return;
      if (!this.paused && this.video.readyState >= 2 && this.video.videoWidth) {
        try {
          // Sur quatre images : deux fois la bande horizontale autour du cadre de visée, une fois une bande
          // verticale (livre tenu en hauteur, code-barre debout), lues vite (pas de rotation ni d'inversion) ;
          // une fois l'image entière avec tous les essais, pour un code tenu de travers ou hors du cadre.
          const k = ++n % 4;
          const kind = k === 0 ? 'f' : k === 2 ? 'v' : 'h';
          const t0 = performance.now();
          let code = null, reader = null;
          if (k === 0) {
            // Image entière réduite à 1080 px de long : lue en entier (1920 px), elle bloquait la caméra environ 140 ms
            // sur iPhone, une image sur quatre. Un code tenu de travers ou hors du cadre reste assez grand pour être lu.
            const v = this.video;
            const r = Math.min(1, 1080 / Math.max(v.videoWidth, v.videoHeight));
            const w = Math.round(v.videoWidth * r), h = Math.round(v.videoHeight * r);
            if (whole.canvas.width !== w || whole.canvas.height !== h) { whole.canvas.width = w; whole.canvas.height = h; }
            whole.ctx.drawImage(v, 0, 0, w, h);
            code = pick(await det.detect(native ? whole.canvas : whole.ctx.getImageData(0, 0, w, h)));
            reader = 'zxing-image';
          } else {
            const { canvas, ctx } = bands[k === 2 ? 1 : 0];
            this.band(canvas, ctx, k === 2);
            const img = native ? null : ctx.getImageData(0, 0, canvas.width, canvas.height);
            code = pick(await det.detect(native ? canvas : img, { tryRotate: false, tryInvert: false }));
            reader = `zxing-${kind}`;
            if (!code) {
              const t1 = performance.now();
              code = this.fallback(img ?? ctx.getImageData(0, 0, canvas.width, canvas.height));
              this.diag.ms.fb += performance.now() - t1;
              reader = `secours-${kind}`;
            }
            if (k === 1) this.diag.band = canvas;
          }
          this.diag.n[kind]++;
          this.diag.ms[kind] += performance.now() - t0;
          // Le même code reste devant la caméra : relu seulement après 1,5 s d'absence (chaque lecture repousse l'échéance).
          if (code && code === this.last.code && Date.now() - this.last.at <= 1500) this.last.at = Date.now();
          else if (code) {
            this.last = { code, at: Date.now() };
            this.report(`lu ${code} par ${reader}`);
            this.onCode(code);
          } else if (Date.now() - this.diag.t0 > 8000) this.report('rien lu en 8 s', true);
        } catch {
          /* image illisible : on continue */
        }
      }
      next();
    };
    next();
  }

  /** Lecture de secours (marge trop étroite pour zxing) : retenue seulement si l'image précédente lue ainsi donnait le même code. */
  fallback(img) {
    const code = decodeEan13(toGray(img), img.width, img.height);
    const prev = this.maybe;
    this.maybe = code ? { code, at: Date.now() } : prev;
    return code && prev?.code === code && Date.now() - prev.at < 1000 ? code : null;
  }

  /** Copie dans `canvas` une bande de l'image vidéo autour du cadre de visée (.scan-frame), en tenant compte du recadrage
   *  « cover ». Horizontale : toute la largeur visible. Verticale : toute la hauteur visible, tournée d'un quart de tour
   *  pour que les barres d'un code debout soient verticales. */
  band(canvas, ctx, vertical = false) {
    const v = this.video;
    const vw = v.videoWidth, vh = v.videoHeight;
    const ew = v.clientWidth || vw, eh = v.clientHeight || vh;
    const scale = Math.max(ew / vw, eh / vh);
    const ox = (vw * scale - ew) / 2, oy = (vh * scale - eh) / 2;
    let sx, sy, sw, sh;
    if (vertical) {
      // Le tiers central de la largeur, sur toute la hauteur visible.
      sx = Math.max(0, (ox + 0.3 * ew) / scale); sw = Math.min(vw - sx, (0.4 * ew) / scale);
      sy = Math.max(0, oy / scale); sh = Math.min(vh - sy, eh / scale);
    } else {
      // Cadre affiché de 34 % à 56 % de la hauteur : on lit de 22 % à 68 %, toute la largeur visible.
      sx = Math.max(0, ox / scale); sw = Math.min(vw - sx, ew / scale);
      sy = Math.max(0, (oy + 0.22 * eh) / scale); sh = Math.min(vh - sy, (0.46 * eh) / scale);
    }
    const long = vertical ? sh : sw;
    const k = Math.min(1, 1280 / long);
    const w = Math.round(sw * k), h = Math.round(sh * k);
    const cw = vertical ? h : w, ch = vertical ? w : h;
    if (canvas.width !== cw || canvas.height !== ch) { canvas.width = cw; canvas.height = ch; }
    ctx.save();
    if (vertical) { ctx.translate(cw, 0); ctx.rotate(Math.PI / 2); }
    ctx.drawImage(v, sx, sy, sw, sh, 0, 0, w, h);
    ctx.restore();
    return canvas;
  }

  /** Mise au point continue et léger zoom quand l'appareil le permet : on tient le livre plus loin, là où l'objectif fait le point. */
  async tuneCamera() {
    const track = this.stream?.getVideoTracks()[0];
    const caps = track?.getCapabilities?.() ?? {};
    const advanced = [];
    if (caps.focusMode?.includes('continuous')) advanced.push({ focusMode: 'continuous' });
    if (caps.zoom && caps.zoom.max >= 1.5) advanced.push({ zoom: Math.min(2, caps.zoom.max) });
    for (const c of advanced) {
      try {
        await track.applyConstraints({ advanced: [c] });
      } catch {
        /* réglage refusé : on garde celui par défaut */
      }
    }
  }

  /** Diagnostic (temporaire) : mesures de la visée en cours envoyées au serveur, avec l'image de la bande de visée
   *  quand rien n'a été lu ; puis une nouvelle visée commence. */
  report(what, withImage = false) {
    const d = this.diag;
    const secs = (Date.now() - d.t0) / 1000;
    if (d.n.h + d.n.v + d.n.f > 0) {
      const avg = (k) => (d.n[k] ? Math.round(d.ms[k] / d.n[k]) : '-');
      const track = this.stream?.getVideoTracks()[0];
      const set = track?.getSettings?.() ?? {};
      const caps = track?.getCapabilities?.() ?? {};
      const info = [
        what,
        `visée ${secs.toFixed(1)} s`,
        `${((d.n.h + d.n.v + d.n.f) / secs).toFixed(1)} im/s`,
        `ms h/v/image/secours ${avg('h')}/${avg('v')}/${avg('f')}/${d.n.h + d.n.v ? Math.round(d.ms.fb / (d.n.h + d.n.v)) : '-'}`,
        `vidéo ${this.video.videoWidth}x${this.video.videoHeight} écran ${this.video.clientWidth}x${this.video.clientHeight}`,
        `zoom ${set.zoom ?? '-'} (max ${caps.zoom?.max ?? '-'}) mise au point ${set.focusMode ?? '-'} ${set.frameRate ? Math.round(set.frameRate) + ' i/s' : ''}`,
      ].join(' · ');
      const send = (blob) => fetch(`/api/scan-diag?info=${encodeURIComponent(info)}`, { method: 'POST', body: blob ?? '', credentials: 'same-origin' }).catch(() => {});
      if (withImage && d.band) d.band.toBlob((b) => send(b), 'image/jpeg', 0.8);
      else send(null);
    }
    this.diag = { t0: Date.now(), n: { h: 0, v: 0, f: 0 }, ms: { h: 0, v: 0, f: 0, fb: 0 }, band: null };
  }

  stop() {
    if (this.running && Date.now() - this.diag.t0 > 3000) this.report('arrêt sans lecture', true);
    this.running = false;
    this.stream?.getTracks().forEach((t) => t.stop());
    this.stream = null;
    this.torch = false;
  }

  pause(p = true) {
    if (!p && this.paused) this.report('reprise'); // nouvelle visée (les mesures de l'écran de verdict ne comptent pas)
    this.paused = p;
    // Reprise : le livre qu'on vient de lire est sans doute encore devant la caméra ; il ne revient qu'après
    // 1,5 s sans le voir (ou après un autre code).
    if (!p) this.last.at = Date.now();
  }

  canTorch() {
    const track = this.stream?.getVideoTracks()[0];
    return !!track?.getCapabilities?.().torch;
  }

  async toggleTorch() {
    const track = this.stream?.getVideoTracks()[0];
    if (!track) return false;
    this.torch = !this.torch;
    try {
      await track.applyConstraints({ advanced: [{ torch: this.torch }] });
    } catch {
      this.torch = false;
    }
    return this.torch;
  }
}

// --- Retour sonore et haptique ---
// iOS ne permet pas la vibration depuis le web : chaque verdict a donc aussi son propre son.

let audio;
export function feedback(kind) {
  const tones = {
    owned: [[880, 0.08], [1320, 0.12]],
    owned_other: [[880, 0.08], [1100, 0.12]],
    missing: [[660, 0.1], [520, 0.16]],
    unknown: [[440, 0.18]],
    unknown_known: [[440, 0.18]],
    invalid: [[220, 0.2]],
    beep: [[1200, 0.06]],
  }[kind] ?? [[600, 0.1]];
  const vib = { owned: [60], owned_other: [60, 40, 60], missing: [150, 60, 150], beep: [30] }[kind] ?? [250];
  navigator.vibrate?.(vib);
  try {
    audio ??= new (window.AudioContext || window.webkitAudioContext)();
    let t = audio.currentTime;
    for (const [freq, dur] of tones) {
      const o = audio.createOscillator();
      const g = audio.createGain();
      o.frequency.value = freq;
      g.gain.setValueAtTime(0.15, t);
      g.gain.exponentialRampToValueAtTime(0.001, t + dur);
      o.connect(g).connect(audio.destination);
      o.start(t);
      o.stop(t + dur);
      t += dur + 0.02;
    }
  } catch {
    /* pas de son disponible */
  }
}

/** iOS n'autorise le son qu'après un geste de l'utilisateur : à appeler sur le premier toucher. */
export function unlockAudio() {
  try {
    audio ??= new (window.AudioContext || window.webkitAudioContext)();
    audio.resume();
  } catch {
    /* rien */
  }
}
