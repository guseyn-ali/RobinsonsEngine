# How to reverse-engineer a format here

Everything in this project was decoded from the data files alone, with this loop. Follow it,
and keep to the evidence bar at the end.

## 1. Find it

```bash
export MTR_GAME="$HOME/Downloads/Meet the Robinson"
mtr() { cargo run -q --release -p mtr-tool -- "$@"; }

mtr dbl scan "$MTR_GAME"                 # every chunk kind: count, size, versions, flags, an example file
mtr dbl list <file.dbl>                  # chunks in one file, with the first readable string of each
mtr dbl extract <file.dbl> -o extracted/x   # one .bin per chunk (padding trimmed)
```

Start with the **smallest** file that contains the chunk. A 224-byte sample explains more than
a 6 MB one. Use `find "$MTR_GAME" -size -8k` and `mtr dbl list` to hunt for one.

## 2. Look at it

- `xxd extracted/x/002_0022.bin | head -80`. Look for:
  - floats: `0000 803f` = 1.0, `0000 80bf` = −1.0; most floats in a range end in `3e`/`3f`/`bf`;
  - offsets: increasing u32s smaller than the chunk size;
  - counts that multiply out: `count × stride == bytes`;
  - tables of fixed-size records: the same byte pattern every N bytes;
  - names: Maya node names, `.tga` paths;
  - markers: `0xDEADBEEF` and `0xFFFFFFFF` are runtime pointer slots; `0xEE` is padding.
- Compare **two or three samples** side by side. Fields that stay the same are constants or
  flags; fields that change are sizes, offsets or counts.
- Throwaway Python helpers are fine. Keep them in your scratch area, not the repo, and run
  them with `python3 -I`.

## 3. Hypothesise, then test on everything

Write the reader in `crates/mtr-formats/src/<name>.rs` **with validation**: bounds checks,
counts that must match, indices that must be in range, values that must be finite or
normalised. Then add a `scan` command that runs it over the whole install and counts problems.

Every hypothesis we got wrong was caught this way, never by looking at one file:

| What we first thought | What the full scan showed |
|---|---|
| A draw record's `+0x08` is its vertex buffer | It's a format-record index; that record names the buffer. Only skinned characters broke the assumption |
| The `u32` before a vertex declaration counts its elements | It doesn't; read until `D3DDECL_END` |
| 256-colour palettes are in order | PS2 CSM1 order: entries 8–15 and 16–23 are swapped in every block of 32 |
| Format `0x1A` is RGBA4444 | It's RGBA5551 with real alpha (the leaves were readable only as 5551) |

## 4. Look at the result

Anything visual has to be checked by eye. The tools can render without a window:

```bash
mtr tex export <file.dbl> -o extracted/tex             # textures to PNG
mtr mesh png <file.dbl> --view front -o extracted/m.png    # shaded, textured model
mtr mesh png <file.dbl> --anim <file.mdb> --clip motion_run --time 45 -o extracted/run.png
cargo run --release -p mtr-viewer -- <level.DBL> --screenshot extracted/shot.png --size 1280x720
```

If you're an AI that can read images, open the PNG. Compare against something you can
recognise: a face, leaves, a staircase, a character's T-pose.

## 5. Write it down

In `docs/formats.md`, give the format a section with:

- a status marker: ✅ decoded and tested, 🔍 partly understood, ❓ not started;
- the reader's path;
- the evidence: "`mtr x scan`: all N chunks, M records, 0 problems" and what was checked by eye;
- the layout, as a short table or code block (the module's `//!` docs hold the full detail);
- **Still open:** fields you don't understand, stated as unknown, not guessed.

## Evidence bar

A format is ✅ only when **all** of these hold:

1. `scan` parses every instance in the install with 0 problems, and the validation checks
   something real (indices in range, sizes adding up, no trailing bytes).
2. Unit tests build synthetic data in code. Never commit real game bytes.
3. Anything visual or audible has been checked by eye or ear on at least three different
   samples, including an unusual one (a skinned character, a world, a cut-out texture).
4. The docs say what was verified and what is still unknown.

## Useful facts

- All integers are little-endian. `.dbl`/`.mdb` chunk layout: see `docs/formats.md`.
- Direct3D conventions: row-major matrices, translation in the last row, `v × M`, Y up,
  UV V down, triangle strips (`D3DPT_TRIANGLESTRIP` = 5), vertex declarations are
  `D3DVERTEXELEMENT9`.
- PS2 heritage: alpha 0x80 = opaque, CSM1 palettes, tables of fixed-size records.
- Names are often truncated to 15 or 31 characters; match on prefixes or suffixes.
- `.mdb` pointers are self-relative, with the low two bits set.
