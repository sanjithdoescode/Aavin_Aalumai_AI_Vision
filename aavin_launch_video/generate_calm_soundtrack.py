import numpy as np
import scipy.io.wavfile as wav
import subprocess
import os

sample_rate = 48000
duration = 40.0
total_samples = int(sample_rate * duration)
t = np.linspace(0, duration, total_samples, endpoint=False)

left = np.zeros(total_samples, dtype=np.float32)
right = np.zeros(total_samples, dtype=np.float32)

# Musical note frequencies in Hz (A4 = 440 Hz)
NOTE_FREQS = {
    'C2': 65.41, 'D2': 73.42, 'E2': 82.41, 'F2': 87.31, 'G2': 98.00, 'A2': 110.00, 'B2': 123.47,
    'C3': 130.81, 'D3': 146.83, 'E3': 164.81, 'F3': 174.61, 'G3': 196.00, 'A3': 220.00, 'B3': 246.94,
    'C4': 261.63, 'D4': 293.66, 'E4': 329.63, 'F4': 349.23, 'G4': 392.00, 'A4': 440.00, 'B4': 493.88,
    'C5': 523.25, 'D5': 587.33, 'E5': 659.25, 'F5': 698.46, 'G5': 783.99, 'A5': 880.00, 'B5': 987.77,
    'C6': 1046.50, 'D6': 1174.66, 'E6': 1318.51, 'G6': 1567.98
}

def add_audio(start_time, wave, gain=1.0, pan=0.0):
    start_idx = int(start_time * sample_rate)
    end_idx = min(start_idx + len(wave), total_samples)
    if start_idx >= total_samples or end_idx <= start_idx:
        return
    part = wave[:end_idx - start_idx] * gain
    # Constant-power panning
    pan_rad = (np.clip(pan, -1.0, 1.0) + 1.0) * np.pi / 4.0
    left[start_idx:end_idx] += part * np.cos(pan_rad)
    right[start_idx:end_idx] += part * np.sin(pan_rad)

# 1. ACOUSTIC GRAND PIANO SYNTHESIZER
# Physical modeling approximation: hammer strike + non-linear harmonic decay
def synth_piano_note(freq, duration_sec, velocity=0.8):
    n_samples = int(sample_rate * duration_sec)
    nt = np.linspace(0, duration_sec, n_samples, endpoint=False)
    
    # Fundamental and harmonic partials (realistic acoustic piano ratios)
    partials = [
        (1.0, 1.0, 1.8),    # fundamental
        (2.0, 0.6, 2.8),    # 2nd harmonic
        (3.0, 0.35, 4.0),   # 3rd harmonic
        (4.0, 0.2, 5.5),    # 4th
        (5.0, 0.12, 7.0),   # 5th
        (6.0, 0.06, 9.0),   # 6th
        (7.0, 0.03, 11.0),  # 7th
    ]
    
    note_wave = np.zeros(n_samples, dtype=np.float32)
    for mult, amp, decay_rate in partials:
        f = freq * mult
        if f > 12000:
            continue
        # Slight detune for natural acoustic chorusing
        phase1 = 2 * np.pi * f * nt
        phase2 = 2 * np.pi * (f * 1.0008) * nt
        env = np.exp(-decay_rate * nt)
        note_wave += (0.5 * np.sin(phase1) + 0.5 * np.sin(phase2)) * (amp * env)
    
    # Soft felt hammer attack (no harsh transient, smooth 8ms attack)
    attack_samples = int(sample_rate * 0.008)
    if attack_samples > 0:
        attack_curve = np.sin(np.linspace(0, np.pi / 2, attack_samples))**2
        note_wave[:attack_samples] *= attack_curve
        
    return (note_wave * velocity).astype(np.float32)

# 2. WARM ORCHESTRAL STRINGS / AMBIENT PAD
def synth_string_pad(chord_notes, start_time, duration_sec, gain=0.35):
    n_samples = int(sample_rate * duration_sec)
    st = np.linspace(0, duration_sec, n_samples, endpoint=False)
    pad_wave = np.zeros(n_samples, dtype=np.float32)
    
    for note in chord_notes:
        base_f = NOTE_FREQS[note]
        # Multi-voice soft detuned sine/triangles
        v1 = np.sin(2 * np.pi * base_f * st)
        v2 = np.sin(2 * np.pi * (base_f * 0.998) * st)
        v3 = np.sin(2 * np.pi * (base_f * 1.002) * st)
        v4 = np.sin(2 * np.pi * (base_f * 2.0) * st) * 0.25 # soft octave
        pad_wave += (v1 + v2 + v3 + v4) * 0.25
        
    # Gentle breathing envelope (smooth fade in, gentle sustain, soft release)
    attack_len = int(sample_rate * 1.2)
    release_len = int(sample_rate * 1.5)
    env = np.ones(n_samples, dtype=np.float32)
    if attack_len < n_samples:
        env[:attack_len] = np.sin(np.linspace(0, np.pi/2, attack_len))**2
    if release_len < n_samples:
        env[-release_len:] = np.cos(np.linspace(0, np.pi/2, release_len))**2
        
    pad_wave *= env * gain
    # Wide stereo spread for strings
    add_audio(start_time, pad_wave, gain=1.0, pan=-0.4)
    add_audio(start_time, pad_wave, gain=1.0, pan=0.4)

# 3. CELESTA / GENTLE CHIME (Pure, crystalline, calming)
def synth_celesta(freq, duration_sec=2.0, gain=0.3):
    n_samples = int(sample_rate * duration_sec)
    ct = np.linspace(0, duration_sec, n_samples, endpoint=False)
    # Pure bell harmonics with exponential natural decay
    s = (np.sin(2 * np.pi * freq * ct) * 0.7 +
         np.sin(2 * np.pi * (freq * 2.756) * ct) * 0.2 +
         np.sin(2 * np.pi * (freq * 5.404) * ct) * 0.1) * np.exp(-3.5 * ct)
    # Soft attack
    att = min(int(sample_rate * 0.005), n_samples)
    s[:att] *= np.linspace(0, 1, att)
    return (s * gain).astype(np.float32)

print("Synthesizing calm, soothing piano + orchestral strings...")

# --- SCENE 1: (0.0s - 7.0s) Peaceful Dawn in Madurai ---
# Ambient morning chords: Cmaj7 -> G/B -> Am9 -> Gsus4
synth_string_pad(['C3', 'G3', 'B3', 'E4'], 0.0, 3.8, gain=0.22)
synth_string_pad(['A2', 'E3', 'G3', 'C4'], 3.5, 3.8, gain=0.25)

# Gentle, flowing acoustic piano arpeggio
piano_intro = [
    (0.0, 'C4', 2.5, 0.65, -0.2),
    (0.4, 'G4', 2.2, 0.60, 0.1),
    (0.8, 'E5', 2.0, 0.65, 0.3),
    (1.4, 'B4', 2.2, 0.55, -0.1),
    (2.0, 'G4', 2.0, 0.50, 0.2),
    (2.8, 'D5', 2.2, 0.60, 0.0),
    (3.5, 'A3', 2.5, 0.65, -0.3),
    (3.9, 'E4', 2.2, 0.55, -0.1),
    (4.4, 'C5', 2.2, 0.65, 0.2),
    (5.0, 'G4', 2.0, 0.50, -0.2),
    (5.8, 'D5', 2.5, 0.60, 0.1),
    (6.4, 'E5', 2.0, 0.60, 0.3),
]
for t_pos, note, dur, vel, pan in piano_intro:
    add_audio(t_pos, synth_piano_note(NOTE_FREQS[note], dur, vel), gain=1.0, pan=pan)

# --- SCENE 2: (7.0s - 14.0s) Aavin Aalumai EMS Hero Reveal ---
# The arrival at 7.0s: Warm, reassuring Fadd9 chord swell with resonant piano hit
synth_string_pad(['F2', 'C3', 'A3', 'C4'], 7.0, 4.0, gain=0.28)
synth_string_pad(['G2', 'D3', 'B3', 'D4'], 10.5, 3.8, gain=0.26)

# Exactly at 7.0s: Warm piano chord + pure celesta chime
add_audio(7.0, synth_piano_note(NOTE_FREQS['F3'], 3.5, 0.85), gain=1.0, pan=-0.3)
add_audio(7.0, synth_piano_note(NOTE_FREQS['C4'], 3.2, 0.80), gain=1.0, pan=0.0)
add_audio(7.0, synth_piano_note(NOTE_FREQS['A4'], 3.0, 0.85), gain=1.0, pan=0.3)
add_audio(7.0, synth_piano_note(NOTE_FREQS['C5'], 2.8, 0.75), gain=1.0, pan=0.4)
add_audio(7.0, synth_celesta(NOTE_FREQS['C6'], 2.2, 0.45), gain=1.0, pan=0.1)

# Flowing piano notes under EMS title & pills
piano_act2 = [
    (7.8, 'E5', 2.0, 0.65, 0.2),
    (8.6, 'C5', 2.2, 0.60, 0.1),
    (9.4, 'A4', 2.2, 0.55, -0.2),
    (10.2, 'D5', 2.5, 0.70, 0.0),
    (11.2, 'B4', 2.0, 0.55, -0.1),
    (12.0, 'G4', 2.0, 0.50, 0.2),
    (12.8, 'C5', 2.2, 0.60, -0.1),
    (13.4, 'D5', 2.0, 0.55, 0.1),
]
for t_pos, note, dur, vel, pan in piano_act2:
    add_audio(t_pos, synth_piano_note(NOTE_FREQS[note], dur, vel), gain=1.0, pan=pan)

# Celesta accent at 7.8s for EMS badges entrance
add_audio(7.8, synth_celesta(NOTE_FREQS['G5'], 1.8, 0.35), gain=1.0, pan=0.2)

# --- SCENE 3: (14.0s - 24.0s) Flagship Milk Products ---
# Strings bed: Am7 -> Fmaj7 -> Cmaj7 -> G
synth_string_pad(['A2', 'E3', 'C4', 'E4'], 14.0, 3.2, gain=0.26)
synth_string_pad(['F2', 'C3', 'A3', 'C4'], 16.8, 3.2, gain=0.28)
synth_string_pad(['C3', 'G3', 'E4', 'G4'], 19.5, 3.2, gain=0.26)
synth_string_pad(['G2', 'D3', 'B3', 'D4'], 22.0, 2.5, gain=0.25)

# 14.0s: Aavin Delite+ spotlight
add_audio(14.0, synth_piano_note(NOTE_FREQS['A3'], 2.8, 0.8), gain=1.0, pan=-0.3)
add_audio(14.0, synth_piano_note(NOTE_FREQS['E4'], 2.5, 0.75), gain=1.0, pan=0.0)
add_audio(14.0, synth_piano_note(NOTE_FREQS['C5'], 2.5, 0.8), gain=1.0, pan=0.3)
add_audio(14.0, synth_celesta(NOTE_FREQS['E5'], 1.8, 0.35), gain=1.0, pan=-0.2)

piano_act3 = [
    (14.8, 'E5', 2.0, 0.60, 0.2),
    (15.6, 'C5', 2.0, 0.55, -0.1),
    # 16.5s: Aavin Gold+ spotlight
    (16.5, 'F3', 2.8, 0.80, -0.3),
    (16.5, 'C4', 2.5, 0.75, 0.0),
    (16.5, 'A4', 2.5, 0.80, 0.2),
    (17.2, 'D5', 2.0, 0.65, 0.3),
    (18.0, 'C5', 2.0, 0.55, -0.1),
    # 19.0s: Aavin Teamate+ spotlight
    (19.0, 'C3', 2.8, 0.80, -0.3),
    (19.0, 'G4', 2.5, 0.75, 0.1),
    (19.0, 'E5', 2.5, 0.80, 0.3),
    (19.8, 'G5', 2.0, 0.65, 0.2),
    (20.6, 'D5', 2.0, 0.55, -0.1),
    # 21.5s: 3-Pack Studio Lineup
    (21.5, 'G3', 2.8, 0.80, -0.2),
    (21.5, 'B4', 2.5, 0.75, 0.0),
    (21.5, 'D5', 2.5, 0.80, 0.2),
    (22.2, 'E5', 2.0, 0.60, 0.1),
    (23.0, 'G5', 2.0, 0.65, 0.3),
]
for t_pos, note, dur, vel, pan in piano_act3:
    add_audio(t_pos, synth_piano_note(NOTE_FREQS[note], dur, vel), gain=1.0, pan=pan)

add_audio(16.5, synth_celesta(NOTE_FREQS['F5'], 1.8, 0.35), gain=1.0, pan=0.0)
add_audio(19.0, synth_celesta(NOTE_FREQS['G5'], 1.8, 0.35), gain=1.0, pan=0.2)
add_audio(21.5, synth_celesta(NOTE_FREQS['B5'], 2.0, 0.40), gain=1.0, pan=0.3)

# --- SCENE 4: (24.0s - 34.0s) Service in Action ---
# Strings bed: F -> G -> Em -> Am -> F -> G
synth_string_pad(['F2', 'C3', 'A3', 'C4'], 24.0, 3.8, gain=0.28)
synth_string_pad(['G2', 'D3', 'B3', 'D4'], 27.5, 3.8, gain=0.28)
synth_string_pad(['E2', 'B2', 'G3', 'B3'], 30.8, 3.5, gain=0.26)

# 24.0s: Live Operations UI
add_audio(24.0, synth_piano_note(NOTE_FREQS['F3'], 3.0, 0.85), gain=1.0, pan=-0.3)
add_audio(24.0, synth_piano_note(NOTE_FREQS['C4'], 2.8, 0.80), gain=1.0, pan=0.0)
add_audio(24.0, synth_piano_note(NOTE_FREQS['A4'], 2.8, 0.85), gain=1.0, pan=0.3)
add_audio(24.0, synth_celesta(NOTE_FREQS['C6'], 2.0, 0.40), gain=1.0, pan=0.0)

piano_act4 = [
    (24.8, 'C5', 2.2, 0.65, 0.1),
    (25.6, 'A4', 2.0, 0.55, -0.2),
    (26.4, 'F4', 2.0, 0.50, 0.2),
    # 27.33s: 12.0L Volume Compliance PASS
    (27.33, 'G3', 3.0, 0.85, -0.2),
    (27.33, 'D4', 2.8, 0.80, 0.0),
    (27.33, 'B4', 2.8, 0.85, 0.2),
    (27.33, 'D5', 2.8, 0.80, 0.3),
    (28.2, 'G5', 2.2, 0.70, 0.2),
    (29.0, 'E5', 2.0, 0.60, -0.1),
    (29.8, 'D5', 2.0, 0.55, 0.1),
    # 30.66s: Overhead Kiosk Display
    (30.66, 'E3', 3.0, 0.85, -0.3),
    (30.66, 'B3', 2.8, 0.80, -0.1),
    (30.66, 'G4', 2.8, 0.85, 0.2),
    (30.66, 'E5', 2.8, 0.80, 0.3),
    (31.5, 'B4', 2.0, 0.60, 0.0),
    (32.3, 'C5', 2.2, 0.65, 0.2),
    (33.0, 'D5', 2.0, 0.60, -0.1),
]
for t_pos, note, dur, vel, pan in piano_act4:
    add_audio(t_pos, synth_piano_note(NOTE_FREQS[note], dur, vel), gain=1.0, pan=pan)

add_audio(27.33, synth_celesta(NOTE_FREQS['D6'], 2.0, 0.40), gain=1.0, pan=0.1)
add_audio(30.66, synth_celesta(NOTE_FREQS['E6'], 2.0, 0.40), gain=1.0, pan=-0.1)

# --- SCENE 5: (34.0s - 40.0s) Shift Audit, Punchlines & Final Lockup ---
# Strings climax resolving into deep peaceful C major chord
synth_string_pad(['F2', 'C3', 'A3', 'C4'], 34.0, 2.5, gain=0.28)
synth_string_pad(['C2', 'G2', 'C3', 'E3', 'G3', 'C4'], 36.5, 3.5, gain=0.32)

# 34.0s: Shift Audit Trail
add_audio(34.0, synth_piano_note(NOTE_FREQS['F3'], 2.5, 0.80), gain=1.0, pan=-0.2)
add_audio(34.0, synth_piano_note(NOTE_FREQS['C4'], 2.5, 0.75), gain=1.0, pan=0.1)
add_audio(34.0, synth_piano_note(NOTE_FREQS['A4'], 2.5, 0.80), gain=1.0, pan=0.3)

# 36.16s: Kinetic Punchlines
add_audio(36.16, synth_piano_note(NOTE_FREQS['G3'], 2.2, 0.85), gain=1.0, pan=-0.1)
add_audio(36.16, synth_piano_note(NOTE_FREQS['D4'], 2.2, 0.80), gain=1.0, pan=0.1)
add_audio(36.16, synth_piano_note(NOTE_FREQS['B4'], 2.2, 0.85), gain=1.0, pan=0.3)

# 37.83s: THE FINAL BRAND LOCKUP - Pure resonant C-major grand chord with long gentle acoustic decay
add_audio(37.83, synth_piano_note(NOTE_FREQS['C2'], 4.5, 0.90), gain=1.0, pan=-0.3)
add_audio(37.83, synth_piano_note(NOTE_FREQS['G2'], 4.5, 0.85), gain=1.0, pan=-0.2)
add_audio(37.83, synth_piano_note(NOTE_FREQS['C3'], 4.5, 0.85), gain=1.0, pan=-0.1)
add_audio(37.83, synth_piano_note(NOTE_FREQS['E3'], 4.5, 0.80), gain=1.0, pan=0.0)
add_audio(37.83, synth_piano_note(NOTE_FREQS['G3'], 4.5, 0.80), gain=1.0, pan=0.1)
add_audio(37.83, synth_piano_note(NOTE_FREQS['C4'], 4.5, 0.85), gain=1.0, pan=0.2)
add_audio(37.83, synth_piano_note(NOTE_FREQS['E4'], 4.5, 0.80), gain=1.0, pan=0.3)
add_audio(37.83, synth_piano_note(NOTE_FREQS['G4'], 4.5, 0.75), gain=1.0, pan=0.35)
add_audio(37.83, synth_piano_note(NOTE_FREQS['C5'], 4.5, 0.75), gain=1.0, pan=0.4)

# Pure crystalline bell on final lockup
add_audio(37.83, synth_celesta(NOTE_FREQS['C6'], 3.5, 0.5), gain=1.0, pan=0.0)

# Master soft limiter & gentle fade out at very end
print("Mastering calm audio track...")
# Gentle 0.5s fade out from 39.5s to 40.0s
fade_out_samples = int(sample_rate * 0.5)
left[-fade_out_samples:] *= np.linspace(1, 0, fade_out_samples)**2
right[-fade_out_samples:] *= np.linspace(1, 0, fade_out_samples)**2

peak = max(np.max(np.abs(left)), np.max(np.abs(right)), 1e-6)
# Warm analog ceiling, no clipping
left = np.tanh(left / peak * 0.9) * 0.88
right = np.tanh(right / peak * 0.9) * 0.88

stereo = np.stack([left, right], axis=1)
wav_path = "/home/aavin/Downloads/Aavin-RFDETR/aavin_launch_video/public/audio/aavin_calm_soundtrack.wav"
wav.write(wav_path, sample_rate, (stereo * 32767).astype(np.int16))

mp3_path = "/home/aavin/Downloads/Aavin-RFDETR/aavin_launch_video/public/audio/aavin_calm_soundtrack.mp3"
subprocess.run([
    "ffmpeg", "-y", "-i", wav_path,
    "-codec:a", "libmp3lame", "-b:a", "320k",
    mp3_path
], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

# Replace the master soundtrack file
master_mp3 = "/home/aavin/Downloads/Aavin-RFDETR/aavin_launch_video/public/audio/aavin_instrumental_soundtrack.mp3"
subprocess.run(["cp", mp3_path, master_mp3], check=True)

print(f"Generated calm acoustic soundtrack successfully: {mp3_path} ({os.path.getsize(mp3_path)} bytes)")
