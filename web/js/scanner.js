// Caméra et lecture des codes-barres EAN-13.
// Safari sur iPhone n'a pas l'API BarcodeDetector activée : on utilise alors zxing-wasm (copie locale, marche hors ligne).

let detector = null;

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
  }

  async start() {
    if (this.running) return;
    this.running = true;
    const det = await getDetector();
    const native = !(det instanceof (window.BarcodeDetectionAPI?.BarcodeDetector ?? class {}));
    this.stream = await navigator.mediaDevices.getUserMedia({
      audio: false,
      // 1080p : des barres plus larges en pixels, donc une lecture qui tolère mieux le flou.
      video: { facingMode: { ideal: 'environment' }, width: { ideal: 1920 }, height: { ideal: 1080 } },
    });
    this.video.srcObject = this.stream;
    this.video.setAttribute('playsinline', '');
    this.video.muted = true;
    await this.video.play();
    await this.tuneCamera();
    const canvas = document.createElement('canvas');
    const ctx = canvas.getContext('2d', { willReadFrequently: true });
    let n = 0;
    const next = () => {
      if (!this.running) return;
      // Une lecture par nouvelle image de la caméra, sans attente fixe entre deux.
      if (this.video.requestVideoFrameCallback) this.video.requestVideoFrameCallback(() => loop());
      else setTimeout(loop, 40);
    };
    const loop = async () => {
      if (!this.running) return;
      if (!this.paused && this.video.readyState >= 2 && this.video.videoWidth) {
        try {
          // Le plus souvent : la bande autour du cadre de visée, lue vite (pas de rotation ni d'inversion).
          // Une image sur quatre : l'image entière avec tous les essais, pour un code tenu de travers ou hors du cadre.
          const full = ++n % 4 === 0;
          const src = full ? this.video : this.band(canvas, ctx);
          const input = full || native ? src : ctx.getImageData(0, 0, canvas.width, canvas.height);
          const codes = await det.detect(input, full ? undefined : { tryRotate: false, tryInvert: false });
          const code = codes.find((c) => /^\d{8,13}$/.test(c.rawValue))?.rawValue;
          // Le même code reste devant la caméra : relu seulement après 1,5 s d'absence (chaque lecture repousse l'échéance).
          if (code && code === this.last.code && Date.now() - this.last.at <= 1500) this.last.at = Date.now();
          else if (code) {
            this.last = { code, at: Date.now() };
            this.onCode(code);
          }
        } catch {
          /* image illisible : on continue */
        }
      }
      next();
    };
    next();
  }

  /** Copie dans `canvas` la bande de l'image vidéo qui entoure le cadre de visée (.scan-frame), en tenant compte du recadrage « cover ». */
  band(canvas, ctx) {
    const v = this.video;
    const vw = v.videoWidth, vh = v.videoHeight;
    const ew = v.clientWidth || vw, eh = v.clientHeight || vh;
    const scale = Math.max(ew / vw, eh / vh);
    const ox = (vw * scale - ew) / 2, oy = (vh * scale - eh) / 2;
    // Cadre affiché de 34 % à 56 % de la hauteur : on lit de 22 % à 68 %, toute la largeur visible.
    const sx = Math.max(0, ox / scale), sw = Math.min(vw - sx, ew / scale);
    const sy = Math.max(0, (oy + 0.22 * eh) / scale), sh = Math.min(vh - sy, (0.46 * eh) / scale);
    const k = Math.min(1, 1280 / sw);
    const w = Math.round(sw * k), h = Math.round(sh * k);
    if (canvas.width !== w || canvas.height !== h) { canvas.width = w; canvas.height = h; }
    ctx.drawImage(v, sx, sy, sw, sh, 0, 0, w, h);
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

  stop() {
    this.running = false;
    this.stream?.getTracks().forEach((t) => t.stop());
    this.stream = null;
    this.torch = false;
  }

  pause(p = true) {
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
