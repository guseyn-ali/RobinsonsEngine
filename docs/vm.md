# Script VM (`mtr-vm`)

`crates/mtr-vm` is a pure, panic-free cooperative bytecode interpreter for Meet the Robinsons `.sx` (`SLNG`) scripts. It depends only on `mtr-formats` and `thiserror` — no GPU, audio, or filesystem I/O.

## Core components

- **`value.rs` (`Value`)**: Dynamic script values (`Int(i32)`, `Float(f32)`, `Str(String)`, `Handle(u32)`, `Unknown`) with coercion helpers (`as_bool`, `as_i32`, `as_f32`, `as_str`, `as_handle`).
- **`lib.rs` (`ScriptInstance`, `ScriptWorld`)**:
  - `ScriptInstance::new(name, &SxScript, self_handle)` initializes `0x4C` global/local slots and `0x5C` function map.
  - Entry point: every script begins at `word 0` (`<entry_0>` when unnamed, or the `0x5C` function at word 0 in 32 of 247 scripts).
  - Cooperative coroutines: `wait` (`0x2F`) suspends for `dt` seconds; `yield` (`0x32`) suspends until the next `step(dt)`.
  - Calls and frames: supports `call` (`0x27`), `return` (`0x29`), `ret` (`0x2E`), negative `i16` parameter slots, `load_array`/`store_array` (`0x01`/`0x08`), and `i2f` (`0x18`).
  - Approximate opcodes (`0x07`, `0x2A..0x2D`): execute with their proven stack effects and increment `approximate_ops` instead of guessing semantics. `0x0A` is `swap` (E17; see docs/formats.md).
  - **Opcode fixes (E17, proven, see docs/formats.md):** `0x0D` is `<=` and `0x0E` is `>` (they were swapped), and `0x1C` ends `||` chains without negating (it was run as `!`). Before this, every `||` condition in the game ran inverted. One visible effect: the science fair kids in `human.sx` hid themselves in lockers right after appearing (9 hide/unhide pairs at `--time 3`; now only the 3 story kids, `sciencegeek1`/`2` and `hallpasskid`, hide).
  - **States (E17, high confidence):** a message handler or state loop that returns the name of a function in the same script switches the script's main thread to that function; `""` means stay. Across the install, handlers returning a string return `""` 300 times and a same-script function name 344 times (1 other). Trigger scripts depend on it: `walkintrigger.sx` returns `"Busy"` to start polling `TriggerBox_ActorCount`.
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

## Still open

- **Remaining `.AP` command types:** `eopcmd`, `trigcmd`, `activateCmd`, `allReceivedCmd`, and `commandN` edge cases.
- **Which warps the real game allows** is only approximated: L follows the message chain, but whether a trigger box is physically reachable isn't checked.
- **`.var` parameter preloading:** `ParmGet*` keys not in `.AP` (e.g. `WalkToRun`) still fall back to defaults (`~36.7%` of `ParmGet*` calls).
- **Cutscenes:** `PlayCutScene` is logged only (needs F11).
- **Remaining `unknown` natives (`7.2%`):** mostly AI navigation (`Ains*`, `UseNavMesh_*`) and minigame-specific helpers (`CBHud*`, `DigDug*`).
