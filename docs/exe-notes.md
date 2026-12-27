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
with an error if execution leaves `.text`. The handler gets a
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

### AiBodyControl ✅

Component `"AiBodyControl"` (factory `0x549320`, `0x84` bytes, vtable `0x6c57a8`). Init
(`0x5491c0`) caches the movement interface (`+0x10`), another interface (`+0x14`) and the
`AiPerception` component (`+0x18`). Reset (`0x549360`) saves the current max turn at `+0x80`
(100 if there is no controller), clears three command channels (mode `+0x20 + 4i`, target,
speed, param) and sets the auto flag `+0x1d`.

| Native | Handler | What it does |
|---|---|---|
| `AibTurnToPoint(p)` | `0x5494b0(p, 0, 0, 0)` | Channel 0: store target, mode 1, head-look at `p` (`0x549240`), then face `p` at full turn input (`0x5492b0`). The SecuROM part is only a stolen block. |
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
- Camera collision push-in and binary `.sc` UI screen parser (mostly behind SecuROM / widget layer).

## R3: Player controller, camera, high-volume natives, K4b leftovers, animation, loaders

### 1. Wilbur's player controller ✅ (jump curves/velocities live in `wilbur.mdb` / `wilbur.sx`)

Wilbur's ground movement is split across four components plus `data/avatars/wilbur.sx`:
- **`ViewRelativeDriver`** (`0x52dcf0`, update `0x52dd05`): reads `ControlMapper` axes 0 and 1, writes `DesiredDriverSpeedSquared` (`0x52ddca`), projects stick input onto the view basis (`0x168..0x170`) when `|axis| > 0.001` (`0x6a6de4`), and drives `SimpleGroundController` via `MoveIF` (`0x729890`).
- **`SimpleGroundController`** (`0x5d0dc0`, update `0x5d1050` / `0x5d1270`):
  - If the actor has a `"gravity"` property (`0x6ae788`, looked up at `0x5d0e79`), sets it to **`-22.0` m/s²** (`0xc1b00000` at `0x5d0e82`).
  - Terminal vertical velocity `+0x9c` = **`-20.0` m/s** (`0xc1a00000` at `0x5d0f47`, clamped at `0x5d19f5`).
  - Integrates `actor+0x58 += actor+0x94 * dt` at `0x5d1a12`. On ground (`onGround`), zeroes `vel.y` unless `!lock_y_on_ground && vel.y > 0` (`0x5d1945`, set by `MoveIF_LockToGround` `0x55f910`).
  - Default maxima: side `5.0`, forward `5.0`, max `5.0` (`0x40a00000` at `0x5d0e8e`), turn `1200.0` rad/s (`0x44960000` at `0x5d0ec7`). `TetherCamHelper` switches them to `(6.0, 3.0, 6.0)` in normal mode (`0x5469e0`) and `(3.0, 3.0, 3.0)` in strafe mode (`0x5469b0`).
- **`Controller` settings** (`0x5452c0`, overridden by `data/var/controller.var`):

  | Setting | Default (`0x5452c0`) | Range |
  |---|---|---|
  | `minControllerSpeed` | `1.0` | `0.0..20.0` |
  | `maxControllerSpeed` | `5.0` | `0.0..20.0` |
  | `minControllerAccelerationTime` | `0.0` | `0.0..10.0` |
  | `maxControllerAccelerationTime` | `0.6` | `0.0..10.0` |

  (`data/var/biped.var` defines `airAcceleration`, `fallVelocityMin`, `sprintFactor`, `maxMove`, etc., but none of those strings exist in `Wilbur.exe` — `biped.var` is unused.)
- **`GroundFollower`** (`0x5e9040`, collision step `0x5e9560`):
  - `groundEscapeVelocity` (`+0x10`) = **`5.5`** (`0x40b00000` at `0x5e92aa`); writable via `GroundFollower_SetGroundEscapeVelocity` (`0x5db420`).
  - `maxSlopeAngle` (`+0x14`) = **`65.0°`** (`0x42820000` at `0x5e92b1`). Sets `onSteepGround` when `groundNormal.y < cos(65°)` (`0x5ea076`).
- **`JumpScanner`** (`0x442f80`, update `0x445030`, ground scan `0x443420`, air scan `0x443990`):
  - Skips ground scan if `onSteepGround` (`0x443441`) or `TargetDodge` (`0x44348f`).
  - Forward ray from `pos + (0, 0.5, 0)` (`0x4434b4`), requires `dot(hitNormal, fwd) < -cos(45°)` (`0x443561`), then probes `0.1 m` (`0x443592`) past hit from `y + 0.3` down `0.5 m`.
  - Triggers `JumpSmall`/`JumpBig`/`JumpOn`/`JumpOver`/`JumpLedge` in `wilbur.sx`, which start baked-motion clips (`SG_StartMotion`) and lock turning (`MoveAllowTurnActorComponent(..., 0)`). There is no double jump; `JumpAir` locks both forward and turn.
- **`GetFallToDeathDistance`** (`0x5356e0`): reads global `0x745274` (set per level).

### 2. Camera ✅ (tethercam update body partly behind SecuROM 🔍)

- **`tethercam` settings** (`0x403920`, overridden by `data/var/tethercam.var`) and **`View` settings** (`0x545160`, overridden by `data/var/view.var`):

  | Setting | Exe default (`0x403920` / `0x545160`) | `tethercam.var` / `view.var` | Ours (`gamecam.rs`) |
  |---|---|---|---|
  | `Distance` | `0.0` (range `0.1..5.0`) | `2.7` m (`sidleDistance = 4.0`, `extraFacingCameraDistance = 1.5`) | `3.5` m |
  | `DefaultPitch` | `0.0` rad | `0.087` rad (5°) | `0.3` rad (17.2°) |
  | `MinPitch` / `MaxPitch` | `0.0` / `0.0` (range `-1.57..1.57`) | `-0.65` / `1.2` rad | – |
  | `FocalYAdjust` | `0.0` | `1.6` m (reduced by `0.3` within `1.0` m) | – |
  | `DistanceFilterTimeConstant` | `0.0` | `0.25` s | – |
  | `AutoCenterTime` | `0.0` | `0.2` s | – |
  | `CenterBehindYawRate` / `PitchRate` | `46°/s` (`0.8` rad/s) / `50°/s` (`0.87` rad/s) | `0.8` / `0.87` rad/s | – |
  | `maxCameraTurnRate` / `PitchRate` | `5.0` / `2.5` (range `0..20`) | `5.0` / `3.5` | – |
  | `minCameraPitch` / `maxCameraPitch` | `-60°` / `60°` | `-60°` / `60°` | – |
  | `cameraAccelerationTime` | `0.3` s | `0.3` s | – |
  | `peekDistance` | `0.55` m | `0.55` m | – |

- **`PathFollowerCam`** (`0x5d2070`, update `0x5d25a0`): drives the camera spline follower (`+0x48` → `+0x2bc` spline, `+0x2c0` distance, `+0x2d0` speed). Mode `2` sets look-at offset `(0, 1.5, 0)` (`0x5d2627`, `0x5d27a9`). When `+0x66` is set and remaining time `< 0.5 s` (`0x5d264d`) or remaining distance `< 1.0` (`0x5d2730`), triggers fade `0x4d2700(3, 1, -1)`.
- **`CameraBot*` natives:**
  - `CameraBot_LookAt(actor, target, deg_s)` (`0x41eda0`): `3/0`, stores `target` at `+0x5c` and `|deg_s * π/180|` at `+0x64`.
  - `CameraBot_Bob(actor, enable)` (`0x41df80`): `2/0`, calls `CamBotController::0x438ef0`.
  - `CameraBot_LookAtSafeSpawn(actor)` (`0x41df50`): `1/0`, calls `CamBotController::0x438fe0`.
  - `CameraBot_GetSafeSpawnPoint(actor)` (`0x41edf0`): `1/3` (`vec3` out), calls `CamBotController::0x439000` or falls back to `actor+0x58`.
  - `CameraBotUpdateSpotlight(a, b, c, d, scale, spotlight_actor)` (`0x4206e0`): `6/1` (pushes `0` int if spotlight actor missing; full raycast path has indirect/SecuROM calls). Positions spotlight at `self`'s `"beam2"` bone (`0x5b0440`, `0x5b2600`, `0x5b2550`) and scales `spotlight+0xb8` by `5.0 / (bbox.max.z - bbox.min.z) * scale` (`0x420861`).

### 3. Top remaining unknown natives ✅

| Native | Handler | Stack | Behaviour |
|---|---|---|---|
| `AicbtRemoveTarget` | `0x41d8a0` | `1/1` (`actor → bool`) | Finds `"AiCbTargets"` on `self`, calls `0x45a930(target)`, returns `1` if removed else `0`. |
| `CameraBotUpdateSpotlight` | `0x4206e0` | `6/1` (early exit) | See Camera section above. |
| `NavMeshTestPoint` | `0x41ead0` | `3/4` (`vec3 → int, vec3`) | Calls `0x6114e0` + `0x612230` to test/snap point onto navmesh; pushes `valid` bool and snapped `vec3`. |
| `GetGroundHeightBelowPointExclude` | `0x53fc10` | `4/1` (`str, vec3 → float`) | Casts ray from `(x, y, z)` to `(x, y - 1000, z)` (`0x53fc7e`) excluding surface `str` (`0x5af710`); pushes hit `y` or `point.y`. |
| `StreamUpdatePosition` | `0x57e2f0` | `2/0` (`actor, int → ()`) | Updates stream handle with `actor+0xac` (`0x591f10`) and velocity `actor+0x94` (`0x591f40`); uses `self` if `actor == 0`. |
| `GetBonePosition` | `0x53a520` | `2/3` (`str, actor → vec3`) | Looks up bone `str` (`0x5b0440`) on `actor`, pushes world position (`0x5b2600`). |
| `SniperAntIsAtHoverPoint` | `0x41d280` | `0/1` (`() → bool`) | Finds `"SniperAntController"`, calls `0x451220`: returns `1` if `count == 0` or XZ distance² to `hover_pts[idx]` `≤ r²[idx]`. |

### 4. K4b leftovers ✅

- **`actor+0xac`** 🔍: a second position vector. ✅ The three actor setters that place or teleport an actor (`0x5b20f0`, `0x5b21bd`, `0x5b3900`) write the new position to both `actor+0x58` and `actor+0xac`. ❓ No per-frame update of `+0xac` was found (review scan of all stores near a `+0x58` read), so "previous-frame position" is a guess. If it is a plain position, the perception eye points start at the feet (offsets ≤ 0.4 m), not our guessed feet + 0.8 m. `StreamUpdatePosition` (`0x57e321`) and `AiPerception` read it.
- **Head-look channel (`0x549240`):** compares target `(x, z)` against `actor+0x58, +0x60`; if different, calls `0x55da50(&target, &(0, 1, 0))` and `vtable[0x1c]` on `AiBodyControl+0x14`.
- **What integrates `actor+0x94`:** both `SimpleGroundController::0x5d1270` (`0x5d1a12`) and `VelocityController::Update` (`0x5edb50`, `0x5edbc0`) integrate **`actor+0x58 += actor+0x94 * dt`** in **world space**. `VelocityController` first adds the actor's gravity property × dt to `vel.y` (`0x5edb9e`..`0x5edbba`), then adds `vel × dt` to the position (`0x5edbc0`..`0x5edc0e`). 🔍 `SimpleGroundController` overwrites `actor+0x94` from its own inputs each frame (not re-checked in review), so `ActorSetVelocity` moves actors that use `VelocityController` (or when `SimpleGroundController` is inactive).

### 5. Action / animation layer ✅

- **`StartAction` (`0x55ef40`) / `EndAction` (`0x55efa0`):** call `ActionHandler` (`0x5ee150`, vtable `0x6d1780`: `0x5eebe0` / `0x5eeca0`). `ActionHandler` only manages action-group priority, overrides (`GroupOverrides`), and blocking—it does **not** select or blend animation clips.
- **Clip selection & blending:** done by `StartMotion(name, layer, interp_frames)` (`0x6762a0`, `3/0` → `0x5b2b20`) and `StartMotionByIndex(idx, layer, interp_frames)` (`0x676d30`, `3/0` → `0x5b0a10`), where `interp_frames` is blend duration in 30 fps frames. The third argument also carries flag bits: bit 6 (`0x40`) loops the clip and bit 2 (`0x4`) plays it once and then blends out over 1/6 s.
- **`MotionEnded(layer)` (`0x676e70` → `0x4d3010`):**
  - Returns `1` if `layer+0x18` (active clip) is null.
  - Returns `0` if `layer.flags & 0x02` (delayed switch, with `layer+0x04 > 0`) or `layer.flags & 0x0800` (time set from outside; not looping, which is bit 6 `0x40`).
  - Otherwise computes `duration = frame_count / 30.0` (plus `1/30` if `layer.flags & 0x2000`), and returns `1` when `time > duration` (strict; forward, `rate >= 0`) or `time <= 0.0` (reverse, `rate < 0`). Checked in emulation. A looping (bit 6) clip wraps in the same update, so scripts never see it end.

### 6. File loaders ✅/🔍

- **`playerdb.txt`:** not referenced anywhere in `Wilbur.exe` (unused leftover, like `trackdb.txt`).
- **`DICT` (`0x5a08b0`, lookup `0x5a0870`):** supports `"DICT"` and byte-swapped `"TCID"`, version `0x2000`. All header and entry offsets (`+0x0c`, `+0x18`, `+0x04`, `+0x08`) are **self-relative** (`field_addr + 1 + value`, e.g. `+0x0c = 19` → `0x0c + 1 + 19 = 0x20`).
- **`.fnt` (`0x606880`):** `"fnt2"` v1; loads `"fonts\\%s.dbl"` (fallback `"%s.dbl"`), chunk `0x82`/`0x86` id `"1000"`. Kerning `i32` is scaled by `1/65536` (`0x6d2f54`). Character lookup (`0x606ad9`) splits UTF-16 code into `code >> 8` (256-row page table) and `code & 0xff`, mapping to `0x2c`-byte (`idx > 0`) or `0x38`-byte (`idx < 0`) glyph records.
- **Particle `0x65` (`0x4ce295`, `0x4d7d90`..`0x4d8100`):**
  - `+0x08` is a **32-bit flags bitfield** (not just shape): `0x80` randomizes initial frame in `[+0x0c, +0x0e]` (`0x4d7bd7`), `0x04` applies spawn transform (`0x4d80b2`), `0x04000000` (`0x4d7dac`) enables separate RGB curves vs monochrome (`curve[2]` only).
  - `curve[2..5]` (`+0x140`, `+0x164`, `+0x188`, `+0x1ac`) are **R, G, B, A**.
  - `Curve4` `head == 3` (`0x4d7dbd`) means evaluate at spawn (`t = 0`) only and skip per-frame curve evaluation.
- **`.sc` binary UI screens:** registration list (`screens/*.sc`) is in `.securom` (`0x1205xxx`); screen widget lookup is `0x604c10` (`GetWidgetById`), parser remains ❓.


### Applied to the engine (R4, branch `ai/R4-apply-exe-behaviour`)
- Checked again in review:
  - `SetGroundMaxSpeeds` (`0x5db330`) and the `TetherCamHelper` switch (`0x5469e0`) both call
    `0x5d0c10(forward, side, max)`, so normal mode is forward 6, side 3, max 6.
  - The `Controller` settings object (`0x5452c0`) has max speed `+0x68`, min speed `+0x6c`,
    max acceleration time `+0x70`, min acceleration time `+0x74`. Where the acceleration times
    are read wasn't found, so Wilbur still has no acceleration.
  - The name `maxSlopeAngle` is ours; the exe has no such string. The 65° test is ✅.
  - `SniperAntHoverPoint(id, point, facing, value)` (`0x41d1c0` → `0x450ea0`):
    - stores up to 5 points in call order; the id is only checked to be < 5;
    - the facing is stored with y = 0;
    - `IsAtHoverPoint` compares the squared XZ distance with `value` as given (scripts pass
      1.5).
    - `SniperAntMoveToId` (`0x450d70`) saves the old index and sets the new one.
  - `AicbtAddTarget(target, int, float)` (`0x41d790` → `0x45ad40`) skips a target already
    listed and always pushes 0. `AicbtRemoveTarget`'s list code is behind SecuROM.
  - `GetBonePosition(actor, bone)`, `StreamUpdatePosition(stream, actor)` and
    `NavMeshTestPoint(point)` pop in that order. `NavMeshTestPoint` returns the input point
    when the test fails.
- **Player (`player.rs`, `collide.rs`):**
  - gravity −22 with fall speed capped at −20;
  - surfaces up to 65° are walkable (was 60°);
  - run speed 5 already matched `maxControllerSpeed`;
  - the jump speed (6.5) is still a guess: the game's comes from the jump clips. With the new
    gravity the jump peaks about 0.1 m lower.
- **Camera (`main.rs`, `play.rs`, `gamecam.rs`), from `tethercam.var`:**
  - distance 2.7 m, default pitch 0.087 rad, focus 1.6 m above the feet;
  - pitch range −0.65..1.2;
  - manual turn 1.5 rad/s;
  - distance filter 0.25 s.
  - Not done: auto-centring behind Wilbur (`autoCenterTime`, `preferredYaw/PitchTurnRate`)
    and collision push-in, whose update code is behind SecuROM.
- **VM natives:**
  - New exe signatures for the seven natives and the sniper-ant ones. The old heuristic had
    split the arguments of `GetGroundHeightBelowPointExclude`, `NavMeshTestPoint`,
    `GetBonePosition` and `CameraBotUpdateSpotlight` wrongly, which shifted the script stack.
  - Real code:
    - `Aicbt*` target lists;
    - sniper-ant hover points;
    - `GetGroundHeightBelowPointExclude`, using a 1000 m ray down through the viewer's static
      collision.
  - Stubs with the right stack effect: `NavMeshTestPoint` (valid, point unchanged; we don't
    load the navmesh), `GetBonePosition` (actor position), `StreamUpdatePosition`,
    `CameraBotUpdateSpotlight` (0).
- **Not applied: moving actors by `ActorSetVelocity`.** Enemies switch `VelocityController` on
  for knockback and launches, set a `gravity` property (−11 to −70), and switch it off once
  `GroundFollower` says they landed. Integrating without ground following would drop them
  through floors, so the velocity is still stored only.
- **Checks:**
  - 197 tests; clippy and all 21 scans unchanged.
  - `mtr vm scan` level unknowns 28,123 → 6,633, 0 faults.
  - Player traces on 5 levels: same paths and end points; only the jump arc differs.
  - Ant runs: same AI actions.
  - a2_magma: the Screwball spawn-fall now gets a real ground height and a correct stack, so
    its reactions and the hoplight fight shift in time. Hits on Wilbur are 2 vs 1 and 5 vs 5,
    with the same respawn.
  - a1_robinson screenshot checked by eye: the closer, lower camera.

## R5: Mission manager natives

Read from the game code in `.text`. Five helpers jump through pointers into SecuROM's sections
(`jmp *0xf…`) and were **not** read: AddTask `0x424f10`, task start `0x426910`, `0x427210`
(probably "tell the parent task"), the `CEncounter` mission-state getter `0x42f040`, and the
periodic entry `0x428ba0`. Two short spans of moved code inside the functions below
(`0x4c6976`, `0x4971dc`) were treated the same way. Their effect is inferred from the code
around them and marked 🔍.

**Manager** (global `0x71b794`): `+0x9c` = current mission file (-1 = none), `+0xb8` = list of
files, `+0xa8` = restoring flag, `+0xb4` = "first update done". **File:** tasks at `+0x730`,
count at `+0x734`, 0x100 bytes per task.

**Task fields** (named from their readers and the a1_robinson data):

| Offset | Meaning | Evidence |
|---|---|---|
| `+0x0c` | `requireditem` | update reads it as the start condition |
| `+0x10` / `+0x9c..` | `requireditemtocomplete` list / its counts (12 slots) | update and restore |
| `+0x1c` | `earneditem` | granted on completion; `pd:ingredientfound` test |
| `+0x20` | second granted item, 🔍 `earneditemaftertalk` | granted by `MissionTaskComplete` |
| `+0x30` | `cutscene` | compared with `cutscene/lz_001.cut` (Lazlo's talk task) |
| `+0x34` | `endcutscene` | played by the update; `mainzero` has `endcutscene=fy_004` and no script plays it |
| `+0x5c` | parent task index | restore and update |
| `+0x60` | `submissions` | `StartMission` only starts mains with `+0x60 ≠ 0` |
| `+0x64` | type: 1 `main`, 2 `sub`, 3 `side` | the parser stores 1/2/3; readers compare them |
| `+0x68` | state: 0 not started, 1 active, 13 done | written by complete / restore |
| `+0x6c` | "show HUD message" for grants | passed to the grant helper |
| `+0x70` | 🔍 `talkto`: blocks completion by items | update skips tasks with it set |
| `+0x94` | 🔍 `inventoryupdate`: allows completion by items | update requires it |
| `+0xcc` / `+0xd0` | HUD suppression while restoring / first update | |

**Grant helper `0x4267c0(item, value, show)`:** a `pd:` item is set to `value` only if it is
0; any other item is added only if none is held. A `HUDMissionMessage` (type 6) follows.

**Update `0x428720`** (the manager tick runs it after 10 frames, then every 0.5 s 🔍). For each
task not yet done:
- **State 0:** a `sub` starts once its `requireditem` is held (or straight away if it has none).
- **State 1:** the task completes when it has `+0x94`, all `requireditemtocomplete` items
  are held, and `+0x70` is clear. It then:
  - goes to state 13;
  - grants `earneditem`;
  - plays `endcutscene` if set;
  - broadcasts `"<6 chars after cutscene\>_go"` (e.g. `fy_004_go`);
  - if the earned item is `pd:ingredientfound`, also broadcasts `SwitchLevel
    a2_altfuture_warehouse2`.

**`MissionTaskComplete` `0x4293c0`:** takes the first task in file order with state 1 that is a
`sub` or `side` task, or a `main` task with `submissions=0`. If there is none, it clears
`0x71b780` and returns. Otherwise:
1. The task goes to state 13, with `HUDMissionMessage` type 2 for a main or 5 for a sub.
2. It grants `+0x1c` and `+0x20`.
3. It runs these hard-coded steps, in order:
   - `pd:zumzatStart > 0`: give the `chargeglove1` weapon (alt `chargeglove1alt`) unless held.
   - `pd:getgloveStart == 1` and no `chargeglove1`: broadcast `chargeballglove_go`.
   - The task's `cutscene` is `lz_001`: add 10 each of `organic`, `synthetic` and `metallic`.
   - The task's `endcutscene` is `bl_002`: set `pd:auntbillyLeave = 1` (no a1 task has it;
     the trainroom script sets the flag itself).
   - Holding `bprint:housekey`: add organic 2, synthetic 10, metallic 8, and give
     `disassembler1` (alt `disass1alt`) unless held.
   - The inventory reports `pd:gathered10`: remove all organic, synthetic and metallic, and
     give `scannerSweep` (alt `scannerPing`) unless held. 🔍 Whether the inventory ever holds
     `pd:` items is unread.

Only `a2_altfuture_warehouse3.sx`, `a2_sciencefair.sx` and `a2_sf_sewer.sx` call it, in
`StartMissions` functions that set a run of `pd:` flags. The native is the method's only
caller in `.text`. How talking to an NPC completes a `talkto` task is behind SecuROM
(`CEncounter`).

**`StartMission` `0x427150`:** the first `main` task with `submissions ≠ 0` and state 0 is
started (`0x426910(1)`, behind SecuROM); one already at state 1 stops the search.
`a1_robinson.sx` `Init` calls it while `pd:repairdoorstart == 0`.

**`RestoreMissionStates` `0x427eb0`:**
1. Sets `+0xa8`, then sets every task and parent task to state 0.
2. For each task, recomputes its state from the items held: a task whose `+0x1c` or `+0x20` is
   held is set to state 13, and its grants are re-applied.
3. Restarts subs and mains whose `requireditem` is held.
4. Clears `+0xcc`.

Eleven sub-level scripts call it from `Init`/`Main`.

**`GetMissionState(actor)` `0x41dd30`:** reads the actor's `CEncounter` component, then calls
the protected getter. The only script use is `encounterNPC.sx` (Gaston): `== 1` broadcasts
`cannonroom_go`, so 1 = active 🔍.

**Applied in the port (branch `ai/R5-mission-natives`):**
- Grants are add-once.
- Item completion needs `inventoryupdate`, plays only `endcutscene`, and sends `<name>_go` and
  the `ingredientfound` level switch.
- `MissionTaskComplete` is real, including the hard-coded steps.
- `StartMission` and `RestoreMissionStates` only re-check completion: the port has no stored
  task states and works "started" and "done" out from held items, which matches what restore
  rebuilds. 🔍 The update runs whenever a flag or item changes, not every 0.5 s.

## S3: What Mission 1 needed (`a1_robinson`)

Read from game code only, for branch `ai/S3-a1-mission-one`. ✅ = read in the code.

**Messages** ✅
- `0x59df40(name, value, target, sender)` messages one actor; `0x59de60(name, value, sender)`
  messages everyone.
- `ActorStartCutScene` (`0x527f84`) / `ActorEndCutScene` (`0x52b64b`): to each actor a cutscene
  drives. `SweepScanned` (`0x486c8f`): to the target when a scan sweep ends. `ActorsCollided`
  (`0x5ca7c3`): to both actors that touch.
- `ActorDied` (`0x5b1720`) and `ManDown` (`0x5b2814`, `0x5d4e2a`) go to everyone, sent by the
  dead actor; `spawner.sx` checks `sender == self`.
- `TeleportComplete` (`0x5d9c2a`, `0x5d9c4a`): to the teleported actor and the requester.
- `actorActivate` / `actorDeactivate` commands (`0x5b42e4`, `0x5b4341`) only send `Activate` /
  `Deactivate` to their target.

**Tutorial pages** ✅ (names `0x42e346`, page table `0x42ec5a`): closing the last one broadcasts
`LevelDodgeTutorialDone` (`dodgeleft`), `TutorialDone` (`chargeball`, `hamsterball`),
`QuickSwapTutorialDone` (`quickswap`) or `PismoTutorialDone` (`pizmodig2`).

**Gaston's cannon challenge** ✅ (`0x42fe92`–`0x42fea4`, sent at `0x4307e6`): after a talk whose
task has `pd:cannonstart`, everyone gets `cannonchallenge_go`. A task in state 13 skips only the
cutscene, so talking to him again is how the player retries. The level's `cannon_temptrigger`
sends the same message but can't be reached on foot.

**Movement natives** ✅
- `MoveRel` (`0x55feb0`) and the `moveRel` command (`0x5b4fd3`) turn the offset by the actor's own
  matrix. `RotateTo*` / `RotateRel*` (`0x5609c0`–`0x560e20`) take radians and the shortest way;
  the `rotRel` command takes degrees (`0x5b5384`).
- `VelocityController` (`0x5edb50`): default gravity −22 (`0x547216`).
- `ActorSetPositiveInclude` (`0x5beb20`): which categories may touch an actor.
- `overrideOBB` (`0x5b63ea`, applied `0x5b7750`): type 1 multiplies the box, others replace it per
  axis. 🔍 Sizes are taken as full extents.

**Levels** ✅: `GetCurrentWorldID` `0x538f70`, `IsWorldName` `0x53b100`; `main` / `mainlevel` mean
`MainLevelID`, `previous` / `previouslevel` the last level (`0x525b67`–`0x525c39`).

**Magnet** ✅ (constructor `0x5ef2d0`, enter `0x5ef340`, pull `0x5ef4d0`): a magnetic pickup within
15 m (`0x48e3ff`) of Wilbur reaches him in 3 s plus up to a quarter at random. 🔍 The port
ignores walls.

**Climb and jump surfaces** ✅: a walk-in climb (`0x43b0c0`–`0x43b142`) needs surface `climbable` or
an actor with `propClimbable`, which confirms the port's E9a rule. The jump scan (`0x443990`) skips
`nojump` and reaches 6.2 m (`0x443e69`). Applied in part: Space now climbs onto a ledge of any
surface but `nojump` (up to 2.5 m) when there is nothing else to jump to; 🔍 the scan's exact
height limits are not read. **Not applied:** the port still jumps up to 7 m and
doesn't read `propClimbable` (53 actors in 11 levels, some in `a1_subbasement`).

## V1: Visual check

**Wilbur's gear** ✅ (`0x4220d0`): his model holds all of it, and eight bones start hidden:
`disassembler`, `chargeglove`, `backpack!1`, `straps`, `glovewrist`, `shield`, `havocgloveleft`,
`havocgloveright` (show/hide `0x4c6aa0`). Owning `scannerSweep` shows `backpack!1` and `straps`
(`0x42216d`). The havoc gloves show only while in use (`0x48a885`). Other gadgets name their parts in
`weapons.lib` (`model0_actorBone0/1`, `model0_name`, `model0_attachBone`; read at `0x4383c3`).

**Drawing** ✅: blend modes are set at `0x565250` (additive is source alpha + one, `0x5653c3`).
Helper bones: `0x4c71d0`. Light records to D3D lights: `0x5659a0`. Vertex shaders `0x6fcc08`,
`0x6fbe58`, `0x6fd450`; pixel shaders `0x6c75b8`, `0x6c7600`. Act skies: `0x4228a1`–`0x42296a`.

**Dying and checkpoints** ✅ (`0x5bc130`, `0x5bc460`, `0x5bc930`): each object's `cpName` decides: missing or
`neverReset` keeps it, `alwaysReset` puts it back, a checkpoint name puts it back until that checkpoint
is finished. Then `CheckpointResetComplete` goes out, and once Wilbur stands again `FinishedRespawn`
(`0x5461d3`, from the avatar), which `a1_egypt`'s eight `R5_ResetAnimatedControl` controllers wait for.
`ai/respawnHeading` is in degrees (`0x5b470f`).

**Commands** ✅ (`0x5b40c0`, `0x5b4221`): `commandDelay` holds back only its own command; sub-commands start at
once and count their own delays.

**`InstanceSetAlpha`** ✅ (`0x6774c0`) fades a scene node (draw state `+0x74`).
