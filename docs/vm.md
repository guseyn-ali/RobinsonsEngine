# Script VM (`mtr-vm`)

`crates/mtr-vm` is a pure, panic-free cooperative bytecode interpreter for Meet the Robinsons `.sx` (`SLNG`) scripts. It depends only on `mtr-formats` and `thiserror` — no GPU, audio, or filesystem I/O.

## Core components

- **`value.rs` (`Value`)**: Dynamic script values (`Int(i32)`, `Float(f32)`, `Str(String)`, `Handle(u32)`, `Unknown`) with coercion helpers (`as_bool`, `as_i32`, `as_f32`, `as_str`, `as_handle`).
- **`lib.rs` (`ScriptInstance`, `ScriptWorld`)**:
  - `ScriptInstance::new(name, &SxScript, self_handle)` initializes `0x4C` global/local slots and `0x5C` function map.
  - Entry point: every script begins at `word 0` (`<entry_0>` when unnamed, or the `0x5C` function at word 0 in 32 of 247 scripts).
  - Cooperative coroutines: `wait` (`0x2F`) suspends for `dt` seconds; `yield` (`0x32`) suspends until the next `step(dt)`.
  - Calls and frames: supports `call` (`0x27`), `return` (`0x29`), `ret` (`0x2E`), negative `i16` parameter slots, `load_array`/`store_array` (`0x01`/`0x08`), and `i2f` (`0x18`).
  - Approximate opcodes (`0x07`, `0x0A`, `0x2A..0x2D`): execute with their proven stack effects and increment `approximate_ops` instead of guessing semantics.
  - Faults: every bad jump, underflow, invalid var/string/native index, or step-limit overrun returns a `VmFault` (`script`, `function`, `word`, `FaultKind`) without panicking.
  - `ScriptWorld`: manages multiple `ScriptInstance`s and a `QueuedMessage` queue (`send_to_actor`, `send_to_all`, `step_all`) invoking registered `RouteMessageToFunction` handlers.
- **`natives.rs` (`Host`, `StubHost`, `NativeSig`, `signature()`)**:
  - Signature table mapping `0x54` native names + `stack_delta` to `(Option<arity>, ret, ret_types, Confidence, note)`.
  - Runtime scan over all 247 `.sx` scripts uncovered two systematic heuristic gaps in `stack_delta == 0` and `stack_delta < 0` natives (`SfxInit`, `UseNavMesh_Init`, `ActorSetShutdownDistanceToMax`, `StartMission`, `HideHud`, `Players_GetAvatar`, `Vector3DotProduct`, `GetMotionFloat`, etc.); fixing those reduced whole-install runtime faults from **77 to 0**.
  - Top 50 natives by call count have explicit signatures (`Proven` or `High` confidence).
- **`world_host.rs` (`WorldHost`, `HostAction`, `ImplKind`)**:
  - Implements real host behavior for core natives: `GameTime`, `GetWorldName`, `Players_GetAvatar`/`Players_GetActor`, `GetRandomReal`/`GetRandomInt`, `sprintf` (`%d`, `%i`, `%u`, `%x`, `%X`, `%f`, `%.Nf`, `%s`, `%%`), `Vector3*` math (`Add`, `Sub`, `Scale`, `Normalize`, `Length`, `LengthSquared`, `DotProduct`, `Cross`), `Set/Get/UnsetPersistentGlobalData`, `ParameterSetString`/`ParmGet*`, `ActorGetPosition`/`ActorSetPosition`/`ActorGetFacingVector`/`ActorHide`/`FindActorByInstanceName`, `RouteMessageToFunction`/`SendMessageToActor`/`SendMessageToAll`, `SfxPlay`/`AieSfxPlay`/`Speak`, `StartAction`/`SetAction`/`GetAction`/`StartMotion`/`MotionEnded`.
  - Tracks call-weighted coverage (`real`, `stub`, `unknown`).

## Whole-install verification (`mtr vm scan`)

Stepping all 247 `.sx` scripts for 600 frames at `1/30` s (`20` s virtual time):

- **Before M5 signature fixes (M4):** 247 scripts: 170 clean (1 finished, 169 running), **77 problems** (`StackUnderflow`).
- **After M5 + M6 (`WorldHost`):** **247 scripts: 247 clean (1 finished, 246 running), 0 problems**; `422,384` native calls (`331` distinct; `real=235,106`, `stub=39,786`, `unknown=147,492`), `66,443` approximate ops.

## Viewer integration (`--scripts`)

`crates/mtr-viewer/src/scripts.rs` loads `<game>/data/scripts/<level>.sx` and cast `.sx` scripts whose file name matches a cast member (a name-matching guess: how the game assigns scripts to placed objects is not yet known, so e.g. `a1_robinson` loads 3 scripts for 166 placed objects) when `--scripts` is passed, registers scene placeholders and cast members in `WorldHost`, and steps `ScriptWorld` each frame (logging `StartMotion`, `StartAction`, `Speak`, `PlaySfx`). Without `--scripts`, the viewer behaves identically to baseline.

## Still open

- **Which script each placed object runs:** not found yet. Until it is, doors, triggers and most props run no script.

- **Hook actions into live viewer rendering/audio:** wire `HostAction::StartMotion`, `ActorHidden`, `PlaySfx`, and `ActorSetPosition` to `CastMember` poses, visibility, and `rodio` SFX playback.
- **`.var` / `0x209` parameter preloading:** populate `WorldHost::params` from level/character `.var` files so `ParmGet*` returns real configured values instead of defaults.
- **Remaining `unknown` natives:** 147,492 of 422,384 dynamic calls (`~35%`) still hit `Heuristic`-confidence natives (mostly AI navigation `Ains*`/`UseNavMesh_*` and HUD/minigame helpers).
