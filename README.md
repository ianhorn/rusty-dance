# rusty-dance
A dance music routine compiler written in Rust.

It does two things: takes the voice out of songs you've downloaded, and mixes
songs together.

## 1. Remove the voice

```
cargo run -- instrumental "song a.mp3" "song b.m4a"
```

Saves a voice-free copy of each song in `out/instrumentals`. Add `--wav` for
full quality instead of MP3. A faint trace of voice can remain, but the words
shouldn't be understandable; listen before relying on it.

The first time a song is used, splitting it takes up to a minute or so on a
good GPU. The result is kept in `.cache`, so after that everything takes seconds.

## 2. Mix songs

Give these the original downloads; the voice is removed automatically. Songs
are matched in tempo and key.

**Piecemeal:** you choose the parts and their order. Each part moves to the
nearest bar line so the beat carries on across joins.

```
cargo run -- piece "a.mp3@0:00-0:40" "b.m4a@0:20-1:00" "a.mp3@1:36-" -o out/piece.mp3
```

**Mashup:** layers the drums of one song under the tune of the other, then
swaps. `--rounds 4` sets the length, in rounds of 36 bars.

```
cargo run -- mashup "a.mp3" "b.m4a" --rounds 4 -o out/mashup.mp3
```

**Blend:** plays two whole songs in order, woven together: sometimes one alone,
sometimes one over the other's drums, and both at once where their chords agree.

```
cargo run -- blend "a.mp3" "b.m4a" -o out/blend.mp3
```

| Option | |
|---|---|
| `--bpm 100` | Tempo of the mix. Default: the fastest song's |
| `--no-key-match` | Keep every song at its original pitch |
| `--vocals` | Mashup and blend only: keep the singing |
| `-o file` | Where to save, as .mp3 or .wav |

## The window

Piecemeal, mashup and blend also work in a window, where you can hear songs and
choose parts on their waveforms:

```
cargo run --bin rusty-dance-gui
```

Add songs with **Add songs…** or by dropping them on the window (or name them
after the command). Each one is split the first time, one at a time, and its
tempo, key and length show when it's ready. Then:

- **Remove the voice:** press ▶ beside a song to hear it without the voice, and
  **Save without voice…** to keep it as a file.
- **Piecemeal:** add parts, drag across a song's waveform to choose each one,
  and reorder them. Click a waveform to listen from there.
- **Mashup:** tick the songs to layer and set the rounds.
- **Blend:** choose two songs.

**Make** mixes it in the background. Play the result, click its waveform to
jump about, and **Save…** it as MP3 or WAV.

## Extra: gymnastics floor music

```
cargo run -- routine "song a.mp3" "song b.m4a" --level 7 --accent 0:20
```

This saves `out/routine.mp3` and a cue sheet, `out/routine.txt`, with the time
and number of 8-counts for each section. The first song opens, the second gives
contrast in the middle, and the finale uses the third song, or the first again.

| Option | |
|---|---|
| `--level 6` to `10` | Required. Sets the time limit: 1:20 for levels 6-7, 1:30 for 8-10 |
| `--length 1:15` | Default: 2 seconds under the limit |
| `--accent 0:12,0:47` | Add a short breath and a punch, on the nearest beat |
| `--bpm`, `--no-key-match`, `-o` | As above |

The limits come from USA Gymnastics' [event rules chart](https://static.usagym.org/PDFs/Women/Rules/dpcop/eventrulescharts6_10.pdf),
read in December 2026. Rules change: have the coach confirm them, and the
permissions for the songs you use.

## Setup (Windows)

Needs Rust, the Visual Studio C++ build tools and LLVM (see
`.cargo/config.toml` for the LLVM paths). Splitting and beat detection use
[Demucs](https://github.com/facebookresearch/demucs) and
[beat_this](https://github.com/CPJKU/beat_this) in a private Python environment.
With [uv](https://docs.astral.sh/uv/) installed, from this folder:

```
uv venv --managed-python --python 3.11 .tools/venv
uv pip install --python .tools/venv/Scripts/python.exe torch==2.7.1 torchaudio==2.7.1 --index-url https://download.pytorch.org/whl/cu128
uv pip install --python .tools/venv/Scripts/python.exe demucs==4.0.1 beat-this==1.1.0 soundfile soxr "numpy<2.3"
```

## How it works

1. `src/song.rs` decodes a song and runs `python/analyze.py` to split it and
   find its beats.
2. `src/piece.rs`, `src/plan.rs` (mashups), `src/blend.rs` and `src/routine.rs`
   decide what plays when.
3. `src/warp.rs` bends each part so every beat lands on the grid, following
   tempo drift, and shifts its pitch to suit the other songs.
4. `src/mix.rs` balances the levels, crossfades and limits the result.
