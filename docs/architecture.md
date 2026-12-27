# Architecture

Four crates. Data flows one way: **bytes → `mtr-formats` → `mtr-vm` → tools / viewer**.

```
game install (read-only)
   │  .dbl .mdb .hog .var .sx WorldDatabase.txt
   ▼
mtr-formats   pure parsers: &[u8] → typed structs, validated, no I/O, no GPU
   │
   ├──► mtr-vm        cooperative `.sx` script VM + `WorldHost` + `.AP` command blocks (pure, no I/O, no GPU)
   │
   ├──► mtr-tool      `mtr` CLI: list / scan / export / vm / software render
   │
   └──► mtr-viewer    real-time proto-engine: wgpu (Metal), winit, rodio (`--scripts` optional)
```

## `crates/mtr-formats`: one module per format

| Module | Reads | Doc section |
|---|---|---|
| `hog` | `.hog` archives (configs, Ogg audio) | `.hog` |
| `dbl` | `.dbl` / `.mdb` chunk container | `.dbl` |
| `texture` | chunk `0x82` textures, `0x87` animated textures | Texture set, Animated textures |
| `mesh` | chunks `0x22` / `0x23`: models, parts, vertex buffers, draws | Meshes |
| `material` | chunks `0x67` materials, `0x29` texture lists | Materials |
| `skeleton` | bone records after the models in `0x23` | Skeletons |
| `anim` | `.mdb` chunks `0x100` / `0x102`, plus `pose()` | Animations |
| `node` | chunk `0x60` level scene nodes | Level layout |
| `props` | chunk `0x209` per-model texture transform properties | Per-model properties (`0x209`) |
| `ap` | `<level>.AP` actor scripts (`ai=`) and parameters | Scripts (`.sx`) |
| `collision` | chunk `0x280` level collision | Collision |
| `light` | chunks `0x200` lights, `0x201` locators | Lights and locators |
| `sx` | `.sx` compiled script containers (`SLNG`) | Scripts (`.sx`): container |
| `sx_ops` | `.sx` bytecode opcode table and disassembler | Scripts (`.sx`): bytecode |
| `var` | `scene.var`, `tonemapping.var`, `LightBloom.var` | Level look |
| `worlddb` | `data/WorldDatabase.txt` | Level music |
| `sound` | `.dba` (`DOMS`) sound banks, `0x600` emitters, `0x601` sound zones | Sound (`.dba`, `0x600`, `0x601`) |
| `campath` | chunks `0x203` polylines, `0x210` splines | Camera paths (`0x203`, `0x210`) |
| `particle` | `data_dx/particles/*.dbl` (`0x64`–`0x6D`, `0x84`–`0x8C`) | Particle systems |
| `tables` | `inventoryInfo.sca`, `scannerMissionInfo.sca`, `transmogrifierInfo.sca`, `collect.hog`, `mission.hog`, `scanner.hog`, `tables/*`, `WorldDatabase.txt` | Game data tables (F15) |

Rules: parsers take byte slices and return `Result`; they never panic on bad input, never
touch the file system, and carry their byte layout in the module's `//!` docs.

## `crates/mtr-tool`: the `mtr` inspector

Command groups: `hog`, `dbl`, `tex`, `mesh`, `mat`, `skel`, `anim`, `world`, `light`, `props`, `sound`, `campath`, `camera`, `particle`, `tables`, `sx`, `vm`. Each has `list`
(one file) and `scan` (the whole install, with a problem count); some can export (PNG, OBJ).
`render.rs` is a small orthographic software rasteriser, used by `mtr mesh png` to check
geometry, textures and poses without a GPU.

## `crates/mtr-viewer`: proto-engine

| Module | Role |
|---|---|
| `main.rs` | CLI flags, winit event loop, input, `active_view` camera routing, mode switching (play / free / model / collision view) |
| `gamecam.rs` | `GameCamera` & `CamView`: third-person follow with wall pull-in, camera volumes, path cameras, scripted cameras, shake |
| `cutscene.rs` | `CutscenePlayer`: plays `.cut` timelines, camera/actor Bézier curves, `0x0100` character animations, `common.hog` sounds & script messages |
| `scene.rs` | `Scene::load(dbl, mdb)`: turns a file into GPU-ready batches and images, places level geometry through nodes, CPU skinning (`posed_vertices`), spawn-point ranking |
| `gpu.rs` | `Renderer`: wgpu pipeline (MSAA, mipmaps, alpha-to-coverage, blending modes, reversed depth), per-node transforms/visibility & trigger AABBs, uploads, `draw`, off-screen `screenshot` |
| `post.rs` | Exposure adaptation, bright pass, blur, bloom composite, tone mapping (DirectX HDR sample formulas) |
| `look.rs` | Reads a level's `.var` files: clear colour, fog, FOV, bloom settings |
| `play.rs` | Play mode: Wilbur's model and animations (`Motion` clips), `.AP` sidle/pushable markers, driven by `player.rs` |
| `player.rs` | Traversal state machine (`PlayerState`: Ground, Air, LedgeHang/Shimmy/Pullup, Climb{Low,Medium,High}, Ladder, Sidle, PushPull, Landing) against `CollisionWorld` |
| `input_script.rs` | Headless `--input` timed key script and `--trace-player` per-frame plain-text recorder |
| `collide.rs` | `CollisionWorld`: a grid of collision triangles (level + props); floor, ray and push-out queries |
| `cast.rs` | Characters standing in levels: a node name → model table, plus the level `.AP`'s `model_name` / `mdb1` for people (`human.sx`, `bowlerhat.sx`); idle animation |
| `pickups.rs` | Pickup models at their nodes: spinning, bobbing, collected on touch |
| `music.rs` | Level music: `WorldDatabase.txt` → `music.hog` → looped with rodio (supports `changeMusic` fade/switch) |
| `sfx.rs` | Game SFX & ambient emitters: `.dba` banks, `say.hog`, `soundocc.txt`, `0x600` positional loops |
| `particles.rs` | Particle simulation & GPU instanced billboards (`data_dx/particles/*.dbl`, `.AP` `emittercontroller`, VM/cutscene emitters) |
| `scripts.rs` | Optional `--scripts` cooperative `.sx` VM runtime (`mtr-vm` `ScriptWorld` + `WorldHost`) |

Frame loop (play mode): input → `Play::step` (controller against `CollisionWorld`, animation
time) → CPU-pose the actor and cast → upload vertices → `Renderer::draw` (scene pass) → `post`.

## Where new things go

- New format → `mtr-formats/src/<name>.rs` + `mtr-tool` `list`/`scan` + `docs/formats.md`.
- New runtime system (sound, particles, scripts VM, UI) → its own module in `mtr-viewer`,
  wired into `main.rs` with as few lines as possible. Once the viewer becomes a game, systems
  may move to a new `mtr-engine` crate. Discuss that with the owner first.
