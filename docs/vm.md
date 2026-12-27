# Script VM (`mtr-vm`)

`crates/mtr-vm` is a pure, panic-free cooperative bytecode interpreter for Meet the Robinsons `.sx` (`SLNG`) scripts. It depends only on `mtr-formats` and `thiserror` — no GPU, audio, or filesystem I/O.

## Core components

- **`value.rs` (`Value`)**: Dynamic script values (`Int(i32)`, `Float(f32)`, `Str(String)`, `Handle(u32)`, `Unknown`) with coercion helpers (`as_bool`, `as_i32`, `as_f32`, `as_str`, `as_handle`).
- **`lib.rs` (`ScriptInstance`, `ScriptWorld`)**:
  - `ScriptInstance::new(name, &SxScript, self_handle)` initializes `0x4C` global/local slots and `0x5C` function map.
  - Entry point: every script begins at `word 0` (`<entry_0>` when unnamed, or the `0x5C` function at word 0 in 32 of 247 scripts).
  - Cooperative coroutines: `wait` (`0x2F`) suspends for `dt` seconds; `yield` (`0x32`) suspends until the next `step(dt)`.
  - Calls and frames: supports `call` (`0x27`), `return` (`0x29`), `ret` (`0x2E`), negative `i16` parameter slots, `load_array`/`store_array` (`0x01`/`0x08`), and `abs` (`0x18`; it was read as `i2f` before E24 K10).
  - Approximate opcodes (`0x2B..0x2D`, the guarded block): execute with their proven stack effects and increment `approximate_ops`; cleanup when a state change interrupts the body isn't modelled. `0x0A` is `swap` (E17; see docs/formats.md).
  - **Opcode fixes from Wilbur.exe (R2, proven from the interpreter loop, docs/exe-notes.md K4a):** `0x07` stores the top value into a variable and *keeps* it on the stack (it used to pop); `0x21` is bitwise NOT on ints (anything else gives 0); `0x1A` is arithmetic shift right.
  - **Opcode fixes (E17, proven, see docs/formats.md):** `0x0D` is `<=` and `0x0E` is `>` (they were swapped), and `0x1C` ends `||` chains without negating (it was run as `!`). Before this, every `||` condition in the game ran inverted. One visible effect: the science fair kids in `human.sx` hid themselves in lockers right after appearing (9 hide/unhide pairs at `--time 3`; now only the 3 story kids, `sciencegeek1`/`2` and `hallpasskid`, hide).
  - **States (E17, high confidence):** a message handler or state loop that returns the name of a function in the same script switches the script's main thread to that function; `""` means stay. Across the install, handlers returning a string return `""` 300 times and a same-script function name 344 times (1 other). Trigger scripts depend on it: `walkintrigger.sx` returns `"Busy"` to start polling `TriggerBox_ActorCount`.
  - Faults: every bad jump, underflow, invalid var/string/native index, or step-limit overrun returns a `VmFault` (`script`, `function`, `word`, `FaultKind`) without panicking.
  - `ScriptWorld`: manages multiple `ScriptInstance`s and a `QueuedMessage` queue (`send_to_actor`, `send_to_all`, `step_all`) invoking registered `RouteMessageToFunction` handlers.
- **`natives.rs` (`Host`, `StubHost`, `NativeSig`, `signature()`)**:
  - **R2:** `exe_signature()` overrides `signature()` for the 67 natives whose pop/push counts in Wilbur.exe differ from what we had, plus the 3 natives that aren't in the exe (no-ops). Those are marked `Proven` with the handler address. Before R2 the VM pushed whatever the host returned whatever `ret` said, so e.g. `Path_PointFromT` (exe 2/3, ours was 0/1) left 2 extra stack slots per call.
  - Signature table mapping `0x54` native names + `stack_delta` to `(Option<arity>, ret, ret_types, Confidence, note)`.
  - Runtime scan over all 247 `.sx` scripts uncovered two systematic heuristic gaps in `stack_delta == 0` and `stack_delta < 0` natives (`SfxInit`, `UseNavMesh_Init`, `ActorSetShutdownDistanceToMax`, `StartMission`, `HideHud`, `Players_GetAvatar`, `Vector3DotProduct`, `GetMotionFloat`, etc.); fixing those reduced whole-install runtime faults from **77 to 0**.
  - Top 50 natives by call count have explicit signatures (`Proven` or `High` confidence).
- **`world_host.rs` (`WorldHost`, `HostAction`, `ImplKind`)**:
  - Implements real host behavior for core natives: `GameTime`, `GetWorldName`, `Players_GetAvatar`/`Players_GetActor`/`Players_GetActorHandle`, `GetRandomReal`/`GetRandomInt`, `sprintf` (`%d`, `%i`, `%u`, `%x`, `%X`, `%f`, `%.Nf`, `%s`, `%%`), `Vector3*` math (`Add`, `Sub`, `Scale`, `Normalize`, `Length`, `LengthSquared`, `DotProduct`, `Cross`), `Set/Get/UnsetPersistentGlobalData`, `ParameterSetString`/`ParmGet*`, `ActorGetPosition`/`ActorSetPosition`/`ActorGetFacingVector`/`ActorHide`/`MoveTo*`/`RotateToPoint`/`RotateAtConstantVelocity`/`FindActorByInstanceName`, `GetHealth`/`GetMaxHealth`/`AddHealth`/`Kill`/`DamageRadius`, `SetupCheckpoint`/`StartCheckpoint`, `RouteMessageToFunction`/`SendMessageToActor`/`SendMessageToAll`, `SfxPlay`/`AieSfxPlay`/`Speak`, `StartAction`/`SetAction`/`GetAction`/`StartMotion`/`ActorLoadMotion`.
  - Fixed-value placeholders (`IsMultiPlayer`, `IsComponentActive`, `MoveForwardAllowed`, `MoveSideAllowed`, `AreBlastersFullyEnergized`, `ActorGetNetMaster`, `AipLastEnemyCollisionTime`, `GetCurrentWorldID`) are classified honestly as `ImplKind::Stub`.
  - Tracks call-weighted coverage (`real`, `stub`, `unknown`).
  - **Argument order fixes (E17, proven from the only callers):** `DamageRadius(source, x, y, z, radius, damage, "")` (`robotscrewball.sx`) and `SetupCheckpoint(0, position xyz, facing xyz)` (`checkpoint.sx`). E16 read both one argument early (checkpoints were saved at the wrong place). `AddHealth(actor, amount)` was right.
- **`commands.rs` (`Command`, `CmdTarget`, `Interactable`), E17:** `.AP` command blocks, the engine-side actions placed objects carry (3,516 objects in the 27 `.AP` files). A block is `<prefix>/commandType` (+ `commandTarget`, `message`, `instanceName`, optional `commandDelayed`/`commandDelay`) with sub-commands `<prefix>/subN=True` → `<prefix>/subN/...` (N up to 11).
  - Trigger scripts run them through the native **`ProcessCommand(prefix, triggeringActor)`** (69 calls in 34 scripts, e.g. `querytrigger.sx` on enter/exit). Implemented: `sendMsg` (targets `self` / `all` / `triggeringActor` / `otherActor` via `instanceName`), `visibilityOn`/`visibilityOff`, `kill` (player: health 0 → death; objects: hidden), `none`, plus delays. Other types (`spawnPickups`, `constVel`, `constRot`, `collisionOff`, `slaveTo`, ...) are counted as `unhandled:<type>`.
  - Run by the host, since no script does (inferred from the key names): `initialcmd` when the level starts, for objects with `initialCommandEnabled=True`, and `interactcmd` when the player uses an **interactable** (`AddComponent_Interactable=True`; starts as `interactInitialState`, toggled by `interactEnableMessage`/`interactDisableMessage`, `interactOnce`). `ActorEnableInteraction`/`ActorIsInteractionEnabled` drive the same state.
  - `.AP` objects **without** a script are now loaded too (their components need parameters), in the viewer and in `mtr vm level`.
  - **Whole-install command survey (`mtr vm commands`, E18 K1):** 27 `.AP` files contain **6,663** command blocks (**3,585** handled before E18, **3,078** unhandled). Summary by prefix family:
    - **Script-run via `ProcessCommand` (proven):** `deathcmd` (1,143; `DisassemblerTarget.sx`, `bug.sx`, `magnifier.sx`), `entrycmd` (1,029; `querytrigger.sx`, `walkintrigger.sx`, `burrowouttrigger.sx`, `laserscannertrigger.sx`), `command<N>` (357; `messagedispatcher.sx`), `cbtcommands` (114) / `cbtoncommands` (36) / `cbscompletecmds` (14; `cballtimedtrigger*.sx`, `chargeballtrigger*.sx`), `allreceivedcmd` (95; `messagecombiner.sx`), `exitcmd` (79; `querytrigger.sx`, `walkintrigger.sx`, `burrowouttrigger.sx`), `activatecmd` (65) / `deactivatecmd` (63; `teleport.sx`, `combopad.sx`, `StanleyTurret.sx`, `flyingBug.sx`, `dofandtexturedfogtrigger.sx`, `teleporterhubstation.sx`), `teleportcmd` (53) / `arrivalcmd` (47; `teleport.sx`), `movedonecmd` (33) / `returndonecmd` (26; `MoveToOffset.sx`), `glowycrystaloncmd` (20) / `glowycrystaloffcmd` (14; `glowycrystal.sx`), `pressureplateon` (20) / `pressureplateoff` (11; `pressureplate.sx`), `initposstartcmd` (12) / `initposstopcmd` (12) / `endposstartcmd` (11) / `endposstopcmd` (9; `Elevator.sx`), `oninvalidcombocmd` (9) / `onvalidcombocmd` (5; `combopad.sx`), `trigcmd` (2; `shootabletrigger.sx`).
    - **Script-referenced string (`sx_str` match, high):** `st1` (213) / `st2` (28) / `st3` (8; `screwballspawner.sx`, `spawner.sx`), `ai` (16; `doris.sx`, `ChargeBall.sx`, `zumzat.sx`, etc.), `state1` (2) / `state2` (2; `accelerator.sx`).
    - **Engine-run (high):** `initialcmd` (1,087 blocks on 890 objects, at level start), `interactcmd` (190 blocks on 148 objects, on player interaction).
    - **Engine-run / dynamic prefix (guess, no literal `ProcessCommand` xref):** `event<N>` (1,193), `entrycmd_<N>` (317), `exitcmd_<N>` (135), `expcmd` (68), `scannedcommand` (26), `restorescancommand` (15), `sub1..sub10` (69 total), `eopcmd` (9), `sbr` (2).

## Whole-install verification (`mtr vm scan`)

Stepping all 247 `.sx` scripts (600 frames) and all **27 levels** (900 frames each):

- **Single scripts (247 files):** **247 clean (1 finished, 246 running), 0 problems**; after E17 `300,571` native calls (`317` distinct; `real=235,711` 78.4%, `stub=29,923` 10.0%, `unknown=34,937` 11.6%), `29,179` approximate ops. (E16: `321,727` calls; the totals moved because conditions now take the right branches.)
- **Whole levels (27 `.DBL` + `.AP`):** **5,051 instances, 11,251 messages delivered (E17), 0 problems**; native calls:
  - Before W7: `real=1,711,221` (64.8%), `stub=102,884` (3.9%), `unknown=825,616` (31.3%).
  - After W7 (before G7 stub reclassification): `real=2,616,161` (89.1%), `stub=100,002` (3.4%), `unknown=220,503` (7.5%).
  - After E16 (G5 real health/rotation + G7 honest stub reclassification): `real=2,473,409` (84.6%), `stub=240,576` (8.2%), `unknown=210,925` (7.2%).
  - After E17 (opcode fixes change which branches run): `real=2,342,487` (**83.0%**), `stub=232,598` (**8.2%**), `unknown=246,561` (**8.7%**). The swap fix removed 12 stack underflows in `spinner.sx` (`a1_robinson_storage` fans) that only appeared once conditions ran correctly.

## Object → script mapping, parameters, triggers & transitions

- **Object → script rule (proven):** Every level has `<level>.AP` (`crates/mtr-formats/src/ap.rs`). Each `[ObjectName]` section with `ai=<script>.sx` maps directly to `data/scripts/<script>.sx` (**4,999 / 4,999 = 100%** across all 27 `.AP` files; `data/characters/*.sx` are separate animation-state scripts). Chunk `0x209` (`crates/mtr-formats/src/props.rs`) holds only `texture_transform_*` properties per `instance_index`.
- **Start order:** Frame 0 (`dt = 0.0`) spawns and steps `<level>.sx`, `data/avatars/wilbur.sx`, and all `.AP` `ai=` instances so `RouteMessageToFunction` routes are registered before messages are delivered on frames `1..N`.
- **Parameters:** Per-actor `.AP` keys (`ai/*` and top-level keys) are loaded into `WorldHost::actors[h].params`. `ParmGet*` hit rate improved from **0 / 3,537 (0%)** to **1,699 / 3,503 (48.5%)** in `a1_robinson` and **104,332 / 164,708 (63.3%)** across all 27 levels.
- **Triggers & transitions (`--scripts`):** `class=triggerbox` / `*trigger*.sx` objects use `0x60` node AABBs (`TriggerVolume`), updating `TriggerBox_ActorCount`/`GetActor` and sending `ActorEntered`/`ActorExited` (including `Handle_<Msg>` auto-routing). `SwitchLevel` + `Players_SetLevelWarpPoint` (also triggered via debug key `L` or `--fire-warp`) loads the target `<level>.DBL`, places Wilbur at the warp node, and transfers `WorldHost::globals` across transitions.
- **Viewer effects (`--scripts`):**
  - **Per-object geometry & collision (E16 G1–G3):** `Scene::batches` and `Scene::prop_node_tris` are split per `0x60` node (`node_batches`; `640x360` `--bench-frames 300`: `a1_robinson` `8.522 -> 8.417 ms/frame`, `a2_altfuture` `7.148 -> 8.113 ms/frame`). `ActorHide`, `MoveTo*`, `SetProceduralPosition`, `ActorSetPosition`, `RotateToPoint`, and `RotateAtConstantVelocity` visibly hide, move, and rotate `0x60` nodes, rebuild `CollisionWorld::with_node_props`, and carry Wilbur on moving platforms.
  - **Cast & object animations (G4):** `StartMotion`/`StartAction` map to `.mdb` `0x102` action names on `CastMember`; `ActorLoadMotion` logs `HostAction::LoadMotion` (prop `.mdb` files such as `transmogrifier.mdb`, `screwballSpawner.mdb`, `lever.mdb`, `MegaElevator.mdb` contain named clips).
  - **Health, death & checkpoints (G5, E17):** `GetHealth`/`GetMaxHealth`/`AddHealth`/`Kill`/`DamageRadius`, `SetupCheckpoint`/`StartCheckpoint`, window-title `HP X/100`, and respawn at checkpoint or `scene::spawn_rank` spawn point. Death planes are data-driven since E17: `DEATH_Plane` (`a1_subbasement2`, the only one) is a `querytrigger.sx` whose `entrycmd` is `kill` → `triggeringActor`. The E16 rule "node name contains `death_plane`" is gone. Verified: `--at DEATH_Plane --walk 0.5` logs enter → `HP 0/100` → respawn. Damage in steps (`DamageRadius` from exploding robots) has a unit test but no in-game repro yet.
  - **Warp gating, debug keys (E17):** `L` fires the nearest warp the game would currently allow. A warp without `ai/message` is a walk-in warp. A warp with `ai/message` M is fired through whatever sends M: an enabled interactable is used, an enabled trigger is entered (Wilbur counts as inside it for 3 s, because trigger scripts poll `TriggerBox_ActorCount`). If nothing can, `L` prints why, e.g. A2_robinson's subbasement warp needs the interactable `Switch_Level_Trigger3`, which stays disabled until message `garagedoor_go` (only `a1_robinson.sx` sends it). Trigger on/off state is estimated from `active`/`onMessage`/`offMessage` (`ai/activeMessage`/`ai/offMessage`) and the messages seen so far. **Shift+L** forces the nearest warp. **I** uses the nearest enabled interactable (4 m). `G` dumps globals and nearby triggers. Test flags: `--force-warp`, `--send-msg <msg>`, `--interact`.
  - **Science fair kids (E14 report, E16 G6):** E16 put the hiding down to the locker logic "on purpose, not a VM bug". It was the `0x1C` bug (see Core components). The kids are placeholder models that aren't drawn yet, so the fix shows in the `ActorHide` log, not in screenshots.
  - **Trigger volume overlay (G7):** `C` collision view draws translucent `0x60` trigger AABBs colour-coded by type (cyan = warp, red = damage/death, green = checkpoint, yellow = camera, magenta = other).
  - Without `--scripts`, `mtr-viewer` rendered byte-identically to `main` until E19 K6. K6 changed the default play camera (the view moved slightly; checked by eye), and the shot has been identical since.

## E18 additions (level-file commands, prop `.mdb`s, game sound, camera paths)

- **`.AP` command blocks (K1–K6):** `mtr vm commands <dir>` inventories all 6,663 blocks across 27 `.AP` files. Added `constVel`, `constRot`, `moveRel`, `rotRel`, `slaveTo`, `collisionOn`/`Off`, `visibilityInstance`, `actorActivate`/`Deactivate`, `overrideOBB`, `setSurfaceType`, `eventN` (`messageEvent` + `proximity`), `deathcmd` + `expcmd`, `spawnPickups`, `changeMusic`, teleporter natives, and `CallNamedFunction`.
- **Prop `.mdb` animations (K7–K8):** Animated placeholder `.dbl`s (`LeftyDoor.DBL`, `Lever.DBL`, etc.) load their matching `.mdb` (`data/characters/*.mdb` / `data/objects/*.mdb`) into `CastMember` on `ActorLoadMotion`/`StartMotion` (`CallNamedFunction`) and toggle `collision_node_tris` on `open`/`close`/`slam`.
- **Game sound & emitters (K9–K11):** `SfxEngine` (`crates/mtr-viewer/src/sfx.rs`) loads `<level>.dba`, `Characters.dba`, `menu.dba`, `data/say.hog`, `data/soundocc.txt`, and `0x600` ambient emitters; plays `SfxPlay`/`AieSfxPlay`/`SfxPlayOnActor`/`Speak`, handles `SfxStop`/`SfxChangeVolume`, and draws `0x600` + `0x203` markers in `C` collision view.

## E21 additions (particle natives)

- **`ParticleEffectCreate` and `ParticleEmitter*` natives (`WorldHost` + `mtr-viewer`):** `ParticleEffectCreate`, `ParticleEmitterCreate`, `ParticleEmitterCreateFromActor`/`WithScale`, `ParticleEmitterActivate`/`Deactivate`/`End`/`Kill`, `ParticleEmitterIsActive`, `ParticleEmitterSetPosition`/`SetDelay`/`GetDelay`/`SetLOD`/`UseMyMatrix`/`SetPath`/`SetOrientation` are implemented in `WorldHost` (`mtr-vm`) and drained into `ParticleSystem` (`mtr-viewer/src/particles.rs`). `mtr vm scan`, summing the 27 per-level lines: `real` 2,842,157 → 2,844,345, `stub` 281,144 → 281,075, `unknown` 143,085 → 140,966 (main → E21), 0 problems. In `--scripts`, `emittercontroller.sx`'s `ParticleEmitterCreateFromActor` binds its handle to the `.AP` emitter that `particles.rs` already placed instead of adding a second copy (a1_egypt 72/72, a1_robinsonhouse_ext 75/75, a1_subbasement_boss 48/48, a2_magma_interior 23/23, a1_robinson 12/12 bound).

## E22 additions (`GameState`, progression & teleporter flow)

- **`GameState` (`crates/mtr-vm/src/game_state.rs`):** Persistent cross-level state holding inventory (`add`/`remove`/`has`/`list`), missions & completed tasks, persistent global/world/world-specific data, and collectibles, cloned across level transitions in `ScriptRuntime::transfer_persistent_state`.
- **Progression natives (`natives.rs` + `world_host.rs`):**
  - Real: `AddInventory(actor, item, count)`, `GetInventory(actor, item)` (items are prefixed strings such as `inventory:housekey`, `weapon:chargeGlove1`, `mission:promdown`), `IsSetPersistentGlobalData`, `Set/GetPersistentWorldData(category, key[, val])`, `Set/GetPersistentWorldSpecificData`, `GetNearestActorByMissionName(actor, name)` (nearest live actor whose `ai/missionName` matches; e.g. 13 `.AP` actors each for `spike` and `dimitri`), `GetCollectibleStateByName`, `RewardCollectibleByName`, `atoi(str, offset)`, `FrontEnd_StartScreen` / `FrontEnd_IsScreenActiveScreen` (a screen counts as active for 2 frames), `TeleporterMenu_*`.
  - Logged stubs: `StartMission`, `MissionTaskComplete` and `RestoreMissionStates` take **no arguments**. Scripts call `MissionTaskComplete()` right after `SetPersistentGlobalData("pd:<task>", 1)`, so it probably means "re-check task conditions" ❓; the mission tables aren't wired to the `pd:` flags yet. `GetMissionState` only sees what `--mission-complete` sets. `ActorCheckPersistentDeath(actor)` is void and records the death in world data, but nothing reads it yet. Also stubs: `GetMissionSayExt`, `ShowMissionMessage`, `ViewUnlock`, `Clear/LookUpActorsForAllCollectibles`.
  - Signatures: every explicit signature now matches the import-table stack delta for all 840 natives in all 247 scripts (K7 fixed `ActorCheckPersistentDeath` −1, `GetNearestActorByMissionName` −1, and `ParticleEmitterSetOrientation` −10 = handle + 3×3 matrix, wrong since E21).
- **Fixes with game-wide effect:**
  - `SendMessageToActor(msg, data, target)`: every one of the 357 call sites in 78 scripts pushes message, data, target. The old `(target, msg, data)` order sent every targeted message to the wrong place.
  - Opcode `0x002A` is `switch`: pops a value, the operand is a header index in `table_60` (see formats.md). Checked on all 365 sites in 85 scripts (2,372 cases, every target inside its own function, every record used once). This runs code the old approximation skipped, so `unknown` native calls rose from 140,966 to 191,988 (per-level sums) and approximate ops fell from 30,231 to 5.
- **`.AP` & `a1_robinson` hub teleporters:** `WorldHost::load_ap_section` respects `startActive=False`, and `run_one_command` handles `commandType=addInventory` (`activateCmd` on `teleporter_Wilbur` grants `TP_wroom`). `mtr vm scan`: 247/247 scripts clean, 27/27 levels (`real=2,888,626`, `stub=262,909`, `unknown=191,988`, `parm=103,527/160,330`), 0 problems.
  - 🔍 Trigger volumes now also test a point 0.8 m above Wilbur's feet (stand-in for his body): `teleporter_Wilbur`'s node is at y 1.05 and his feet at 0.16, so a feet-only test never fires it. This applies to every trigger.
  - `--screenshot` with `--scripts` keeps Wilbur out of trigger tests for the first 0.5 s: `--at` can start him inside a trigger, and `TeleporterHubStation` only finishes `Initialize` after 0.5 s.
  - ❓ Not found yet: what unlocks a locked destination (`Context_Yard`, `Context_TrainRoom`: `destInitiallyActive=False`, no per-destination enable message in the `.AP`), and what activates `teleporter_dinning` (`startActive=False`). The `TP_*` items granted by `addInventory` are read by no script; presumably the menu/HUD uses them.
- **Viewer debug tools:** `--dest <Context_name>`, `--give <item>` or `<item=count>`, `--set-global <k=v>`, `--mission-complete <name>` (only `GetMissionState` reads it), `F7` state dump, and `game_state:` summary line on `--screenshot`.

## E23 additions (state re-entry, swinging doors)

- **State re-entry:** a `jmp` from the main thread's base frame into another function relabels the frame (`ScriptInstance::follow_state_jump`), because that is how compiled scripts leave a state (`GoDamage` → `jmp Idle`). Before, returning a state name the thread had left by `jmp` was ignored as "already there". Jumps inside a called helper (deeper frames) don't relabel, so a polling loop waiting in a helper isn't restarted.
- **Angle natives:** `ActorGetRotationY(actor)` = world yaw (`base_yaw + rot[1]`, wrapped to (-π, π]); `AngleDelta(a, b)` = wrapped `a - b`; `NormalAngle(a)`; `Sign(x)` (float -1/0/1); `RotateToYVel(actor, yaw, rad/s)` turns the short way to a world yaw over `|Δ| / speed` seconds through `rot_target`. All match their import-table stack deltas.
- **`ActorState::base_yaw`:** the placed yaw of objects positioned by a `0x60` node (not cast characters, whose `rot[1]` is an absolute facing). `rot` stays relative to the placed pose because that is what the renderer and collision rotate about the node position. Side and facing vectors now include `base_yaw`.
- `mtr vm scan`: unknown native calls 191,988 → 191,522 (per-level sums), 0 faults.

## E19 additions (game camera & path natives)

- **Path & `PathFollower` natives (`WorldHost`, K5):** backed by the level's `0x210` B-splines (`vm` scan, all of E19: `real 263,758 -> 265,563`, `unknown 21,406 -> 19,601`, 0 faults. `a1_subbasement3` unknown rose 174 -> 4,670 because its 5 CameraBots now patrol their paths and reach `CameraBotUpdateSpotlight` every frame): `Path_GetPathByName(name) -> handle`, `Path_Length(path) -> f32`, `Path_PointFromT(path, t) -> vec3`, `Path_PointFromDistance(path, d) -> vec3`, `Path_NearestDistance(path, x, y, z) -> f32`, `Path_TangentFromT(path, t) -> vec3`, `Path_TangentFromDistance(path, d) -> vec3`, `PathFollower_SetPath(actor, path)`, `PathFollower_GetPath(actor)`, `PathFollower_Go(actor)`, `PathFollower_Stop(actor)`, `PathFollower_SetPosition(actor, x, y, z)`, `PathFollower_SetDistance(actor, d)`, `PathFollower_GetDistance(actor)`, `PathFollower_SetCurrentSpeed(actor, s)`, `PathFollower_GetCurrentSpeed(actor)`, `PathFollower_SetTargetSpeed(actor, s)`, `PathFollower_GetPoint(actor, d) -> vec3`, `PathFollower_GetT(actor)`, `PathFollower_GetTangent(actor)`, `PathFollower_IsAtEndPoint(actor)`, `PathFollower_PlaceActor(actor)`.
- **Path follower cameras (K13):** `ActorActivatePathFollowerCam(actor)` and
  `ActorDeactivatePathFollowerCam(actor)` start and stop a `pathfollowercam.sx` camera. The
  `SetPathCam*` calls before them only set it up (see "Camera data" in `formats.md`). Before K13,
  every `SetPathCam*` call started a camera on the level's *first* path, so in most levels an
  unrelated path took over the view at load. A `PathFollower` on a periodic path now loops (our
  reading of the closed flag, not stated by the data).
- **Argument orders checked at call sites:** `SetGeneralCamPositionAndTarget(0, "General", ex, ey,
  ez, tx, ty, tz)` at all 4 call sites (`a2_prometheus.sx`, `a3_industries.sx` ×2,
  `actionfigureviewer.sx`). `CameraShake(a, b, c, x, y, z)`: call sites pass `(0.3, 0.3, 4.5, 1, 0,
  1)`, `(0.8, 0.7, 3.5, 1, 0, 1)`, `(2, 1, 3, 1, 1, 0)`, and `(0, amp, 3, 1, 1, 0)` every frame. The
  reading `(duration s, amplitude m, frequency Hz, axis flags)` is a guess.
  `CameraShakeSimple(0.6, 0.3, 200)` and `(0.1, 0.05·m, 20·m)`: the third argument is not on the
  same scale as `CameraShake`'s, so ❓.
- **Camera natives (`GameCamera`, K7–K10):** `SetPathCamTimeActive(t)` / `SetPathCamTarget(actor)` / `SetPathCamTargetPoint(x, y, z)` / `SetPathCamProperties` (K8), `SetMainCameraByName(idx, name)` / `SetGeneralCamPositionAndTarget(idx, name, ex, ey, ez, tx, ty, tz)` / `CameraSetBossCamTarget(idx, actor)` / `CameraSetBossCamSourceDistance(idx, dist)` (K9), `CameraGetPosition()` / `CameraGetFacingVector()` / `CameraGetFocalPoint()` / `CameraShake(dur, amp, freq, x, y, z)` / `CameraShakeSimple(dur, amp, freq)` (K10; shake argument units/meanings inferred from `ExplodingTank.sx`, `Prometheus.sx`, `rock.sx`, `lizzythrone.sx`).
- **Prometheus `General` arena camera (E20 K10–K11):** `a2_prometheus.sx` calls `SetGeneralCamPositionAndTarget(0, "General", ...)` in `Init` and every frame in `Main` (`Async__SetCameraPos`) without ever calling `SetMainCameraByName("General")`, while `[trigger_volume]` (`entrycmd/message=gocamera`) starts `[camera]` (`pathfollowercam.sx`, `gm_intropath`, `6 m/s`, `end delay 0 s`). `GameCamera` now activates `ScriptedMode::General` on `SetGeneralCamPositionAndTarget` and evaluates `path_cam` before `scripted` so `gm_intropath` plays first and `General` takes over cleanly afterward. 🔍 **This is a guess, not a decoded mechanism:** no script or data was found that switches the game to the General camera here. Evidence against it as a general rule: `a3_industries.sx` (`GameOverCamera`) calls `SetMainCameraByName(0, "General")` *before* setting the pose. In practice the rule only changes `a2_prometheus`: the other callers either switch explicitly first (`a3_industries` game over, `actionfigureviewer`) or are never called (`a3_industries` `UpdateCamera`).
- **Cutscenes (E20 K8):** `PlayCutScene(path, skippable)` triggers `CutscenePlayer` (skipping cleanly if the `.cut` file is absent, as with `guardian_bighit.cut` / `guardian_defeated.cut`), locks gameplay input (`Enter` skips), and `IsCutScenePlaying()` returns `1` while playing / `0` when finished or skipped.

## Enemy AI (`mtr ai survey`, E24 K1)

Surveyed across `data/scripts/*.sx`, all 27 `<level>.AP` files (including spawner `stN/ai=...` placements), and `data/var/weapons/weapons.lib`:

| Script | Placements | States / Dispatch | AI / Nav Natives | Weapons (`AiwAddWeapon` → `weapons.lib`) | `.AP ai/*` keys |
|---|---|---|---|---|---|
| `antsmall.sx` | 75 (`a2_altfuture` 34, `a2_altfuture_warehouse` 14, `a2_oldtown` 13, `a2_lizzy` 6, `a2_altfuture_warehouse2` 5, `chargeball` 2, `a2_oldtown2` 1) | `ChangeState` / `StatePicker` (19 top-level fns, 10 `Handle_*`) | 41 (`Aip*`, `Aib*`, `Aic*`, `Aie*`, `Aim*`, `Aiw*`, `UseNavMesh_*`) | `sniperant` → `var/weapons/weapon23.var` (`proj=snipeshot`, `rof=0.75`, `speed=7`, `fuse=2`, `dmg=25`) | `ai/overridefade` (75: `0`) |
| `armyant.sx` | 45 (`a2_altfuture` 15, `a2_lizzy` 14, `a2_oldtown2` 11, `a2_altfuture_warehouse2` 4, `a2_oldtown` 1) | `ChangeState` / `StatePicker` (17 top-level fns, 15 `Handle_*`) | 38 (`Aip*`, `Aib*`, `Aic*`, `Aie*`, `Aim*`, `Aiw*`, `UseNavMesh_*`) | `antspit` → `weapon24.var` (`proj=spittal`, `speed=20`, `dmg=25`), `lantspit` → `weapon53.var` (`proj=lspittal`, `speed=20`, `dmg=25`) | `ai/overridefade` (45: `0`) |
| `sentry.sx` | 22 (`a1_subbasement2` 16, `a1_subbasement` 3, `a1_subbasement3` 3) | `ChangeState` / `SwitchToSubstate` (29 top-level fns, 12 `Handle_*`) | 38 (`Aip*`, `Aib*`, `Aic*`, `Aie*`, `Aim*`, `AiwCreateAoe`/`AiwAllowFriendlyFire`, `UseNavMesh_*`) | none (`AiwCreateAoe` melee/taser) | `ai/overridefade` (22: `0`) |
| `hoplight.sx` | 10 (`a2_magma_interior` 6, `a2_magma` 4) | `ChangeState` / `StatePicker` (29 top-level fns, 6 `Handle_*`) | 34 (`Aip*`, `Aib*`, `Aic*`, `Aie*`, `Aim*`, `Aiw*`, `UseNavMesh_*`) | `cannon` → `var/weapons/weapon42.var` (`proj=cannonball`, `rof=0.75`, `speed=20`, `fuse=2`, `dmg=25`) | `ai/overridefade` (10: `0`) |
| `zumzat.sx` | 14 (`a1_robinsonhouse_ext` 9, `a1_robinson` 5) | `ChangeState` / `SwitchToSubstate` (22 top-level fns, 5 `Handle_*`) | 25 (`Aip*`, `Aib*`, `Aic*`, `Aie*`, `Aim*`, `UseNavMesh_*`) | none | `ai/overridefade` (14: `0`) |
| `bug.sx` | 38 (`a2_lizzy` 38) | `ChangeState` (27 top-level fns, 9 `Handle_*`) | 11 (`Aip*`, `Aib*`, `Aim*`, `Ains*`) | none | none |
| `spike.sx` | 26 (`a1_robinson` 8, `a2_robinson` 8, `a3_robinson` 8, `a1_robinsonhouse_ext` 2) | 9 `*__Enter` states (`Cutscene`, `React_*`, `Wait`, `Yell`, `YellWait`) | 4 (`AinmSetNavSpeed`, `AipSetAlert`, `AipSetHearingRadius`, `AipSetVisualRadius`) | none | `ai/missionName` (`dimitri`, `spike`), `ai/npcSubType` (`0..1`) |
| `robotscrewball.sx` | 15 (`a2_magma` 9, `a2_magma_interior` 6) | 50 `*__Enter` states (`Patrol`, `Attack*`, `Combat_*`, `React*`, `Explode*`, `TubeControl`) | 8 (`AimSetAiSpyText`, `Aiw*`) | `rsb_cannon_lobbed` → `weapon62.var` (`proj=rsb_cannon_aoe`, `rof=0.1`, `dmg=50`, `rad=1`) | 15 `ai/*` keys (`attackDrillSpeed=6`, `attackDrillTime=2`, `attackInnerRadius=2`, `attackOuterRadius=7`, `deathMessage*`, etc.) |

## E24 additions (Enemy AI, navmesh, spawners & AI weapons)

- **Perception (`Aip*`):** `AipSetAlert`, `AipSetVisualRadius`, `AipSetHearingRadius`, `AipSetMinAggroRadius`, `AipSetFov`, `AipSetDeactive`, `AipReset`, `AipInsight` (radius + FOV + `CollisionWorld` eye-level LOS), `AipDistanceSqrd`, `AipGetTargetPosition`, `AipTargetHandle`, `AipGetLastKnownDot`, `AipGetRecentContact`, `AipLastCollisionTime`, `AipLastEnemyCollisionTime`, `AipGetHeadingTo`, `AipGetAtLeastOneStimulis`.
- **Navigation (`UseNavMesh_*`, `Ainm*`, `Aib*`, `Aic*`, `Ains*`):** `NavWorld` (`crates/mtr-vm/src/nav.rs`) backed by `0x0284` world navmesh triangles/adjacency (A* corridor waypoint steering in `WorldHost::advance`); `MoveForward`, `MoveStop`, `UseNavMesh_Init/Activate/Deactivate/SetTarget/SetTargetActor/SetGoalRange/SetWaypointRange/GetPointOnMesh/GetPointOnMesh_Y`, `Ainm*`, `AibSetDeactive/SetGroundMaxTurnSpeed/StopTurning`, `AicSetTerrainCollisions`, `Ains*`; `ScriptRuntime::step_ai_terrain_collision` resolves wall `push_out`, floor gravity/snap, and enemy-player contact.
- **AI weapons & combat (`Aiw*`, `Aie*`, `CombatSystem`):** `VarLib::lookup_weapon` parses `weapons.lib` projectile/damage/ROF/range fields; `AiwAddWeapon`, `AiwSelectWeapon`, `AiwWeaponControlEnabled`, `AiwSetTargetActorWithOffset`, `AiwUseWeaponForRounds`, `AiwUseWeaponAtWill`, `AiwCreateAoe`, `AiwAllowFriendlyFire`, `AiwEnableTargetTracking`, `AieSfxPlay`; `CombatSystem::fire_enemy_projectile` / `fire_enemy_aoe` damage Wilbur (`MunitionImpactActor(ai)`).
- **Spawners, death, & animation/path fixes:** `Spawner*` + `ActorCreateFromParameters*` spawn dynamic enemies (`spawn_with_handle`), `take_new_cast` loads `model_name` DBL + `.mdb` per handle (`actor_handle`), `ActorMarkForDeath` / `ActorMarkForDeathForced` trigger death, `AttachComponent("PathFollower")` binds `orien_path`/`path_name` + `path_target_speed` and stops open paths at endpoint, `AnimFrame` tracks 30 fps elapsed action/motion frames, and `AimSetAiSpyText` / `--ai-trace <pattern>` trace AI state headless.
- **K10 fixes (review):**
  - `0x18` is `abs`; `AngleDelta(from, to)` returns `wrap(to - from)` (Prometheus.sx and
    robotscrewball.sx compute `end = start + AngleDelta(start, end)`).
  - **Action layer (stand-in for anim scripts).** The `.AP` `anim1` scripts
    (`data/characters/*.sx`) are not run. They hold one function per action, e.g. `fn BlAr`:
    `SG_StartMotion("BACKLEFT_ACROSSRIGHT", 0, 0, 0)`, wait for `MotionEnded`, then
    `EndAction("BlAr")`. `sx_ops::action_start_motions` reads that table statically: in all 50
    anim scripts, 368 of the 559 `SG_StartMotion` call sites pass a literal motion. The other
    191 are shared helpers that pass a variable (7 per file). `StartAction` plays that motion
    (else the `RegisterActionAnim` one), and the action stays in progress for the clip's length
    (`ActionInProgress`, `EndAction`, `EndGroupActions`, `MotionEnded` are real). Without a clip
    it lasts 0.5 s (guess). Wilbur is excluded.
  - `MoveToPoint(x, y, z, speed)`: the 4th argument is a speed (scripts pass variables named
    `speed`, `Roam__speed`, `navSpeed`). Unit read as m/s (guess).
  - Body turning and perception are now from Wilbur.exe (R1 K4b; see the movement bullet
    below). Still guessed: the sight candidate (Wilbur), the eye height (0.8 m), and that
    teammate alerts are always sent.
  - `ActorGetUpVector` returns `(0, 1, 0)`; `AiwCreateAoe` uses the `weapons.lib` radius and
    damage (fallback 2.0 / 20, guesses).
  - Viewer guesses: enemy-player contact is edge-triggered within 0.85 m; enemy body radius
    0.45 m; enemy fall speed 9.8 m/s; Wilbur gets 1 s of invulnerability after an AI hit
    (wilbur.sx sets none itself).
  - Not modelled: root motion (pivot animations rotating the body).
- **E25:** `AiState::has_body` is set when an actor calls an `Aib*` native or
  `AicSetTerrainCollisions`. The viewer makes those actors solid to each other and to Wilbur
  (see the E25 card in ROADMAP).
  - After K10, `mtr vm scan`: 247/247 clean, 0 problems; standalone natives called
    `351,623 → 333,562` (real 288,848, stub 20,014, unknown 24,700). Fewer calls, because
    actions and motions now end, so wait-loops on `MotionEnded` / `ActionInProgress` finish. 27
    levels: real 3,008,815, stub 191,728, unknown 122,804, 0 faults.
- **`mtr vm scan`:** `247 scripts: 247 clean (1 finished, 246 running), 0 problems`; standalone `unknown` fell `28,918 → 26,347`; across 27 levels: `real=2,980,694`, `stub=219,340`, `unknown=122,437` (down from `191,522`), `0 problems`.

## S3 additions (states, animation scripts)
- **Current state:** a state can run on into the next function without a jump
  (`messagecombiner.sx` `Recount` → `SleepForever`), so the state is the function the base frame's
  code has reached, not the one it started in.
- **Animation scripts:** an actor with an `anim1` script and no `ai` runs that script. With both,
  `anim1` is still only read for motion names.
- **`AiwSelectWeapon`** takes a name or an index in the order weapons were added.
- `GetBonePosition`, `GetBoneEndPosition` and `GetBoneDirection` are stubs: the actor's position and
  facing (a `gun` bone is 0.6 m up).

## V1 additions (arrays, delays, restarting)
- **Arrays** are flat slots (see formats.md, `0x4C`). Before, only element 0 of a name list was seen
  (`Ladder1_1` but not `Ladder1_2`..`_5`).
- **`commandDelay`** delays one command, not its sub-commands.
- **Dying** resets objects by `cpName`, restarts their scripts and runs their initial commands again
  (`WorldHost::reset_to_checkpoint`; addresses in exe-notes.md).

## Still open

- **Remaining `.AP` command types:** `eopcmd`, `trigcmd`, `activateCmd`, `allReceivedCmd`, and `commandN` edge cases.
- **Which warps the real game allows** is only approximated: L follows the message chain, but whether a trigger box is physically reachable isn't checked.
- **`.var` parameter preloading:** `ParmGet*` keys not in `.AP` (e.g. `WalkToRun`) still fall back to defaults (`~36.7%` of `ParmGet*` calls).
- **Cutscenes:** `PlayCutScene` is logged only (needs F11).
- **Combat & gadget natives (E9b):** `ActorIsWeaponSelectedAndVisible`, `TargetSelectActive`, `TargetRelativeModeActive`, `SetInvulnerable`, `GetMunitionImpactFourCCInt`, `GetMunitionImpactIntersection`, `GetMunitionImpactDamage`, `GetHitReactParameters`, plus logged `DisassemblerFX*` stubs (`DisassemblerFXStart`, `DisassemblerFXReset`, `DisassemblerFXSetAlpha`, `DisassemblerCrateCableHack`).
- **Remaining `unknown` natives (`3.7%` across levels; `26,347` standalone):** mostly minigame-specific helpers (`CBHud*`, `DigDug*`) and remaining character-specific natives.
- **Math natives checked against the exe (R2):** `min`, `max`, `Clamp`, `SameSign`, `MoveToZero`, `LinearMap`, `LinearMapClamped`, `SmoothMap`, `InterpolateCubic`, `InterpolateCubicVec3`, `InterpolateCubicDerivativeVec3`, `Vector3CrossProduct`, `Vector3Rotate`, `Vector3RotateAxisAngle`, `Matrix3x3Multiply`, `MultiplyVector`, `SetRow0/1/2`, `GetFacingVector`, `Matrix3x3Rotate`, `AngleDelta`, `StrChar`, `SpawnerGetHeadingFromLookAtPoint`: each was run in a CPU emulator on the original handler (a local study script (not published), local unpacked exe) for 25 random inputs and our `WorldHost` gave the same results. `Matrix3x3RotateAxisAngle` is still a stub that returns its matrix.
- **Cheap natives from Wilbur.exe (R1):** `sin`/`cos`/`asin`/`acos`/`sincos`/`sqrt`/`exp`/`pow`/`mod`/`frac`/`floor`/`ceil`/`round`/`trunc`, `StrCmpI`, `Hash*`, `ActorIsValid`, `ActorGetInstanceName`, `ActorGetPositionY`, `ActorGet/SetVelocity`, `ActorGetScale`/`ActorScale`, `FindActorByInstanceNameNoAssert`. Level `unknown` calls 74,025 → 28,123. Hash internals and what integrates `ActorSetVelocity` are guesses (stored only). Details in docs/exe-notes.md "Cheap natives".
- **R3/R4 natives:** exe signatures for `AicbtRemoveTarget`, `CameraBotUpdateSpotlight`, `NavMeshTestPoint`, `GetGroundHeightBelowPointExclude`, `StreamUpdatePosition`, `GetBonePosition` and the sniper-ant natives (the heuristic had split several of them wrongly). `GetGroundHeightBelowPointExclude` uses the viewer's collision through `WorldHost::set_ground_checker`; `NavMeshTestPoint` and `GetBonePosition` are stubs (no navmesh or skeleton in the host). Level `unknown` 28,123 → 6,633.
- **Guesses added in R2 (labelled in code):** `ActorGetOrientation`/`ActorGetBodyToWorld`/`InstanceGetBodyToWorld` build a yaw-only matrix from the actor's facing; script arrays (`ArrayCreate`/`Add`/`Get`/`Size`/`Remove`/`Clear`/`Destroy`) are float lists, `ArrayRemove` keeps order.
- **Movement from Wilbur.exe (R1 K4b):** `MoveToPoint` follows the `SimpleGroundController` (horizontal direction, capped by the max forward speed, default 5, slowed by 4·d² inside 0.5, speed 0 stops); `SetGroundMaxForwardSpeed`/`SideSpeed`/`Speed`/`Speeds` set those caps; `AnimFrame` is 30 fps rounded to the nearest frame.
  - Turning, in rad/s:
    - `MoveToPoint` turns the actor toward its point at the ground controller's max turn
      speed (`SetGroundMaxTurnSpeed`, default 1200).
    - An active body (`AibSetDeactive(0)`) faces the perception target at that speed while it
      isn't moving and has no turn command.
    - `AibTurnToPoint` faces a point at the same speed.
    - `AibTurnAtSpeed(v)` spins until `AibStopTurning`, which also zeroes the movement.
  - Perception runs every frame (`WorldHost::perception_update`), the way Wilbur.exe's
    `AiPerception` does:
    - a sight scan every 0.1 s, against the radius, FOV and line of sight;
    - a sighting sets alert;
    - hearing Wilbur's shots, his hits, teammate alerts and the `.AP` perception messages
      give stimuli.
    - `AipInsight` only reads the result.
    - With nothing perceived, `AipGetTargetPosition` is (0, 0, 0) and `AipDistanceSqrd` is
      10000.
  - Details in docs/exe-notes.md K4b.
- **Native stack effect (R2):** after a native call the VM pushes exactly `sig.ret` values (missing ones padded with zeros of the declared type, extras dropped). Before, it pushed whatever the host returned. `AieSfxStopAll` is 0/0 (it was 1/1 and made `antsmall.sx` underflow after `SideSpinFinish`).
