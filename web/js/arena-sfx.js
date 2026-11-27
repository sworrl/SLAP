/**
 * SLAP WebAudio Broadcast SFX Engine (Arena Goal Horn, PP Stinger, Buzzer)
 */
class ArenaSfx {
    constructor() {
        this.ctx = null;
        try {
            this.enabled = localStorage.getItem("slap.sfx") === "1";
        } catch (_) {
            this.enabled = false;
        }
    }

    _ensureCtx() {
        if (!this.ctx) {
            const AudioCtx = window.AudioContext || window.webkitAudioContext;
            if (AudioCtx) this.ctx = new AudioCtx();
        }
        if (this.ctx && this.ctx.state === "suspended") {
            this.ctx.resume().catch(() => {});
        }
        return this.ctx;
    }

    setEnabled(val) {
        this.enabled = Boolean(val);
        if (this.enabled) this._ensureCtx();
        try { localStorage.setItem("slap.sfx", this.enabled ? "1" : "0"); } catch (_) {}
        return this.enabled;
    }

    toggle() {
        return this.setEnabled(!this.enabled);
    }

    playGoalHorn(force = false) {
        if (!this.enabled && !force) return;
        const ctx = this._ensureCtx();
        if (!ctx) return;

        const now = ctx.currentTime;
        const master = ctx.createGain();
        master.gain.setValueAtTime(0.001, now);
        master.gain.exponentialRampToValueAtTime(0.32, now + 0.08);
        master.gain.setValueAtTime(0.30, now + 1.5);
        master.gain.exponentialRampToValueAtTime(0.001, now + 2.4);

        const filter = ctx.createBiquadFilter();
        filter.type = "lowpass";
        filter.frequency.setValueAtTime(920, now);
        filter.frequency.exponentialRampToValueAtTime(480, now + 2.3);
        filter.connect(master);
        master.connect(ctx.destination);

        // Dual detuned brass chord + sub-bass growl
        const freqs = [116.54, 146.83, 174.61, 58.27];
        for (const f of freqs) {
            const osc = ctx.createOscillator();
            osc.type = f < 80 ? "triangle" : "sawtooth";
            osc.frequency.setValueAtTime(f, now);
            osc.detune.setValueAtTime((Math.random() - 0.5) * 14, now);
            osc.connect(filter);
            osc.start(now);
            osc.stop(now + 2.45);
        }

        // Crowd roar burst
        const bufSize = Math.floor(ctx.sampleRate * 2.2);
        const buf = ctx.createBuffer(1, bufSize, ctx.sampleRate);
        const data = buf.getChannelData(0);
        for (let i = 0; i < bufSize; i++) data[i] = Math.random() * 2 - 1;
        const noise = ctx.createBufferSource();
        noise.buffer = buf;
        const nFilter = ctx.createBiquadFilter();
        nFilter.type = "bandpass";
        nFilter.frequency.setValueAtTime(650, now);
        nFilter.Q.value = 0.7;
        const nGain = ctx.createGain();
        nGain.gain.setValueAtTime(0.001, now);
        nGain.gain.exponentialRampToValueAtTime(0.16, now + 0.25);
        nGain.gain.exponentialRampToValueAtTime(0.001, now + 2.2);
        noise.connect(nFilter);
        nFilter.connect(nGain);
        nGain.connect(ctx.destination);
        noise.start(now);
    }

    playPowerPlayStinger(force = false) {
        if (!this.enabled && !force) return;
        const ctx = this._ensureCtx();
        if (!ctx) return;

        const now = ctx.currentTime;
        const notes = [440, 554.37, 659.25];
        notes.forEach((f, idx) => {
            const t = now + idx * 0.08;
            const osc = ctx.createOscillator();
            const g = ctx.createGain();
            osc.type = "triangle";
            osc.frequency.setValueAtTime(f, t);
            g.gain.setValueAtTime(0.001, t);
            g.gain.exponentialRampToValueAtTime(0.18, t + 0.03);
            g.gain.exponentialRampToValueAtTime(0.001, t + 0.45);
            osc.connect(g);
            g.connect(ctx.destination);
            osc.start(t);
            osc.stop(t + 0.48);
        });
    }

    playBuzzer(force = false) {
        if (!this.enabled && !force) return;
        const ctx = this._ensureCtx();
        if (!ctx) return;

        const now = ctx.currentTime;
        const g = ctx.createGain();
        g.gain.setValueAtTime(0.24, now);
        g.gain.exponentialRampToValueAtTime(0.001, now + 1.1);
        g.connect(ctx.destination);

        for (const f of [92.5, 98.0, 185.0]) {
            const osc = ctx.createOscillator();
            osc.type = "sawtooth";
            osc.frequency.setValueAtTime(f, now);
            osc.connect(g);
            osc.start(now);
            osc.stop(now + 1.15);
        }
    }
}

window.arenaSfx = new ArenaSfx();
