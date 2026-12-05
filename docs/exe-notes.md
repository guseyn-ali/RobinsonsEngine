# Wilbur.exe study notes (R1)

What the original executable tells us, for checking our own guesses. **Notes only**: nothing
from the executable is in this repository except names, addresses, constants and our own
descriptions. The executable, unpacked copies, disassembly and Ghidra projects stay local in
`extracted/` (ignored). Never paste decompiled or disassembled code here.

Evidence key, as in [formats.md](formats.md): ✅ read directly in code / 🔍 likely / ❓ guess.
All addresses are virtual addresses in the unpacked image (image base `0x400000`).

## The build we studied

| | |
|---|---|
| File | `Wilbur.exe`, 6,287,360 bytes, file date 2016-05-05 |
| MD5 | `5f6b81846723a197925ca41a3d950bae` |
| SHA-256 | `269c8fefd5b8a571b3f24ea068f1432f0d3a80feba597024ba18043c9f6c0a50` |
| PE timestamp | `0x45E580BB` = 2007-02-28 13:16:43 UTC, MSVC 7.10 linker |

Other install files: `Launcher.exe` (MFC settings and disc-check front end; starts
`Wilbur.exe -launchit`) and `binkw32.dll`. Neither was studied further.

How the analysable copy was made is not part of the public repository.

## K3: Script natives ✅

Full table: [exe-natives.md](exe-natives.md).

### Registration ✅

Each native is registered with the byte pattern `push handler; push "Name"; mov ecx, 0x731B88;
call register` (`68 <u32> 68 <u32> B9 <u32>`). There are 1,222 registrations into the
registry object `0x731B88`:
- 529 sites are in `.text`;
- 692 sites have been moved into `.securom`;
- 1 site is in `.memory`.

The handler addresses always point into `.text`, so the moved sites still give the
name → handler map. A few other objects use the same pattern for non-native names (8 into
`0x728810`, file and display names).

a local study script (not published) lists them.

**Of the 840 natives the game scripts call, 837 are registered.** The three that aren't
(`ChangeAvatarClothes`, `ResetAvatarClothes`, `Participant_GetTeam`) don't appear anywhere
in the executable. Those script calls can never have worked in the shipped game, so our VM
can treat them as no-ops.

### VM stack API ✅

Handlers take one argument, the script context, and use these helpers on it. Stack values
are 8 bytes, `{tag, value}`: tag 0 = int, 1 = float, 2 = string. The stack top counter is at
`[ctx+0x1C]` and the value array at `[[ctx+0x8]]`.

| Address | Does |
|---|---|
| `0x57F1D0` | pop int (a float is converted to int) |
| `0x57F200` | pop bool (int or float ≠ 0) |
| `0x57F250` | pop float (an int is converted; any other tag gives the constant at `0x6A6498`) |
| `0x57F280` | pop string (anything else gives null) |
| `0x57F2A0`, `0x57F2C0` | pop raw value / pop tagged value into a struct |
| `0x57F4B0`, `0x580F00` | pop int (variants) |
| `0x580D50` | pop vec3 (3 floats) |
| `0x580E10` | pop vec4 (4 floats) |
| `0x57F550` | push int |
| `0x57F100` | push float |
| `0x57F130` | push string |
| `0x57F160` | push vec3 |
| `0x57F500` | push actor (writes the actor's id from `actor+0x1A8`, or 0 for none) |

The handler pops its **last argument first**. The bytecode interpreter loop is at
`0x57F8A0`; it has 8 pops and 29 pushes inline, which is where to look for opcode questions
in K4.

### Arity and return count per native

a local study script (not published) follows each handler's control flow from its entry:
- it follows calls up to 4 deep and reads jump tables;
- it records the pop/push count on every path to `ret`;
- a path that enters `.securom` is marked unreadable.

I then compared the result with `mtr_vm::natives::signature(name, stack_delta)`, which is
what our VM uses. To get those values I ran a throwaway program that prints `signature()`
for every name and delta `mtr sx natives` reports.

**Results** for the 840 natives the scripts call:

| Count | Outcome |
|---:|---|
| 470 | ✅ agree exactly |
| 159 | 🔍 one of several paths agrees (usually the other path is an early exit, e.g. "actor not found → push nothing") |
| 141 | ❓ unconfirmed: the handler runs through SecuROM code, or it's variadic (`BufferSize`, `PackBuffer`) |
| 67 | ❌ **differ** |
| 3 | not in the exe |

All 67 that differ have the same net stack change as ours (`pushes − pops`; checked by
script). For example `GetHitReactParameters` is `0/6` in ours and `1/7` in the exe, +6
both ways. So in all 67 the *signature* had the right net change but split it wrongly between
arguments and results. (R2 found one more effect: our VM pushed whatever the host returned,
whatever the signature said, so host-implemented ones such as `Path_PointFromT` really did
leak stack slots.) The host then sees the wrong arguments, and the script gets a leftover argument
instead of the result.

**Hand-checked** (straight-line handlers, no branches):

| Native | Exe | Ours |
|---|---|---|
| `min`, `max` | pop 2 floats, push float (2/1) | 1/0 |
| `IsStreamedActorDataReady` | pop int, push int (1/1) | 0/0, marked "Proven" |
| `SpawnerGetHeadingFromLookAtPoint` | pop 2 vec3, push float (6/1) | 5/0, marked "Proven" |
| `GetHitReactParameters` | pop actor, then push int, float, float, vec3, actor (1/7) | 0/6 (set in E9b K11) |
| `MoveToPoint` | pop float (speed), then vec3: (x, y, z, speed), 4/0 | ✅ confirms E24 K10 |
| `AngleDelta` | pop b, pop a, push wrap(b − a): wrap(to − from) | ✅ confirms E24 K10 |

**The 67 that differ, by kind.** Most are math, path and vector helpers that our delta
heuristic split wrongly:

| Native(s) | Exe | Ours |
|---|---|---|
| `Clamp` | 3/1 | 2/0 |
| `LinearMap`, `LinearMapClamped`, `SmoothMap` | 5/1 | 4/0 |
| `Vector3CrossProduct`, `Vector3Rotate` | 6/3 | 3/0 |
| `Path_PointFromT`, `Path_PointFromDistance`, `Path_TangentFromT`, `Path_TangentFromDistance`, `PathFollower_GetPoint`, `PathFollower_GetTangent` | 2/3 | 0/1 |
| `Matrix3x3*` | e.g. `Multiply` 18/9 | 9/0 |
| `ActorGetOrientation`, `ActorGetBodyToWorld`, `InstanceGetBodyToWorld` | 1/9 (actor in, 3×3 matrix out) | 0/8 |
| `ActorCategoryPositiveMatch`, `HasComponent`, `HasProperty`, `HasVoiceSet`, `Affliction_Afflicted` | 2/1 (actor, name) | 1/0 |
| `GetPropertyFloat` | 2/1 | 1/0 |
| `GetPropertyVector` | 2/3 | 0/1 |
| `ShowHud`, `ViewLock`, `FadeIn`, `JukeboxNextTrack`, `CBHudStop`, `HamsterBallStart`, MiniHamster HUD calls | 0/0 | 1/1 |

The full list is in [exe-natives.md](exe-natives.md) (status ❌).

**Limits:**
- Kinds (`int`/`float`/…) come from the helper used. An `int` pop also accepts floats.
- Paths count *possible* pops/pushes; they don't prove which path a given call takes.
- Calls through function pointers inside a handler aren't followed (flag `indirect-call`).
  A ❌ with that flag deserves a manual look before we change our signature.
- SecuROM-routed handlers (❓) need another source of evidence.

## R2: Checking handlers in an emulator ✅

a local study script (not published) runs one native handler from the local unpacked exe in the
unicorn CPU emulator. Only `.text`, `.rdata`, `.data` and `.data1` are mapped; the run stops
with an error if execution leaves `.text`, so SecuROM is never executed. The handler gets a
fake script context whose stack holds the typed arguments, and the script prints what it
pushed. This is only useful for self-contained handlers (math, vectors, strings).

Checked this way, each with 25 random inputs against our `WorldHost`: `min`, `max`, `Clamp`,
`SameSign`, `MoveToZero`, `LinearMap`, `LinearMapClamped`, `SmoothMap`, `InterpolateCubic`,
`InterpolateCubicVec3`, `InterpolateCubicDerivativeVec3`, `Vector3CrossProduct`,
`Vector3Rotate`, `Vector3RotateAxisAngle`, `Matrix3x3Multiply`, `MultiplyVector`,
`SetRow0/1/2`, `GetFacingVector`, `Matrix3x3Rotate`, `AngleDelta`. Formulas found:

| Native | Result |
|---|---|
| `LinearMap(x, a0, a1, b0, b1)` | `b0 + (x − a0)/(a1 − a0)·(b1 − b0)`; `Clamped` clamps to the output range |
| `SmoothMap` | as `LinearMap`, with t clamped to [0, 1] and smoothstep `t²(3 − 2t)` |
| `InterpolateCubic(a, b, t)` | `a + (b − a)·smoothstep(t)`; the derivative is `(b − a)·6t(1 − t)` |
| `Vector3Rotate(v, angles)` | `v × E(angles)`, E from the Euler builder at `0x4F2530` |
| `Vector3RotateAxisAngle(v, axis, deg)` | quaternion `(axis·sin(θ/2), cos(θ/2))`, θ in degrees, axis not normalised |
| `Matrix3x3Rotate(M, ax, ay, az)` | `M × (Ry·Rx·Rz)`, the only order of the six that matched |
| `MultiplyVector(M, v)` | row vector `v × M` |
| `GetFacingVector(M)` | row 2 |
| `SpawnerGetHeadingFromLookAtPoint(from, to)` | `atan2(dx, dz)` |

### Found in the window test: hidden stack leaks
In the owner's window test, an ant (`antsmall.sx`) faulted with a stack underflow right after
its `SideSpinFinish` attack, on R2 but not on main. Cause: on main the ant's stack had leaked
to **4,574 values** by then, from the wrong signatures R2 fixed. That leak hid another wrong
signature: `AieSfxStopAll` was 1/1 by the delta heuristic, but its handler (`0x537b30`) is 0/0
on its direct path and the script's stack change is 0. Fixes: `AieSfxStopAll` is 0/0, and the
VM now makes every native call's stack effect match its signature (it pads missing results
with zeros and drops extras), so a host bug can't unbalance a script again. A whole-install
`mtr vm` run with a temporary check found no host returning a different count.

## Cheap natives ✅ (the hash table itself is behind SecuROM)
High-volume natives that were unknown to our VM. Their handlers are short stack code. Tags:
**E** = run in the emulator (a local study script (not published)), **R** = read from the code,
**G** = guess.

| Native | Handler | Stack | What it does |
|---|---|---|---|
| `sin` `cos` `asin` `acos` `sqrt` `exp` | `0x682ad0`..`0x682c70` | 1/1 | x87 ops in extended precision, rounded once to f32 (E: sin 0.5, asin 0.5; acos(-1.25) = π; sqrt(-4) = NaN). asin out of range enters the CRT error path: clamp is G |
| `sincos` | `0x682bf0` | 1/2 | sin, then cos (E) |
| `pow` | `0x682c30` | 2/1 | CRT pow (E: 2^10, 9^0.5) |
| `mod` | `0x682d30` | 2/1 | fmod; sign of the dividend (E: 7.5,2 → 1.5; -7.5,2 → -1.5; 7,-3 → 1) |
| `frac` | `0x682d70` | 1/1 | x - trunc(x) (E: -1.25 → -0.25; constant 1.0 at `0x6bbca8`) |
| `floor` `ceil` | `0x682ca0` `0x682cd0` | 1/1 | CRT floor `0x62b320`, ceil `0x62b7a0` (R; CRT bodies jump into SecuROM) |
| `round` | `0x682d00` | 1/1 | floor(x + 0.5), constant at `0x6a662c` (R) |
| `trunc` | `0x682da0` | 1/1 | x ≥ 0 → floor, else ceil (R) |
| `StrCmpI` | `0x536660` | 2/1 | CRT `0x63599d`, read as `_stricmp` (R/G) |
| `HashCreate` | `0x4a2d40` | 0/1 | new table handle; the counter starts at 1 (R) |
| `HashFind(h, key)` | `0x4a2d60` | 2/2 | found flag, then value; the value is 0.0 when not found (R) |
| `HashAdd(h, key, v)` | `0x4a2ed0` | 3/1 | ok flag (R); overwriting an existing key is G |
| `HashRemove(h, key)` | `0x4a2f20` | 2/1 | ok flag (R) |
| `HashClear(h)` / `HashDestroy(h)` | `0x4a2f50` / `0x4a2f70` | 1/0 | (R) |
| `ActorIsValid(id)` | `0x5bff80` | 1/1 | 1 if an actor has that id (R) |
| `ActorGetInstanceName` | `0x5bf200` | 1/1 | name string of the actor's instance (`instance+0xd0`) (R) |
| `ActorGetPositionY` | `0x5be4c0` | 1/1 | position y (`actor+0x5c`), 0.0 without an actor (R) |
| `ActorGetVelocity` / `ActorSetVelocity` | `0x5be6a0` / `0x5be6c0` | 1/3, 4/0 | read/write `actor+0x94` (R) |
| `ActorGetScale` / `ActorScale` | `0x5bf500` / `0x5be200` | 1/3, 4/0 | vec3 at `actor+0xb8` (R for get; set is G) |
| `FindActorByInstanceNameNoAssert` | `0x5be9a0` | 1/1 | like `FindActorByInstanceName` without the assert (R) |

- Hash keys are strings and values floats. The table code (`0x436f90` and others) is behind
  SecuROM, so case sensitivity is unknown: we use exact keys (G).
- What moves an actor by `actor+0x94` isn't known, so our `ActorSetVelocity` only stores it.
  The callers are the crowd `Wander` scripts in a1_sciencefair and a2_oldtown2.
- Applied to the VM (`WorldHost`, exe signatures in `natives.rs`):
  - `mtr vm scan` unknown calls over 27 levels: 74,025 → 28,123, 0 faults.
  - 196 tests; clippy and all scans unchanged.
  - Player traces on 5 levels identical; a1_robinson screenshot identical.
  - Ant and hoplight runs: AI traces identical.
  - One new message in a3_industries: `FindActorByInstanceNameNoAssert("panelA1")` now finds
    the panel and sends it `DisassembleEnable`.

## K4a: VM opcodes ✅

The interpreter is `0x57F8A0`. It dispatches `movzwl (pc)` through a 51-entry jump table at
`0x580C7C` (opcodes `0x00..0x32`).

**Context fields** (offsets from the context pointer):

| Offset | Field |
|---|---|
| `+0x18` | pc in words, saved on exit |
| `+0x1C` | pointer to the stack top |
| `+0x20` | call depth; return addresses are at `+0x0C` |
| `+0x24` / `+0x10` | pending-jump stack, used by the guarded blocks below |
| `+0x28` / `+0x14` | guarded-block records |
| `+0x2C` | wait timer |
| `+0x38` | re-entry counter |

**Entry:** if the wait timer is above 0, the caller's `dt` is subtracted. While it's still
above 0, the interpreter returns without running anything.

**What each open opcode really does:**

| Op | Our table / VM | Exe (handler) |
|---|---|---|
| `0x07` | `-1/+0`, approximate, pops | **store-and-keep**, `0/0` (`0x57FB3F`): assigns the top value to the variable and leaves it on the stack. Used for `a = b = v` and `(n = F()) > 0`, 12 sites. Our VM popped; fixed in R2. |
| `0x06` | `store_var` | assigns through `0x57ECD0` and then pops ✅ |
| `0x1A` | not in our table (unused by scripts) | arithmetic shift right on ints; non-ints give 0 (`0x580598`); implemented in R2 |
| `0x21` | approximate, value passes through | **bitwise NOT `~x`** on ints; non-ints give 0 (`0x58077B`); our VM fixed in R2 |
| `0x1B` / `0x1C` | "to_bool" / "or_bool", `-1/+1` | logical **AND** / **OR** of the top two, `-2/+1` (`0x5803EA` / `0x58047C`) |
| `0x24` / `0x25` | `jnz_or` / `jz_and`, `-1/+0` | **peek**: jump if true / false, never pop, `0/0` (`0x5808EE` / `0x580953`) |
| `0x22`, `0x23` | `jcc_22`, `jz` | jump if true / jump if false; both pop on either path ✅ |
| `0x29` | `return` | pops the return address (`+0x0C[depth]`); with no caller left, leaves the interpreter (`0x580A41`) |
| `0x2E` | `ret` | leaves the interpreter **without advancing the pc**, so the thread stays parked on it (`0x580C5E`) |
| `0x2F` | `wait(t)` | pops t into the wait timer, advances, and **leaves the interpreter right away** (`0x580C3F`) |
| `0x32` | `yield` | **no-op**: advances one word (`0x57F910`). The yield happens in `0x2F`. |
| `0x31` | approximate | re-dispatches the same word (would loop forever); never emitted |
| `0x30` | `debug_log` | pops argc, then argc values ✅ (`0x580A96`) |
| `0x2B` | guessed `try_begin` | **guard begin** (`0x580B52`): pushes the record {this pc, cleanup pc = operand, call depth} |
| `0x2C` | guessed `catch` | **guard end, normal path** (`0x580B9A`): pushes "no pending jump" (-1), drops the record, falls into the cleanup code |
| `0x2D` | guessed `try_end` | **end of cleanup** (`0x580BC1`): if the pending entry is -1, drops it and continues. Otherwise it jumps to the pending target, first running the cleanup of any enclosing guard (same call depth) whose range the target leaves. |

How a guard works in the scripts (e.g. `receptionist.sx`):

```
0x2B cleanup; <body with waits>; 0x2C; cleanup: <cleanup code>; 0x2D
```

The body loops while an action plays; the cleanup kills its particle emitter. When a
state change interrupts the body, the engine queues the new target and runs the cleanup first
🔍. The code that queues it, `0x57F300`, partly runs through SecuROM.

Our model of `&&`/`||` (peek jump keeps the value on the jump path, pops on fall-through; then
`0x1B`/`0x1C` normalise one value) gives the same values and stack depth as the exe. The
compiler always pairs them (2,290 `jz_and` = 2,290 `0x1B`; 704 `jnz_or` = 704 `0x1C`), so
only the names in our docs are wrong.

**Variables are typed** (`0x57ECD0`). Assigning keeps the variable's current tag:

| Variable is | Value stored | Result |
|---|---|---|
| int | float | truncated (`0x62A740`) |
| int | string | 0 |
| float | int | converted to float |
| float | string | the constant at `0x6A6498` |
| string | anything but a string | null |

Only an int-tagged variable receiving an int, or a string variable receiving a string, copies
the value as is. ❓ Where a variable's initial tag comes from (the `0x4C` table, or the first
value stored) is still open. Our VM stores the value's own type.

## K4b: Movement, animation, combat, perception 🔍

Started with the natives behind our labelled guesses whose handlers are readable (not routed
through SecuROM): `MoveToPoint`, `SetGroundMaxTurnSpeed`, `AibSetDeactive`,
`AipGetAtLeastOneStimulis`, `AnimFrame`, `GetHitReactParameters` (the last one was settled in
R2). `ArrayCreate` runs through SecuROM.

### How handlers reach components

There is no C++ type information for game classes (only ~65 runtime-library names). Two
patterns lead from a native to the code that does the work:
- **By name:** `component = actor.components.find("SimpleGroundController")` (`0x5ad820`,
  a lookup in `actor+0xd04`). The component's `GetName` method returns the same string, which
  is how its vtable is found (`SimpleGroundController::GetName` = `0x5d0db0`, in the vtable at
  `0x6ce9e0`; the constructor at `0x5d0dc0` writes that vtable and the sub-object vtable
  `0x6ce980` at `+0x14`).
- **By interface id:** `actor->vtable[0x44](id)` returns an interface pointer. Ids are lazily
  numbered statics (`if (!id) id = ++counter`, counter at `0x72988c`). `MoveToPoint` asks for
  id `0x729890`; four classes answer it, among them `SimpleGroundController` (its sub-object at
  `+0x14`).

### SimpleGroundController ✅ (read from the code; numbers are constants in it)

The controller keeps four input axes, each clamped to a range `±max`:

| Axis | Meaning | Default max | Set by |
|---|---|---|---|
| 0 | side | 5 | `SetGroundMaxSideSpeed(actor, v)`, `SetGroundMaxSpeeds` |
| 1 | forward | 5 | `SetGroundMaxForwardSpeed(actor, v)`, `SetGroundMaxSpeeds` |
| 2 | ? | 1 | – |
| 3 | turn | 1200 | `SetGroundMaxTurnSpeed(actor, v)` |

Plus a scalar `max speed` (default 5) set by `SetGroundMaxSpeed(actor, v)`;
`SetGroundMaxSpeeds(actor, forward, side, max)` sets all three. Other constructor constants
not yet identified: 4, 0.2, 5, 0.01, −20, and −22 given to another component.

**`MoveToPoint(x, y, z, speed)`** (method `0x5d1a70`, called with flag 0):
1. `d = point − position`, then the height is dropped (`d.y = 0`).
2. If `|d|² < 0.25` (within 0.5): `speed *= 4·|d|²`.
3. If `|speed|` is below a minimum (`+0x68`, default 0) it becomes 0.
4. The normalised direction is split onto the actor's side and forward axes (matrix rows at
   `+0x70` and `+0x88`), multiplied by `speed`, and written as that frame's side/forward input,
   clamped to the ranges above. Some controller flags (`+0x18`, `+0x19`, `+0x1b`) select other
   branches; which actors set them is unknown.
5. Both exits end with a face-point call (sub-object slot 11) at full turn input: a moving
   actor turns toward the point (or toward position + a travel direction on the other path)
   at the max turn speed.

The inputs are only written by the setters (`0x5ecce0` clamp, `0x5cf7e0` mapped `t × max`);
nothing clears them each frame, so an input stays until a script sets it again or zeroes it
(sub-object slot 14, `0x55d460`, zeroes all four).

So the speed is a real speed capped by the max forward speed, not a duration; 0 means no
input. Scripts: the rat uses 1 (roam) and 5 (scatter); the hoplight raises all maxima to 1000
and ramps `navSpeed` up from 0 every frame.

**Turning** (update `0x5d1050`, face-heading slot 10 `0x5d0d30`, face-point slot 11
`0x55d6d0`): a face call stores a target heading and sets the turn input to `t × max turn`.
Each frame `err = wrap(target − atan2(fwd.x, fwd.z))`; if `|err| < dt·|turn input|` the turn
input becomes `err / dt`, so the actor lands exactly on the heading. **So the turn axis is in
radians per second**, and the default 1200 rad/s turns within one frame. Scripts pass 0.01–10
when they want a visible turn (hoplight: 10 while lunging, 0.1 in melee range, 8 or 0.01 per
swing frame) and 1000 for "instant". Whether forward/side speeds are metres per second is
still open.

### Other handlers ✅

| Native | What the exe does |
|---|---|
| `AibSetDeactive(x)` | Sets `AiBodyControl`'s active flag (`+0x1c`) to `x == 0`; when it switches off, it calls a stop method on a sub-object (`0x549170`). What an active body does: see below. |
| `AnimFrame(layer)` | `ftol(layer.time × 30 + 0.5)`, i.e. 30 fps rounded to the nearest frame. Layers are `0x108` bytes apart, time at `+0x1fc`. |
| `AipGetAtLeastOneStimulis()` | `AiPerception` (by name, `0x54a300`): 1 if one of the two stimulus times (`+0x12c`/`+0x130`) is set and perception is not deactivated (`+0x204`). See below. |

### AiBodyControl ✅ (except the part of `AibTurnToPoint` behind SecuROM)

Component `"AiBodyControl"` (factory `0x549320`, `0x84` bytes, vtable `0x6c57a8`). Init
(`0x5491c0`) caches the movement interface (`+0x10`), another interface (`+0x14`) and the
`AiPerception` component (`+0x18`). Reset (`0x549360`) saves the current max turn at `+0x80`
(100 if there is no controller), clears three command channels (mode `+0x20 + 4i`, target,
speed, param) and sets the auto flag `+0x1d`.

| Native | Handler | What it does |
|---|---|---|
| `AibTurnToPoint(p)` | `0x5494b0(p, 0, 0, 0)` | Partly SecuROM (`jmpl *0xf871b0`); the readable end calls `0x5492b0`: unless `p` has the actor's own x/z, face `p` through the controller at full turn input (max turn speed). |
| `AibTurnAtSpeed(v)` | `0x549590(v, 0, 0)` | Channel 0 mode 3. If max turn < `|v|`, saves it at `+0x80` and raises it to `|v|`. Sets the turn input to `v` (slot 7): **a continuous spin at v rad/s** until stopped. |
| `AibStopTurning()` | `0x549130(0)` | Zeroes every controller input (slot 14), channel 0 mode 0. The saved max turn is not restored here. |

Update (slot 13, `0x5496d0`) runs only while active and calls `0x549640(dt)`:
1. For channel modes 1–2: when the turn input reaches 0 the turn is done; the mode is cleared
   and the max turn is lowered back to the saved `+0x80` if it is higher.
2. If the auto flag is set (`0x5493d0`): with a perception component, channel 0 idle and a
   perception target point `p` (`0x54aa70`): look at `p` (channel 2, `0x549240`) unless
   channel 2 is busy; and **if the forward input is exactly 0** and channel 1 is idle, face `p`
   at the max turn speed (`0x5492b0`).

So an active body faces its target only while it stands still; a moving actor faces where it
moves because `MoveToPoint` itself turns it (step 5 above).

### AiPerception ✅ (except the parts behind SecuROM, marked)

Component `"AiPerception"` (`GetName` `0x54ac20`, vtable `0x6c5c18`). Init `0x54a640`
subscribes to 11 messages and ends with a reset.

**Fields and defaults** (radii are stored squared by the setters):

| Field | Meaning | Default | Set by |
|---|---|---|---|
| `+0x118` | alert | 0 | `AipSetAlert(x)` (`x != 0`); a sighting sets 1 |
| `+0x11c` | target in sight | 0 | the sighting routine; scans clear it |
| `+0x128` | spotted actor id | 0 | the sighting routine; `AipTargetHandle` |
| `+0x12c`/`+0x144` | stimulus A: time, point | – | the sighting routine (sight) |
| `+0x130`/`+0x150` | stimulus B: time, point | – | heard shots, teammate alerts, `GiveAvatarPosition`, `born_knowing` |
| `+0x134`/`+0x138` | visual radius² idle / alert | 800 / 1600 (28.3 m / 40 m) | `AipSetVisualRadius(idle, alert)` |
| `+0x13c` | hearing radius² | 400 (20 m) | `AipSetHearingRadius` |
| `+0x140` | min-aggro radius² | 0.1 (0.32 m) | `AipSetMinAggroRadius` |
| `+0x15c`/`+0x160` | FOV dot threshold idle / alert | −1 / −1 | `AipSetFov(idle, alert)`, stored as given |
| `+0x168`/`+0x16c` | eye-point count (6) / index | | |
| `+0x170`, `+0x1b8` | six eye offsets for self / target | self ±0.1, target ±0.3 x, +0.4/−0.4 y | constants |
| `+0x204` | deactivated | 0 | `AipSetDeactive`, `SuspendPerception`/`ResumePerception` |
| `+0x208` | scan timer | | |
| `+0x20c` | view-direction override | | `AipSetViewDirOverride` |
| `+0x218` | `AttackForce` target | 0 | `AttackForce`, `AttackCease` |

**Per frame** (`0x54be00`, skipped while deactivated): the timer runs down; when it goes
below 0 a sight scan runs and the timer is set to 0.1 s. Between scans, a target in sight is
re-spotted at its live position.

**Sight scan** (`0x54bb90`):
1. Candidate: chosen through SecuROM (`0x54acc0`); presumably Wilbur, or the `AttackForce`
   target.
2. A dead candidate is not seen.
3. Not seen if its 3D distance² is more than the idle or alert radius².
4. Inside the min-aggro radius it is seen with no other test.
5. Else `dot(normalised d, view dir) ≥` the idle or alert FOV threshold. The view direction
   is the override, else a head component's, else the actor's forward axis.
6. Then a line-of-sight ray between two eye points. Each is a base (`actor+0xac`) plus one of
   the six offsets; the index steps on every scan while nothing is in sight, so a partly
   hidden target is tried from several points.

**Sighting** (`0x54ade0` jumps through SecuROM; its body at `0x532f60` is readable):
- stimulus A = the target's position, now;
- target id stored;
- on a new sighting, unless an `AttackForce` target is set, it broadcasts
  `TeammateAlerted(target, sender = self)`. It skips that if there was recent contact within
  a time the exe fills in at run time (the static value is 0);
- in sight = 1, alert = 1.

**Messages** (handler records at `0x6c5b64`, in the same order as the subscriptions):

| Message | Handler | Effect |
|---|---|---|
| `MunitionFired` | `0x54b020` | Not in sight, shooter is Wilbur or the forced target, distance² ≤ hearing² → stimulus B at the shooter |
| `MunitionImpactActor`, `MunitionImpactBlocked` | `0x54b110` | Shooter is Wilbur or the forced target → a sighting of the shooter |
| `TeammateAlerted` | `0x54b1c0` | Not in sight; sender isn't Wilbur, the forced target or self; sender within hearing radius → stimulus B at the alerted-about actor |
| `ActorDied`, `ManDown` | `0x54abc0` | Sender is the spotted actor → reset |
| `GiveAvatarPosition` | `0x54b280` | Not in sight → stimulus B at Wilbur, then a sighting of Wilbur |
| `SuspendPerception` / `ResumePerception` | `0x54a3b0` / `0x54a3d0` | In sight = 0 and deactivated = 1 / deactivated = 0 |
| `AttackForce(name)` | `0x54b3a0` | Actor named by the data (with a class check) becomes the forced target; in sight = 0; a sighting of it |
| `AttackCease` | `0x54abe0` | Forced target = 0, in sight = 0 |

The `.AP` files send `GiveAvatarPosition` (3 levels), `AttackForce` (2) and
`SuspendPerception` (1); `ManDown` is common.

**Reset** (`0x54b440`; also `AipReset`): clears everything above, including alert,
deactivation and the forced target. If the actor's parameter `born_knowing` is 1, Wilbur's
position then becomes stimulus B.

**Natives:**

| Native | Handler | What it does |
|---|---|---|
| `AipInsight` | `0x536b20` | The in-sight flag, 0 while deactivated. It computes nothing. |
| `AipTargetHandle` | `0x53a280` | The spotted actor id. |
| `AipGetTargetPosition` | `0x53c470` | The target point (`0x54aa70`), or (0, 0, 0) when there is none. |
| `AipDistanceSqrd` | `0x54ad30` | 3D distance² to the target point; 10000 when there is none. |
| `AipGetHeadingTo` | `0x54afd0` | atan2(dx, dz) to the target point; 0 when there is none. |
| `AipGetRecentContact(t)` | `0x54ab10` | The newer stimulus is at most `t` s old (and not deactivated). |
| `AipGetAtLeastOneStimulis` | `0x54a300` | There is a target point. |
| `AipIsActorVisible`, `AipGetLastKnownDot` | – | Through SecuROM. |

Target point (`0x54aa70`): none while deactivated or with no stimulus; stimulus A while in
sight; else the newer of A and B (B on a tie).

### Applied to our VM (branch `ai/R2-vm-from-exe`)
- `MoveToPoint`: horizontal direction, clamp to max forward speed (default 5), 4·d² slowdown
  inside 0.5, speed 0 stops (it used to snap to the point). Height is still interpolated as a
  stand-in for the ground controller's terrain following.
- `SetGroundMaxForwardSpeed`/`SideSpeed`/`Speed`/`Speeds` are real (were unknown).
- `AnimFrame` rounds instead of truncating.
- Checks: 192 tests, `mtr vm` 0 faults, player traces on 5 levels identical to main, ant fight
  identical, hoplight walk-in identical; in a 27 s hoplight run its path matches main for 12 s
  and then its pivots and charges shift (17 hits on Wilbur vs 16).

- Second round (body control and perception):
  - `MoveToPoint` turns the actor toward its point at the max turn speed.
  - The ground controller's max turn speed (default 1200 rad/s) is a separate field;
    `SetGroundMaxTurnSpeed` sets it, including values below 0.1 that we used to clamp.
  - An active body (`AibSetDeactive(0)`) faces the perception target only while it isn't
    moving and has no turn command. Before, it always turned toward a live target.
  - `AibTurnAtSpeed` spins until `AibStopTurning`, which also stops the move. Before, it
    only changed a turn rate. `AibTurnToPoint` turns at the max turn speed instead of over a
    fixed 0.15 s.
  - `AipGetTargetPosition` gives (0, 0, 0) and `AipGetAtLeastOneStimulis` 0 until something
    is perceived after `AipReset`, or while perception is deactivated. Before, they fell back
    to the avatar's or the actor's own position, and a sighting counted for 2 s.
  - Our only stimulus was still a sighting by `AipInsight` (replaced in the third round).
  - Checks:
    - 194 tests; clippy and every scan unchanged; `mtr vm` 0 faults.
    - Player traces on 5 levels match main.
    - Ant fight and spin: logs identical.
    - Hoplight walk-in and 27 s run: same hits, actions and death.
    - a2_oldtown2 makes 34 more calls to the already unknown `ActorSetVelocity`.
    - Without the `MoveToPoint` turn, the hoplight's melee swings missed: our old always-on
      body turn had been standing in for it.

- Third round (perception):
  - Perception now runs every frame for actors whose script uses an `Aip*` native: a scan
    every 0.1 s, live re-spotting while in sight, alert set by a sighting, the exe's defaults.
    Min-aggro sightings skip the FOV and line-of-sight tests. The FOV test is 3D. The eye
    points cycle through the six offsets.
  - `AipInsight`, `AipDistanceSqrd`, `AipGetHeadingTo`, `AipGetRecentContact`,
    `AipTargetHandle`, `AipReset` and `born_knowing` now follow the exe. Before, `AipInsight`
    computed sight on call, and the distance and heading fell back to Wilbur's live position.
  - Hearing Wilbur's shots, being hit by him, teammate alerts, `GiveAvatarPosition`,
    `Suspend`/`ResumePerception`, `AttackForce`/`AttackCease`, and resetting when the
    spotted actor dies.
  - Still guessed:
    - the scan candidate (Wilbur);
    - the eye base (feet + 0.8 m);
    - teammate alerts are always broadcast (the "recent contact" window is filled in at run
      time);
    - `ActorDied` being sent when Wilbur dies;
    - `AttackForce`'s class check is skipped.
  - Checks:
    - 194 tests; clippy and every scan unchanged; `mtr vm` counts identical per level.
    - Player traces on 5 levels match main.
    - Ant fight and ant spin: same hits and actions.
    - An oldtown sniper ant now notices Wilbur and loops on the unimplemented
      `SniperAntIsAtHoverPoint`.
    - Hoplight runs: same hits on Wilbur and same respawn. They end in "Combat Idle" when
      Wilbur is out of view (fallen off the ledge, or respawned 200 m away). Before, the old
      code always knew his live position.
  - Viewer quirk: after a respawn the host still has Wilbur's old position for one frame,
    so a nearby AI can re-spot him there.

### Still to do in K4b
- The scan candidate and the sighting entry (`0x54acc0`, `0x54ade0`), both behind SecuROM.
- What `actor+0xac` is (the eye-point base).
- The look channel (`0x549240`, head turning) and the `AibTurnToPoint` part in SecuROM.
- Camera/cutscene code and the open format questions.
