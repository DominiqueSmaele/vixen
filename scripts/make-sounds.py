#!/usr/bin/env python3
"""Make Vixen's own notification sounds, synthesized from scratch: nothing to license.

Every sound is something struck, like macOS's Glass: a few sine partials, each dying away at its
own pace, with a touch of noise for the mallet. Sawtooth "brass" and filtered-noise "steam"
sound cheap when synthesized this simply, so none are made that way. Each file is set to the
same loudness (LOUDNESS, in LUFS, a little above Glass), not to the same peak, so switching sounds
never makes one jump out.

Run it from the repository root after changing a sound; it writes src-tauri/sounds/<id>.m4a.

    python3 scripts/make-sounds.py          # all sounds
    python3 scripts/make-sounds.py marimba  # just one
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
# macOS's Glass measures -25.8 LUFS and Hero -19.5; this sits between, nearer Glass.
LOUDNESS = -24.0


# ---- Building blocks -----------------------------------------------------------------


def silence(seconds):
    return [0.0] * int(seconds * RATE)


def noise(seconds, seed):
    rng = random.Random(seed)  # The same noise every run, so regenerating changes nothing.
    return [rng.uniform(-1, 1) for _ in range(int(seconds * RATE))]


def lowpass(samples, cutoff):
    a = 1 - math.exp(-2 * math.pi * cutoff / RATE)
    out, y = [], 0.0
    for x in samples:
        y += a * (x - y)
        out.append(y)
    return out


def highpass(samples, cutoff):
    return [x - low for x, low in zip(samples, lowpass(samples, cutoff))]


def fade(samples, attack=0.0015, release=0.03):
    """A short fade in and out, so nothing starts or stops with a click."""
    n = len(samples)
    a, r = max(1, int(attack * RATE)), max(1, int(release * RATE))
    return [x * min(1.0, i / a, (n - 1 - i) / r) for i, x in enumerate(samples)]


def strike(freq, modes, mallet=0.0, mallet_tone=3000, seed=0):
    """Something struck. Each mode is (ratio to `freq`, level, ring): a sine at that ratio that
    falls to about a third of its level every `ring` seconds. `mallet` adds that much of a 4 ms tap.
    It lasts until the longest ringing mode is 60 dB down, so no note is ever cut off."""
    n = int(7 * max(ring for _, _, ring in modes) * RATE)
    out = [0.0] * n
    for ratio, level, ring in modes:
        f = freq * ratio
        if f > 16000:  # Inaudible to most, and harsh on laptop speakers to those who hear it.
            continue
        step, keep, amp = 2 * math.pi * f / RATE, math.exp(-1 / (ring * RATE)), level
        for i in range(n):
            out[i] += amp * math.sin(step * i)
            amp *= keep
    if mallet:
        tap = lowpass(highpass(noise(0.004, seed), 300), mallet_tone)
        tap = [x * mallet * math.exp(-i / (0.0012 * RATE)) for i, x in enumerate(tap)]
        out = mix(out, tap)
    return fade(out)


def mix(*tracks):
    out = [0.0] * max(len(t) for t in tracks)
    for t in tracks:
        for i, x in enumerate(t):
            out[i] += x
    return out


def gain(samples, amount):
    return [x * amount for x in samples]


def notes(*hits):
    """(seconds, sound) pairs, each placed that far into one track."""
    return mix(*(silence(when) + sound for when, sound in hits))


# ---- Instruments: (ratio, level, ring) per mode ------------------------------------

# A marimba bar, tuned so its first overtones sit near 4 and 10 times the note.
def marimba(freq):
    return strike(freq, [(1, 1.0, 0.32), (3.99, 0.22, 0.06), (9.95, 0.05, 0.02)], mallet=0.25, mallet_tone=1800, seed=int(freq))


# A free metal bar: the glockenspiel's partials, struck with a hard mallet.
def glockenspiel(freq):
    return strike(freq, [(1, 1.0, 0.55), (2.76, 0.2, 0.18), (5.40, 0.06, 0.07)], mallet=0.12, mallet_tone=6000, seed=int(freq))


# A kalimba tine: nearly pure, with one high overtone that's gone at once.
def kalimba(freq):
    return strike(freq, [(1, 1.0, 0.45), (2.0, 0.06, 0.12), (6.1, 0.18, 0.025)], mallet=0.08, mallet_tone=2500, seed=int(freq))


# A doorbell's bar, struck with a felt hammer: warm, and it rings.
def chime_bar(freq):
    return strike(freq, [(1, 1.0, 0.6), (2.76, 0.12, 0.2), (5.40, 0.03, 0.08)], mallet=0.05, mallet_tone=1500, seed=int(freq))


# A wood block: short and hollow, the tap of the stick as loud as the tone.
def wood_block(freq):
    return strike(freq, [(1, 1.0, 0.035), (2.57, 0.3, 0.015), (4.1, 0.1, 0.008)], mallet=0.7, mallet_tone=4500, seed=int(freq))


C5, E5, G5, C6, E6, G6, C7 = 523.25, 659.25, 783.99, 1046.50, 1318.51, 1567.98, 2093.00
G4 = 392.00


# ---- The sounds --------------------------------------------------------------------
# For "finished": they rise and land on the home note. For "needs you": they repeat or fall,
# like a knock or a doorbell.


def marimba_up():
    return notes((0.0, marimba(E5)), (0.085, marimba(G5)), (0.17, marimba(C6)))


def sparkle():
    return notes((0.0, gain(glockenspiel(C6), 0.7)), (0.06, gain(glockenspiel(E6), 0.75)), (0.12, gain(glockenspiel(G6), 0.8)), (0.18, glockenspiel(C7)))


def kalimba_up():
    return notes((0.0, kalimba(G4)), (0.14, kalimba(C5)))


def doorbell():
    return notes((0.0, chime_bar(E5)), (0.5, chime_bar(C5)))


def knock():
    return notes((0.0, wood_block(880)), (0.17, gain(wood_block(880), 0.85)))


SOUNDS = {
    "marimba": marimba_up,
    "sparkle": sparkle,
    "kalimba": kalimba_up,
    "doorbell": doorbell,
    "knock": knock,
}


# ---- Loudness, as ITU-R BS.1770 measures it ---------------------------------------


def biquad(samples, b, a):
    b0, b1, b2 = (x / a[0] for x in b)
    a1, a2 = a[1] / a[0], a[2] / a[0]
    out, x1, x2, y1, y2 = [], 0.0, 0.0, 0.0, 0.0
    for x in samples:
        y = b0 * x + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2
        x2, x1, y2, y1 = x1, x, y1, y
        out.append(y)
    return out


def k_weighted(samples):
    """The ear's weighting: a shelf lifting the highs, then a cut below 38 Hz."""
    w = 2 * math.pi * 1681.974450955533 / RATE
    A, alpha = 10 ** (3.999843853973347 / 40), math.sin(w) / (2 * 0.7071752369554196)
    shelf = biquad(
        samples,
        (A * ((A + 1) + (A - 1) * math.cos(w) + 2 * math.sqrt(A) * alpha), -2 * A * ((A - 1) + (A + 1) * math.cos(w)), A * ((A + 1) + (A - 1) * math.cos(w) - 2 * math.sqrt(A) * alpha)),
        ((A + 1) - (A - 1) * math.cos(w) + 2 * math.sqrt(A) * alpha, 2 * ((A - 1) - (A + 1) * math.cos(w)), (A + 1) - (A - 1) * math.cos(w) - 2 * math.sqrt(A) * alpha),
    )
    w = 2 * math.pi * 38.13547087602444 / RATE
    alpha = math.sin(w) / (2 * 0.5003270373238773)
    return biquad(shelf, ((1 + math.cos(w)) / 2, -(1 + math.cos(w)), (1 + math.cos(w)) / 2), (1 + alpha, -2 * math.cos(w), 1 - alpha))


def loudness(samples):
    """Integrated loudness in LUFS: 400 ms blocks every 100 ms, gated as the standard says."""
    weighted = k_weighted(samples)
    size, hop = int(0.4 * RATE), int(0.1 * RATE)
    powers = [sum(x * x for x in weighted[i : i + size]) / size for i in range(0, max(1, len(weighted) - size + 1), hop)]
    lufs = lambda power: -0.691 + 10 * math.log10(max(power, 1e-12))
    gated = [p for p in powers if lufs(p) > -70]
    relative = lufs(sum(gated) / len(gated)) - 10
    gated = [p for p in gated if lufs(p) > relative]
    return lufs(sum(gated) / len(gated))


# ---- Writing ----------------------------------------------------------------------


def trim(samples, threshold=0.0005):
    """Cut leading and trailing silence, keeping a few milliseconds."""
    floor = threshold * max(abs(x) for x in samples)
    loud = [i for i, x in enumerate(samples) if abs(x) > floor]
    pad = int(0.005 * RATE)
    return samples[max(0, loud[0] - pad) : loud[-1] + pad]


def write(name, samples):
    samples = trim(samples)
    samples = gain(samples, 10 ** ((LOUDNESS - loudness(samples)) / 20))
    peak = max(abs(x) for x in samples)
    if peak > 0.9:
        sys.exit(f"{name}: peaks at {peak:.2f} at {LOUDNESS} LUFS; make it less spiky")
    os.makedirs(OUT, exist_ok=True)
    with tempfile.TemporaryDirectory() as folder:
        path = os.path.join(folder, f"{name}.wav")
        with wave.open(path, "w") as w:
            w.setnchannels(1)
            w.setsampwidth(2)
            w.setframerate(RATE)
            w.writeframes(b"".join(struct.pack("<h", int(x * 32767)) for x in samples))
        target = os.path.join(OUT, f"{name}.m4a")
        subprocess.run(["afconvert", "-f", "m4af", "-d", "aac", "-b", "128000", path, target], check=True)
    print(f"{name}: {len(samples) / RATE:.2f}s, {loudness(samples):.1f} LUFS, peak {20 * math.log10(peak):.1f} dBFS → {os.path.relpath(target)}")


if __name__ == "__main__":
    wanted = sys.argv[1:] or list(SOUNDS)
    for name in wanted:
        if name not in SOUNDS:
            sys.exit(f"Unknown sound: {name}. Known: {', '.join(SOUNDS)}")
        write(name, SOUNDS[name]())
