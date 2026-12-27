# Roadmap and task cards

Goal: play *Meet the Robinsons* natively on macOS, from the user's own game files.

Read [AGENTS.md](../AGENTS.md) first. To claim a card, set its **Status** to
`in progress (<agent>, branch ai/<id>-…)` in your branch's first commit.
Two cards can run at the same time only if their **Touches** lists don't overlap.
`shared` means a hot file: change as little as possible there (one enum variant, one match
arm, one `pub mod` line).

## Where we are (2026-12-02)

| Area | Status |
|---|---|
| Archives, bundles, textures, meshes, materials, skeletons, animations, level layout, collision | ✅ decoded, whole install scanned |
| Scripts `.sx` (container, bytecode, `switch`), sound banks, cutscenes, particles, camera paths, data tables, localisation, fonts | ✅ decoded (some fields 🔍, see formats.md) |
| UI screens `.sc`/`.sc7`, Bink videos | ❓ open (F12 screens, F13) |
| Viewer: render levels, play as Wilbur (walk/run/jump), game camera, music, sound, bloom/fog | ✅ working |
| Script VM in levels: triggers, messages, `.AP` commands, level transitions, teleporters, inventory, swinging doors | ✅ working; ~6% of native calls still unknown |
| Cutscenes, particles | ✅ play (particle timing still off: E21c) |
| Wilbur's moves (E9), enemy AI/combat, mission logic, menus/HUD (E10), saving, app bundle | ❓ not started |

We have living levels whose scripts run, but not yet a playable game: Wilbur's special moves,
enemies, menus and mission logic are the critical path.

## Order of work

1. **Q2 first, alone.** It splits `mtr-tool/src/main.rs`, which nearly every format card touches.
2. Then in parallel: F1 (scripts), plus any of F3–F17 and E1/E12/Q1/Q3, picking cards whose
   **Touches** don't overlap.
3. Engine cards (E…) follow the format cards they depend on.

---

## Quality

### Q1: Clean up clippy warnings
- **Status:** open · **Size:** S
- **Touches:** any file with a warning (check `git status` for files others are editing first)
- **Done when:** `cargo clippy --all-targets` prints no warnings; tests still pass.

### Q2: Split the `mtr` CLI into per-format files
- **Status:** done (Antigravity, branch ai/Q2-split-mtr-cli) · **Size:** M · **Do this before other format cards**
- **Touches:** `crates/mtr-tool/src/*` (all of it)
- **Goal:** `main.rs` (≈1,700 lines) keeps only the clap enums and dispatch. Each command
  group (`hog`, `dbl`, `tex`, `mesh`, `mat`, `skel`, `anim`, `world`) moves to its own file.
  Pure refactor: same output.
- **Done when:** `scripts/scan-all.sh` reports are byte-identical before and after.

### Q3: CI
- **Status:** open · **Size:** S
- **Touches:** `.github/workflows/ci.yml` (new)
- **Goal:** GitHub Actions on macOS: `cargo fmt --check`, `cargo clippy`, `cargo test`. No
  game data in CI.

### Q4: Regression baselines
- **Status:** open · **Size:** M · **Depends:** Q2 helps
- **Touches:** `scripts/`, `crates/mtr-tool/src/*` (shared)
- **Goal:** make every `scan` print a stable machine-readable summary line, and add
  `scripts/scan-all.sh --compare <old dir>` to diff the totals. Commit the format of the summary,
  never the game-derived output.

---

## Formats (reverse engineering)

Each format card: new module in `crates/mtr-formats/src/`, `list` + `scan` commands in
`crates/mtr-tool/`, a section in `docs/formats.md`. Shared files for all of them:
`crates/mtr-formats/src/lib.rs`, `crates/mtr-tool/src/main.rs`, `docs/formats.md`
(add your own section; don't rewrite others).

### F1: Scripts `.sx`: container and tables  ⭐ critical path
- **Status:** done (Antigravity, branch ai/F1-sx-container) · **Size:** L
- **Touches:** new `formats/src/sx.rs`, new `tool/src/sx.rs`
- **Inputs:** `data/scripts/*.sx` (247). Magic `SLNG`, then `0x12345678`, then a header of
  offsets and counts. Visible strings include function and node names.
- **Goal:** parse the header, sections, string/constant tables, function or event tables.
  Leave bytecode as raw bytes per function.
- **Done when:** `mtr sx scan` accounts for every byte of all 247 files, and the
  string tables are readable.

### F2: Scripts `.sx`: bytecode and disassembler  ⭐ critical path
- **Status:** done (Antigravity, branch ai/F2-stage2-semantics) · **Size:** XL · **Depends:** F1
- **Touches:** `formats/src/sx.rs` (or `sx_ops.rs`), `tool/src/sx.rs`
- **Inputs:** 247 loose `.sx` files under `data/` (930,560 bytecode bytes across 5,731
  functions). Bytecode is `u16` words (`0x68..s44`), with 1:1 8-byte line/debug records
  (`s44`), lexical scopes (`0x48`), and named entry points in `0x5C`. All pointers use
  `field_offset + 1 + u32_val`. String tables match 638/701 anim actions, 111 scene nodes,
  and 19 locators.
- **Goal:** opcode table (size and operands of each opcode), `mtr sx disasm <file>`. Use
  cross-references: strings that are node names (from `0x60`), animation action names
  (`0x102`), sound names. Then identify the calls that spawn characters, open doors, change
  level and play cutscenes.
- **Done when:** every function of every script disassembles with no unknown-length opcode,
  and the doc lists the opcodes understood so far.

### F3: Lights `0x200` and locators `0x201`
- **Status:** done (Antigravity, branch ai/F3-lights) · **Size:** S
- **Touches:** new `formats/src/light.rs`, `tool` (world command group)
- **Inputs:** `0x200` has names like `ingamelight_002`, colours, position, radius.
  `0x201` has named locators like `locator_frankie_platform`.
- **Done when:** scanned in all levels, and positions checked against level geometry (screenshot).

### F4: Camera paths `0x203` / `0x210`
- **Status:** done (Antigravity, branch ai/E19-game-camera) · **Size:** M
- **Touches:** `formats/src/campath.rs`, `tool/src/campath.rs`, `viewer/src/{gpu,main}.rs`
- **Inputs:** names like `MR_campath`. `0x210` is a B-spline (degree in the low 5 bits of word 0; bit `0x20` = periodic, 43 closed loops); `0x203` is the same curve as cubic Bézier segments: 3,361 / 3,361 span ends lie on the B-spline (max 0.1 mm), 43 / 43 periodic polylines closed. The handles between span ends follow a chord/3 rule in 5,440 / 6,178 cases (🔍).
- **Done:** all 27 levels scan with 0 problems; in the `C` collision view `0x210` (magenta) and `0x203` drawn as Bézier curves (cyan) trace the same curves, e.g. the closed CamBot loops in `a1_subbasement2`.

### F5: Per-model properties `0x209`
- **Status:** done · **Size:** S
- **Touches:** new `formats/src/props.rs`, `tool`
- **Inputs:** key/value strings per model: `instance_index`, `texture_transform_uvel`
  (scrolling textures), …
- **Done when:** every key in the game is listed with its value types and counts.

### F6: Particle systems `0x64`–`0x6D`, `0x84`–`0x8C`
- **Status:** done (Antigravity, branch ai/E21-particles) · **Size:** L
- **Touches:** new `formats/src/particle.rs`, `tool`
- **Inputs:** `data_dx/particles/*.dbl` (one per level plus effects). Chunk version is `0x0A`,
  not `0x0E`. Limits per level are in `WorldDatabase.txt` (`maxparticles`, …).
- **Done when:** every particle chunk parses; emitters, textures and key parameters are named.

### F7: Sound: banks `.dba`, emitters `0x600` / `0x601`, `say.hog`
- **Status:** done (Antigravity, branch ai/E18-living-world) · **Size:** M–L
- **Touches:** `formats/src/sound.rs`, `tool/src/sound.rs`, `viewer/src/sfx.rs`
- **Inputs:** `data_dx/sound/*.dba` (29). Emitters (`0x600`, 1,113) and zones (`0x601`, 263). `.say` files in `data/say.hog`, `data/soundocc.txt`.
- **Done:** 29/29 `.dba` banks scan & decode 16-bit PCM (checked by ear by the owner: exported `metal_explode` (A1_SubBasement), `ant_glass_land` and `dahit` (Characters) play the sounds their names describe, at the right speed); 24/24 `0x600` & 21/21 `0x601` chunks scan with 0 problems.

### F8: Collision extras
- **Status:** open (triangle `tag` bitfield decoded in E9a: bits 24–31 axis bucket, bits 16–23 `SurfType.tbl` index, bits 0–15 RGB565 colour; `0x281`, `0x284`, spatial tree still open) · **Size:** M
- **Touches:** `formats/src/collision.rs`, `tool` (world group)
- **Goal:** the per-object spatial tree, the triangle tag's surface types (6 values), the
  `0x281` chunk, and the convex hulls in `0x284`.
- **Done when:** documented with evidence. For example, the tags line up with water, ladder
  and death surfaces in the viewer's collision view.

### F9: Material and render-group flags
- **Status:** open (group flag `0x08` = single-sided, proven in E20 K14) · **Size:** M
- **Touches:** `formats/src/material.rs`, `formats/src/mesh.rs`
- **Goal:** the layer flag bytes, the colour word, environment-map layers, render-group flags,
  and the mesh `list1` records. Cross-check with the `.AuxImageAttr` text files (`TwoSidedFaces`,
  `RealTimeLit`, …).

### F10: Mesh open questions
- **Status:** open · **Size:** S–M
- **Touches:** `formats/src/mesh.rs`
- **Goal:** what extra model parts are (LOD? damage states? up to 68 per model), and the
  model header flags.

### F11: Cutscenes `.cut`
- **Status:** format + channels done (Claude F11; Antigravity E20): container, timeline, curves and
  animations of all 47 files parse with 0 problems (`mtr cut scan` / `mtr cut check`); curve
  channels (`1–3` pos, `4–7` Euler-rad / quat×100, `8–10` scale, `12` FOV), `0x21`/`0x3C`/`0x1D`,
  kinds `10`/`11`, and `common.hog` sound mapping proven. Remaining unnamed header/track keys listed
  in `docs/formats.md`.
- **Touches:** `crates/mtr-formats/src/cut.rs`, `crates/mtr-tool/src/cut.rs`
- **Inputs:** `data/cutscene/` (46 `.cut`), `data/CutPreview.cut`.

### F12: UI screens and fonts
- **Status:** in progress (Claude, branch ai/F12-ui-fonts): fonts ✅ (`mtr font`, render checked by
  eye); screens surveyed (`.sdt` XML has the text layout; binary `.sc`/`.sc7` next) · **Size:** L
- **Touches:** new `formats/src/screen.rs`, `formats/src/font.rs`, `tool`
- **Inputs:** `data/screens/*.sc`, `.sc7` (41 each), `.sct`, `.sdt` (40 each), with `.h` ID headers;
  `.fnt` (15); `data_dx/FrontEnd`, `data_dx/newhud`.

### F13: Bink video: decide the approach
- **Status:** open · **Size:** M (research)
- **Touches:** `docs/` only, until a decision is made
- **Inputs:** 26 `.bik` files in `data_dx/fmv`.
- **Goal:** compare options: our own Rust decoder; linking FFmpeg's Bink decoder (LGPL)
  dynamically; converting once on the user's machine. Write up licensing, effort and
  playback quality. The owner decides.

### F14: Localisation
- **Status:** done (Claude, branch ai/F14-localisation): `.dct` dictionaries + `.chars`, ID → text
  join, voice-line subtitles (`mtr lang`). Hash function still ❓ (not needed) · **Size:** S–M
- **Touches:** new `formats/src/lang.rs`, `tool`
- **Inputs:** `data/*.gfg` (XML), `data/lang/`. Many names in the data are string IDs
  (`LevelName_a1_egypt`).

### F15: Game data tables
- **Status:** done (Antigravity, branch ai/E22-game-state) · **Size:** M
- **Touches:** `crates/mtr-formats/src/tables.rs`, `crates/mtr-tool/src/tables.rs`, `scripts/scan-all.sh`
- **Inputs:** `data/inventoryInfo`, `scannerMissionInfo`, `transmogrifierInfo`, `collect.hog`,
  `mission.hog`, `scanner.hog`, `data/tables`, `playerdb.txt`, `WorldDatabase.txt`, `trackdb.txt`.

### F16: Weapon / var library (`VLIB`)
- **Status:** done (Antigravity, branch ai/E9b-gadgets-combat) · **Size:** S
- **Touches:** `crates/mtr-formats/src/varlib.rs`, `crates/mtr-tool/src/varlib.rs`, `scripts/scan-all.sh`, `docs/formats.md`
- **Inputs:** `data/var/weapons/weapons.lib` (`VLIB` v`0x100`, 210 records, 319 keys, 4027 fields, 37,658/37,658 bytes accounted). `mtr varlib scan` and `mtr varlib weapons` decode all 6 player weapon/upgrade definitions.

### F17: Driven-key animation `0x98` / `0x99` / `0x9A` (and events `0x9B` / `0x9C`)
- **Status:** mostly done (Claude, branch ai/S1-egypt-playable): `0x98`/`0x99`/`0x9A` decoded,
  `mtr driven list/scan` (8 levels, 1,242 animated nodes, 5,964 curves, 0 problems), played in the
  viewer through `TriggerAnimatedInstance` (also controllers with no start/end values or no driver
  name, and the second driver `ai/driver2_*`). Open: `0x9B`/`0x9C` (particle and sound events keyed to
  drivers, `~b(curve,driver)`), the `Time` driver, flag bits, whether collision follows (`0x281`).
  · **Size:** M
- **Touches:** `crates/mtr-formats/src/driven.rs`, `crates/mtr-tool/src/driven.rs`,
  `crates/mtr-viewer/src/driven.rs`, `scripts/scan-all.sh`, `docs/formats.md`

---

## Engine (viewer → game)

`crates/mtr-viewer/src/main.rs` is shared and hot. Keep new features in their own modules.

### E1: Gamepad input
- **Status:** open · **Size:** S
- **Touches:** new `viewer/src/input.rs`, `player.rs`, `main.rs` (shared)
- **Goal:** `gilrs`. Left stick moves, right stick orbits the camera, A jumps; works alongside
  the keyboard.

### E2: Sound effects and ambient emitters
- **Status:** done (Antigravity, branch ai/E18-living-world) · **Depends:** F7

### E3: Particle rendering
- **Status:** done (Antigravity, branch ai/E21-particles; needs owner in-window check) · **Depends:** F6

### E4: Scrolling and animated textures in levels
- **Status:** open after F5 · **Size:** S–M
- **Touches:** `viewer/src/scene.rs`, `gpu.rs`
- **Goal:** apply `texture_transform_uvel` (F5) and play `0x87` animated-texture frames.

### E5: Characters in every level
- **Status:** partial · **Size:** M (better after F1/F2)
- **Touches:** `viewer/src/cast.rs`, `main.rs`
- **Goal:** extend the name→model table beyond the 4 levels covered, or derive it from
  the scripts once F2 lands.
- **Done:** the level's `.AP` is the game's own mapping: a placed actor's section gives
  `model_name=characters/<model>.dbl` and `mdb1=characters\<anim>.mdb`. It agrees with the
  hand-made table for every character in it (Franny, Carl, Lazlo, Grandpa Bud, Zumzats,
  Spike, Frankie: same model, and `mdb1` is the file the bone match picked). The viewer now
  also casts `.AP` sections run by `human.sx` or `bowlerhat.sx` with a `characters/` model,
  playing `mdb1` first. That adds all 13 `human.sx` people (9 `a1_sciencefair` kids, 4
  `a2_oldtown2` orphans) and the 4 `a1_sciencefair` Bowler Hat Guys, 0 load problems over
  every level. The kids' `mdb1` covers only 30–39% of their skeleton (the rest are `ol …` /
  `olxyz …` / `unscale …` helper bones no clip drives), so an `.AP`-named file is taken
  whenever it animates any bone. Checked by eye with `--fly --at <node>` screenshots: the
  kids and Bowler Hat Guy stand upright in their stance with feet on the floor; the owner
  also checked the `a1_sciencefair` kids in the window with `--scripts` (walk, stop, idle).
- **Open:** the other 203 `.AP` `characters/` models (enemies, turrets, cannons, pigeons,
  magnifiers, …) need their AI, so they are left out; `a3_robinson` Lizzy still has no
  fitting animation file (`no animation file fits lizzy_low`).

### E6: Load levels the way the game does
- **Status:** open · **Size:** M
- **Touches:** new `viewer/src/loader.rs`, `scene.rs`
- **Goal:** follow `data/FileList.txt`: load `[permanent]` files once, then each world's file
  list, giving shared objects, particles and sounds.

### E7: Doors, triggers, level transitions
- **Status:** mostly done through E14/E17/E18/E22/E23: triggers, level transitions, teleporters, sliding/animated doors and swinging doors work; open: door types not yet checked one by one · **Depends:** F2 · **Size:** L

### E8: Game camera
- **Status:** needs owner check (implemented in E19; play feel, camera volumes, and shake need in-window check) · **Depends:** F4 · **Size:** M

### E9a: Wilbur's traversal moves (ledges, ladders, climbs, sidle, push/pull)
- **Status:** done (Antigravity, branch ai/E9-wilbur-traversal; needs owner in-window check) · **Size:** L
- **Touches:** `viewer/src/{player,play,collide,input_script(new),scene,gpu,main}.rs`, `formats/src/collision.rs`
- **Done:** `PlayerState` state machine + `wilbur.mdb` clips (`Ground`, `Air`, `LedgeHang`, `LedgeShimmy`, `LedgePullup`, `Climb{Low,Medium,High}`, `Ladder`, `Sidle`, `PushPull`, `Landing`); headless `--input` & `--trace-player`; `--collision-tags` (`T` toggle); synthetic unit tests for every move.
- **Review fixes (K11, Claude):** ledge grabs and climbs only on `climbable` (SurfType 7) walls, a **hypothesis** (`--grab-anywhere` turns it off), which stopped Wilbur escaping `a1_sciencefair` over its boundary wall; shimmy holds `LEDGEHANG` (no shimmy clip exists); thin ladders (the sciencefair gate) are climbed over when there is floor beyond, and a ladder jump-off only moves straight back; sidling ignores forward/jump and only steps off onto floor; landings after small and running drops no longer stop him (only `FallRecover` does); pushables move: their model, their collision (moving triangles in `CollisionWorld`; props without any collision get their node's bounding box, guessed), they stop at walls and can't be grabbed through walls; sidle zones and pushables survive the scripts' collision rebuilds.
- **Verified in real levels (headless traces):** `a1_egypt` climbable ledge near `R1_PressurePlate_2` (ClimbLow onto the step, then LedgeHang → LedgePullup onto the 2.06 m dais; screenshot checked); `a2_oldtown` ClimbMedium; `a1_subbasement` PP_Vase9 pushed/pulled 1.77 m from `Blip2` (screenshot shows the vase moved), `a1_subbasement2` SodaPack1 pushed 2.0 m; `a1_robinson` `SIDLE_ENT2` sidle; sciencefair gate climb; walk-and-jump sweep over 5 levels × 8 headings with no fall out of a level that the level itself doesn't have.
- **Open:** ladders that are objects (`Ladder1_*`, `FireEscape_Ladder*`) aren't climbable yet unless the level has a `ladder…` path (S1 added those; 16 in 9 levels); the only `ladder`-tagged surfaces are the sciencefair gate and fence strips; is `climbable` really the ledge marker; constants marked `// guessed` in `player.rs`; in-window feel.

### E9b: Wilbur's combat & gadgets (charge ball, Havoc gloves, hits, health)
- **Status:** done (Antigravity + Claude K11/K12, branch ai/E9b-gadgets-combat; owner window-tested 2026-12-04) · **Size:** L · **Depends:** F16, E9a
- **Touches:** `crates/mtr-formats/src/varlib.rs`, `crates/mtr-vm/src/{game_state,natives,world_host,lib}.rs`, `crates/mtr-viewer/src/{combat,player,scripts,input_script,main}.rs`, `crates/mtr-tool/src/varlib.rs`
- **Done:** `weapons.lib` (`VLIB`, F16) decoded; Charge Glove (`cb1` / charged `cb2` bounce, `J`), Havoc Glove clap (`hg`, weapon7 → proj6: 1.6 m AoE, damage 0.01, hitReaction 1000, i.e. a knock-back; havoc2's slow 1000-damage shot proj74 is not modelled, `J`), Disassembler (`disa` 2.0 m `"Disassemble"`, `J`), Scanner (`scan`), gadget cycling (`K`), target lock (`Tab`), forward-cone aim assist, wall occlusion, reactive actor filtering; `MunitionImpactActor` + `GetMunitionImpact*` + `GetHitReactParameters` + `DisassemblerFX*` stubs; Wilbur hit reactions (`REACT_HIT`/`REACT_HITBACK`/`REACT_SHOCK`/`REACT_DIE`), `SetInvulnerable` / `DamageRadius` i-frame guard, and target health deduction + `ManDown`. Verified (headless, `--at <node>` spawns Wilbur *on* the node, so those shots are point-blank): `a1_sciencefair` `CHARGEBALL_TRIG` (a ceiling light 3.5 m up) also hit from 2.9–3.5 m on three approach headings, aim assist pitching up (script plays `cb_target_on`); `a1_subbasement`: walking away from `CB_Trigger8` hits `Cambot1` (script plays `camerabot_hit`/`hurt`), and `DIS_Box7` sits in front of `CB_Trigger8` and takes the shot until it is disassembled (3 pickups); `a1_robinson` `DiningChair11` disassembled point-blank (6 pickups); `a2_prometheus` lava kills twice in a 4.5 s walk, same as main. `a2_oldtown` `CB_Target` only point-blank: it sits on `PowerBox1` ~22 m above where Wilbur lands; the real vantage point is not found. **Review fixes (K11, Claude):** havoc damage taken from the clap's own projectile; `SetInvulnerable` pops 5 (actor first, per `wilbur.sx` / `a3_industries.sx` call sites) and applies to that actor; `GetHitReactParameters` pops 0 and pushes 6 (`wilbur.sx` stores them as angle, speed, velocity xyz, sender; angle/speed values are guesses); impact records capped at 64. **K12 (Claude, after the owner's window test):** dead and taken-apart actors stopped being targets: `ParmSetInt`/`ParmSetFloat` take (actor, key, value) like `ParmSetString` (117/15 call sites; `ParmSetInt` read the actor as the key since c8cf03d), `SetPropertyBool` added (DisassemblerTarget.sx `IsDisassembling`), and hit targets drop actors with `propTargetable` false or `IsDisassembling` set. Checked headless: Cambot1 stops taking hits after `camerabot_death`; with DIS_Box7 disassembled the next charge ball reaches `CB_Trigger8` (`cb_target_off`); a second disassemble passes a broken desk to the one behind it. Owner's window test (2026-12-04): charge hits on NPCs, CB_Trigger8, Cambot1 (hurt → death, turret alarm), charged shot (50 dmg), disassembled desks/boxes with pickups collected, lava kills 4/4.
- **Open:** target-relative strafe/dodge animation clips (`TARGET_*` / `TargetDodge*`), Charge-Ball minigame (`ChargeBall.sx`), hamster ball, transporter cannon, monorail, digDug/mini-hamster variants, aim assist ignores `propTargetablePriority` (a near desk beats the sciencefair light even with `Tab`), `ManDown` on any actor whose default 100 HP runs out is a guess, `rateOfFire` read as a cooldown in seconds is a guess, in-window feel, and `// guessed` hitbox/timing constants in `combat.rs` / `player.rs`.

### E10: Menus and HUD
- **Status:** blocked · **Depends:** F12, F14

### E11: Cutscene player
- **Status:** needs owner check (implemented in E20: `CutscenePlayer`, `--cut`, `PlayCutScene`/`IsCutScenePlaying`, `0x0100` character posing, `common.hog` sounds, `Enter` skip; needs in-window check; Bink FMVs remain F13) · **Depends:** F11, F13 (only for Bink movies)
- **Goal:** play a `.cut` from `PlayCutScene`: camera from its curves/lens, characters from the
  cut's own animations, sounds and script messages at their times; check the camera curve
  channels (guessed 1–3 position, 4–6 rotation, 30 field of view) by eye.

### E12: macOS app packaging
- **Status:** open · **Size:** M
- **Touches:** new `packaging/`, small change to viewer start-up
- **Goal:** a `.app` bundle that asks for the game folder on first launch and remembers it.
  Never bundle game files.

### E13: Script VM
- **Status:** VM done; level wiring partial (scripts picked by file name, effects only logged; see E14) · **Size:** XL · **Depends:** F2
- **Touches:** new `crates/mtr-vm/`, `crates/mtr-tool/src/vm.rs`, `crates/mtr-viewer/src/scripts.rs`, `docs/vm.md`
- **Goal:** cooperative stack-based VM executing `.sx` (`SLNG`) scripts (`0x00..0x32` opcodes,
  `wait`/`yield` coroutines, `0x4C` variable slots, `SendMessageToAll`/`RouteMessageToFunction`
  dispatch, `WorldHost` real implementations for core natives). All 247 `.sx` scripts run
  600 frames with 0 faults (`235,106` real / `39,786` stub / `147,492` unknown native calls),
  and `mtr-viewer --scripts` steps level + cast scripts alongside rendering.

### E14: Live VM effects in the viewer
- **Status:** partial: `.AP` scripts, triggers and level transitions work; visible effects limited to cast members (doors/platforms are baked level geometry, see Still open in docs/vm.md) · **Size:** M · **Depends:** E13
- **Touches:** `crates/mtr-viewer/src/scripts.rs`, `cast.rs`, `scene.rs`, `main.rs`
- **Goal:** connect `<level>.AP` scripts, triggers (`0x60` AABBs), `SwitchLevel` transitions,
  and `WorldHost` actions (`StartMotion`, `ActorHide`, `MoveTo*`) to `CastMember`s in `--scripts`.

### E15: `.var` script parameters & remaining native coverage
- **Status:** partial (`.AP` parameters + 30+ core natives done -> 89.1% "real" across 27 levels, ~4 points of which are fixed-value placeholders; `.var` preloading & AI/nav natives open) · **Size:** M · **Depends:** E13
- **Touches:** `crates/mtr-vm/src/world_host.rs`, `crates/mtr-vm/src/natives.rs`
- **Goal:** preload `WorldHost::params` from `.var` / `0x209` actor properties for `ParmGet*`
  and implement the remaining high-frequency AI/navigation natives (`Ains*`, `UseNavMesh_*`).

### E16: Visible world (per-object geometry, health, checkpoints)
- **Status:** mostly done (Antigravity, branch ai/E16-visible-world). Review: G1–G3, G5, G7 verified; G4 only logs object animations; G6's `L` gating didn't cover the A2_robinson case and its science fair explanation was wrong; death planes went by node name and `DamageRadius`/`SetupCheckpoint` read arguments one slot early. All fixed in E17. · **Size:** XL · **Depends:** E14
- **Touches:** `crates/mtr-viewer/src/{scene,gpu,collide,play,player,scripts,main}.rs`, `crates/mtr-vm/src/{world_host,natives}.rs`
- **Goal:** split level geometry and prop collision per `0x60` scene node so `ActorHide`, `MoveTo*`,
  and `Rotate*` visibly hide/move/rotate doors, barriers, and platforms; check object animations;
  add Wilbur health, damage, death planes, and checkpoints; fix ScienceFair flicker and gate `L`
  on enabled warp triggers; reclassify fixed-value natives honestly and colour-code trigger volumes in `C`.

### E17: `.AP` command blocks, script states, opcode fixes
- **Status:** done (Claude, branch ai/E17-script-gating) · **Size:** L · **Depends:** E16
- **Touches:** `crates/mtr-vm/src/{commands,lib,world_host}.rs`, `crates/mtr-formats/src/sx_ops.rs`, `crates/mtr-viewer/src/{scripts,main}.rs`, `crates/mtr-tool/src/vm.rs`
- **Done:** `ProcessCommand` + `.AP` command blocks (`sendMsg`, visibility, `kill`, delays), interactables, `initialcmd`; message-driven warp gating for `L` (Shift+L forces, I interacts); script state switching by returned function name; opcode fixes `0x0D`/`0x0E` (swapped), `0x1C` (not a negation), `0x0A` (`swap`); `DamageRadius`/`SetupCheckpoint` argument order. See docs/vm.md.

### E18: Living world: level-file commands, object animations, game sound, camera paths
- **Status:** done (Antigravity, branch ai/E18-living-world) · **Size:** XL · **Depends:** E17
- **Touches:** `crates/mtr-vm/src/{commands,world_host}.rs`, `crates/mtr-formats/src/{sound,campath}.rs`, `crates/mtr-tool/src/*`, `crates/mtr-viewer/src/{scripts,scene,gpu,collide,pickups,music,sfx,cast,main}.rs`
- **Goal:** Phase A: `.AP` command blocks (`constVel`/`constRot`/`moveRel`/`slaveTo`, `collisionOn`/`Off`, `visibilityInstance`, `actorActivate`/`Deactivate`, `overrideOBB`, `setSurfaceType`, `eventN`/`commandN`/`deathcmd`/`expcmd`/`eopcmd`/`trigcmd`/`activateCmd`/`allReceivedCmd`, `spawnPickups`, music triggers & teleporters); Phase B: prop `.mdb` playback & animated doors/levers with collision updates; Phase C: `.dba` sound banks, `SfxPlay`/`.say`/`soundocc.txt`, `0x600`/`0x601` ambient emitters; Phase D: camera paths `0x203`/`0x210` & docs/verification.
- **Progress:** K1–K12 done (all 4 phases complete: `.AP` commands, prop `.mdb` animations & door collision, `.dba`/`.say`/`0x600`/`0x601` sound, `0x203`/`0x210` camera paths, docs & full verification)

### E19: Game camera
- **Status:** done (Antigravity, branch ai/E19-game-camera) · **Size:** XL · **Depends:** E18
- **Touches:** `crates/mtr-viewer/src/{gamecam(new),main,scripts,gpu}.rs`, `crates/mtr-vm/src/world_host.rs`, `crates/mtr-formats/src/{campath,sound}.rs`, `crates/mtr-tool/src/{camera(new),campath,sound}.rs`, `docs/*`
- **Goal:** Replace the viewer's simple chase camera with the game's camera driven by camera volumes, camera paths (`0x203`/`0x210`), named camera actors, and camera/path natives; fix E18 review loose ends (`.dba` via `Dbl::parse`, magnifier model & empty sound name checks, house-style docs).
- **Progress:** K1–K12 done (all 4 phases complete: E18 loose ends fixed, `mtr camera survey`, `0x210` B-spline basis verified, `Path_*`/`PathFollower_*` natives, `GameCamera` follow/volumes/path/scripted/queries/shake/controls/`--cam`, docs & final verification)
- **K13 (Claude, review fixes):** `0x210` periodic flag decoded (43 closed paths had been evaluated with "degree 35"); exact `0x203`↔`0x210` check replaces the basis-comparison table; `PathFollower` loops on closed paths; `pathfollowercam.sx` cameras now start only on `ActorActivatePathFollowerCam`, stationary ones at their own node and path ones on their `path_name` curve (before, every `SetPathCam*` call put the camera on the level's first path); camera shake now applies on every camera mode, not just follow; screenshot mode applies camera events without `--walk`.

### E20: Cutscene player + Prometheus arena camera
- **Status:** done (Antigravity, branch ai/E20-cutscene-player; needs owner in-window check) · **Size:** XL · **Depends:** E19, F11
- **Touches:** `crates/mtr-viewer/src/{cutscene(new),main,scripts,gamecam,cast,sfx,scene}.rs`, `crates/mtr-tool/src/cut.rs`, `crates/mtr-vm/src/world_host.rs`, `docs/*`
- **Goal:** `PlayCutScene("cutscene\\xxx.cut")` plays `.cut` cutscenes in `mtr-viewer` (camera curves, character `0x0100` animations at tracked positions, sounds and script messages at their times, restoring the game when done), plus fix the `a2_prometheus` General arena camera.
- **Progress:** K1–K12 done (all 5 phases complete: cutscene survey, curve channels/rotations/FOV, `CutscenePlayer` + `--cut` + `0x0100` posing + `common.hog` sounds + VM `PlayCutScene`/`IsCutScenePlaying`, bulk check 47/47 + 6 renders, `a2_prometheus` `General` arena camera fix, docs).
- **K14 (Claude, review fixes):** back-face culling on render-group flag `0x08` (the Lazlo cutscene showed only a wall without it; mirrored nodes get reversed triangles); bones matched by `anim::bone_key` (lower-case, first 15 characters: clip bones found in their skeleton 24.7 % → 88.2 % by the right measure); `mtr cut check` finds the game root itself and reports clip-bone coverage; K2 rotation order and quaternion scale, and K10's General-camera rule, now marked as guesses with their evidence; 2 new clippy warnings fixed.

### E21: Particle systems, format (F6) + rendering (E3)
- **Status:** done (Antigravity, branch ai/E21-particles; needs owner in-window check) · **Size:** XL · **Depends:** F6, E3
- **Touches:** `crates/mtr-formats/src/particle.rs` (new), `crates/mtr-tool/src/particle.rs` (new), `crates/mtr-viewer/src/{particles(new),gpu,main,scripts,cutscene}.rs`, `crates/mtr-vm/src/{natives,world_host}.rs`, `docs/*`
- **Goal:** Decode `data_dx/particles/*.dbl` (`0x64`–`0x6D`, `0x84`–`0x8C`), document field semantics and level placement, and render instanced billboard particles in `mtr-viewer` (level emitters, VM script natives, cutscene `ParticleEmitter` tracks).
- **Done:** K1–K12 complete: 39/39 particle `.dbl`s (2,502,432/2,502,432 bytes, 0 problems), 387/387 level positions & 378/387 definitions resolved, instanced billboard pass + `--no-particles` (byte-identical baseline `bec58ff99ad4898d97098f807b18e5d0`), `Particle*` VM natives, cutscene `ParticleEmitter` show/hide, 16/16 `scan-all.sh` passes, 0 new clippy warnings.
- **K13 (Claude, review fixes):** level emitters with `ai/initialState = Off` (169 / 395 `.AP` emitter sections) now start off; the old `active=false` check matched no section. In `--scripts`, `ParticleEmitterCreateFromActor` binds to the existing level emitter instead of spawning a duplicate. Cutscene `ParticleEmitter` show events reuse their emitter instead of adding one per show. `Curve4` keeps its three unknown fields (`head`, `extra`, `tail`). K3 claims downgraded from ✅ to 🔍 where the falsification test couldn't fail (spread has 616 values above 2π; lifetime/size scales are guesses; colour order is untested). With `initialState` respected, the K10 shots at `a2_magma` `FX_Sparks3` and `a1_subbasement_boss` `ParticleEffect1` (both `Off` in their `.AP`) now match their `--no-particles` twins. So does every boss arena shot (`a1_subbasement_boss`, `a2_lizzy_boss`, `a2_prometheus`): boss effects come only from scripts during the fight, and no screenshot shows them yet.

### E22: Game state & progression (F15)
- **Status:** done (Antigravity, branch ai/E22-game-state; K7 review fixes by Claude) · **Size:** L · **Depends:** F15, E18
- **Touches:** `crates/mtr-formats/src/{tables(new),sx,sx_ops}.rs`, `crates/mtr-tool/src/tables.rs` (new), `crates/mtr-vm/src/{game_state(new),lib,natives,world_host}.rs`, `crates/mtr-viewer/src/{main,scripts}.rs`, `scripts/scan-all.sh`, `docs/*`
- **Goal:** Add a persistent cross-level `GameState` layer, decode F15 data tables, wire inventory/mission/persistent/collectible VM natives and `.AP` commands (`startActive=False`, `addInventory`), and verify `a1_robinson` hub teleporter gating end-to-end.
- **Done:** K1–K6 complete: all K1 tables parsed with 0 problems; `GameState` preserved across level transitions; progression natives + `0x002A` (`switch`) + `SendMessageToActor` order fix + `atoi`; `teleporter_Wilbur` grants `TP_wroom` and teleports to `Context_DiningRoom` (`[-23.99, 0.81, -30.87]`), while `Context_Yard` stays locked; `--give`/`--set-global`/`--mission-complete`/`--dest`/`F7` debug tooling; 17/17 `scan-all.sh` clean, byte-identical baseline screenshot (`bec58ff99ad4898d97098f807b18e5d0`).
- **K7 (Claude, review fixes):** three native signatures that left a value on the stack fixed (`ActorCheckPersistentDeath`, `GetNearestActorByMissionName`, and E21's `ParticleEmitterSetOrientation`); all 840 now match their import deltas. Mission natives downgraded to logged stubs (they take no arguments; the old version invented mission names). `GetNearestActorByMissionName` implemented from `ai/missionName`. Switch checked on all 365 sites and covered by a unit test; opcode renamed `switch` in the disassembler, and the `sx` scan no longer counts its operand as a variable. New clippy warning fixed (back to 19); unrelated `look.rs` reformat reverted. Trigger "torso point" and screenshot warm-up kept and documented: K5 fails without either. `--give item=count` now works as documented.
- **Open:** what unlocks locked hub destinations and `teleporter_dinning`; what reads the `TP_*` items; real mission/task logic (`pd:` flags vs `mission.hog` tasks).

### E23: World interaction fixes (state re-entry, swinging doors)
- **Status:** done (Claude, branch ai/E23-world-interaction; needs owner in-window check) · **Size:** M
- **Touches:** `crates/mtr-vm/src/{lib,natives,world_host}.rs`, `crates/mtr-viewer/src/{main,scripts}.rs`, `docs/*`
- **State re-entry:** compiled scripts leave a state with a plain `jmp` into another function (`damagetrigger.sx`: `GoDamage` ends `jmp Idle`). The VM kept the old state name, so a handler returning `"GoDamage"` again counted as "already there" and was dropped: Prometheus lava killed only once. A `jmp` from the main thread's base frame into another function now relabels the frame. Checked: unit test (fails without the fix), and the real `damagetrigger.sx` run in the VM with three `ActorEntered`: `Kill` 1/1/1 before, 1/2/3 after.
- **Swinging doors** (`swingingDoor.sx`; 48 doors: 10 each in a1/a2/a3_robinson, 18 in a1_sciencefair): new natives `RotateToYVel(actor, yaw, rad/s)`, `ActorGetRotationY`, `AngleDelta`, `NormalAngle`, `Sign`. Placed objects now start with their node's yaw (`ActorState::base_yaw`); cast characters are left at 0. Swinging doors get collision that turns with the door. Use (I) → `.AP` `interactcmd` → Wilbur's `Handle_UseSwingingDoor` → door; locked pairs open on their message (`cannonroom_go`, `musicroom_go`). Checked headless on `a1_robinson` `Door_gen29`/`30`: both turn 90° in 2 s (`openAngle=90`, `duration=2`), and the collision view shows the slab across the doorway closed and turned clear after Use. `--interact` now steps 2.5 s so the swing finishes.
- **Open / owner check:** whether a door swings *away* from Wilbur (the side test uses his position; headless tests put him on the hinge); door push animation on Wilbur; door sounds (`rotationStartSoundName`).

### E24: Enemy AI, pathfinding & navmesh (`Aip*`, `UseNavMesh_*`)
- **Status:** done (Antigravity, branch ai/E24-enemy-ai; needs owner in-window check) · **Size:** L · **Depends:** E9b
- **Touches:** `crates/mtr-formats/src/{navmesh(new),varlib,lib}.rs`, `crates/mtr-tool/src/{ai(new),navmesh(new),main}.rs`, `crates/mtr-vm/src/{nav(new),lib,natives,world_host}.rs`, `crates/mtr-viewer/src/{cast,combat,main,scripts}.rs`, `scripts/scan-all.sh`, `docs/*`
- **Done:** `mtr ai survey` & `0x0284` navmesh decoder (`18` files, `138` chunks, `10,099` tris, `0` problems); `NavWorld` A* steering; `Aip*` perception + `CollisionWorld` eye-level LOS; `UseNavMesh_*`/`Ainm*`/`Aib*`/`MoveForward` + terrain collision; `weapons.lib` (`AiWeaponSpec`) + `Aiw*`/`Aie*` enemy projectiles & AoE hitting Wilbur; `Spawner*`/`ActorCreateFromParameters*` + `take_new_cast` per-handle model loading + `ActorMarkForDeath*`; `AttachComponent("PathFollower")` + `AnimFrame` (30 fps); `AimSetAiSpyText` + `--ai-trace`. Verified headless: `a2_oldtown` `antsmall.sx` spawns, completes `Intropathing`, spots Wilbur, charges on street (`y=0.01`), enters `Sidespin`, takes 4 ChargeBall hits and dies (`dead=true`); `a2_magma` `hoplight.sx` spawns, spots Wilbur, chases on floor, enters `melee attack` and deals 25 dmg/hit to Wilbur; `a1_subbasement` `sentry.sx` spawns on `LO_WalkinTrigger24` and transitions `deactivated -> stationary` (LOS blocked by `SentryGlssCntr` tube). `21/21` `scan-all.sh` ok (`vm`: `247/247` clean, `unknown` across levels `191,522 -> 122,437`), `181` tests pass, `19` clippy warnings, baseline MD5 `bec58ff99ad4898d97098f807b18e5d0`.
- **Review fixes (K10, Claude):**
  - Op `0x18` is `abs` (was `i2f`); `AngleDelta(from, to)` = `wrap(to - from)`.
  - The ant's charge no longer loops on contact (edge-triggered contact); it now lands its
    `antsidespin` hits.
  - The hoplight's melee now lands. Three causes:
    - Actions now last their clip's length, taken from the motion that the `anim1` script's
      per-action function starts (`sx_ops::action_start_motions`). Before, every swing ended
      after 0.5 s and reset `meleeClock` before the swing fired.
    - `MoveToPoint`'s 4th argument is a speed.
    - `AibSetDeactive(0)` turns the body toward the target, at the rate set by
      `SetGroundMaxTurnSpeed`.
  - `MotionEnded` / `ActionInProgress` / `EndAction` / `EndGroupActions` are real.
  - `AieKillVelocitySound` pops 0.
  - Wilbur gets 1 s of invulnerability after an AI hit (guess).
  - The remaining guesses are labelled in code and in docs/vm.md.
  - **Checked headless:**
    - a2_oldtown ant: hits Wilbur 3× (80/60/40) while he moves, and dies after 4 charge hits.
    - a2_magma hoplight: `hopswing` hits for 20 when Wilbur walks in (`W:0-4`, `W:0-6`); cannon
      hits when he stays back. The K9 note "melee 25 dmg/hit" was the cannon.
  - **Regression checks:**
    - Player traces are byte-identical to main on 5 levels; lava kills and the sciencefair
      charge hit are unchanged.
    - Baseline MD5 is unchanged.
    - Clippy per file is identical to main.
    - Scans differ only in `sx` (the `abs` label) and `vm` (0 faults).
    - Native stack deltas: 0 mismatches.
- **Open / owner check:**
  - Interactive window playtest of enemy chase and combat.
  - Running the anim scripts themselves (follow-up card: root motion, `SG_StartMotion` helpers
    with variable motions, sounds and effects keyed to frames).
  - `StartMotion` flags (branch `ai/R5-motion-flags`): the viewer loops on bit 6 (not on the
    clip name) and blends out on bit 2. `MotionEnded(layer)` is per channel and strict, from
    the recovered update `0xf9a640`. Still open: channels in
    the renderer, start frames, and bit 18.
  - ~~Actor-actor collision~~: done in E25.
  - `sentry.sx` outside `SentryGlssCntr` (`LO_Spawners_go` / `LO_Sentryspawner2`).
  - End-to-end runs of `bug.sx`, `spike.sx`, `robotscrewball.sx`, `zumzat.sx`.

### E25: Solid enemies (actor-actor collision)
- **Status:** done (Claude, branch ai/E25-actor-collision; needs owner in-window check) · **Size:** S · **Depends:** E24
- **Touches:** `crates/mtr-vm/src/world_host.rs`, `crates/mtr-viewer/src/{scripts,main}.rs`, `docs/*`
- **Done:**
  - Actors whose script drives an AI body (`Aib*` or `AicSetTerrainCollisions`) are solid
    upright cylinders, while alive, visible and with terrain collision on. That covers ant,
    army ant, hoplight, sentry, bug, zumzat, bowlerhat, genericbot and GenericAI.
    `Aicbt*` charge-ball target helpers don't count.
  - Bodies push each other apart.
  - An enemy is pushed out of Wilbur, and Wilbur is pushed out of enemies after each player
    step, without being pushed into walls.
  - Body radius 0.45 m (the existing wall radius), Wilbur 0.3 m (`player::RADIUS`), and the
    1.5 m height band are guesses. The game data has no character body size; `.AP`
    `ai/nCollisionOff` is only set on movers and props.
- **Checked headless:**
  - a2_oldtown ant: closest approach to Wilbur 0.75 m. Before: 0.16 m standing still and
    0.17 m walking into it.
  - The ant still lands its hits (1 standing, 3 moving) and dies to 4 charge hits.
  - a2_magma hoplights still land their melee and cannon hits.
  - Regression checks: player traces byte-identical to main on 5 levels, baseline MD5
    unchanged, scans equal to main, clippy per file equal to main, 188 tests.
- **Open:** real body sizes (per model?); NPCs without `Aib*` (human.sx, encounterNPC*) are
  not solid; no push-back/knock-back feel.

### E26: Path followers walk on `path_name`, lean by `orien_path`
- **Status:** open (found 2026-12-05 in the owner's window test; owner: do later) · **Size:** S (step 1) + M (step 2) · **Depends:** E24
- **Touches:** `crates/mtr-vm/src/world_host.rs` (`AttachComponent` PathFollower setup, path
  follower update), maybe `crates/mtr-viewer/src/scripts.rs` / renderer for pitch and roll
- **Symptom:** the a2_oldtown gate ant (`antsmall.sx`) appears in the air, walks along about
  1.2 m above its path, hangs there at the end, and drops to the street when it charges.
- **Cause:** our `AttachComponent("PathFollower")` prefers `.AP` `orien_path` over
  `path_name`, so the actor walks on the orientation path.
- **Evidence:** every actor with `orien_path` also has `path_name` (40 of 40 in all `.AP`
  files). Each pair has the same point count and lies at a small offset that points to the
  actor's head:
  - straight up 1.19 m: a2_oldtown gate and roof (`path_grunt_*` / `pathorient_grunt_*`),
    and chargeball (`AntPath*_curve` / `AntPath*_orient`, 1.05 m);
  - sideways about 0.4 m: a2_altfuture `GP_WallPath*`, ants walking on a wall;
  - turning from tilted to upright: a2_altfuture_warehouse(2) `GruntAntPath*` /
    `WH2_AntPath*`, ants coming down onto the floor.
- **Step 1:** follow `path_name`; keep `orien_path` only for orientation. At the gate the ant
  then walks at y = 0.44. The street there is at 0.01; whether 0.44 is a curb or the gate's
  base isn't checked.
- **Step 2:** orient the body: up = normalise(orient point − path point) at the same
  distance along the path, forward = path tangent. Needs full pitch and roll for actors
  (today only yaw is used for enemies). Then the altfuture ants can walk on walls.
- **Check:** gate ant trace: y follows `path_grunt_gate`, no 1.6 m drop; a2_altfuture wall ants
  in a screenshot; scans, traces and enemy runs as usual.

### S1: Story mode, level 1: `a1_egypt` playable start to exit
- **Status:** in progress (Claude, branch ai/S1-egypt-playable) · **Size:** L · **Depends:** E9a, E18, F17
- **Touches:** `crates/mtr-viewer/src/{scripts,player,driven,main,input_script,collide,play}.rs`,
  `crates/mtr-vm/src/{world_host,natives}.rs`
- **Done:** standing on `ActorOn`/`ActorOff` objects (pressure plates) sends those messages and makes
  them solid; Wilbur's feet bridge small gaps (the plate sits 7 cm inside its pit); the play world
  is rebuilt once play starts, so props made solid at load count from the first frame; the
  headless `--input` loop syncs scripts every frame like the window; the collision overlay mesh is
  only rebuilt while shown (a moving door cost ~25 ms a frame); driven animation (F17).
  Verified headless: plate → `Door4` rises; running (Shift) gets through before it closes; the
  Room 1 walk-in triggers start `Fall1`, `Fall1B`, `fall4`, `fall5`, `fall9`; a pillar falls by eye.
  Animated pieces are solid (Room 1's breakable tiles have no level collision under them;
  without this, walking on them dropped Wilbur into `Death_Area1`, found in the owner's window
  test); a chunk that falls takes Wilbur with it. Collision layers (`0x280` slots switched by
  `collisiontoggle.sx`): the rotunda's layer 2 starts off, which frees the way from the stairs to
  `CP1b` (owner's test was walled in). Headless autopilot `--goto "x,z;..."` (jumps when stuck):
  `--at Trigger_Set2 --goto "20,-12;30,-12;38,-12;40.5,-5.5;46,-5.5"` reaches `CP1b` and x 45.
  Owner's window run then went through Room 3 to `CutsceneTrigger2`. A `sendMsg PlayCutScene`
  command (no script handles it; 5 in the install) now plays the `.cut` in its `data`
  (`egy001.cut`), and when a cutscene ends Wilbur is put where its `MainCharacter` track ends: for
  `egy001` that is exactly `CP1b_Start` (182.58, 1.33, -129.84) in the sand room, 70 m from the
  hole he falls through. Room 3's floor collapses as you go (`Trigger_Set14` drops the `Fall14`
  pieces): the gap at x 70.5–71.5 and another at x 77 need a jump; running straight in falls to
  `Death_Area1` and restarts at `CP1` (the next checkpoint, `CP1b_Start`, is in the sand room).
  Checked headless: `--at R1_PressurePlate_1 --goto "55.6,-9,3;80,-8.5" --run --input Space@5.75`
  clears the first gap (`x,z,wait` waypoints wait on the plate while `Door2` opens).
  Ladders are `0x203` paths named `ladder…` (see `docs/formats.md`), so the sand room's
  `Ladder_room2` now climbs to the `CP2_Start` ledge: `--at CP1b_Start --goto
  "161.8,-126.3;161.2,-128.2;160.8,-129.0;159.3,-129.9,3" --walk 16 --screenshot …` climbs y 1.3 →
  6.5, steps onto the ledge and enters `CP2_Start` (screenshot checked).
  Controls as in the game (owner): Wilbur always runs (no run button), and jump only acts where
  there is something to jump to. `wilbur.sx` `JumpTo` jumps at a target the engine picks (its
  scanner is in the packed exe): forward 5 m/s (3.5 under 1.75 m), timed to land on it,
  `JumpSmall`/`JumpBig`/`JumpLedge`; `biped.var` gravity -22 matches ours. The viewer's scanner
  (guessed): a gap starting within 1.5 m with floor past it (up to 4 m), a raised floor up to
  1 m, a climb, or a ledge to jump up and grab; else nothing. Room 3's gaps are real: the static
  floor has 1 m holes at x 70.5 and 76.5 under `Egypt_Room2_BrokenFloor7`, whose `Fall14` keys
  drop at 1.0–1.5 s, before Wilbur can get there; `R1_WalkinTrigger12` (x 69.7) sends
  `Tutorial jump`. Checked headless: holding Space from x 65 jumps exactly at both gaps and
  reaches x 99; Room 1's 0.75/0.85 m ledges are climbed (`ClimbLow`). A jump press counts for
  0.5 s (guessed buffer): the owner fell into the second gap (x 77) because the jump only fired
  in the last 1.5 m, 0.3 s at running speed; now one tap ~2–3 m early clears each of Room 3's
  three gaps (x 70.5, 77, 95).
  Edge guard (owner: invisible walls stop you at Room 3's gaps; nothing in `0x280`, `0x281` is
  a spatial tree, no script or `biped.var` setting, so it is engine code): Wilbur won't walk
  where there is no floor within the level's `scene.var` `fallToDeathDistance` (8 m in most
  levels) and none 0.6 m on; he slides along the edge. Checked: without Space he stops at
  x 69.97 by the first gap.
  Rest of the route, checked headless in two runs (`--at CP2_Start`, then
  `--at R3_WalkinTrigger5`, with `--goto` waypoints):
  - Sand room: three jumps up the ledges, both sidle ledges (`SidleSteps1`/`2`), the crumbling
    path (`Set68`–`78`), then the rope bridge. Sidle boxes sit only at each end of a ledge; between
    them he keeps sidling while the floor is a narrow ledge, and the step hugs the wall (the
    ledges are ~0.5 m wide and curve). The bridge's middle has no planks or collision: a 6 m
    gap that `R3_WalkinTrigger3` marks `Tutorial bigjump`, so the jump scanner now reaches 7 m
    (guessed). Behind him `COLL_trig_sandBridge` drops layer 30, the bridge end.
  - Room 4: `R1_PressurePlate_3` opens `Door5`; pushing `PUSHPULL_STATUE` 4.6 m west puts it on
    `R4_PressurePlate_1`, which now counts pushed props as well as Wilbur, so `R4_Door1` stays
    open.
  - Room 5: `R5_WalkinTrigger2` runs `placeActorAtTarget R5_port1` (new: no level gives it a
    target, every destination is a player port, so it places the player). `R5_WalkinTrigger3`
    sends `R5_DeathTrigger1` after him (+65 m in 12 s); running he stays ahead and reaches
    `R5_LevelSwitch`, `SwitchLevel("A1_Robinson")`.
  Camera cutscenes (owner: Room 5 is a chase from a rolling stone head): `pathfollowercam.sx`
  cameras with `ai/isCutscene=True` now hold Wilbur still, and when the shot ends the camera is
  sent `EndPathFollowerCam`, so its `ai/stopMsg` goes out. That chains the sand-room intro
  (`R3_Camera1` -> `R3_Camera2_go`: the second shot, `Sand_Ladder` tips, layer 31 off) and
  Room 5 (`R5_Camera1` -> `Go_Controller_Set43`: the `Head` rolls, `Fall43` over 23 s, and
  `R5_WalkinTrigger3` turns on). That trigger fires for Wilbur already inside it only through
  `walkintrigger.sx` `HandleD_Activate`, which needed the `ActorValid` native (exe handler
  0x5be110, 1 arg, returns int; 49 calls in 21 scripts, was unknown and returned 0). Checked
  headless: the chase runs, `R5_DeathTrigger1` follows, Wilbur outruns it; a shot looking back
  shows the stone ball rolling behind him. `R3_Cam1target1`/`R3_Cam2target1` don't exist in the
  level, so those shots look at Wilbur (guessed). vm scan: 0 faults; with `ActorValid`
  a1_sciencefair runs 5 more messages.
  Checkpoints: the level's `checkpointStart` `.AP` commands now set the respawn point (before,
  every death went back to the level start). `CP2_Start` gives an exact spot by the ladder top;
  the others use where Wilbur is, or a named point.
  Headless runs no longer pile up GPU writes: moving pieces rewrote their vertex buffers every
  frame with nothing submitted until the shot (~30 MB per simulated second; long runs ran the
  owner's laptop out of memory). The loop now flushes once a second: peak 0.9–1.0 GB.
- **Open:** the jump scanner's ranges are guesses (7 m for the bridge); the `Tutorial`
  messages show no hint yet. Holding Space on `R1_PressurePlate_1` makes a small jump (it did
  before the 7 m change too). Walk-in triggers marked `pushpull_included` still test only
  Wilbur. Camera cutscenes can't be skipped yet (`ai/abortable`). Is the sand-room
  ledge edge a stop (like Room 3) or a fall into the sand? (asked the owner).
  `Room_02BrokFloor6`/`15`/`16` (never animated, no collision under them) in Room 1's north-west corner still drop Wilbur.
  `Sand_Ladder` tips over (`event1` on `R3_Camera2_go`, which also drops layer 31) but nothing in
  the `.AP` sends that message, and its ladder path stays climbable.
- **Next:** owner play-test of the whole level in the window. Then the next story levels:
  `a1_robinson` → `a1_subbasement` → … → `a2_robinson`.

### S2: Story mode, level 2: `a1_robinson` hub & mission loop
- **Status:** in progress (Antigravity, branch `ai/S2-a1-robinson`, off `ai/S1-egypt-playable`) · **Size:** L · **Depends:** S1, E22, E9b
- **Touches:** `crates/mtr-formats/src/tables.rs`, `crates/mtr-vm/src/{game_state,lib,world_host}.rs`,
  `crates/mtr-viewer/src/{scripts,combat,cutscene,main}.rs`
- **Done:**
  - Data-driven Mission Manager (`mission.hog` `*.MISSION`, `inventoryInfo.sca`, and `transmogrifierInfo.sca` loaded into `GameState`): parses `requireditem`, `requireditemtocomplete`/`count`, `cutscene`/`endcutscene`, `talkto`/`inventoryupdate`, and blueprint resource costs (`metal`, `synth`, `org`, `itemN`).
  - Wired `StartMission`, `MissionTaskComplete`, `RestoreMissionStates`, `GetMissionState` (resolves actor `ai/missionName`), case-insensitive `pd:` persistent globals, and `ScriptWorld::call_actor_function` (`OnInteraction`).
  - Interact (`I`) now talks to active mission NPCs (`franny`, `unclelazlo`, `grandpabud`, `unclegaston`, etc.) and invokes scripted `OnInteraction` (so `Transmogrifier` runs `Transmogrofier.sx` -> `FrontEnd_StartScreen("WilburInventoryPg2")` and crafts owned blueprints when resources are met).
  - Collected pickups (`organic`, `metallic`, `synthetic`, gadgets) now update `GameState` inventory and re-evaluate missions.
  - Scanner (`weapon:scannerSweep`) now scans `propScannable` actors (`s:<propScannableName>` + `ScanToggler` `"scanned"` message) and locks onto the aim-assist-selected target so `garage_panel` (priority 1) isn't blocked by `door_lobby` (priority 0).
  - `cutscene::resolve_cut_path` resolves extensionless and mixed-case mission cutscene names (`fy_001` -> `fy_001.cut`, `lz_001.cut`, `fy_004.cut`, `gb_001.cut`).
  - Verified headless in `a1_robinson`: Mission 0 (`mainzero`) end-to-end — talk to Franny (`fy_001.cut` + `pd:repairdoorstart`), talk to Uncle Lazlo (`lz_001.cut` + `bprint:scanner`), gather 10/10/10 (`pd:gathered10`), craft `weapon:scannerSweep` at `Transmogrifier` (`pd:builtScanner` -> `pd:scandoor`), scan `garage_panel` (`s:SO_keypad` -> `pd:scandoor_finished` -> `pd:fetchscannercomplete` + `fy_004.cut`, screenshot checked by eye); talk to Grandpa Bud (`gb_001.cut` + `pd:grandpastart`); `Switch_Level_Trigger3` after `garagedoor_go` -> `SwitchLevel("A1_subbasement")`.
- **Review (Claude, K1):** E9b's open item "aim assist ignores propTargetablePriority" was
  real: `.AP` values are strings and `Value::as_i32` read them all as 0, so `garage_panel`
  (priority 1) lost to `door_lobby` from most angles. Fixed. Mission 0 re-run headless in
  segments (Franny → Lazlo → craft at the Transmogrifier, walked to from Lazlo's lab →
  scan from the side → `fy_004`; Grandpa Bud after). Lazlo and Grandpa Bud correctly refuse
  before their gates. Egypt routes give the same results as S1. Mission natives,
  `GetMissionState`'s 0/1/2 and the auto-craft stand-in are now marked ❓ (stubs in scans).
- **S3 play-test fix (Claude, 2026-12-22):** the owner was stuck after Lazlo gave the scanner
  blueprint. Two causes. Enter dropped the skipped part of a cutscene, including `lz_001.cut`'s
  `tubetrigger` that raises the storage tube; skipping now runs the remaining events without
  sound (`--input Enter@t` does it headless). In `a1_robinson_storage` the Disassembler sits on
  a stand (steps of 0.9, 1.4, 1.6 m) and the way back to the tube is a 2.3 m step, none
  `climbable`; Space now climbs any ledge but `nojump` (see `docs/exe-notes.md`). Checked
  headless in segments: talk → skip → tube → climb → collect → disassembling yields all three
  ingredients → tube back → Transmogrifier crafts `weapon:scannerSweep` (ingredients and
  Disassembler given with `--give` for the last leg). Three documented `a1_egypt` jump routes
  end where they did. 🔍 Not played in the window; Space may now reach ledges elsewhere that
  the game would not allow.
- **Open:**
  - (Done in S3) Mission 1 (`mainone`) full walkthrough across hub sub-levels: Grandpa's teeth (`mission:grandpasteeth` in Music Room), Uncle Art (`a1_robinsonhouse_ext` + 5 Zumzats), Aunt Billie (`a1_robinson_trainroom`), Uncle Lazlo (`bprint:housekey` + `skeleton_alloy`), Uncle Gaston's Cannon Room challenge (`pd:ccComplete` -> `YoureDoneDell` -> `garagedoor_go`).
  - Transmogrifier UI screen (`WilburInventoryPg2`) currently auto-crafts the highest-priority affordable owned blueprint until `F12`/`E10` UI screens land.
  - Owner in-window play-test of `a1_robinson`.

### S3: Story mode, Mission 1 in `a1_robinson` (`mainone`)
- **Status:** done, pending owner play-test and merge (Claude, branch `ai/S3-a1-mission-one`, off `ai/R5-mission-natives`) · **Size:** L · **Depends:** S2, R5
- **Touches:** `crates/mtr-vm/src/*`, `crates/mtr-formats/src/varlib.rs`,
  `crates/mtr-viewer/src/{scripts,main,combat,collide,pickups,cutscene,input_script,route}.rs`
- **Done:** every step of the mission completes headless, in segments that start from flags set by
  hand: Grandpa Bud → frog → Uncle Art → glove → zumzats → Billie's train puzzle → Lazlo →
  storage-room alloy → key → cannon room → Gaston's challenge → garage door →
  `SwitchLevel("A1_subbasement")`. What the exe does is in `docs/exe-notes.md` § S3.
  - Cannons: actors with only an `anim1` script now run it (43 in the install), so
    `MeatballCannon2.sx` fires. Speed, damage and model come from `weapons.lib` (10 m/s, 100,
    `meatball`); balls are drawn. One hit kills; talking to Gaston again restarts the course.
    A replay dodges to the end in 8.3 s; screenshot checked.
  - The house train now runs. Moving objects carry Wilbur only when he stands on them (before,
    anything within 3 m did, and the train swept him out of the level).
  - Rerun on the final build: Mission 0 steps, Egypt routes, storage tube and lift, house to glove.
  - Headless `--goto`: `@node` finds a route, `=node` turns to it, `!E` taps a key, `|` goes on in
    the next level.
- **Stand-ins ❓:** the hamster-ball ride and the ChargeBall match are skipped; help pages count as
  read at once.
- **Guesses 🔍:** enemy shots pass through the back of collision walls (the cannons stand behind
  one); the disassembler's probe goes on along the beam (11 m reach); a bone's position and
  direction are the actor's.
- **Open:**
  - Not played in the window, nor in one run from start to end.
  - `a1_subbasement` `LO_Elevator1`: the ride up works; riding down, Wilbur drops ahead of the lift
    and is taken up again (same before this branch).
  - From the tube by Franny the train room is listed as locked; the tube in the yard gets there.
  - Garage door: the level switch was seen, but not Gaston's exit message opening the door.
  - The charge glove appears again when already owned; `pd:storageroomcomplete` isn't checked.
  - `ActorPauseScripts`, pickup launch motion, climbable props.

### S4: Story mode, level 3: `a1_subbasement`
- **Status:** in progress (Claude, branch `ai/S4-a1-subbasement`, off `ai/S3-a1-mission-one`) · **Size:** L · **Depends:** S3
- **Touches:** `crates/mtr-viewer/src/{collide,scripts}.rs`, `crates/mtr-vm/src/world_host.rs`
- **Done:** objectives 1 and 2 of 4 complete headless in one run from the level start (given
  `disassembler1` and `chargeglove1`): take apart the box in front of `CB_Trigger1`, charge it,
  the clock runs, the receptionist wakes (`mainzerosubone`); past the flywheels (their collision
  goes off 8 s after the shot) and the scanner beams; the CamBot raises its alarm, the vault door
  shuts, the hand reader gives `mainzerosubtwo` (`pd:SBAlternateWay`).
- **Guesses 🔍:**
  - `damage1` triangles on collision layer 0 aren't solid (the two scanner sheets close the only
    corridor and hold the alarm's walk-in triggers). No damage dealt. Also affects
    `a1_subbasement2`, not checked there.
  - Triggers test Wilbur's body (0.3 m radius), not two points: `Snd_AccessDTrig` is 0.5 m wide
    and against a wall. Applies to every trigger.
  - CamBot spotlight: the exe's test is unreadable, so it catches Wilbur within 6 m on the
    ground with line of sight.
- **Open:** objective 3 (`guardianfound`, in `a1_subbasement3`) and 4 (boss); the route from the
  vault to `LevelSwitch` (`A1_SubBasement2`). Not played in the window.

### V1: Visual check of the first six levels
- **Status:** done, pending owner look and merge (Claude, branch `ai/V1-visual-check`, off `ai/S4-a1-subbasement`) · **Size:** M · **Depends:** S4
- **Touches:** `crates/mtr-formats/src/{anim,skeleton}.rs`,
  `crates/mtr-viewer/src/{scene,gpu,play,cast,cutscene,scripts,main}.rs`
- **Done:** looked at frames from `a1_egypt`, `a1_robinson`, `a1_robinsonhouse_ext`,
  `a1_robinson_trainroom`, `a1_robinson_storage` and `a1_subbasement`. Fixed:
  - Wilbur wore every gadget at once; now only what he owns, in cutscenes too.
  - The garden and train room drew both acts' skies over each other.
  - Pieces that start hidden were drawn (white slabs in Egypt).
  - Light shafts were solid white; tinted windows were a dot pattern.
  - Sleeves, elbows and shoulders were bent; Lazlo, Carl and Gaston stood arms out.
  - Characters and props use the level's own lights.
  - Eight headless routes and cutscenes log exactly the same as before the change.
- **Then, after the owner's look at `a1_egypt`:** the sand room was a mess, rocks shook, and rising sand
  did nothing. Fixed:
  - Sand, slabs and rock pieces were drawn in mid-air or never hidden (split nodes, start pose, arrays).
  - Falling pieces follow the game's own curve shapes. The small rumble before a fall (≈3 cm) is the game's.
  - Sand starts at the bottom, rises 0.83 m/s, kills Wilbur, and he restarts at the checkpoint with sand
    and rocks put back. Same for Room 5's stone (caught, restarted, then won, headless).
  - A jump still counts 0.25 s after a plank drops away (🔍 guessed), and he no longer hovers at an edge
    whose floor has gone.
  - Correction to S1: until now `R5_DeathTrigger1` never actually moved its kill box. It does now; a runner
    who jumps the blocks finishes about 10 m ahead, one who climbs them is caught.
  - Checked headless: the whole sand climb, 50 s of standing still (dies twice), Rooms 4 and 5, 18 spots
    by eye, 7 other levels against the old build.
- **Then a grey slab on the stairs to Lazlo's lab** (owner): the viewer drew every room at once. It now
  follows the levels' visibility regions (chunks `0x68`/`0x69`, `mtr vis`).
- **Then Wilbur walked through the closed foyer doors** (owner): only furniture and script-toggled
  objects were solid. Objects now follow their `.AP` setting `collideWithPlayers`, as in the game.
  Checked headless against the old build: 56 routes and starts in 21 levels; what changed is Wilbur
  stopping at things he used to pass through. Later levels only at their start.
- **Then Franny's teeth stuck out through her lips** (owner): animation keys moved bones along the parent's
  axes instead of their own, and her two right lip-corner bones shared one track. The first also bent
  Wilbur's mouth, the foreman's limbs, MiniSentry and the broken pieces of furniture (182 of the 201
  animation files hold such keys). Checked by eye: Franny, Wilbur, Lazlo and Bud
  talking, 8 robots and creatures, 4 objects. Later cutscenes not looked at.
- **Guesses 🔍:** ambient light, directional scale, which clips are layers, which textures are
  tinted glass (see `docs/formats.md`).
- **Open:** heads don't turn to follow Wilbur (`FOLLOW`), lights don't flicker, later levels not
  looked at, not checked in the window.

## Research (original executable)

### R1: Study Wilbur.exe (notes only)
- **Status:** in progress (Claude, branch ai/R1-exe-study): K1–K3 done, K4 next · **Size:** L
- **Touches:** `docs/exe-notes.md`, `docs/exe-natives.md`, `.gitignore`
- **Rules:** see [exe-notes.md](exe-notes.md). Unpacked images, disassembly and Ghidra
  projects stay in `extracted/`; nothing decompiled goes into the repo.
- **Done:**
  - K3: 1,222 natives with handler addresses. 837 of the 840 that scripts call are
    registered. Pop/push counts were compared with our `signature()`: 470 agree, 159 agree on
    one path, 141 can't be read statically, 67 differ, 3 aren't in the exe.
  - K4a: all VM opcodes from the interpreter loop (`0x57F8A0`).
  - K4b (in progress):
    - `SimpleGroundController` decoded enough for `MoveToPoint`, the `SetGroundMax*` setters
      and turning (turn units are rad/s).
    - `AiBodyControl` read: auto-facing while standing, `AibTurnToPoint`/`AtSpeed`/
      `StopTurning`.
    - `AiPerception` read in full except two SecuROM entry points: the sight scan, the
      sighting routine, all 11 message handlers, reset, defaults and the `Aip*` natives.
    - `AnimFrame` read.
    - All of the above applied to the VM.
  - Cheap natives: math (`sin`..`trunc`), `StrCmpI`, `Hash*` and simple actor queries read
    or emulated and applied; level unknown calls 74,025 → 28,123.
- **Next (K4b):**
  - The eye-point base `actor+0xac`.
  - The head-look channel.
  - Camera/cutscene code.

### R2: Fix native signatures from the exe table
- **Status:** done (R2 branch `ai/R2-vm-from-exe`) · **Size:** M · **Depends:** R1 K3
- **Touches:** `crates/mtr-vm/src/natives.rs`, `crates/mtr-vm/src/world_host.rs`, `docs/vm.md`
- Correct the 67 ❌ entries in [exe-natives.md](exe-natives.md). Most are math, path and
  vector helpers (`min`/`max`/`Clamp`/`LinearMap`, `Path_*`, `Vector3*`, `Matrix3x3*`,
  `ActorGetOrientation`…) plus `GetHitReactParameters` (1/7, not 0/6),
  `IsStreamedActorDataReady` (1/1) and `SpawnerGetHeadingFromLookAtPoint` (6/1). Hand-check
  the ones flagged `indirect-call` first.
- Make the three natives missing from the exe (`ChangeAvatarClothes`, `ResetAvatarClothes`,
  `Participant_GetTeam`) explicit no-ops.
- Mark the signatures the exe confirms as `Proven`.
- Check: `mtr vm` scans (0 faults), player traces unchanged, enemy runs (ant, hoplight)
  unchanged.
- **Result:** the 67 are set from the exe (`exe_signature()`), the 3 missing natives are
  no-ops, and the opcodes `0x07` (store and keep), `0x21` (bitwise NOT) and `0x1A` (shift
  right) follow the exe. 23 math natives are implemented and match the original handler in a
  CPU emulator (25 random inputs each). Checks: 191 tests, `mtr vm` 247 clean / 0 faults,
  unknown native calls 122,804 -> 74,159, all scans ok, player traces on 5 levels and the
  ant/hoplight combat logs byte-identical to main, baseline screenshot md5 unchanged.
- **Left:** `Matrix3x3RotateAxisAngle` (stub), actor orientation matrices (yaw-only guess),
  the 141 natives that run through SecuROM, guarded-block cleanup, typed variables.

### R5: Mission manager natives from `Wilbur.exe`
- **Status:** done, pending owner merge (Claude, branch `ai/R5-mission-natives`, off `ai/S2-a1-robinson`) · **Size:** M
- **Touches:** `crates/mtr-formats/src/tables.rs`, `crates/mtr-vm/src/{game_state,world_host}.rs`, `docs/exe-notes.md`
- **Done:** read the mission update (`0x428720`), `MissionTaskComplete`, `StartMission`,
  `RestoreMissionStates`, the grant helper and the task layout. The port now follows them:
  add-once grants, item completion only for `inventoryupdate` tasks, `endcutscene` plus a
  `<name>_go` broadcast, and `MissionTaskComplete` with its hard-coded story steps. See
  `docs/exe-notes.md` § R5.
- **Open:** five helpers sit behind SecuROM (task start, AddTask, parent notify, the
  `CEncounter` state getter, the 0.5 s tick entry), so the NPC talk path and the exact
  `GetMissionState` values stay 🔍. The port has no stored task state.

### R3: Study `Wilbur.exe` for behaviour & remaining systems (notes only)
- **Status:** done (R3 branch `ai/R3-exe-behaviour`, Part A skipped by owner) · **Size:** L · **Depends:** R1, R2
- **Touches:** `docs/exe-notes.md`, `docs/ROADMAP.md`
- **Read in `Wilbur.exe`:**
  - **Wilbur's player controller:** `ViewRelativeDriver` (`0x52dcf0`), `SimpleGroundController`
    (`0x5d0dc0` — `gravity = -22.0`, terminal velocity `-20.0`, `6.0`/`3.0` m/s normal vs strafe
    speeds via `TetherCamHelper`), `Controller` settings (`0x5452c0`), `GroundFollower` (`0x5e9040` —
    `groundEscapeVelocity = 5.5`, `maxSlopeAngle = 65°`), `JumpScanner` (`0x442f80` — `45°` wall
    facing, `0.5 m` ray height, `0.1 m` probe; jump velocities come from `wilbur.mdb` clips via
    `SG_StartMotion`, no double jump), `GetFallToDeathDistance` (`0x5356e0`).
  - **Camera:** `tethercam` (`0x403920`) and `View` (`0x545160`) defaults + `tethercam.var`/`view.var`
    (`distance = 2.7 m`, `defaultPitch = 0.087 rad`, `focalYAdjust = 1.6 m`), `PathFollowerCam`
    (`0x5d25a0`), and `CameraBot*` natives (`0x41df50`..`0x4206e0`).
  - **Top 7 unknown natives:** `AicbtRemoveTarget` (`0x41d8a0`, `1/1`), `CameraBotUpdateSpotlight`
    (`0x4206e0`, `6/1` early exit), `NavMeshTestPoint` (`0x41ead0`, `3/4`),
    `GetGroundHeightBelowPointExclude` (`0x53fc10`, `4/1`), `StreamUpdatePosition` (`0x57e2f0`, `2/0`),
    `GetBonePosition` (`0x53a520`, `2/3`), `SniperAntIsAtHoverPoint` (`0x41d280`, `0/1`).
  - **K4b leftovers:** `actor+0xac` is previous/cached world position (`0x5b2113`, `0x5b21bd`,
    `0x5b3937`), head-look channel `0x549240`, `actor+0x94` integrated in world space by
    `SimpleGroundController` (`0x5d1a12`) and `VelocityController` (`0x5edb50`).
  - **Action/animation layer:** `StartAction`/`EndAction` → `ActionHandler` (`0x5ee150`, priority/override
    only); clips/blending via `StartMotion`/`StartMotionByIndex` (`0x6762a0`/`0x676d30`); `MotionEnded`
    (`0x676e70` → `0x4d3010`).
  - **File loaders:** `playerdb.txt` unused; `DICT` (`0x5a08b0`) self-relative offsets; `.fnt`
    (`0x606880`) page table + kerning; particle `0x65` (`0x4d7d90`..`0x4d8100`) flags & `curve[2..5]` RGBA.
- **Still open:** `tethercam` update body / collision push-in (behind SecuROM), `.sc` binary UI screen
  parser (`screens/*.sc` table in `.securom`), `0x203`/`0x210` camera path chunk loader, and `0x281`/save
  format loaders.

### R4: Apply the R3 findings
- **Status:** done (branch `ai/R4-apply-exe-behaviour`, on R3) · **Size:** M · **Depends:** R3
- **Touches:** `crates/mtr-viewer/src/{player,collide,play,gamecam,main,scripts}.rs`,
  `crates/mtr-vm/src/{natives,world_host}.rs`, `docs/exe-notes.md`
- **Done:**
  - Player gravity −22, fall cap −20, 65° walkable slope.
  - Tether camera values from `tethercam.var`.
  - Exe signatures and host code for the R3 natives and the sniper-ant hover points; level
    unknown calls 28,123 → 6,633.
- **Left:**
  - Moving actors by velocity (`VelocityController` + `GroundFollower` landing).
  - Camera auto-centre and push-in.
  - Controller acceleration.
  - Jump speeds from the clips.
  - Navmesh and bone positions.
