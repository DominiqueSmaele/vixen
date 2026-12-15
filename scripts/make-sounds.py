#!/usr/bin/env python3
"""Make Vixen's fun notification sounds, synthesized from scratch: nothing to license.

Voices are not recorded here. Apple's voices may be used on the Mac but not redistributed,
so Vixen speaks them live with `say` when it plays a sound (see `sound_steps` in
src-tauri/src/settings.rs). `voice()` below is only for trying a mix out locally. Run it from the
repository root after changing a sound; it writes src-tauri/sounds/<id>.m4a.

    python3 scripts/make-sounds.py            # all sounds
    python3 scripts/make-sounds.py choo-choo  # just one
"""

import math
import os
import random
import struct
import subprocess
import sys
import tempfile
import wave

RATE = 44100
OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "src-tauri", "sounds")
random.seed(7)  # The same noise every run, so regenerating doesn't change files needlessly.


# ---- Building blocks -----------------------------------------------------------------


def silence(seconds):
    return [0.0] * int(seconds * RATE)


def tone(freq, seconds, harmonics=(1.0,), vibrato=0.0, vibrato_rate=5.5, glide_to=None):
    """A tone with the given harmonic amplitudes; glides linearly to `glide_to` Hz."""
    n = int(seconds * RATE)
    out = [0.0] * n
    phase = 0.0
    for i in range(n):
        t = i / RATE
        f = freq if glide_to is None else freq + (glide_to - freq) * (i / n)
        f *= 1 + vibrato * math.sin(2 * math.pi * vibrato_rate * t)
        phase += 2 * math.pi * f / RATE
        out[i] = sum(a * math.sin(phase * (k + 1)) for k, a in enumerate(harmonics) if a)
    return out


def saw(count, rolloff=1.0):
    """Harmonic amplitudes for a softened sawtooth."""
    return tuple(1.0 / (k ** rolloff) for k in range(1, count + 1))


def noise(seconds):
    return [random.uniform(-1, 1) for _ in range(int(seconds * RATE))]


def lowpass(samples, cutoff):
    a = 1 - math.exp(-2 * math.pi * cutoff / RATE)
    out, y = [], 0.0
    for x in samples:
        y += a * (x - y)
        out.append(y)
    return out


def highpass(samples, cutoff):
    low = lowpass(samples, cutoff)
    return [x - l for x, l in zip(samples, low)]


def bandpass(samples, low, high):
    return lowpass(highpass(samples, low), high)


def envelope(samples, attack=0.01, release=0.05, decay=None):
    """Fade in and out; `decay` adds an exponential decay (per second) for plucked sounds."""
    n = len(samples)
    a, r = max(1, int(attack * RATE)), max(1, int(release * RATE))
    out = []
    for i, x in enumerate(samples):
        g = min(1.0, i / a, (n - i) / r)
        if decay:
            g *= math.exp(-decay * i / RATE)
        out.append(x * g)
    return out


def gain(samples, amount):
    return [x * amount for x in samples]


def mix(*tracks):
    n = max(len(t) for t in tracks)
    out = [0.0] * n
    for t in tracks:
        for i, x in enumerate(t):
            out[i] += x
    return out


def at(samples, seconds, length=None):
    """Place a sound `seconds` into a track."""
    track = silence(seconds) + samples
    if length is not None:
        track += silence(max(0.0, length - len(track) / RATE))
    return track


def then(*parts):
    out = []
    for p in parts:
        out += p
    return out


def voice(text, name, rate=None):
    """Speech from macOS `say`, as samples."""
    with tempfile.TemporaryDirectory() as folder:
        path = os.path.join(folder, "voice.wav")
        args = ["say", "-v", name, "-o", path, "--file-format=WAVE", f"--data-format=LEI16@{RATE}"]
        if rate:
            args += ["-r", str(rate)]
        subprocess.run(args + [text], check=True)
        with wave.open(path) as w:
            frames = w.readframes(w.getnframes())
            channels = w.getnchannels()
    values = struct.unpack(f"<{len(frames) // 2}h", frames)
    return [v / 32768 for v in values[::channels]]


def normalize(samples, peak=0.85):
    top = max(1e-9, max(abs(x) for x in samples))
    return [x * peak / top for x in samples]


def write(name, samples):
    samples = normalize(trim(samples))
    os.makedirs(OUT, exist_ok=True)
    with tempfile.TemporaryDirectory() as folder:
        path = os.path.join(folder, f"{name}.wav")
        with wave.open(path, "w") as w:
            w.setnchannels(1)
            w.setsampwidth(2)
            w.setframerate(RATE)
            w.writeframes(b"".join(struct.pack("<h", int(max(-1, min(1, x)) * 32767)) for x in samples))
        target = os.path.join(OUT, f"{name}.m4a")
        subprocess.run(["afconvert", "-f", "m4af", "-d", "aac", "-b", "96000", path, target], check=True)
    print(f"{name}: {len(samples) / RATE:.1f}s → {os.path.relpath(target)}")


def trim(samples, threshold=0.002):
    """Cut leading and trailing silence, keeping a few milliseconds."""
    loud = [i for i, x in enumerate(samples) if abs(x) > threshold]
    if not loud:
        return samples
    pad = int(0.01 * RATE)
    return samples[max(0, loud[0] - pad) : loud[-1] + pad]


# ---- The sounds ------------------------------------------------------------------------


def steam_whistle(seconds):
    """Three detuned pipes and a rush of steam, rising into pitch like a real whistle."""
    pipes = [
        envelope(tone(f * 0.94, seconds, (1, 0.35, 0.12), vibrato=0.004, vibrato_rate=6.3, glide_to=f), 0.06, 0.12)
        for f in (369.99, 466.16, 554.37)
    ]
    steam = envelope(gain(bandpass(noise(seconds), 900, 3500), 0.35), 0.02, 0.15)
    return mix(*pipes, steam)


def chuff(count=6, start_gap=0.32):
    """Chugga-chugga: bursts of low steam, picking up speed."""
    out, gap = [], start_gap
    for i in range(count):
        burst = envelope(gain(bandpass(noise(0.14), 120, 900), 0.9 - i * 0.08), 0.005, 0.1, decay=14)
        out += burst + silence(max(0.0, gap - 0.14))
        gap *= 0.86
    return out


def choo_choo():
    # Vixen says "All aboard!" (Ralph) first, live.
    return then(steam_whistle(0.32), silence(0.07), steam_whistle(0.75), chuff())


def ta_da():
    brass = saw(10, 1.15)
    pickup = envelope(tone(392.0, 0.13, brass, vibrato=0.002), 0.01, 0.04)
    chord = mix(*(envelope(tone(f, 1.1, brass, vibrato=0.006, vibrato_rate=5), 0.02, 0.45) for f in (523.25, 659.25, 783.99, 1046.5)))
    cymbal = gain(envelope(highpass(noise(1.0), 5000), 0.002, 0.6, decay=3.5), 0.25)
    return lowpass(then(pickup, silence(0.04), mix(chord, cymbal)), 4200)


def boing():
    n = int(0.9 * RATE)
    out, phase = [], 0.0
    for i in range(n):
        t = i / RATE
        f = 140 + 90 * math.exp(-3.5 * t) * math.sin(2 * math.pi * 11 * t) + 60 * math.exp(-6 * t)
        phase += 2 * math.pi * f / RATE
        out.append((math.sin(phase) + 0.3 * math.sin(2 * phase)) * math.exp(-3.2 * t))
    return envelope(out, 0.003, 0.08)


def slide_whistle():
    up = tone(520, 0.55, (1, 0.08), vibrato=0.012, vibrato_rate=7, glide_to=1700)
    down = tone(1700, 0.18, (1, 0.08), glide_to=1250)
    breath = gain(bandpass(noise(0.73), 1500, 5000), 0.12)
    return envelope(mix(then(up, down), breath), 0.03, 0.06)


def sad_trombone():
    horn = saw(12, 1.1)
    notes = [(293.66, 0.42), (277.18, 0.42), (261.63, 0.42)]
    parts = [lowpass(envelope(tone(f, d, horn), 0.04, 0.08), 1400) + silence(0.05) for f, d in notes]
    last = lowpass(envelope(tone(246.94, 1.5, horn, vibrato=0.035, vibrato_rate=6), 0.04, 0.4), 1300)
    return then(*parts, last)


def ka_ching():
    clack = envelope(bandpass(noise(0.05), 800, 6000), 0.001, 0.03, decay=40)
    drawer = envelope(gain(bandpass(noise(0.18), 200, 1200), 0.5), 0.005, 0.1, decay=12)

    def bell(f, seconds):
        partials = [(1.0, 1.0), (2.76, 0.45), (5.4, 0.25), (8.93, 0.12)]
        return mix(*(gain(envelope(tone(f * ratio, seconds), 0.001, 0.2, decay=4.5 + ratio), amount) for ratio, amount in partials))

    ring = mix(at(gain(bell(1568, 1.2), 0.5), 0.0), at(gain(bell(2093, 1.1), 0.45), 0.09))
    return then(clack, drawer, ring)


def air_horn():
    def blast(seconds):
        pitches = (466.16, 470.0, 587.33, 592.0)
        horn = mix(*(tone(f, seconds, saw(14, 0.9), vibrato=0.002) for f in pitches))
        return envelope(lowpass(horn, 3000), 0.015, 0.06)

    return then(blast(0.16), silence(0.07), blast(0.16), silence(0.07), blast(0.75))


def robot():
    bleeps = then(*(envelope(tone(random.choice((880, 1175, 1318, 1568, 1760)), 0.07, (1, 0, 0.33, 0, 0.2)), 0.003, 0.01) + silence(0.025) for _ in range(6)))
    # Vixen says "Beep boop. Task complete." (Zarvox) after these, live.
    return gain(bleeps, 0.6)


def drumroll():
    total, step = 1.3, 0.042
    hits = []
    for i in range(int(total / step)):
        loudness = 0.25 + 0.75 * (i * step / total)
        hits.append(at(envelope(gain(bandpass(noise(0.05), 180, 6000), loudness), 0.001, 0.03, decay=45), i * step))
    roll = mix(*hits)
    kick = envelope(tone(110, 0.35, (1, 0.3), glide_to=45), 0.002, 0.2, decay=9)
    crash = envelope(highpass(noise(1.6), 4500), 0.002, 0.8, decay=2.6)
    return then(roll, mix(kick, gain(crash, 0.6)))


SOUNDS = {
    "choo-choo": choo_choo,
    "ta-da": ta_da,
    "boing": boing,
    "slide-whistle": slide_whistle,
    "sad-trombone": sad_trombone,
    "ka-ching": ka_ching,
    "air-horn": air_horn,
    "robot": robot,
    "drumroll": drumroll,
}

if __name__ == "__main__":
    wanted = sys.argv[1:] or list(SOUNDS)
    for name in wanted:
        if name not in SOUNDS:
            sys.exit(f"Unknown sound: {name}. Known: {', '.join(SOUNDS)}")
        write(name, SOUNDS[name]())
