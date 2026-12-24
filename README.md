# rusty-mixer
Removes the voice from songs, then joins, blends or mashes them up. Written in
Rust.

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

**Keep the pieces:** to save the drums, bass, other (guitars, keys and the rest)
and vocals as separate files:

```
cargo run -- pieces "song a.mp3"
```

They go in `pieces/song a/`, about 100 MB each for a five-minute song. Rename or
move them as you like: the tempo, beats and key are stored inside each file, so
they can be used in a piecemeal mix like any song, without splitting again. An
audio editor may drop that information; the file is then treated as a new song.

Beside them is `song a - no vocals.wav`, the whole song without its voice. It's
the original with only the voice taken out, so it sounds cleaner than the
separate pieces added together.

## 2. Mix songs

Give these the original downloads; the voice is removed automatically. Songs
are matched in tempo and key.

**Piecemeal:** you choose the parts and their order. Each part moves to the
nearest bar line so the beat carries on across joins.

```
cargo run -- piece "a.mp3@0:00-0:40" "b.m4a@0:20-1:00" "a.mp3@1:36-" -o out/piece.mp3
```

Put `+` in front of a part to play it at the same time as the one before, such as
one song's drums under another's bass:

```
cargo run -- piece "pieces/a/a - drums.wav@0:30-1:00" "+pieces/b/b - bass.wav@1:00-1:30"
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

For arranging songs by hand, there's a window with projects and a timeline, much
like a video editor:

```
cargo run --bin rusty-mixer-gui
```

**Projects.** Create one, or open one you've worked on. Each is a folder, in
`projects` unless you choose elsewhere, and changes are saved as you make them.
**File > Save as** makes a separate copy, songs and all, and carries on in that.

**Media.** Import songs with the button, or drop them on the window. Each is
copied into the project and split, and its drums, bass, other and vocals are
saved beside it in the project's `Media` folder: about 550 MB for a five-minute
song. There's also a `no vocals` copy of the whole song, listed first under it as
**No vocals**. A song is split only once. To use one that's been split already,
here or with the `pieces` command, drop its folder on the window, or any file in
it, and its pieces are copied instead. Right-click a song and choose **Show its files** to see them.

**Source.** Click a song, or one of its pieces, to see it here. Click the
waveform to listen from there, or drag across it to mark the stretch to use.
The buttons choose which pieces are included. The voice starts switched off.
Markers and parts to cut out work here too, with the same keys as below: they go
in whichever you used last, the song or the timeline. The parts you mark are
left out each time you add the song, and its markers show on its clips.

**Timeline.** Drag songs, pieces or marked stretches onto the tracks. Clips on
different tracks play on top of each other. Dropping a clip on another covers
what's underneath, and nothing else moves. Drag a clip's end to trim it.
With drums, bass and other all on, a clip plays from the original recording with
the voice taken out, which is cleaner than the separate pieces.
Select a clip to set its volume, fades and pieces. Each track has its own volume,
mute (M) and solo (S). You can change things while the mix is playing.

**Cutting parts out.** Pick the cut marker (X) and drag over what you don't want: on
a track for just that track, or along the times above for all of them. Or press
I while listening where the part starts, and O where it ends. Mark as many
as you like, then press Enter to cut them all out and close the gaps, or
Shift+Enter to leave silence. Drag a mark's end to adjust it; click it with the
cut marker to remove it.

**Markers.** Press M to drop a marker at the playhead, also while listening, to
find a place again. Markers change nothing you hear. Click one to go there, drag
it to move it, double-click to name it, and right-click to delete it. Clips you
drag snap to them, to the nearest beat.

Songs play at their own speed and in their own key. To play them on top of each
other, select the clips and switch on **Match the mix**, which bends them to the
same beat and key. Leave it off for songs that play one after another. The
panel says how much faster or slower a matched clip plays; you can also match
the mix to that song instead.

Everything keeps to whole bars; switch **Snap to bars** off to work in beats.
The first song placed sets the tempo and key of the mix. With nothing selected,
you can change the tempo at the right.

**Auto mix** puts a mashup or a blend on the timeline as clips you can change.
**Export** saves the mix as MP3 or WAV, or each track as a WAV.

| Key | |
|---|---|
| Space | Play or stop |
| S | Split at the playhead |
| C, X, V | Razor, cut marker, select |
| M | Drop a marker |
| Shift+M, Ctrl+Shift+M | Next marker, previous marker |
| I, O | Start and end a part to cut out |
| Enter, Shift+Enter | Cut out what's marked, or leave silence |
| Ctrl+Z, Ctrl+Y | Undo, redo |
| Ctrl+S, Ctrl+Shift+S | Save, save as |
| Ctrl+X, Ctrl+C, Ctrl+V, Ctrl+D | Cut, copy, paste, duplicate |
| Delete, Shift+Delete | Delete, delete and close the gap |
| Alt while dragging | Leave a copy behind |
| Home, End, arrows | Move the playhead |
| Ctrl+wheel | Zoom |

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

The window prepares each clip with `src/warp.rs` in the background, and
`src/live.rs` mixes them as they play.
