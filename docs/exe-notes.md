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

Of the 67 that differ:
- 66 have the same net stack change as ours (`pushes − pops`).
- **`GetHitReactParameters` is wrong in net change too:** ours is `0/6`, the exe is `1/7`.

So in all 67 our VM keeps the stack balanced but splits it wrongly between arguments and
results. The host then sees the wrong arguments, and the script gets a leftover argument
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

## K4: Open guesses

Not started. Next: the VM opcodes (`0x07`, `0x2A..0x2D`) via the interpreter loop at
`0x57F8A0`, then the movement, animation, combat and perception natives from their handlers in
[exe-natives.md](exe-natives.md).
