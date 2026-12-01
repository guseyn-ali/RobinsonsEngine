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
  - Implements real host behavior for core natives: `GameTime`, `GetWorldName`, `Players_GetAvatar`/`Players_GetActor`/`Players_GetActorHandle`, `GetRandomReal`/`GetRandomInt`, `sprintf` (`%d`, `%i`, `%u`, `%x`, `%X`, `%f`, `%.Nf`, `%s`, `%%`), `Vector3*` math (`Add`, `Sub`, `Scale`, `Normalize`, `Length`, `LengthSquared`, `DotProduct`, `Cross`), `Set/Get/UnsetPersistentGlobalData`, `ParameterSetString`/`ParmGet*`, `ActorGetPosition`/`ActorSetPosition`/`ActorGetFacingVector`/`ActorHide`/`MoveTo*`/`RotateToPoint`/`RotateAtConstantVelocity`/`FindActorByInstanceName`, `GetHealth`/`GetMaxHealth`/`AddHealth`/`Kill`/`DamageRadius`, `SetupCheckpoint`/`StartCheckpoint`, `RouteMessageToFunction`/`SendMessageToActor`/`SendMessageToAll`, `SfxPlay`/`AieSfxPlay`/`Speak`, `StartAction`/`SetAction`/`GetAction`/`StartMotion`/`ActorLoadMotion`.
  - Fixed-value placeholders (`IsMultiPlayer`, `IsComponentActive`, `MoveForwardAllowed`, `MoveSideAllowed`, `AreBlastersFullyEnergized`, `ActorGetNetMaster`, `AipLastEnemyCollisionTime`, `MotionEnded`, `GetCurrentWorldID`) are classified honestly as `ImplKind::Stub`.
  - Tracks call-weighted coverage (`real`, `stub`, `unknown`).

## Whole-install verification (`mtr vm scan`)

Stepping all 247 `.sx` scripts (600 frames) and all **27 levels** (900 frames each):

- **Single scripts (247 files):** **247 clean (1 finished, 246 running), 0 problems**; `321,727` native calls (`329` distinct; `real=250,691` 77.9%, `stub=34,271` 10.7%, `unknown=36,765` 11.4%), `28,596` approximate ops.
- **Whole levels (27 `.DBL` + `.AP`):** **5,051 instances, 11,212 messages delivered, 0 problems**; `2,924,910` native calls:
  - Before W7: `real=1,711,221` (64.8%), `stub=102,884` (3.9%), `unknown=825,616` (31.3%).
  - After W7 (before G7 stub reclassification): `real=2,616,161` (89.1%), `stub=100,002` (3.4%), `unknown=220,503` (7.5%).
  - After E16 (G5 real health/rotation + G7 honest stub reclassification): `real=2,473,409` (**84.6%**), `stub=240,576` (**8.2%**), `unknown=210,925` (**7.2%**).

## Object → script mapping, parameters, triggers & transitions

- **Object → script rule (proven):** Every level has `<level>.AP` (`crates/mtr-formats/src/ap.rs`). Each `[ObjectName]` section with `ai=<script>.sx` maps directly to `data/scripts/<script>.sx` (**4,999 / 4,999 = 100%** across all 27 `.AP` files; `data/characters/*.sx` are separate animation-state scripts). Chunk `0x209` (`crates/mtr-formats/src/props.rs`) holds only `texture_transform_*` properties per `instance_index`.
- **Start order:** Frame 0 (`dt = 0.0`) spawns and steps `<level>.sx`, `data/avatars/wilbur.sx`, and all `.AP` `ai=` instances so `RouteMessageToFunction` routes are registered before messages are delivered on frames `1..N`.
- **Parameters:** Per-actor `.AP` keys (`ai/*` and top-level keys) are loaded into `WorldHost::actors[h].params`. `ParmGet*` hit rate improved from **0 / 3,537 (0%)** to **1,699 / 3,503 (48.5%)** in `a1_robinson` and **104,332 / 164,708 (63.3%)** across all 27 levels.
- **Triggers & transitions (`--scripts`):** `class=triggerbox` / `*trigger*.sx` objects use `0x60` node AABBs (`TriggerVolume`), updating `TriggerBox_ActorCount`/`GetActor` and sending `ActorEntered`/`ActorExited` (including `Handle_<Msg>` auto-routing). `SwitchLevel` + `Players_SetLevelWarpPoint` (also triggered via debug key `L` or `--fire-warp`) loads the target `<level>.DBL`, places Wilbur at the warp node, and transfers `WorldHost::globals` across transitions.
- **Viewer effects (`--scripts`):**
  - **Per-object geometry & collision (E16 G1–G3):** `Scene::batches` and `Scene::prop_node_tris` are split per `0x60` node (`node_batches`; `640x360` `--bench-frames 300`: `a1_robinson` `8.522 -> 8.417 ms/frame`, `a2_altfuture` `7.148 -> 8.113 ms/frame`). `ActorHide`, `MoveTo*`, `SetProceduralPosition`, `ActorSetPosition`, `RotateToPoint`, and `RotateAtConstantVelocity` visibly hide, move, and rotate `0x60` nodes, rebuild `CollisionWorld::with_node_props`, and carry Wilbur on moving platforms.
  - **Cast & object animations (G4):** `StartMotion`/`StartAction` map to `.mdb` `0x102` action names on `CastMember`; `ActorLoadMotion` logs `HostAction::LoadMotion` (prop `.mdb` files such as `transmogrifier.mdb`, `screwballSpawner.mdb`, `lever.mdb`, `MegaElevator.mdb` contain named clips).
  - **Health, death & checkpoints (G5):** `GetHealth`/`GetMaxHealth`/`AddHealth`/`Kill`/`DamageRadius`, `SetupCheckpoint`/`StartCheckpoint`, `DEATH_Plane` triggers, window-title `HP X/100`, and respawn at checkpoint or `scene::spawn_rank` spawn point.
  - **ScienceFair NPCs & warp gating (G6):** `human.sx` (`NPC_Boy_A1`, `sciencegeek1`, `hallpasskid`, etc.) intentionally un-hides at `w1546` (`ActorHide(self, 0)`) and then hides at `w1669..w1686` (`!inLocker` -> `ActorHide(self, 1)` + `LOCKER_STANCE`) to place NPCs inside lockers (not a VM bug). `L` (`fire_nearest_warp`) skips hidden or `ai/initialState == Off` triggers (`is_trigger_enabled`), and `G` (`dump_debug_state`) dumps nearby triggers and actors.
  - **Trigger volume overlay (G7):** `C` collision view draws translucent `0x60` trigger AABBs colour-coded by type (cyan = warp, red = damage/death, green = checkpoint, yellow = camera, magenta = other).
  - Without `--scripts`, `mtr-viewer` renders byte-identically to `main`.

## Still open

- **Skinned prop animations (`ActorLoadMotion`):** `ActorLoadMotion` is logged and prop `.mdb` clips exist (`transmogrifier.mdb`, `lever.mdb`, etc.), but static `0x60` node props do not yet swap to skinned `.mdb` playback.
- **`.var` parameter preloading:** `ParmGet*` keys not in `.AP` (e.g. `WalkToRun`) still fall back to defaults (`~36.7%` of `ParmGet*` calls).
- **Sound banks & cutscenes:** `SfxPlay` and `PlayCutScene` are logged only (sound banks need F7; cutscenes need F11).
- **Remaining `unknown` natives (`7.2%`):** mostly AI navigation (`Ains*`, `UseNavMesh_*`) and minigame-specific helpers (`CBHud*`, `DigDug*`).
