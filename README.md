# RobinsonsEngine

A from-scratch Rust reimplementation of the engine behind *Meet the Robinsons* (2007, PC),
aimed at running the game natively on macOS.

**No game data is included or ever committed.** You need your own copy of the game;
the tools read files from your install directory.

## Layout

- `crates/mtr-formats`: readers for the game's file formats
- `crates/mtr-tool`: the `mtr` command-line inspector
- `crates/mtr-viewer`: real-time viewer (wgpu → Metal) for models, levels and animations
- `docs/formats.md`: reverse-engineering notes
- **Contributing (humans and AI agents): start with [AGENTS.md](AGENTS.md)**, then
  [docs/ROADMAP.md](docs/ROADMAP.md) (task cards), [docs/reverse-engineering.md](docs/reverse-engineering.md)
  and [docs/architecture.md](docs/architecture.md). `scripts/scan-all.sh` checks the whole install.

## Usage

```bash
cargo run --release -p mtr-tool -- hog list "/path/to/Meet the Robinson/data/mission.hog"
cargo run --release -p mtr-tool -- hog extract "/path/to/Meet the Robinson/data_dx/stream/music.hog" -o extracted/music
cargo run --release -p mtr-tool -- dbl scan "/path/to/Meet the Robinson"
cargo run --release -p mtr-tool -- dbl list "/path/to/Meet the Robinson/data_dx/Worlds/a1_egypt/a1_egypt.DBL"
cargo run --release -p mtr-tool -- tex scan "/path/to/Meet the Robinson"
cargo run --release -p mtr-tool -- tex export "/path/to/Meet the Robinson/data_dx/characters/spike_hi.DBL" -o extracted/spike
cargo run --release -p mtr-tool -- mesh scan "/path/to/Meet the Robinson"
cargo run --release -p mtr-tool -- mesh obj "/path/to/Meet the Robinson/data_dx/avatars/wilbur_low.DBL" -o extracted/wilbur.obj
cargo run --release -p mtr-tool -- mesh png "/path/to/Meet the Robinson/data_dx/characters/Cornelius_Hi.DBL" --view front -o extracted/cornelius.png
cargo run --release -p mtr-tool -- mat list "/path/to/Meet the Robinson/data_dx/Worlds/a1_egypt/a1_egypt.DBL"
cargo run --release -p mtr-tool -- mat scan "/path/to/Meet the Robinson"
cargo run --release -p mtr-tool -- mesh png "/path/to/Meet the Robinson/data_dx/avatars/wilbur_low.DBL" --view front --frame 2 --bones -o extracted/wilbur.png
cargo run --release -p mtr-tool -- skel list "/path/to/Meet the Robinson/data_dx/avatars/wilbur_low.DBL"
cargo run --release -p mtr-tool -- skel scan "/path/to/Meet the Robinson"
cargo run --release -p mtr-tool -- anim list "/path/to/Meet the Robinson/data/avatars/wilbur.mdb"
cargo run --release -p mtr-tool -- anim scan "/path/to/Meet the Robinson"
cargo run --release -p mtr-tool -- world list "/path/to/Meet the Robinson/data_dx/Worlds/a1_robinson/a1_robinson.DBL"
cargo run --release -p mtr-tool -- world scan "/path/to/Meet the Robinson"
cargo run --release -p mtr-tool -- mesh png "/path/to/Meet the Robinson/data_dx/avatars/wilbur_low.DBL" --anim "/path/to/Meet the Robinson/data/avatars/wilbur.mdb" --clip motion_run --time 45 --view side -o extracted/run.png  # add --bones for the skeleton, --animate for the whole clip
```

## Viewer

Run from this folder. It opens a window; a model with `--anim` plays its animation live.

```bash
cargo run --release -p mtr-viewer -- "/path/to/Meet the Robinson/data_dx/avatars/wilbur_low.DBL" --anim "/path/to/Meet the Robinson/data/avatars/wilbur.mdb" --clip motion_run
cargo run --release -p mtr-viewer -- "/path/to/Meet the Robinson/data_dx/Worlds/a1_robinson/a1_robinson.DBL"
```

**Levels open as Wilbur** (the level's own costume, from `WorldDatabase.txt`) at the spawn point,
walking on the level's collision with his real stand/walk/run animations:

- **W/A/S/D** walk (relative to the camera), hold **Shift** to run, **Space** to jump.
- **Click** the window to capture the mouse, then **move the mouse** to orbit the camera;
  **scroll** zooms it in and out.
- **R** respawns him, **F** switches to the free camera and back (`--fly` starts in it).

Free camera (and models): click, then move the mouse to look; **W/A/S/D** move, **E/Q**
up/down, **Shift** faster, **scroll** changes speed, **R** resets the camera.

Everywhere:

- **`[` `]`** previous/next animation (models), **P** pause.
- **C** switches to the level's collision mesh (coloured by surface type) and back;
  `--collision` starts in that view.
- **M** mutes the music. Levels play their own track (as listed in `WorldDatabase.txt`);
  `--music FRANKIE` picks any track from `music.hog`, `--music none` turns it off.
- **Esc** releases the mouse; press it again to quit.

Levels start at the player spawn (`Start_Position`); `--at <node name>` starts elsewhere, e.g.
`--at DiningChair11main` (`mtr world list <level>` lists node names).

`--screenshot out.png --size 1280x720` renders one frame off-screen instead of opening a window
(`--time`, `--yaw`, `--pitch`, `--zoom` set the pose and camera). `--pick 400,300` with it names the
level geometry under that pixel.
In levels, `--walk 3` (and `--run`) first simulates holding W for 3 seconds, and prints how far
Wilbur went.
