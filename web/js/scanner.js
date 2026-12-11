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
    this.stream = await navigator.mediaDevices.getUserMedia({
      audio: false,
      video: { facingMode: { ideal: 'environment' }, width: { ideal: 1280 }, height: { ideal: 720 } },
    });
    this.video.srcObject = this.stream;
    this.video.setAttribute('playsinline', '');
    this.video.muted = true;
    await this.video.play();
    const loop = async () => {
      if (!this.running) return;
      if (!this.paused && this.video.readyState >= 2) {
        try {
          const codes = await det.detect(this.video);
          const code = codes.find((c) => /^\d{8,13}$/.test(c.rawValue))?.rawValue;
          // Le même code reste devant la caméra : on ne le relit pas avant 3 secondes.
          if (code && (code !== this.last.code || Date.now() - this.last.at > 3000)) {
            this.last = { code, at: Date.now() };
            this.onCode(code);
          }
        } catch {
          /* image illisible : on continue */
        }
      }
      setTimeout(loop, 120);
    };
    loop();
  }

  stop() {
    this.running = false;
    this.stream?.getTracks().forEach((t) => t.stop());
    this.stream = null;
    this.torch = false;
  }

  pause(p = true) {
    this.paused = p;
    if (!p) this.last = { code: null, at: 0 };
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
