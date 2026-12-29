import numpy as np
import scipy.io.wavfile as wav
import subprocess
import os

sample_rate = 48000
duration = 40.0
total_samples = int(sample_rate * duration)
t = np.linspace(0, duration, total_samples, endpoint=False)

# Stereo buffers
left = np.zeros(total_samples, dtype=np.float32)
right = np.zeros(total_samples, dtype=np.float32)

# Musical timing: 128 BPM -> energetic tech tempo
bpm = 128
beat_len = 60.0 / bpm
bar_len = beat_len * 4

# Key: D minor
freqs = {
    'D2': 73.42, 'E2': 82.41, 'F2': 87.31, 'G2': 98.00, 'A2': 110.00, 'Bb2': 116.54, 'C3': 130.81,
    'D3': 146.83, 'E3': 164.81, 'F3': 174.61, 'G3': 196.00, 'A3': 220.00, 'Bb3': 233.08, 'C4': 261.63,
    'D4': 293.66, 'E4': 329.63, 'F4': 349.23, 'G4': 392.00, 'A4': 440.00, 'Bb4': 466.16, 'C5': 523.25,
    'D5': 587.33, 'E5': 659.25, 'F5': 698.46, 'A5': 880.00, 'C6': 1046.50
}

# 1. KICK DRUM
def make_kick():
    k_len = int(sample_rate * 0.28)
    kt = np.linspace(0, 0.28, k_len, endpoint=False)
    pitch = 45 + (180 - 45) * np.exp(-40 * kt)
    phase = 2 * np.pi * np.cumsum(pitch) / sample_rate
    env = np.exp(-14 * kt)
    click = np.sin(2 * np.pi * 1400 * kt) * np.exp(-140 * kt) * 0.35
    return (np.sin(phase) * env + click).astype(np.float32)

kick_sample = make_kick()

# 2. SNARE / CLAP
def make_snare():
    s_len = int(sample_rate * 0.22)
    st = np.linspace(0, 0.22, s_len, endpoint=False)
    tone = np.sin(2 * np.pi * 190 * st) * np.exp(-28 * st) * 0.4
    noise = (np.random.rand(s_len) * 2 - 1) * np.exp(-18 * st) * 0.65
    return (tone + noise).astype(np.float32)

snare_sample = make_snare()

# 3. HI-HAT
def make_hat(open_hat=False):
    h_len = int(sample_rate * (0.15 if open_hat else 0.04))
    ht = np.linspace(0, 0.15 if open_hat else 0.04, h_len, endpoint=False)
    decay = 22 if open_hat else 80
    noise = (np.random.rand(h_len) * 2 - 1) * np.exp(-decay * ht)
    hp = np.diff(noise, prepend=0) * 1.6
    return hp.astype(np.float32)

hat_closed = make_hat(False)
hat_open = make_hat(True)

# 4. CHIME
def make_chime(f=880.0, d=0.9):
    c_len = int(sample_rate * d)
    ct = np.linspace(0, d, c_len, endpoint=False)
    env = np.exp(-4.5 * ct)
    s = (np.sin(2 * np.pi * f * ct) * 0.65 +
         np.sin(2 * np.pi * f * 2.76 * ct) * 0.25 +
         np.sin(2 * np.pi * f * 5.4 * ct) * 0.1) * env
    return s.astype(np.float32)

def add_sample(buf, start_time, sample, gain=1.0, pan=0.0):
    start_idx = int(start_time * sample_rate)
    end_idx = min(start_idx + len(sample), total_samples)
    if start_idx >= total_samples:
        return
    s_part = sample[:end_idx - start_idx] * gain
    left_gain = np.cos((pan + 1) * np.pi / 4)
    right_gain = np.sin((pan + 1) * np.pi / 4)
    left[start_idx:end_idx] += s_part * left_gain
    right[start_idx:end_idx] += s_part * right_gain

# 5. SEQUENCE DRUMS (Beat drop at 7.0s)
print("Sequencing fast 128 BPM drums...")
for bt in np.arange(3.0, 7.0, beat_len / 2):
    add_sample(left, bt, hat_closed, gain=0.2, pan=0.2)

num_bars = int((37.0 - 7.0) / bar_len) + 1
for bar_idx in range(num_bars):
    bar_start = 7.0 + bar_idx * bar_len
    if bar_start >= 37.0:
        break
    for b in range(4):
        kick_t = bar_start + b * beat_len
        if kick_t < 37.0:
            add_sample(left, kick_t, kick_sample, gain=0.9, pan=0.0)
    for b in [1, 3]:
        snare_t = bar_start + b * beat_len
        if snare_t < 37.0:
            add_sample(left, snare_t, snare_sample, gain=0.65, pan=0.0)
    for s in range(16):
        hat_t = bar_start + s * (beat_len / 4)
        if hat_t < 37.0:
            is_open = (s % 4 == 2)
            add_sample(left, hat_t, hat_open if is_open else hat_closed,
                       gain=0.32 if is_open else 0.16,
                       pan=0.35 if s % 2 == 0 else -0.35)

# 6. BASSLINE
print("Sequencing bassline...")
chord_prog = ['D2', 'Bb2', 'F2', 'C3']
for bar_idx in range(num_bars):
    bar_start = 7.0 + bar_idx * bar_len
    if bar_start >= 37.0:
        break
    root_note = chord_prog[bar_idx % len(chord_prog)]
    f0 = freqs[root_note]
    for s in range(16):
        note_t = bar_start + s * (beat_len / 4)
        if note_t >= 37.0:
            break
        octave = 2 if s in [3, 7, 10, 14] else 1
        note_f = f0 * octave
        n_len = int(sample_rate * 0.09)
        nt = np.linspace(0, 0.09, n_len, endpoint=False)
        saw1 = (2 * (nt * note_f - np.floor(0.5 + nt * note_f)))
        saw2 = (2 * (nt * (note_f * 1.005) - np.floor(0.5 + nt * (note_f * 1.005))))
        env = np.exp(-22 * nt)
        bass_note = (saw1 + saw2) * 0.5 * env
        gain = 0.28 if (s % 4 == 0) else 0.48
        add_sample(left, note_t, bass_note, gain=gain, pan=0.0)

# 7. CHORDS & PADS
print("Sequencing chords...")
pt = np.linspace(0, 7.0, int(sample_rate * 7.0), endpoint=False)
pad_wave = (np.sin(2 * np.pi * 146.83 * pt) * 0.2 +
            np.sin(2 * np.pi * 220.0 * pt) * 0.15 +
            np.sin(2 * np.pi * 349.23 * pt) * 0.1)
env = np.clip(pt / 1.5, 0, 1) * np.clip((7.0 - pt) / 1.0, 0, 1)
add_sample(left, 0.0, pad_wave * env, gain=0.35, pan=-0.2)
add_sample(left, 0.0, pad_wave * env, gain=0.35, pan=0.2)

for bar_idx in range(num_bars):
    bar_start = 7.0 + bar_idx * bar_len
    if bar_start >= 37.0:
        break
    for beat in [0.5, 1.75, 2.5, 3.5]:
        stab_t = bar_start + beat * beat_len
        if stab_t >= 37.0:
            break
        s_len = int(sample_rate * 0.2)
        st = np.linspace(0, 0.2, s_len, endpoint=False)
        stab_wave = (np.sin(2 * np.pi * 293.66 * st) + 0.3 * np.sin(2 * np.pi * 349.23 * st) + 0.3 * np.sin(2 * np.pi * 440.0 * st))
        env = np.exp(-14 * st)
        add_sample(left, stab_t, stab_wave * env, gain=0.25, pan=0.15)

# 8. HIGH ARPEGGIO
arp_notes = ['D4', 'F4', 'A4', 'C5', 'D5', 'C5', 'A4', 'F4']
for bar_idx in range(num_bars):
    bar_start = 7.0 + bar_idx * bar_len
    for s in range(16):
        arp_t = bar_start + s * (beat_len / 4)
        if arp_t >= 37.0:
            break
        note = arp_notes[s % len(arp_notes)]
        fn = freqs[note]
        a_len = int(sample_rate * 0.08)
        at = np.linspace(0, 0.08, a_len, endpoint=False)
        arp_s = np.sin(2 * np.pi * fn * at) * np.exp(-28 * at)
        pan = 0.45 * np.sin(s * 0.6)
        add_sample(left, arp_t, arp_s, gain=0.2, pan=pan)

# 9. RISERS & IMPACTS
print("Adding risers and foley...")
riser_len = int(sample_rate * 2.5)
rt = np.linspace(0, 2.5, riser_len, endpoint=False)
noise_riser = (np.random.rand(riser_len) * 2 - 1) * (rt / 2.5)**2.5 * 0.3
add_sample(left, 4.5, noise_riser, gain=0.9, pan=0.0)

add_sample(left, 7.0, make_chime(f=587.33, d=1.5), gain=0.7, pan=0.0)
add_sample(left, 10.0, make_chime(f=880.0, d=0.8), gain=0.5, pan=0.2)
add_sample(left, 14.0, make_chime(f=587.33, d=0.8), gain=0.55, pan=-0.3)
add_sample(left, 17.5, make_chime(f=659.25, d=0.8), gain=0.55, pan=0.0)
add_sample(left, 21.0, make_chime(f=880.0, d=0.8), gain=0.55, pan=0.3)
add_sample(left, 24.0, make_chime(f=1046.5, d=1.0), gain=0.5, pan=0.0)
add_sample(left, 27.5, make_chime(f=1174.6, d=1.2), gain=0.7, pan=0.0)
add_sample(left, 31.0, make_chime(f=880.0, d=0.9), gain=0.5, pan=0.2)
add_sample(left, 34.0, make_chime(f=587.33, d=1.5), gain=0.6, pan=0.0)
add_sample(left, 37.0, make_chime(f=880.0, d=3.0), gain=0.75, pan=0.0)

peak = max(np.max(np.abs(left)), np.max(np.abs(right)), 1e-6)
left = np.tanh((left / peak) * 1.15) * 0.92
right = np.tanh((right / peak) * 1.15) * 0.92

stereo_audio = np.stack([left, right], axis=1)
audio_dir = os.path.join(os.path.dirname(os.path.abspath(__file__)), "public", "audio")
os.makedirs(audio_dir, exist_ok=True)
wav_path = os.path.join(audio_dir, "aavin_instrumental_soundtrack.wav")
mp3_path = os.path.join(audio_dir, "aavin_instrumental_soundtrack.mp3")
wav.write(wav_path, sample_rate, (stereo_audio * 32767).astype(np.int16))

subprocess.run([
    "ffmpeg", "-y", "-i", wav_path,
    "-codec:a", "libmp3lame", "-b:a", "320k",
    mp3_path
], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
os.remove(wav_path)

print(f"Generated 40s fast-paced soundtrack: {mp3_path} ({os.path.getsize(mp3_path)} bytes)")
