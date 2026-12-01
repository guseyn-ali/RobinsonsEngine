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

Stepping all 247 `.sx` scripts (600 frames) and all **27 levels** (900 frames each):

- **Single scripts (247 files):** **247 clean (1 finished, 246 running), 0 problems**; `321,727` native calls (`329` distinct; `real=254,332` 79.1%, `stub=28,225` 8.8%, `unknown=39,170` 12.2%), `28,596` approximate ops.
- **Whole levels (27 `.DBL` + `.AP`):** **5,051 instances, 11,212 messages delivered, 0 problems**; `2,936,666` native calls:
  - Before W7: `real=1,711,221` (64.8%), `stub=102,884` (3.9%), `unknown=825,616` (31.3%).
  - After W7: `real=2,616,161` (**89.1%**), `stub=100,002` (3.4%), `unknown=220,503` (7.5%).
  - Caveat (review): some natives counted as `real` return a fixed value or do nothing (`GetHealth`/`GetMaxHealth` = 100, `MoveForwardAllowed`/`MoveSideAllowed`/`AreBlastersFullyEnergized`/`ActorGetNetMaster` = 1, `IsMultiPlayer`/`IsComponentActive` = 0, `AipLastEnemyCollisionTime` = -1, `RotateToPoint`/`RotateAtConstantVelocity` no-op). In `a1_robinson` they are 13,381 of 322,796 calls (~4%), so honest real coverage there is ~87%, not ~91%. They should be reclassified as `stub` (`IsComponentActive` = 0 is probably wrong, since scripts call `ActivateComponent`).

## Object → script mapping, parameters, triggers & transitions

- **Object → script rule (proven):** Every level has `<level>.AP` (`crates/mtr-formats/src/ap.rs`). Each `[ObjectName]` section with `ai=<script>.sx` maps directly to `data/scripts/<script>.sx` (**4,999 / 4,999 = 100%** across all 27 `.AP` files; `data/characters/*.sx` are separate animation-state scripts). Chunk `0x209` (`crates/mtr-formats/src/props.rs`) holds only `texture_transform_*` properties per `instance_index`.
- **Start order:** Frame 0 (`dt = 0.0`) spawns and steps `<level>.sx`, `data/avatars/wilbur.sx`, and all `.AP` `ai=` instances so `RouteMessageToFunction` routes are registered before messages are delivered on frames `1..N`.
- **Parameters:** Per-actor `.AP` keys (`ai/*` and top-level keys) are loaded into `WorldHost::actors[h].params`. `ParmGet*` hit rate improved from **0 / 3,537 (0%)** to **1,699 / 3,503 (48.5%)** in `a1_robinson` and **104,332 / 164,708 (63.3%)** across all 27 levels.
- **Triggers & transitions (`--scripts`):** `class=triggerbox` / `*trigger*.sx` objects use `0x60` node AABBs (`TriggerVolume`), updating `TriggerBox_ActorCount`/`GetActor` and sending `ActorEntered`/`ActorExited` (including `Handle_<Msg>` auto-routing). `SwitchLevel` + `Players_SetLevelWarpPoint` (also triggered via debug key `L` or `--fire-warp`) loads the target `<level>.DBL`, places Wilbur at the warp node, and transfers `WorldHost::globals` across transitions.
- **Viewer effects (`--scripts`):** `StartMotion`/`StartAction` map to `.mdb` `0x102` action names on `CastMember`; `ActorHide`/`ActorHideGeometry` hide cast members; `ActorSetPosition`/`MoveTo*` update actor positions; `PlayCutScene`/`SfxPlay`/`SfxStop` are logged clearly. Without `--scripts`, `mtr-viewer` renders byte-identically to `main`.

## Still open

- **No visible script effect yet (review):** `a2_altfuture` with `--scripts` at `--time 0` and `--time 10` differs in 16 of ~2M image bytes, i.e. looks identical. Hides and stance animations are applied at t=0, and the objects scripts mostly move (doors, platforms) are baked level geometry. Splitting level batches per node is the next step.

- **Static level geometry transforms/visibility:** `ActorHide` and `MoveTo*` drive `CastMember`s; static level prop batches baked into `Scene::batches` (doors/platforms) are not yet split per node, and trigger AABBs are not yet drawn in collision view (`C`).
- **`.var` parameter preloading:** `ParmGet*` keys not in `.AP` (e.g. `WalkToRun`) still fall back to defaults (`~36.7%` of `ParmGet*` calls).
- **Sound banks & cutscenes:** `SfxPlay` and `PlayCutScene` are logged only (sound banks need F7; cutscenes need F11).
- **Remaining `unknown` natives (`7.5%`):** mostly AI navigation (`Ains*`, `UseNavMesh_*`) and minigame-specific helpers (`CBHud*`, `DigDug*`).
