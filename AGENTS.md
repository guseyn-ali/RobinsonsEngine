# AGENTS.md: instructions for AI coding agents

Read this whole file before changing anything. It applies to every agent (Claude Code, Codex,
Cursor, Copilot, Gemini, …) and to humans too.

## What this project is

RobinsonsEngine reimplements the engine of *Meet the Robinsons* (Disney / Avalanche Software,
2007, Windows PC) from scratch in Rust, so the game runs natively on macOS. The original game
files are read at run time from the user's own install. Nothing from the game is ever stored in
this repository.

The original executable (`Wilbur.exe`) is packed, so it can't be disassembled. **Everything we
know comes from studying the data files.** Every format claim has to be checked against the whole
game install.

## Hard rules

1. **Never commit game data.** No `.dbl`, `.mdb`, `.hog`, `.ogg`, `.bik`, textures, models,
   extracted text, screenshots of game content, or excerpts of game scripts. `.gitignore` covers
   the common types; check `git status` before every commit anyway. `extracted/` is local
   scratch output and is ignored.
2. **No code or data from leaked, decompiled or pirated sources.** Write everything from your own
   observation of the data files. Don't try to unpack, crack or bypass the protection on
   `Wilbur.exe`.
3. **Don't touch work you didn't start.** Run `git status` first. If files have uncommitted
   changes you didn't make, another agent or the owner is working on them: don't edit, format,
   revert or commit them. Pick a task that doesn't touch those files, or ask.
4. **One task, one branch.** Work on a branch named `ai/<task-id>-<slug>` (e.g.
   `ai/F3-lights`), ideally in its own `git worktree`. Never commit to `main` directly and never
   force-push. The owner merges.
5. **Prove it, don't guess.** A format is "decoded" only when a `scan` command parses *every*
   instance in the game with 0 problems, and anything visual has been checked by eye. Write
   down what you verified and what is still a guess. See
   [docs/reverse-engineering.md](docs/reverse-engineering.md).
6. **Leave the tree green.** `cargo build --release`, `cargo test` and the relevant
   `scripts/scan-all.sh` scans must pass before you commit. Don't add new clippy warnings.

## Setup

- Rust stable (built with 1.100). macOS: the viewer uses Metal through `wgpu`.
- The game install: the owner keeps it at `~/Downloads/Meet the Robinson` (folders `data/` and
  `data_dx/`). Scripts read it from `MTR_GAME`:

```bash
export MTR_GAME="$HOME/Downloads/Meet the Robinson"
```

## Commands

```bash
cargo build --release                 # everything
cargo test                            # unit tests (64; no game data needed)
cargo clippy --all-targets            # lint (some warnings already exist; don't add more)
scripts/scan-all.sh                   # parse the whole game with every scanner; saves reports
cargo run --release -p mtr-tool -- --help          # the `mtr` inspector (hog, dbl, tex, mesh, mat, skel, anim, world)
cargo run --release -p mtr-viewer -- "$MTR_GAME/data_dx/Worlds/a1_robinson/a1_robinson.DBL"
cargo run --release -p mtr-viewer -- <level.DBL> --screenshot extracted/shot.png --size 1280x720
```

`--screenshot` renders one frame without opening a window, so agents can check visual changes by
reading the PNG.

## Where things are

| Path | What |
|---|---|
| `crates/mtr-formats/` | Format readers. Pure, no I/O beyond byte slices; one module per format |
| `crates/mtr-tool/` | `mtr` CLI: `list` / `scan` / export subcommands per format, plus a software renderer (`render.rs`) |
| `crates/mtr-viewer/` | Real-time viewer / proto-engine: wgpu renderer, play mode, collision, music |
| `docs/formats.md` | **The reference** for every decoded format: byte layouts, evidence, open questions |
| `docs/ROADMAP.md` | Status and **task cards** you can pick up |
| `docs/reverse-engineering.md` | How to decode a new format, and the evidence bar |
| `docs/architecture.md` | How the crates and viewer modules fit together |
| `scripts/scan-all.sh` | Regression check over the whole install |

## How to pick up work

1. Read `docs/ROADMAP.md`. Choose a card whose **Touches** list doesn't overlap a card someone
   else is on, or files with uncommitted changes.
2. Create your branch / worktree.
3. Read the relevant `docs/formats.md` sections and module docs (`//!` at the top of each file).
4. Do the work. Follow the conventions below.
5. Verify: build, test, scans, screenshots for anything visual.
6. Update `docs/formats.md` (new findings) and the card's status in `docs/ROADMAP.md`.
7. Commit with a clear message. End with a short report: what changed, how it was verified,
   what is still unknown.

## Conventions

- **New format:** new module `crates/mtr-formats/src/<name>.rs` with a `//!` header giving the
  byte layout, typed structs, a `thiserror` error enum, bounds-checked reads (never panic on
  bad data), and unit tests that build a small synthetic sample in code (never real game bytes).
- **New CLI commands:** put the implementation in a new file `crates/mtr-tool/src/<name>.rs`.
  Touch `main.rs` only to add the enum variant and one match arm. `main.rs` is the most
  conflict-prone file in the repo.
- **Every format gets `list` (one file) and `scan` (whole install) subcommands.** `scan` prints
  totals and a `problems` count, and lists the first problems found.
- **Docs:** when you finish a format, add or extend its section in `docs/formats.md`, using the
  status key ✅ / 🔍 / ❓. State counts ("all 455 chunks, 0 problems") and how you checked visuals.
  Keep text short and factual. Mark guesses as guesses.
- **Coordinates:** data is Direct3D style: Y up, row-major matrices with translation in the
  last row, row vectors (`v × M`), UV V pointing down.
- **Style:** `cargo fmt`. Small focused commits. Explain *why* in comments only where the data
  is surprising.

## Things that have bitten us

- Fields that look like counts or indices often aren't. Draw records select a *format record*,
  not a vertex buffer; a declaration's "count" field isn't the element count. Only a
  whole-install scan reveals this.
- 256-colour palettes use the PS2 CSM1 order, and alpha 0x80 means opaque. The engine is a PS2 port.
- Collision is in level space; render geometry is placed through scene nodes (`0x60`).
- Several characters share one placeholder model. The node *name* says who it is.
