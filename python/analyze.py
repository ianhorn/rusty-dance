"""Split one song into stems and find its beats. Called by rusty-mixer.

usage: analyze.py <source.wav> <output folder>

Writes drums/bass/other/vocals.wav (44.1 kHz stereo float) and beats.json.
"""
import json
import sys
from pathlib import Path

import numpy as np
import soundfile as sf
import soxr
import torch
from beat_this.inference import Audio2Beats
from demucs.apply import apply_model
from demucs.pretrained import get_model

RATE = 44100


def main():
    source, out = Path(sys.argv[1]), Path(sys.argv[2])
    device = "cuda" if torch.cuda.is_available() else "cpu"
    audio, rate = sf.read(source, dtype="float32", always_2d=True)
    if rate != RATE:
        audio = soxr.resample(audio, rate, RATE)
    if audio.shape[1] == 1:
        audio = np.repeat(audio, 2, axis=1)
    audio = audio[:, :2]

    print("  finding beats...", file=sys.stderr, flush=True)
    beats, downbeats = Audio2Beats(device=device)(audio.mean(axis=1), RATE)

    print(f"  splitting into stems on {device}...", file=sys.stderr, flush=True)
    model = get_model("htdemucs_ft").eval()
    mix = torch.from_numpy(audio.T.copy())
    mean, std = mix.mean(), mix.std() + 1e-8
    with torch.no_grad():
        stems = apply_model(model, ((mix - mean) / std)[None], device=device)[0]
    stems = (stems * std + mean).cpu().numpy()
    for name, stem in zip(model.sources, stems):
        sf.write(out / f"{name}.wav", stem.T, RATE, subtype="FLOAT")

    # Written last: its presence marks the cache folder as complete.
    (out / "beats.json").write_text(json.dumps({
        "duration": len(audio) / RATE,
        "beats": [round(float(b), 4) for b in beats],
        "downbeats": [round(float(b), 4) for b in downbeats],
    }))


main()
