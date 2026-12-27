# Meet the Robinsons (PC, 2007) — data format notes

Status key: ✅ decoded and tested · 🔍 partly understood · ❓ not started

## Engine overview (from Wilbur.exe imports)

| Subsystem | Original | Mac replacement (planned) |
|---|---|---|
| Graphics | Direct3D 8 (`d3d8.dll`) | `wgpu` → Metal |
| Input | DirectInput 8 | `winit` + `gilrs` |
| Audio | DirectSound | `kira` / `cpal` + `lewton` (Ogg) |
| Video | Bink (`binkw32.dll`, `.bik`) | ❓ |

[exe-notes.md](exe-notes.md) has what the executable shows (R1). Data files stay the primary evidence.

## ✅ `.hog` — archive

Little-endian. Used for `data/*.hog` (text configs, alignment 0x20) and
`data_dx/stream/*.hog` (Ogg Vorbis audio, alignment 0x800).

```
0x00 u16 version = 1
0x02 u16 unknown = 2
0x04 u32 alignment        entry table and file data start on this boundary
0x08 u32 0
0x0C u32 hash             unknown
0x10 u32 file_count
0x14 u32 table_size       entry table + name table, bytes
0x18 u32 hash             unknown
0x1C u32 0
align_up(0x20, alignment):
     file_count × { u32 name_offset (absolute), u32 data_offset, u32 size, u32 hash }
     NUL-terminated ASCII names
```

Checked against all 7 shipped archives (2,708 entries).
The stream hogs contain plain Ogg Vorbis (44.1 kHz, libVorbis 1.1.2).

## ✅ Level music

`data/WorldDatabase.txt` is INI-style per-level settings (reader:
`crates/mtr-formats/src/worlddb.rs`). Section names are matched case-insensitively, and a key a
level leaves out comes from `[defaultsection]`. `musiclist = *a1_robinson` names
`A1_ROBINSON.OGG` in `data_dx/stream/music.hog`. All 27 level folders have a section, and every
one resolves to a track that exists. `mtr-viewer` plays it on a loop.

Tracks no level lists (`LZBATTLE1`, `SUBBOSS2`, `FRANKIE`, …) are situational music the game
switches to during play. `data/trackdb.txt` is unrelated: a leftover track list from another game.

## 🔍 Text formats (readable as-is)

- `FileList.txt`: which `.dbl`/`.dba` files each world loads; `[permanent]` section loads once.
- `WorldDatabase.txt`: INI-style per-level settings (music, intro/ending movies, particle limits).
- `*.gfg`: XML localization config.
- `screens/*.h`: C `#define`s of UI element IDs.
- `.say` (in `say.hog`), `.mission`, `.col`, `.sca`: INI-style text.

## ✅ `.dbl` — chunk bundle

All 1,212 shipped `.dbl` files parse with no trailing bytes (1,203 tagged `DX`,
9 loadscreens tagged `DB`). Reader: `crates/mtr-formats/src/dbl.rs`.

```
File header (0x20 bytes)
0x00 u32 0x30            constant
0x08 [u8;2] "DX" | "DB"  platform tag
0x10 u32 0x100           format version?
0x18 u32 chunk_count
0x1C u32 max_chunk_size  = largest chunk data_size in the file (verified on all files)

Chunk = 0x40-byte header + data
0x00 u16 kind
0x02 u16 version         0x0E for most kinds, 0x0A for particle kinds (0x64-0x6D, 0x84-0x8C)
0x04 u32 data_size       always a multiple of 0x20; tail padded with 0xEE
0x08 u16 flags           constant per kind (load pool / alignment?)
0x0A char[] tag          "1000" in every file
```

### Chunk kinds (45 total). Purpose guessed from contents unless marked ✅

| kind | files | MB | guess |
|---|---|---|---|
| 0x0082 | 1183 | 832 | ✅ texture set (below) |
| 0x0104 | 690 | 0.1 | texture name → index table (`backpack.01` → 1 …) |
| 0x0023 | 190 | 96 | ✅ meshes (skinned characters and most world geometry), then a skeleton in 170 of them (below) |
| 0x0087 | 121 | 41 | ✅ animated / swappable textures (below) |
| 0x0060 | 27 | 36 | ✅ level scene nodes: places every model (below) |
| 0x0022 | 265 | 30 | ✅ static meshes (below) |
| 0x0280 | 26 | 10 | ✅ level collision: objects of triangles (below) |
| 0x0067 | 455 | <1 | ✅ materials (below) |
| 0x0029 | 455 | <1 | ✅ per-model texture lists (below) |
| 0x0101 / 0x0103 | 1 | — | `objects/boneinfo.dbl` skeleton info |
| 0x0200 | ~27 | — | lights: name (`ingamelight_002`), colours, position, radius |
| 0x0201 | ~25 | — | named locators with positions (`locator_frankie_platform`) |
| 0x0203 / 0x0210 | ~24 | — | camera paths (`MR_campath`) |
| 0x0209 | ~25 | 0.9 | per-model key/value properties (`instance_index`, `texture_transform_uvel`: scrolling textures) |
| 0x0600 / 0x0601 | ~24 | — | world sound emitters? (`fire_loop`) |
| 0x0098 / 0x0099 / 0x009A | 8 | 3 | ✅ driven-key animation: animated nodes, curves, drivers (below); `0x009B`/`0x009C` (particle and sound events on those drivers) not decoded |
| 0x0068 / 0x0069 (levels) | 27 | <1 | ✅ visibility regions (below) |
| `0x0064–0x006D, 0x0084–0x008C` | ≤39 | 2.5 | ✅ particle systems (`data_dx/particles/*.dbl`, below) |

Run `mtr dbl scan <game dir>` for the full table.

## ✅ Texture set — `.dbl` chunk `0x82`

8,026 textures: 7,905 decode directly; the other 121 are animated placeholders whose frames
are in `0x87` chunks (below). 0 errors.
Reader: `crates/mtr-formats/src/texture.rs`.

```
0x00 u32 texture_count
0x18 char[32] truncated source path
0x38 texture_count × 0x48-byte record:
  +0x00 u32 format          low 6 bits = base format, higher bits = flags
  +0x0C u32 pixel_offset    from start of chunk data
  +0x10 u16 width, u16 height
  +0x1C u32 palette_offset
  +0x20 u16 pal_w, u16 pal_h   entries = pal_w × pal_h
  +0x28 char[32] name       tail of the .tga path
```

| base | meaning | verified by eye |
|---|---|---|
| 0x02 | RGBA5551 (R in low bits), alpha bit always set | skin tones correct |
| 0x08 | 4-bit palette, 16 × RGBA32 entries, low nibble first | |
| 0x09 | 8-bit palette, 256 × RGBA32, **PS2 CSM1 order** (swap entries 8–15 ↔ 16–23 in each 32) | speckle gone after unswizzle |
| 0x1A | RGBA5551 with real cut-out alpha | leaf mask correct |
| 0x1C | RGBA32 | |

Flags: `0x40` = animated placeholder (`*_atx.tga`, pixel_offset 0, frames in a `0x87` chunk);
`0x4000` = unknown, every case is 256×128.

Alpha uses the PS2 range: 0x80 = opaque. Decoders double it, clamped to 255.
Some textures are white with alpha only (e.g. blueprint line art), so they look blank in a viewer.
No mipmaps: pixel data is exactly w × h × bpp.

## ✅ Meshes — `.dbl` chunks `0x22` and `0x23`

All 455 mesh chunks parse: 10,430 models, ~3.9 M part-0 triangles, every draw call's
index and vertex ranges checked. Reader: `crates/mtr-formats/src/mesh.rs` (byte layout in
its module docs). Checked by eye with `mtr mesh png`: pickups, world geometry and skinned
characters (in bind pose) all render correctly.

Structure:

- **Chunk:** `u16 model_count`, then a table of model offsets.
- **Model:** bounding sphere and box, a 64-byte name (Maya shape names), `part_count` parts.
  Flags at +0x02 are `0x20` for static models and `0x160` for skinned ones.
  - Parts are stored back to back. In the samples checked, extra parts overlap part 0, so
    they're probably LOD levels. Some models have up to 68 parts, though, so this isn't settled.
  - 139 `0x23` models have no parts (e.g. `MusicRmTableShape`); probably placeholders.
- **Part:** starts with `0xDEADBEEF` (a runtime pointer slot). All offsets inside a part
  are relative to that marker.
  - **Vertex buffers:** a `{data_offset, count, stride, bytes}` header for each.
  - **Format records:** each holds an FVF (0 for skinned), a vertex-declaration offset,
    and a vertex-buffer index.
  - **Vertex declaration:** real Direct3D 9 `D3DVERTEXELEMENT9` entries ending in
    `D3DDECL_END`. Position isn't listed: it's always a float3 at offset 0. Skinned
    vertices add one float after it (only 0.0 / 1.0 seen, so likely a bone slot).
  - **Indices:** one `u16` index list.
  - **Draw calls (40 bytes each):** render group, format index, bone-palette index, start
    index, min vertex, vertex count, primitive count, primitive type. Every draw in the
    game is type 5, `D3DPT_TRIANGLESTRIP`. A draw picks its vertex buffer *through the
    format record*.
  - **Render groups (32 bytes each):** flags, an unknown word, `100.0f`, and a material
    index into the file's `0x67` list. A draw's group field selects one.
  - ✅ **Group flag `0x08` = single-sided (cull back faces).** Set on 32,144 of 50,487 level
    draws (27 levels). Proven by eye on `lz_fly.cut`, whose camera sits behind a one-sided
    wall of `a1_robinson`: drawn two-sided the whole shot is that wall; with back faces
    culled it shows Lazlo flying past; culling front faces instead still shows the wall. 50
    such draws sit on 34 mirroring nodes (negative determinant), whose triangles the viewer
    reverses so the visible side survives. Other group flag bits (`0x02`, `0x04`) are ❓.
  - **Bone palettes (skinned parts):** count at `P+0x2C`, list at `P+0x30`. Each entry is
    `{u32 count, u32 offset}`, pointing at `{u8 bone, u8 slot}` pairs with slots 0, 1, 2… in order.
    A draw's palette field selects one. See "Skinning" below.

Vertex layouts seen: position only; + colour; + colour + UV; + normal ± colour ± UV;
a second UV set (lightmaps?); skinned = position + blend + normal + colour + UV (± UV2).
UVs follow D3D convention (V down); the OBJ exporter flips them.

Still open: what the extra parts are, the render-group flags, and how bone palettes map draws to bones.

## ✅ Collision — `.dbl` chunk `0x280`

Reader: `crates/mtr-formats/src/collision.rs`. `mtr world scan` checks all of it: 26 levels have a
collision chunk, holding 123 objects and 142,858 triangles. Every triangle has a unit normal, none
is degenerate, every normal agrees with its vertex winding (all the same way), and every triangle
lies inside its object's bounding box.

**Layout:**

- `0x00`: `u32 object_size[32]` (0 = unused slot). Objects follow back to back from `0x80`.
- **Object:** a `0x44`-byte descriptor, then its triangles, then its spatial tree (not decoded).
  - Descriptor: flags (`0x10000` in all 123), bounding box, bounding sphere, triangle count at
    `+0x30`, and a small number at `+0x34` (3–6, probably the tree depth).
  - Triangle, 56 bytes: `u32 tag`, unit normal, three vertices, `u32` (usually 0). `tag` is a packed bitfield:
    - ✅ **Bits 24–31 (`tag >> 24`):** dominant normal axis/sign bucket (`0` = `+Z`, `1` = `+Y`, `2` = `+X`, `4` = `-Z`, `5` = `-Y`, `6` = `-X`), verified against all **142,858 / 142,858** triangles across 27 levels (`1`: 58,476/58,476 have `ny > 0.5`; `5`: 8,076/8,076 have `ny < -0.5`; `0`/`4`: 37,267/37,267 have `|nz| >= |nx|`; `2`/`6`: 39,039/39,039 have `|nx| > |nz|`).
    - ✅ **Bits 16–23 (`(tag >> 16) & 0xFF`):** `SurfType.tbl` index (`0..50` seen across 64 entries): `0` `default` (34,350), `4` `ladder` (8 tris in `a1_sciencefair`), `5` `vaulttrigger` (945 tris, 11 levels), `7` `climbable` (19,080 tris, 15 levels), `10`/`12` `damage1`/`damage3` (102 + 5,047), `16`–`18` `shallowwater`/`deepwater`/`water` (1,445 + 5,868 + 345), `50` `sidlebarrier` (2,659 tris in `a1_robinsonhouse_ext`).
    - 🔍 **Bits 0–15 (`tag & 0xFFFF`):** RGB565 debug/editor colour (`0xFFFF` white, `0x7BEF` grey, `0xF81F` magenta).
    - **Ladders & traversal markers:** Most ladders are `0x60` scene nodes / `.AP` actors (`Ladder1_1`, `Sand_Ladder`, `FireEscape_Ladder*`, `S_ladderA`, `LADDER`) or `climbable` (`7`) collision rather than tag `4` (`ladder`, only 8 tris in `a1_sciencefair`). 🔍 What makes them climbable is a vertical `0x203` path named `ladder…` (see Camera paths): none of the 16 stands on tag-`4` collision. Sidle ledges use `sidletrigger.sx` + `SidleBarrier.sx` in `.AP` (`a1_robinson`, `a1_egypt`); pushable props use `propPushPullable=True` in `.AP` (`a1_subbasement`, `pushpull_included=True` in `a1_egypt`). The `ladder` (4) triangles are a chain-link gate panel and two fence-top strips in `a1_sciencefair`, not ladders. 🔍 `climbable` (7) is used by the viewer as the ledge-grab/climb marker: plausible (it sits on ledge walls and tops across 15 levels), not proven; `noledgegrab` (61) and `vaultable` (6) occur nowhere. Of the 11 pushables, only `a1_egypt`'s `PUSHPULL_STATUE` has collision of its own; the `a1_subbasement` vases and `a1_subbasement2` soda packs have none in the level or on their node.

**Placement:** collision is stored directly in level space, with no node transforms. Checked: the
collision floor is 0.24 below `Start_Position` in `a1_robinson`, and 1.5 cm from a dining chair's
base. It is much coarser than the visible mesh: stairs are ramps, for example.

Object 0 is the level itself (`a1_egypt`: 7,040 triangles); the others are small separate pieces.

**Collision layers.** Each object's slot (1–31) is a *layer* that scripts switch on and off:
`collisiontoggle.sx` reads `ai/nLayer` (the slot), `ai/nInitOn` and `ai/strMsgOn`/`ai/strMsgOff`, and
calls `EnableCollisionLayer(layer)` / `DisableCollisionLayer(layer)` (101 toggles across the
install; `HoloMiniHamster.sx` also calls them). 🔍 Slot = layer is shown by `a1_egypt`: slot 2 is a
ring of 12 m invisible walls around Room 1's rotunda (x 11–21), its toggle
`CollisionTriggerVolume_001` has `nInitOn=0`, and `WalkInTrigger_OnCol2` (active only after
`EnableSet3`, just past `CP1b`) sends its `OnColl2`. With the layer always on, Wilbur was walled in
at the foot of the stairs (owner's window test); with it off he walks through to `CP1b`. Layers no
toggle names stay on (a guess).
`0x283` holds two bounding boxes covering the collision; `0x281` is not decoded yet. `0x284` is
the AI navmesh (see the navmesh section below).

## ✅ Level layout — `.dbl` chunk `0x60`

Reader: `crates/mtr-formats/src/node.rs`. `mtr world scan` checks all 27 levels with 0 problems:
24,692 nodes; every model index is valid, and every model in every level is placed by at least
one node. Verified in `mtr-viewer`: the Robinson house foyer and dining room appear fully
furnished, with ten instanced dining chairs set around the table.

**Level geometry is drawn only through nodes.** Each node places one model with a 4×4 transform
(row-major, translation in the last row, may scale: the sky dome is placed at 0.6). Models are
reused: all ten dining chairs share the same seat, back and leg models.

Node record (`0xF0` bytes, from offset `0x10`; count at `0x00`, record size `0xF0` at `0x04`):

| offset | field |
|---|---|
| `0x00` | transform (16 × f32) |
| `0x40` | bounding sphere, level space |
| `0x50` / `0x5C` | bounding box min / max, level space |
| `0x68` | flags: `0x01` starts hidden, `0x04` glass (`0x80` is *not* "visible": walls and floors lack it) |
| `0x70` | kind: `0x27` prop parts, `0x2F` / `0x37` / `0x3F` actors and doors, `0x31` most others |
| `0x7C` | model index (`0xFFFFFFFF` = none) |
| `0x9C` | offset of extra data after the node table |
| `0xD0` | name (32 bytes): `DiningChair11seat`, `Start_Position`, `occluder13`, … |

**What not to draw:**

- **Nodes with flag `0x01`** (1,716 of 16,577): broken halves of breakable things, forced-hide
  collision, triggers, effect markers. Scripts show them later; `Wilbur.exe` sets and clears the
  same bit (`0x422950`). Their collision still counts.
- **The other act's sky.** The garden and the train room hold two skies, `a1_0`–`a1_17` (bright day)
  and `a2_0`–`a2_17` (ruined city). The second is shown when `pd:actNumber` is 1 (`0x4228d1`).
- **Placeholder models:** named after another file (`characters/Frankie_Hi.DBL`,
  `objects/HavocGloveSeal.dbl`), just a unit box or marker, used by spawn points, triggers,
  occluders and sound emitters. The transmogrifier keeps a full embedded copy and *is* drawn.
- **`Start_Position`:** has its own small cube.
- **Draws with an empty material:** flat white or magenta helper panels (occluders, portals).

Model flag bit `0x100` marks instanced sub-objects (`DiningChairShape->seat`); it does not
mean "placeholder".

Characters standing in levels are spawned at runtime. Several share one proxy box (`franny`,
`unclelazlo` and `grandpabud` all use the Grandpa Bud box), so which model to load is decided
elsewhere (probably the `.sx` scripts).

## ✅ Materials — `.dbl` chunks `0x67` and `0x29`

Reader: `crates/mtr-formats/src/material.rs`. `mtr mat scan` cross-checks all 455 files with
0 errors: every texture index is in range and every render group points at a real material.
Checked by eye with `mtr mesh png`: Cornelius, the glasses and the Egypt mummy render with the
right textures in the right places.

**How a draw finds its texture:** draw → render group (`draw.group`) → material
(`group.material`, an index into `0x67`) → first layer's texture index → the file's texture set
(`0x82`). Every file has at most one texture set.

**`0x67` materials:** `u16 count, u16 1, u32 offset[count]`, then records:

- `u32 0xFFFFFFFF`, `u32 layer_count`, then 44-byte layers.
- Layer counts seen: 0 (623 empty records — not only at index 0), 1 (3,336), 2 (371).
- Layer: `u16 texture`, `u8 0`, `u8 1|6`, `u8[4]` flags (last byte 0/4/6; 6 on the second,
  environment-map layer), `u32` colour/flags (e.g. `0x00D3F6D2`), `char[32]` Maya node name.

**`0x29` per-model texture lists:** same table header, one record per model in the mesh chunk:
`u32 count, u32 texture[count]`. They're *texture* indices, not material ones, covering every
layer of every material the model uses — probably a preload list. They match the meshes for
10,285 of 10,430 models. Exceptions: the 139 models with no geometry, and 6 crate /
ground-break models that list one extra texture (likely a damaged version swapped in at runtime).

Still open: the layer flag bytes and colour word, and the render-group flags.

Draws whose material has no layers render untextured. In every file checked that is the only
cause (`mtr mesh png` reports it), so those surfaces are presumably vertex-coloured or invisible.

## ✅ Skeletons — tail of `.dbl` chunk `0x23`

Reader: `crates/mtr-formats/src/skeleton.rs`. `mtr skel scan` parses all 170 skeletons (8,045
bones, up to 219 per character) with 0 problems. Checked by eye with `mtr mesh png --bones`:
on Wilbur, joints land on the hips, knees, ankles, spine, neck, head, face and fingers, in front
and side views.

There is no header: bone records start where the last model ends and run to the end of the
chunk (before the `0xEE` padding). 20 `0x23` chunks have no skeleton.

```
Bone (0xF0 bytes)
0x00 f32[16] bind           bone -> model space; row-major, translation in the last row (D3D)
0x40 f32[16] inverse_bind   inverse of bind; exact to ~0.005 except one bone (ant_fly "bone1")
0x80 u32 first_child        0 = none
0x84 u32, 0x8A u16          unknown
0xA0 f32[4]                 bounding sphere?
0xB0 char[16] name          truncated ("unscale thighle", "ol calfleft-40")
0xC0 u32                    unknown link; not the next sibling
0xC4 u32 parent             record 0 is the root
0xC8 u8 group               body-part group: 1 root/body, 2 spine, 3 head, 8/9 right leg/foot,
                            10/11 left leg/foot, 14 twist, 23 face, 31 helper bones
0xC9 u8 index               the bone's own index; in record 0, the bone count
0x94 f32[3]                 pivot: the bind position (part of the bind matrix)
0xCA u8 per_axis            1 on "olxyz" helper bones: one share per axis
0xCB u8[3] percent          share of the followed bone's turn, NN on "ol <bone>-NN"
0xCE u8 follows             the followed bone, 0 = none
0xCF u8 follows_too         a second followed bone, taking percent[1]; 0 = none
0xE8 u8, 0xE9 u8            0xE9 is 1 on "unscale" bones 🔍
```

- Parents don't always come before their children (e.g. `Chain2`).
- Some rigs are flat: the receptionist robot's arm segments are all parented to `main`.
- Rigs include helper bones, which no `.mdb` has tracks for. `ol <bone>-NN` turns by NN % of
  the followed bone's turn away from its bind pose, about its own pivot (`0x4c71d0`); it shapes
  sleeves, elbows and shoulders. `mtr skel scan` checks that the followed bones exist.
  `unscale <bone>` probably undoes scaling 🔍 (not implemented).

**Skinning** is rigid, one bone per vertex. A skinned vertex's extra float (always a whole number
0–15) is a *slot*; the draw's palette turns the slot into a skeleton bone index. The posed vertex is
`position × inverse_bind[bone] × posed_world[bone]`. `mtr skel scan` checks all 20,902 palette
entries in the game name real bones; `mtr mesh scan` checks every vertex a draw uses has a slot
inside its palette. (Vertex *ranges* overlap between draws, so the check follows the indices.)
Verified by eye with `mtr mesh png --anim`: Wilbur standing, running and walking, fully textured;
Frankie's stance; Carl's walk.

Still open: the unknown fields above.

## ✅ Animations — `.mdb` files, chunks `0x100` and `0x102`

`.mdb` files (201: characters, avatars, objects) use the same container as `.dbl` with tag `DB`.
Each has two chunks: `0x100` (animations) and `0x102` (action names). Reader:
`crates/mtr-formats/src/anim.rs` (byte layout in its module docs). `mtr anim scan` parses
all 1,434 animations (54,360 tracks, 1.49 M keys) with 0 problems.

**Pointers** in `0x100` are self-relative: the stored `i32` with its low two bits cleared (they
are always `11`) is added to the pointer's position + 4.

**Structure:**

- **Header:** animation count, bone count, a pointer to the bone table, one pointer per animation.
- **Bone table:** 56-byte entries: name, a flags word (equal to the skeleton bone's group in every
  case checked on Wilbur), and the local rest rotation as a 3×3 matrix. The rest rotation is
  identical to the skeleton's `bind × inverse(parent bind)`. Bones are matched to skeleton bones
  by name; a table can list bones from several rigs.
- **Animation:**
  - A 16-byte name (truncated to the last 15 characters), duration in frames, track count.
  - Key/value property strings: `MotionRate=2.5`, `CameraPelvisModeOffFrame=0`, …
  - Tracks, each with a channel mask, a pointer to its bone, and a pointer to its channels.
    Mask bits 0–2 are translation `xyz`, 3–5 scale `xyz`, 6–9 the rotation quaternion `xyzw`.
- **Channel:** key count, key pointer, and an `f32` scale. Keys are `{u16 time, i16 value}` with
  `value = i16 × scale` (about 2⁻¹⁵ for rotations). With no keys, the scale word *is* the
  constant value. Key times always start at 0 and increase, running to about 10 × the duration.

**Applying keys:** they are offsets from the rest pose. A bone's local rotation is
`R(key quaternion) × R(rest)`, in the D3D row-vector convention; its translation is
`rest translation + key translation × R(rest)`: keys move a bone along its *own* rest axes, not
its parent's. That matters wherever the rest rotation is not the identity (lips, jaws and brows,
which hang from a turned `head`; the limbs of the foreman and MiniSentry). Evidence: the middle
upper lip (child of `head`) should move with its neighbours (children of `jaw4`); over 7,475
frames of 46 cutscenes it differs from them by 2.8 mm rms along its own axes, 10.6 mm along the
parent's (they move 7.3 mm). By eye, Franny's upper lip stays whole, the foreman's legs fit his
chair, and the pieces of a disassembled couch, lamp and table land on the floor instead of hanging
in the air. `mtr_formats::anim::pose` implements this. The rotations were confirmed by eye:
Wilbur's stance stands naturally and his walk and run cycles stride correctly. The transposed
quaternion, and the reversed multiplication order, both produce broken poses.

**`0x102` action names:** `u32 count, u32 id[count]`, then the names. There is exactly one per
animation in the same order, so they give the full gameplay names that the truncated animation
names lose: `WALK`, `RUN`, `LEDGEGRAB`, `CHARGEBALL_THROWC`, `FACE_BLINK_GROUP`…

**Partial clips:** scripts also start clips with tracks for only 1–7 bones (`FOLLOW`, `SHUFFLE`,
`PROPELLER_SPIN`); full-body clips have 40 or more. The viewer plays them on top of the current clip
(guess 🔍: a clip counts as partial when it has under a quarter of the playing clip's tracks).
Alone they leave the character in its bind pose, arms out.

Still open: what the action ids and the two header words after the track count mean, and the
exact time unit (keys run to ~10 × duration, slightly over in a few clips).

## ✅ Animated textures — `.dbl` chunk `0x87`

Reader: `AnimatedTexture` in `crates/mtr-formats/src/texture.rs`. `mtr tex scan` checks all of
them: 121 chunks, one for each of the 121 `_atx` placeholders; 5,097 frames (1,122 distinct
images) decode; every frame matches its placeholder's size; 0 problems.

```
0x00 u32 0
0x04 u16 33   u16 33     same in every chunk: probably ms per frame (30 fps)
0x0C u32 frame_count
0x10 u32 texture         the placeholder's index in the file's texture set
0x18 frame_count × 0x48-byte texture record (same layout as chunk 0x82),
     offsets relative to this chunk
```

- Frames with identical pixels share data, so repeated records encode holds: one animation
  has 241 frames but only 3 images.
- Not all are animations. Some hold alternate looks picked at runtime: Wilbur's
  `WilburQuilt_00_ATX` has 4 shirts (`mtr mesh png --frame N` shows each), and the generic kids
  have outfit variants. How the game chooses a frame is still unknown.
- The `.AuxImageAttr` text files next to many `.dbl`s are per-texture import settings
  (`FilterType`, `TwoSidedFaces`, `RealTimeLit`, `MipMapping`, per-platform formats), not frames.

## 🔍 Cutscenes — `.cut` (container ✅, timeline 🔍, curves ✅)

Reader: `crates/mtr-formats/src/cut.rs`; tool: `mtr cut list <file> [--all]`, `mtr cut scan <dir>`.
**All 47 `.cut` files (46 in `data/cutscene/` + `data/CutPreview.cut`) parse with 0 problems:**
208 tracks, 2,037 timed elements, 1,165 curves (6,087 Bézier segments), 157 character
animations (14,414 bone tracks), 847 s of cutscenes in total.

**Container ✅.** A text header from the build tool "DBLMerge", then an ordinary `.dbl` bundle
(tag `DB`). The first line is the header length in decimal (416 in every file). The `Contents:`
lines list the merged parts with sizes (`.cutbin`, `.dbl`, `.mdb`). Each part was a one-chunk
`.dbl`, so `file size = header + 0x20 + Σ(part − 0x20)` exactly, in 47/47 files. The chunks are
always `0x0403`, `0x0092`, `0x0100`, in that order.

**`0x0100` animation ✅.** Same layout as `.mdb` chunk `0x100`; the existing reader parses all
47. One animation per animated character (157 in all, 1–3 per file), named `<cut>_<character>`
or after a motion (`AR_801_Stanley`, `_001_WilburAllB`, `lbur_motion_run`; names keep the last
15 characters). All animations in a `.cut` share `set.bones`, while each `Animation` holds only
that character's `tracks`. Bone names match the model's skeleton by `anim::bone_key`: lower-case
and the first 15 characters, because skeleton names (chunk `0x23`) are stored lower-case and cut
to 15 characters while clip bone names keep their case and run to 16 (`lowereyelid1Righ`).
The cut leaves about 33 characters with two bones called `lipscornerright`, for the clips'
`LipsCornerRight1` and `LipsCornerRight2`. The mirrored left bones keep their digit and tell them
apart (`2` is the outer one ✅, and comes first in the skeletons); where both sides are cut, the
reader numbers them in skeleton order 🔍.
With that rule **88.2 %** of a clip's animated bones are found in its model's skeleton (mean over
90 resolved character tracks, range 31–100 %; 9 tracks at 100 %). Whole-name, case-sensitive
matching found far fewer (e.g. `ar_001.cut` Wilbur: 64 of 193, vs 156 of 193 now). The rest are
mostly face bones whose names differ between clip and rig (`BrowLeft1` vs `uppereyelidleft`) and
props carried in the clip (`album`, `bag`, `camera`) ❓.

**Character placement & open keys (proven across 47 `.cut` files):**
* `MainCharacter` / `EnvironmentalActor` track positions sit directly in **level world coordinates**
  (e.g. `lz_fly.cut` `unclelazlo` lands at `(19.31, 7.49, -23.39)` next to `A1_robinson` node `(21.00, 8.34, -23.95)`;
  `gs_can.cut` `unclegaston` stands at `(-38.84, -0.11, 4.02)` near node `(-37.68, 0.47, 8.70)`).
* `0x0F` `model_name=` resolves to `data_dx/{characters,avatars,objects}/*.DBL` for all shipped
  cutscenes (only `CutPreview.cut`'s `characters\carl_hi` is absent; `carl_low.DBL` exists). Tracks
  without `model_name=` use the level actor (`MainCharacter` → `wilbur_low`, `EnvironmentalActor` →
  `0x0D` instance name).
* `0x21` (kind 12): `1` in all 44 Euler-radian `Camera` tracks, `2` in all 3 quaternion `Camera` tracks.
* `0x3C` (kind 3): animation playback speed (`1.0` in 157/192 clips, `0.47..2.40` in 35/192).
* `0x1D` (kind 3): `0` in 191/192 clips, `1` in 1/192 (loop flag).
* `0x14` (track): track category/flags (`0`: 54, `3`: 3, `4`: 1, `6`: 19, `7`: 90, `8`: 1, `10`: 40).
* Kinds `10` / `11`: show/activate (`114`: 71 `EnvironmentalActor`, 42 `MainCharacter`, 1 `ParticleEmitter`)
  and hide/deactivate (`8`: 6 `EnvironmentalActor`, 1 `MainCharacter`, 1 `ParticleEmitter`).

**`0x0092` curves ✅ (layout), evaluation 🔍.** A `u16` count, `u16` 1, then `u32` offsets
(`offs[0] = 4 + 4·count`). Each curve is `char[16]` name (last 15 characters of the channel
name, e.g. `to Camera10_1_0`), `u32` segment count n, `u32` flags (0 in 1,132/1,165), `f32`
duration, a start point `(t, v)`, then n × (control 1, control 2, end point), each `(t, v)`. The
size is exactly `36 + 24n` and the last time equals the duration for all 1,165 curves. In 1,107
the control times sit at exactly ⅓ and ⅔ of the segment: cubic Bézier in (time, value);
`Curve::eval` solves time → value. Not yet checked visually (no cutscene playback yet).

**`0x0403` timeline 🔍.** A stream of `u32 key` + value. The value type depends only on the key:
`i32`, `f32`, or a NUL-terminated ASCII string padded to 4 bytes. The padding bytes are often
leftover garbage, not zeros (e.g. `file\0\xce\x96\x01`). With the key table in `cut.rs`,
all 47 timelines parse to the exact end, and an unknown key is a parse error.

```text
header   0x00 "file", 0x01 1.4, 0x05 0, 0x06 duration (s), 0x3A 0, 0x3B duration, 0x22,
         0x37/0x38/0x39 strings (empty in 45/46; "sand_port"/"all" once), 0x02 track count,
         0x03 "0".."n-1"
track    0x04 id, 0x00 type, 0x12 index, 0x13 parent (-1 always), 0x14 ? (0/3/4/6/7/10),
         fields (0x0D instance or text id, 0x0E, 0x0F ";model_name=...;cut_scene_shadow_..."),
         elements, 0x08 1 = end of track
element  0x07 start time (s), 0x09 kind, then:
         3  play animation 0x10 (192/192 name an animation in the same .cut), 0x1D, 0x3C
         5  curve link: 0x15 channel, 0x16 curve name (the set equals 0x0092's names in 47/47)
         6  position 0x17..0x19          8  rotation 0x17..0x1A (meaning of 4 values open)
         9  event: sound 0x31 + 0x1C file, or script message 0x2B + 0x0D target
         10, 11 no fields (open)        12 camera lens: 0x1E field of view (deg), 0x1F, 0x20, 0x21
         (no 0x09) cue: a bare time; TextPoint tracks are made of these (subtitle timing, guess)
```

Track types: Camera 47, EnvironmentalActor 66, MainCharacter 41, TextPoint 34, Sound 14,
Trigger 5, ParticleEmitter 1. Proven: track count = `0x02` (47/47), every track closed by
`0x08` (208/208). Element times lie in `[0, duration]` and never decrease in 207/208 tracks.
Script messages sent from cutscenes: 6 distinct (e.g. `VidOn`/`VidOff`). Sound files: 14.

**Curve channels & rotation (47 `.cut` files; what is proven and what is not is marked):**
* Channels `1–3` = position `(X, Y, Z)` (matches kind-6 `0x17..0x19` at `t=0` in 151/152 curved tracks; only `ar_sphere.cut:ParticleEmitter` differs).
* ✅ Channels `4–6` (+ `7` when present) hold the same rotation values as the kind-8 element
  (`0x17..0x1A`) at `t = 0`, exactly, in all 47 `Camera`, 63 `EnvironmentalActor` and 41
  `MainCharacter` tracks. This proves which channels are rotation; it says nothing about how to
  interpret the numbers, which are the same values stored twice.
  * 🔍 Without channel `7` (44/47 `Camera` tracks, `0x1A = 0`): Euler angles in radians, applied in
    `YXZ` order with `+Z` forward. The order was chosen **by eye** (the six cutscene shots in this
    section frame their subjects), not proven numerically.
  * 🔍 With channel `7` (3/47 `Camera` tracks — `gg_001`, `st_107`, `wm_001` — and all 104 curved
    character tracks): a quaternion `(x, y, z, w)` scaled by about 100. Of the 105 kind-8 values
    on such tracks, 95 have length 100.0 (±1 %); 10 do not (98.0 to 280.2, e.g. `ar_801.cut`
    280.2, `old_02.cut` 165.8, `sub_boss2.cut` 159.9). The viewer normalizes them; why those 10
    differ is ❓.
* Channels `8–10` = scale `(sx, sy, sz)` (`1.0` in sampled tracks; 17 `EnvironmentalActor`, 24 `MainCharacter`).
* Channel `12` = camera FOV in degrees (matches kind-12 `0x1E` at `t=0` in 26/26 tracks with `0.000000` max error; channel `30` does not appear).

**Bulk verification (`mtr cut check`, all 47 `.cut` files):**
* **Cameras:** `47 / 47` finite across `t = 0, duration/2, duration`; FOV range `[20.0°, 70.0°]`.
* **Explicit `model_name=`:** `16 / 17` distinct paths resolve in `data_dx/{characters,avatars,objects}/` (only `CutPreview.cut`'s `characters\carl_hi` is absent; `carl_low.DBL` exists).
* **`0x0100` clip bones found in the model's skeleton:** 31–100 %, mean 88.2 % over 90 resolved character tracks (matched with `anim::bone_key`). `mtr cut check` takes `data/` or `data/cutscene/` and finds the game root by looking for `data_dx` above it.
* **Sounds:** `12 / 14` resolve to `<stem>.OGG` in `data_dx/stream/common.hog` (`convTest.wav`, `lab_explode` absent).

**Still open:** keys `0x01`, `0x05`, `0x0E`, `0x22`, `0x27`–`0x2A`, `0x2D`–`0x36`, `0x3A`.
(Euler `YXZ` with `+Z` forward chosen by eye from `gs_can.cut`, `lz_002.cut`, `fk_001.cut`,
`ar_sphere.cut`, `st_101.cut`, `or_001.cut`, and since back-face culling `lz_fly.cut`.)

## 🔍 Particle systems — `data_dx/particles/*.dbl` (container ✅, semantics ✅/🔍/❓)

39 `.dbl` files under `data_dx/particles/` (23 level-named, 16 effect/character-named).
All particle-specific chunks have chunk version `0x0A` (10); every file also contains a `0x0082`
texture set (version `0x0E`, 14). Every particle chunk begins with a `u16 count`, `u16 table_type`
(`1` = `u32` offset table of `count` entries; `2` = `u32` fixed record stride).
`mtr particle scan "$MTR_GAME/data_dx/particles"` parses all **39 / 39 files** (`264` chunks,
`2,502,432 / 2,502,432` bytes accounted for: `51,372` header, `2,436,694` records, `14,366` `0xEE`
padding, `0` unexplained, **0 problems**). Visuals checked by eye in `mtr-viewer` across 6 levels
(`a1_robinson`, `a1_egypt`, `a1_robinsonhouse_ext`, `a1_sciencefair`, `a2_altfuture`, `a2_magma`) and
`a1_subbasement_boss` against `--no-particles` twins.

| Kind | Name table | Files | Records | Bytes | Table type / stride |
|---|---|---:|---:|---:|---|
| `0x0064` | `0x0084` | 38 | 693 | 34,208 | type 2, stride 48 bytes |
| `0x0065` | `0x0088` | 39 | 4,173 | 2,137,888 | type 1, variable (observed ~508–536 B) |
| `0x0066` | `0x0085` | 39 | 1,575 | 125,760 | type 1, variable (`12 + 20 * N` B) |
| `0x006A` | `0x008A` | 11 | 165 | 39,776 | type 2, stride 240 bytes |
| `0x006C` | `0x008B` | 3 | 167 | 9,376 | type 2, stride 56 bytes |
| `0x006D` | `0x008C` | 2 | 4 | 1,280 | type 2, stride 312 bytes |
| `0x0084` | — | 38 | 693 | 14,688 | type 1, NUL-terminated strings |
| `0x0085` | — | 39 | 1,575 | 31,808 | type 1, NUL-terminated strings |
| `0x0088` | — | 39 | 4,173 | 100,608 | type 1, NUL-terminated strings |
| `0x008A` | — | 11 | 165 | 3,392 | type 1, NUL-terminated strings |
| `0x008B` | — | 3 | 167 | 3,520 | type 1, NUL-terminated strings |
| `0x008C` | — | 2 | 4 | 128 | type 1, NUL-terminated strings |

Observed record cross-references (0 out-of-range indices across all 39 files):
- `0x0064[i]` (`u16` at `+0x04`) → `0x0066[idx]` (693 / 693 valid).
- `0x0066[i]` (`u32` sub-count at `+0x08`, then `u32` at `+0x00` of each 20-byte sub-entry from `+0x0C`) → `0x0065[idx]` (all sub-entries valid across 1,575 records).
- `0x006C[i]` (`u32` at `+0x00`) → `0x006A[idx]` (`0..152` in `robot_sentry.dbl` where `0x006A` has 153 records; `0` in `a1_egypt.dbl` and `universal.dbl`).

Reproduce with `mtr particle survey "$MTR_GAME/data_dx/particles"`.

### Emitter (`0x0065`), Effect (`0x0066`), and System (`0x0064`) field semantics (K3)

| Chunk / Offset | Field | Type / Scale | Observed range (all 39 files) | Named example | Status & falsification |
|---|---|---|---|---|---|
| `0x65 +0x0C, +0x0E` | `tex_start..=tex_end` | `u16, u16` into `0x82` | `0..tcnt-1` (`4,166 / 4,173`); `0xFFFD` on `7` `*HeatDistort*`/`*Distortion*` | `Bubble` → `2..2` (`bubble.tga`); `LabSmoke_Cloud` → `3..7` (`clclouds01..05.tga`) | ✅ proven (would fail if indices exceeded `0x82` count or mismatched emitter names) |
| `0x65 +0x0B` bit `0x01` | `is_additive` | `u8` bitflag | `0` or `1` (`119 / 120` `additiveonly\*` textures have bit `0x01 == 1`) | `Blue_Sparks` (`additiveonly\blue_glowballlrg_r.tga`) = `1`; `LabSmoke_Cloud` = `0` | ✅ proven (would fail if `additiveonly` textures had bit 0 = 0) |
| `0x65 +0x92, +0x93` | `lifetime`, `var_pct` | `u8` (viewer: ÷ 30 fps), `u8` % | `1..255`; `var` `0..100` | median: flash `2`, spark `5`, smoke/cloud `9` (294 / 423 / 902 emitters) | 🔍 likely lifetime: the order flash < spark < smoke holds across the install. The ÷ 30 unit is a guess (smoke would live only 0.3 s) |
| `0x65 +0x98, +0x9A` | `size_x`, `size_y` | `u16` centimetres | `0..14745` | median: leaf `11`, drip `13`, bubble `19`, rain `65`, flame `131`; `Fire_Pot_Wisp` = `(45, 65)`; largest `LavaB_Dead_Flash` = `14745` (a 147 m full-screen flash) | 🔍 centimetres: they fit these sizes, and the Egypt fire pot then matches a frame of the original game (owner, by eye). The earlier `÷ 655.35` made leaves 1.7 cm and flames 20 cm |
| `0x65 +0xAC` | `spawn_radius` | `f32` (m) | `-10.0..12.0` | `MagniShotCharge_OuterRing` = `1.40`; `CBGAttract_GlowRing` = `0.25` | 🔍 likely (would fail if ring emitters had 0 radius while point sparks had large radius) |
| `0x65 +0xB8` | `initial_speed` | `f32` (m/s) | `0.0..54.44` | `LabSmoke_Sparks` = `8.0`; `Blue_Sparks` = `1.2`; `Bubble` = `0.2`; `MACHINESPARKS_FLUTTRL` = `0.0` (trail) | ✅ proven (would fail if static trails had high speed or sparks had 0) |
| `0x65 +0xC4, +0xC8` | `spread_1`, `spread_2` | `f32` (radians) | every one of 8,346 values is a whole number of degrees; 616 are above 2π (218 × `17.44` = 999°, 192 × `9.42` = 540°); 4,715 are `0` | `LabSmoke_Sparks` = `2π`; `CBGAttract_GlowRing` = `π/6` | 🔍 an angle in radians stored from degrees. A cone spread can't exceed 2π, so at least some of these are something else (rotation speed?) |
| `0x65 +0xD0` | `gravity` | `f32` (m/s²) | `-9.80..+15.00`; sparks avg `-4.71`, smoke avg `-0.08` | `LabSmoke_Sparks` = `-7.5`; `LabSmoke_Cloud` = `0.0`; `Bubble` = `+1.0` | ✅ proven (would fail if sparks had `+9.8` or smoke had `-9.8`) |
| `0x65 +0xD4` | `drag_or_vy` | `f32` | `-20.0..+1.0` | `LabSmoke_Sparks` = `-1.0`; `LabSmoke_Cloud` = `0.0`; `Bubble` = `+0.2` | 🔍 likely (would fail if unrelated to vertical damping/velocity) |
| `0x65 +0x0F8..+0x11B` | `size_x_curve` | `Curve4` | `3,814 / 4,173` non-default | `LabSmoke_Cloud`: `0.31 → 0.90 → 0.92 → 1.00` | 🔍 likely (curve shape over life; which property it scales is not tested) |
| `0x65 +0x11C..+0x13F` | `size_y_curve` | `Curve4` (4 keys) | `334 / 4,173` non-default | `Fire_Pot_BaseFlame`: `0.00 → 0.50 → 1.17 → 0.72` | 🔍 likely (would fail if unrelated to Y-stretch) |
| `0x65 +0x140..+0x163` | `color_curve` | `Curve4` (4 keys) | `2,302 / 4,173` non-default | `Dust_Chunk_Fly`: `1.00 → 0.50 → 0.50 → 0.05` | 🔍 likely (would fail if unrelated to color1→color2 blend) |
| `0x65 +0x164..+0x1AB` | `curve[3], curve[4]` | `Curve4` × 2 | values always `1.0, 0.5, 0.5, 1.0`; `curve[3]`'s head byte still varies (`3` × 2,053, `2` × 943, `0` × 766, `1` × 411) | — | ❓ unknown |
| `0x65 +0x1AC..+0x1CF` | `alpha_curve` | `Curve4` | `4,001 / 4,173` non-default; start value > 1 in 287 | `LabSmoke_Cloud`: `0.48 → 0.20 → 0.80 → 0.05`; `Blue_Sparks`: `1.50 → 0.50 → 0.50 → -0.02` | 🔍 likely (most fade towards 0 at the end) |
| `0x65 +0x1D4..+0x1EB` | `color1`, `color2` | `[f32; 3]` × 2, RGB `0..255` | whole numbers in all 24,000+ values | `Blue_Sparks` = white → black; `Fire_Pot_BaseFlame` = `[115,247,207]` → `[255,159,89]` | 🔍 two colours mixed by `color_curve`: curve `1.0` selects `color1`, `0.0` `color2`. Evidence: of 661 additive emitters with the default colour curve (`1.0` at birth and death), 579 have a black `color2` and 0 a black `color1` (additive black is invisible); 389 / 431 fire/flame/lava/ember emitters have a warm `color1`. Before E21b the viewer mixed the other way and the Egypt fire pot rendered green-cyan (owner-checked). RGB vs BGR is still untested |
| `0x65 +0x08` | `shape_flags` | `[u8; 4]` | `0x00..0xE8` | `LabSmoke_Cloud` = `0xC0`; `Bubble` = `0x20`; `LabSmoke_Sparks` = `0x42` | ❓ unknown exact emitter-shape enum bits |
| `0x66 +0x0C` | `spawn_count` | `u16` | `0..N` | `Active_TransTube` = `1`; `Bubbles` = `3`; `Blue_Sparks` = `5`; `Meatsplosion` = `12` | 🔍 likely (would fail if burst effects had count 0) |
| `0x64 +0x14, +0x18` | `fade_dist`, `cull_dist` | `f32, f32` (m) | `15..10000`; `fade ≤ cull` in 693 / 693 | `LabSmoke` = `(15.0, 25.0)`; `TrainSmoke` = `(30.0, 35.0)` | 🔍 likely (a consistent pair; the order is a consistency check, not proof of meaning) |
| `0x64 +0x1C, +0x1E` | `emit_interval`, `var_pct` | `u16` (÷ 655.35 s), `u16` | `0.08..1.70 s` in `a1_robinson` | `LabSmoke` = `78` (`0.12s`); `TrainSmoke` = `1114` (`1.70s`) | 🔍 likely (would fail if continuous emitters had 0 interval) |

Each `Curve4` block (36 bytes) is `head`, then `v0, t1, v1, t2, v2, v3`, then `extra` (`f32`) and `tail` (`u32`). The viewer uses only the six values. `head` is one byte `0..3` padded with `0xEE` for curves 1–5, but an `f32` (mostly `1.0`) for curve 0, so it may belong to the previous block. `extra` is `1.0` almost everywhere but has 76 distinct values in the alpha curve. `tail` is `0` except in 22 records. ❓ meaning unknown for all three. (Review K13.)

### Level placement (K4)

Levels place continuous/scripted emitters via `<level>.AP` sections with `emitter_name=<name>` (typically `ai=emittercontroller.sx`, plus `LOD1RadiusOverride`, `LOD2RadiusOverride`, `align_emitter_to_rotation`, `ai/messageOn`, `ai/messageOff`). The section name resolves to a `0x0060` scene node (or `0x0201` locator) for its 3D transform, and `emitter_name` resolves to a `0x0064` system (or `0x0066` effect) in `data_dx/particles/<level>.dbl`, `universal.dbl`, or `WorldDatabase.txt` `particlesN` files.

Across all 27 levels (`mtr particle place "$MTR_GAME"`):
- **Positions resolved:** **387 / 387** (`0x60` / `0x201`).
- **Definitions resolved:** **378 / 387** (`0x64` / `0x66`).

| Level | `maxparticles` | Pos | Def | Extra `particlesN` |
|---|---:|---:|---:|---|
| `a1_egypt` | 1200 | 72/72 | 72/72 | — |
| `a1_robinson` | 500 | 12/12 | 12/12 | `ZumZat` |
| `a1_robinson_storage` | 1000 | 7/7 | 7/7 | `ZumZat` |
| `a1_robinson_trainroom` | 1000 | 2/2 | 2/2 | — |
| `a1_robinsonhouse_ext` | 400 | 75/75 | 75/75 | `ZumZat` |
| `a1_sciencefair` | 750 | 23/23 | 23/23 | — |
| `a1_subbasement` | 900 | 10/10 | 9/10 | `Robot_Sentry`, `CameraBot` |
| `a1_subbasement2` | 1000 | 15/15 | 15/15 | `Robot_Sentry`, `CameraBot` |
| `a1_subbasement3` | 1000 | 4/4 | 2/4 | `Robot_Sentry`, `CameraBot` |
| `a1_subbasement_boss` | 1000 | 48/48 | 48/48 | `Robot_Guardian` |
| `a2_altfuture` | 700 | 16/16 | 16/16 | — |
| `a2_lizzy` | 500 | 9/9 | 9/9 | — |
| `a2_magma` | 1000 | 16/16 | 16/16 | `Screwball`, `Hoplight` |
| `a2_magma_interior` | 1000 | 29/29 | 23/29 | `Screwball`, `Hoplight` |
| `a2_oldtown` | 1000 | 6/6 | 6/6 | — |
| `a2_oldtown2` | 500 | 21/21 | 21/21 | — |
| `a2_robinson` | 500 | 11/11 | 11/11 | `ZumZat` |
| `a3_robinson` | 1000 | 11/11 | 11/11 | `ZumZat` |

(`a2_altfuture_warehouse`, `a2_altfuture_warehouse2`, `a2_lizzy_boss`, `a2_prometheus` [`Promethuis`, max 1500], `a3_industries` [`mini_bowlerHat`, `MegaDoris`, max 2500], `actionfigureviewer`, `chargeball` [`ChargeBall`, max 1000], `digdug` [`Screwball`], `frontend` have `0/0` `.AP` `emitter_name` entries; their emitters are spawned by scripts/characters.)

Unresolved definitions (9 / 387):
- `a1_subbasement`: `FX_ReGlowPulse` → `RedGlowPulse`
- `a1_subbasement3`: `Particle7` → `spark_trail_blue`, `Particle14` → `spark_trail_blue`
- `a2_magma_interior`: `FX_Sparks`, `FX_Sparks1`..`FX_Sparks5` → `Motor_Sparks` (6)

## ✅ Driven-key animation — `.dbl` chunks `0x98`, `0x99`, `0x9A`

Reader: `crates/mtr-formats/src/driven.rs` (byte layout in its `//!` header). Viewer:
`crates/mtr-viewer/src/driven.rs`. `mtr driven scan` parses the whole install with **0 problems**:
8 levels, 181 drivers, 1,242 animated nodes, 5,964 curves, 108,300 keys.

It is Maya's set-driven keys, exported. A **driver** (`0x9A`) is one number named by a Maya
attribute path (`|DriverSets_RM003|Set14|Driver_Set14.Fall14`). An **animated node** (`0x98`) names
a parent and a `0x60` scene node, stores its rest transform (translate, rotate in radians, scale,
local to the parent) and lists **channels**: target (0 visibility, 1–3 translate, 4–6 rotate,
7–9 scale), driver index and curve index. A **curve** (`0x99`) is keys of (time = driver value,
value, in/out tangents). Levels start a driver from `.AP`: `animatedinstancecontrol.sx` calls
`TriggerAnimatedInstance(reset, immediate)`, and `ai/driver_name` (matched to the attribute name,
`Fall14`), `ai/driver_duration` (seconds), `ai/driver_start_value`/`ai/driver_end_value` and
`ai/driver_type` (`oneshot`, `oneshotanddone`, `loop`) say what to play. In `a1_egypt` this drives the
collapsing pillars, crumbling floors, shattering statues and rumbling rocks.

Over all `.AP` files there are 177 `animatedinstancecontrol.sx` controllers. 153 set
`ai/driver_start_end_times=True` and give start/end values. The other 24 set it to `False` and give
no values; the viewer then plays the driver over its curves' whole key range (`a1_sciencefair`
`HideBooks` 0→1, `a1_subbasement2` grates 0→49). Some name no driver (`a1_subbasement2`
`FallingGrate_A`, `a1_robinson` `train`): every driver under `ai/instanceName` runs.
`ai/driver2_enable=True` adds a second driver with the same keys under `ai/driver2_*`
(`a2_altfuture_warehouse` cranes: the swing goes back to zero, then the platform drops).

| Claim | Status | Evidence |
|---|---|---|
| Offset-table layout of all three chunks; 20-byte channels; 28-byte keys | ✅ | every record of all 8 levels ends exactly at the next offset (or its `0xEE` padding); 0 problems |
| Channel indices point into `0x99` / `0x9A`; node and parent into `0x60` | ✅ | all in range; `a1_egypt` uses all 133 drivers and all 3,835 curves |
| Local transform is `v · S · Rx · Ry · Rz · T`, then times the parent's level matrix | ✅ | rest pose × parent = the node's own `0x60` matrix for **1,231 / 1,242** records (other rotation orders: fewer). The 11 others mostly have flag bit `0x100` (a pivot? not decoded) |
| Target 0 is visibility | ✅ | 0/1 step curves; shattered statue pieces go 1 → 0 at the end of their fall |
| `.AP` `ai/driver_name` = attribute after the last `.` | ✅ | 132 of 140 `a1_egypt` controllers match; the other 8 are `return_to_zero` resets that name only an instance. `Fall22` names two drivers |
| Curve shape = key flags `& 0xF0`: `0x20` straight line, `0x50` hold, else a 2D Hermite whose tangents bend time as well as value | ✅ | read in `Wilbur.exe` (`0x4e2d80`, `0x4e2ce0`) |
| A level starts with every driver at 0, not in the `0x98` rest pose | ✅ | exe; in `a1_egypt` the rest pose left the sand room's sheets and slabs in mid-air |
| `ai/driver_name` counts only among the drivers of `ai/instanceName`'s own pieces | ✅ | `0x4e3b60`; `Controller_Set68Rumble` asks a set-68 piece for `Rumble67`, and nothing happens |
| `ResetAnimationDrivers` (message, `data` = a group in the driver's path) puts those drivers back to 0 | ✅ | 3 uses in the game; `DriverSets_SandRoom` is 76 drivers |
| A pillar falls by eye | ✅ | `a1_egypt`, `--send-msg Go_Controller_Set1 --msg-time 9`: `PillarBig9Pcs_1` topples into pieces on the floor |
| Bit `0x20` on some targets, `layer` 0/1 (summed), the `0x98` flags word, the curve flags word | ❓ | |
| The `Time` driver (160 `a1_egypt` nodes) | ❓ | no controller names it; the viewer leaves it at 0 (the rest pose) |
| `ai/driver_start_end_times=False` = play the driver's whole key range | 🔍 | those 24 controllers give no values, and the key ranges fit what the names say (`HideBooks` 0..1, grates 0..49, `DropSign` 1..75). By eye: `FallingGrate_A` swings down flat into a walkway (`--send-msg GO_FallingGrate_A --msg-time 3`) |
| Driven pieces are solid and their collision moves with them | 🔍 | `a1_egypt` Room 1's breakable tiles (`Room_02BrokFloor*`, `Rm1Flr_BigChunk*`) sit at floor height over holes in `0x280`, with the kill plane `Death_Area1` underneath: the game must collide with the pieces. The viewer uses each animated node's mesh. Checked headless: Wilbur crosses the tiles, and dies when he rides `Rm1Flr_BigChunk7` down. Open: 3 never-animated tiles (`Room_02BrokFloor6`/`15`/`16`) over a hole have no collision yet; `0x281` (not decoded) may say what the game really uses |

## ❓ Binary formats still to decode

- `.sx` (247): compiled scripts, magic `SLNG`, then `0x12345678` (byte-order marker?).
- `.sc`/`.sc7`/`.sct`/`.sdt`. (`.dba`, `.dct` and `.fnt` now have sections.) (`.mdb`, `.var`, `.cut` now have sections above.)

## ✅ Visibility regions: `.dbl` chunks `0x69`, `0x68`

Reader: `crates/mtr-formats/src/visibility.rs` (byte layout in its `//!` header); `mtr vis list` / `scan`:
27 levels, 422 regions, 17,525 of 24,692 nodes in one, **0 problems**.

A level is cut into named, possibly turned boxes (`VIS_Music`, `VIS_mainFoyer`). `0x69` holds the boxes and,
for each, the regions seen from it. `0x68` is a tree whose top branches are the regions and whose leaves are
`0x60` nodes. The last region, `_REST_OF_WORLD_`, is always drawn and sees everything. Nodes outside the
tree (actors, triggers, markers) have no region. Without this, scenery meant for one room shows in another:
`a1_robinson`'s `Dinning_facade_view` (in `VIS_backyard`) blocked the stairs to Lazlo's lab.

| Claim | Status | Evidence |
|---|---|---|
| Layout; one branch per region; no node twice; no region lists itself | ✅ | every level; turned boxes fill their level-space bounds within 5 cm |
| Regions are picked by the camera's position, and overlapping boxes add up | 🔍 | not read in the exe. With it on, 68 of 74 sampled views in 10 levels are unchanged; the others lose only misplaced scenery |
| A node a script has moved is drawn from everywhere | 🔍 | our own safety rule |
| Record flags `0x20000000`, `0x40000000`, `0x2000000` | ❓ | |

## Split nodes (`(Vis …)`)

The exporter cuts a mesh at visibility-zone borders: several `0x60` nodes share one name and position,
and their model names differ only in `(Vis …)`. A script that hides, moves or fades the name means all of
them ✅ (`a1_egypt` sand sheets: moving only the first left the others floating).

## Level characters (viewer, `crates/mtr-viewer/src/cast.rs`)

Character nodes in a level's `0x60` table point at shared placeholder boxes. For example, `franny`,
`unclelazlo` and `grandpabud` all use the Grandpa Bud box, so the box doesn't say who
stands there. The node name does. The viewer maps node names to model files in `data_dx/characters`:
a hand-made table keyed by the name with trailing digits and `_N` removed (`zumzat_3` → `zumzats`,
`dimitri2` → `spike_hi`). The game's own mapping is presumably in its scripts, which aren't
decoded.

The viewer picks the animation file by scanning every `.mdb` in `data/{characters,avatars,objects}`.
Only files that animate at least half of the model's skeleton bones are considered. Those are
ranked by:

1. A file named after the node or the model (`frogbass.mdb` for `Frog_Bass`,
   `encounterNPClazlo.mdb` for `unclelazlo`).
2. A file that has a `…Stance` clip.
3. Bone coverage.

Bone names alone can't decide: all human characters share one biped rig, so they match about
equally (55–65%). The bones no file ever animates are helper bones (`ol …`, `olxyz …`,
`unscale …`), presumably driven at run time.

The idle clip is the one mapped to the `STANCE` action, else a clip named `…Stance` or `…idle`.
A character with neither stays in its bind pose. Spike's `STANCE` is `Spike__Hiding`, a
two-frame clip with no tracks.

Characters are placed in 4 levels: a1_robinson (24), a2_robinson (19), a3_robinson (14) and
a1_robinson_trainroom (1). Other levels name their characters differently, and the table doesn't
cover them yet.

## Props, glass, decals and untextured geometry (viewer)

- **Props.** Nodes of kind `0x27` are loose props: tables, chairs, vases and food. They are
  often articulated (`DiningChair11seat`, `…chairback`). The level collision (`0x280`) leaves them
  out; a1_robinson has no collision triangles at the dining table. The viewer adds the props'
  render triangles to the collision world, turning their normals to face up, so the player
  bumps into furniture and can stand on it. (`0x284` chunks are the AI navmesh, not prop
  shapes; see the navmesh section.)
- **Objects with settings** ✅ (`Wilbur.exe` `0x5add25`). An `.AP` object stops the player unless it has
  `collideWithPlayers=False` (1,259 do); a missing key means yes. This, not the node kind, makes doors,
  lifts and moving platforms solid: about 800 objects of class `compactor` / `compActor` with a mesh of
  their own. 32 kind `0x27` nodes (food, gears, a train) are switched off by it. Sibling keys:
  `collideWithActors`, `collideWithWeapons`, `collideWithCamera`, `collideWithTerrain`,
  `collideTransparent` (not used by the viewer yet).
- **Glass.** Node flag `0x04` marks windows, glass and reflection shells (`dr_window1`,
  `N_Foyer_glass`, `teletube_reflect*`). Their texture is often plain black (`black.tga`), and
  their vertex alpha is 0xFF. Drawing them additively makes them see-through, which matches the
  black texture: black means nothing is reflected. The dining room window then shows the
  garden outside. The game adds `source × alpha` (`0x5653c3`), so light shafts fade out at their
  edges.
- **Tinted glass.** Windows without flag `0x04` have a texture that is half transparent all over.
  They are blended; cut-outs such as leaves are only so along their edges (guess 🔍: over half of
  the pixels).
- **Decals.** Shadow decals (`shadow_diningtable`, `dimitri_shadow*`) also use `black.tga`. Their
  vertex alpha runs from 0 to 0x7C, so they are blended by texture alpha × vertex alpha. Any level
  draw with vertex alpha below 1 is treated this way, without writing depth.
- **Empty materials.** Materials with no layers are used two ways:
  - Helpers (occluders, help volumes, in a1_robinson materials 225, 240 and 170) have no
    normals and are hidden.
  - Real untextured geometry (fridge trim, couch backs, a dining room panel; material 1) has
    normals and is drawn plain and lit.

## Level look: `scene.var`, `tonemapping.var`, `LightBloom.var`

Every level folder has a plain-text `scene.var`. Twelve have a `tonemapping.var` and 13 have a
`LightBloom.var`; eight have both. Five levels (a2_altfuture, a2_lizzy_boss, a2_oldtown,
a2_oldtown2, a3_industries) have only `LightBloom.var`. The syntax is
`context <name>` … `Key value` … `end`, with `#` comments. Numbers can be written `1.` or
`.75`, and flags as `True`/`False` or `0`/`1` (parser: `mtr_formats::var`).

- **`scene`:**
  - `clearColorR/G/B` (0–255) is the background colour.
  - Linear fog runs from `fogNear` to `fogFar` (metres) towards `fogColorR/G/B`. `fogDensity`
    is always 1 in the files, which suggests linear rather than exponential fog.
  - `baseFOV` is the field of view (65 in every level). The viewer uses it as the vertical angle.
  - `fallToDeathDistance` (8 in most levels, 12 in `a2_magma_interior`, 200 in
    `a1_robinson_storage`) is the drop the viewer's edge guard won't let Wilbur walk off
    (the exe's `GetFallToDeathDistance` reads a per-level global).
  - `clipNear`/`clipFar`, `fadeSpan`, `defaultShutdownDistance` and `deathPlaneY` are not
    used yet. `clipFar` (75) is shorter than `fogFar`, so the game
    presumably streams or fades distant geometry.
- **Scene node flag `0x200`** marks the sky dome and far backdrops (`skydome_*`,
  `city_facade*`). The viewer leaves them out of the fog.
- **`tonemapping`:** the key names are those of the DirectX SDK's HDRLighting sample, and the
  viewer follows that sample's formulas:
  - The log-average luminance is measured each frame and adapted towards at
    `AdaptationSpeed`.
  - Exposure is `MiddleGrayKey / luminance`.
  - The bright pass is `max(c·exposure − BrightPassThreshold, 0)`, then `c / (BrightPassOffset + c)`.
  - The bright pass is blurred at quarter resolution, with a spread of `BloomSize`, and added
    with a strength of `BloomBrightness × BloomScale × BloomAmount`.
  - `ToneAmount` mixes in the Reinhard tone-mapped image. Only three files set it, so the
    viewer treats a missing value as 0. Full tone mapping of these low-range textures would
    grey them out.
- **`lightbloom`:** `Threshold` (0–255) is applied to the plain colour, `ShiftPixels` is the
  blur spread, and the strength is `Brightness × Iterations`. `OffsetPixels` and `FullScreen`
  are unused. The viewer only reads this file when there is no `tonemapping.var`.
- **Exposure cap:** the game's textures are low-range, so the measured average brightness of a
  dark view (hedges, shade) would boost the bright pass several times over, and plain grey
  stone would glow. The viewer caps the exposure at 1.5×. Before the cap, a1_robinsonhouse_ext's
  concrete stairs came out as a blue-white sheen.

## Pickups (viewer, `crates/mtr-viewer/src/pickups.rs`)

Pickups are object nodes (kind `0x27`, once `0x3f`) whose stand-in model is named after the
pickup's file. The name is a path, sometimes without `.dbl` (`objects/pickup_battery`). The
same stand-in box is also borrowed by trigger and effect markers (kind `0x31`) and characters
(`0x37`), so the node kind decides what's a pickup. Stand-ins are now recognised by any
path-like model name with at most 100 triangles, with or without the extension.

The pickups placed in levels:

| Level | Pickups |
| --- | --- |
| a1_robinsonhouse_ext | 14 batteries |
| a2_altfuture | 8 batteries |
| a2_oldtown2 | 6 batteries (named `Energy…`) |

`digdug` and `a1_robinson_storage` only use pickup files as markers (kind `0x31`).

The viewer loads each pickup's own model from `data_dx/objects`, spins and bobs it, and collects
it when it is within 1.2 m of the middle of Wilbur's body. The window title shows the count per
kind. The level's spawn point now also accepts a node named `startPosition`
(a1_robinsonhouse_ext).

## Layered draws and depth

Levels draw the same triangles several times with different materials. The base layers are
solid, and later layers are blended by vertex alpha, like a terrain splat. In
a1_robinsonhouse_ext, `Stair_baseShape Merged` draws light concrete, then dark concrete, then a
metal layer with vertex alpha 0/115/255, all over the same 195 triangles. The depth test must
therefore accept equal depth (Direct3D's default `LESSEQUAL`), so that each later pass paints
over the earlier one. A strict test makes them flicker.

The viewer also uses reversed depth (near = 1, far = 0, test `GREATER_EQUAL`), so nearby
surfaces don't fight at a distance in large levels. A model placed twice with an identical
transform, as `Stair_base` is, is drawn once.

## Spawn points

The viewer starts the player at the best-ranked spawn node:

1. `Start_Position`, `startPosition` or `Starting_Position`
2. `STARTPOS`
3. `WILBUR_START…`
4. `WILBUR`
5. `telspawn_wilbur_on` (a2_robinson's teleporter pad)
6. `CheckPoint1` (a2_altfuture)

Four levels have no such node: a2_altfuture_warehouse, a2_altfuture_warehouse2,
a2_magma_interior and a3_industries. In those, the player starts on the walkable collision
triangle nearest the area-weighted middle of the level's floor. The game itself presumably
places the player from its scripts or from the level it was entered from.

With these rules, all 24 real levels open in play mode. The other two level folders
aren't playable levels: `actionfigureviewer` (the action figure viewer) and `digdug` (a list
of digging spots). In each of these 24 levels, a 3-second walk from the spawn keeps the player
on the ground.

## Lights and locators

* Lights (`0x200`): 🔍 partly understood
* Locators (`0x201`): ✅ decoded and tested
* Reader: [`crates/mtr-formats/src/light.rs`](../crates/mtr-formats/src/light.rs)

Evidence: `mtr light scan` parses all **27 `0x200` chunks (162 lights: 60 point, 66 directional, 36 ambient)** and all **25 `0x201` chunks (362 locators)** with **0 problems**. Locator positions were cross-checked against `mtr world list` node coordinates and inspected by eye in `mtr-viewer --screenshot` across three levels (`a1_robinson` `locator_frankie_platform` above `MR_platform_riser`, `a1_egypt` `LOC_sandDoor_up`/`LOC_sandDoor_down` bracketing `Door5`, and `a2_prometheus` `chain1_vomitTarget` next to `ANIM_CHAINS_HOT_1`).

### Lights (`0x200`)

Header: `u16 count`, `u16 version` (`9` in every shipped file), followed by `count × u32` offsets (`align16(4 + count × 4) + i × 0xD0`). Each `0xD0`-byte record:

| Offset | Type | Field | Notes |
| --- | --- | --- | --- |
| `0x00` | `f32[4]` | `color` | RGBA; alpha is `0.0` in all 162 records |
| `0x10` | `f32[4]` | `color2` | Identical to `color` in all 162 records |
| `0x20` | `f32[3]` | `position` | Level-space `(x, y, z)` |
| `0x2C` | `f32[3]` | `position2` | Identical to `position` in all 162 records |
| `0x38` | `f32[3]` | `direction` | Unit vector (`(0, 0, 1)` when unused) |
| `0x44` | `f32[6]` | `reserved_44` | All `0.0` in all 162 records |
| `0x5C` | `u32` | `kind` | `0` = point, `4` = directional, `5` = ambient |
| `0x60` | `f32[9]` | `params` | `+0x68` attenuation, `+0x70` intensity now, `+0x74` base intensity, `+0x78` intensity noise, `+0x7C` probably noise speed ❓ |
| `0x84` | `u32` | `flags_84` | `0x70` in all 162 records |
| `0x88` | `char[72]` | `name` | NUL-terminated ASCII name, NUL-padded |

**Use.** Geometry without baked vertex colours is lit by these, from `Wilbur.exe`'s converter
(`0x5659a0`) and vertex shader (`0x6fcc08`):
`ambient + Σ colour × intensity × sat(N·L)`, a point light divided by `0.33 × [+0x68] × distance²`.
`direction` points towards the light. Checked by eye in the first six levels.
Guesses 🔍: ambient is the same from sky and ground, and the global scale on directional
lights (`0x72536c`) is 1. Flicker is not implemented.

### Locators (`0x201`)

Header: `u16 count`, `u16 version` (`1` in every shipped file), followed by `count × u32` offsets (`offs[0] = 4 + count × 4`). Each record is variable-length, 4-byte aligned with `0xEE` padding:

| Offset | Type | Field | Notes |
| --- | --- | --- | --- |
| `0x00` | `f32[3]` | `position` | Level-space `(x, y, z)` |
| `0x0C` | `char[]` | `name` | NUL-terminated ASCII name, padded with `0xEE` |

**Still open:**
* Why `0x200` stores duplicate `color2`/`position2` slots, and what `reserved_44` and `flags_84` (`0x70`) represent.
* The other `params` floats, and whether `+0x7C` is the noise speed.

## ✅ Per-model properties — `.dbl` chunk `0x209`

* Reader: [`crates/mtr-formats/src/props.rs`](../crates/mtr-formats/src/props.rs)

Evidence: `mtr props scan` parses all **25 `0x209` chunks** (`2,977` records, `11` distinct keys) with **0 problems**.

Layout: a flat sequence of NUL-terminated ASCII `(key, value)` string pairs (chunk padded to 16 bytes with `0xEE`, so read `chunk.trimmed()`). Each record begins with `"instance_index"` (`int`) followed by 10 `texture_transform_*` properties (`enable`/`initially_active` `bool`, `start_frame` `int`, `frame_rate`/`u`/`uvel`/`v`/`vvel`/`rot`/`rotvel` `float`). It does **not** hold object script assignments (those live in `<level>.AP`).

## Scripts (`.sx`): container

* Status: 🔍 container and tables decoded (bytecode opcodes are F2)
* Reader: [`crates/mtr-formats/src/sx.rs`](../crates/mtr-formats/src/sx.rs)

Evidence: `mtr sx scan` parses all **247 `.sx` files** (loose files under `data/scripts/`, `data/objects/`, `data/actors/`, `data/characters/`, `data/avatars/`) and accounts for **5,869,584 / 5,869,584 bytes** (5,731 functions, 3,900 scopes, 32,439 strings / 10,817 unique, 930,560 bytecode bytes) with **0 problems**. Cross-checking the string tables against the rest of the install matches **111 / 18,079** scene nodes, **638 / 701** animation action names, **0 / 128** lights, and **19 / 335** locators.

Every pointer in the format is self-relative using `target = field_offset + 1 + u32_value`.

| Offset | Type | Field | Notes |
| --- | --- | --- | --- |
| `0x00` | `[u8; 4]` | `magic` | `"SLNG"` |
| `0x04` | `u32` | `version` | `0x100A` in all 247 files |
| `0x08` | `u32` | `endian_check` | `0x12345678` |
| `0x0C` | `u32` | `file_size` | Exact byte length of the file |
| `0x10` | `u32` | `source_sx_ptr` | Self-relative ptr → source `.sx` path |
| `0x14` | `u32` | `sla_name_ptr` | Self-relative ptr → `.sla` filename |
| `0x18` | `u32` | `code_words` | `u16` bytecode unit count (`0x68..s44`) |
| `0x1C` | `u32` | `line_count` | 8-byte debug/line records (`== code_words`) |
| `0x20` | `u32` | `scope_count` | 8-byte scope records (`parent, start_word, end_word, flags`) |
| `0x24..0x3C` | `u32[7]` | table counts | Counts for `0x4C` (12 B), `0x50` (16 B), `0x54` (16 B), strings (4 B ptrs), `0x58` (8 B), `0x5C` (12 B function hash slots), `0x60` (8 B) |
| `0x40..0x64` | `u32[10]` | section ptrs | Self-relative ptrs tiling `0x68..string_pool` contiguously |

Following `string_offsets` (`string_count × u32` self-relative pointers) are the NUL-terminated string pool, `source_sx`, `sla_name`, and `0..3` NUL alignment bytes to EOF.

**Still open:**
* Bytecode instruction encoding inside `0x68..s44` (F2).
* Exact semantics of the intermediate tables (`0x44` line/debug records, `0x4C`, `0x50`, `0x54` constants/globals, and `0x58`/`0x60` variable hash/records).
* The `0x48` "scope" table is a guess at a name: only 47 of the 5,731 function entry points (`0x5C`) equal a record's `start_word`, so the records are probably not function or block scopes. Don't build F2 on that name.
* The function-table `name_hash` algorithm (not yet checked against the names).

## Scripts (`.sx`): bytecode

* Status: 🔍 stage 2: instruction lengths, stack effects, natives and variables decoded (99.48% stack-consistent); 31 functions, a few opcodes and native argument/return splits still open
* Reader: [`crates/mtr-formats/src/sx_ops.rs`](../crates/mtr-formats/src/sx_ops.rs)

Evidence (`mtr sx scan` across all 247 `.sx` files):
* **a. Function/range decode:** **5,934 / 5,934** (100%) ranges (all 5,731 `0x5C` functions plus `<entry_0>`/`<main>` blocks) decode to their exact `end_word` with **0** unknown opcodes and **0** overruns.
* **b. Jump targets:** **28,103 / 28,103** (100%) jump operands (`0x22..0x26`, `0x2B`) land on valid instruction starts (or `end_word` for 71 end-of-function conditional branches), with **22,863** within the same function and **0** invalid targets. All **7,911 / 7,911** `0x27` (`call`) targets match `0x5C` function entry points.
* **c. String operands:** **19,903 / 19,903** (100%) `0x04` (`push_str`) operands are `< string_count`.
* **d. Word coverage:** **465,280 / 465,280** (100%) code words (930,560 bytes) belong to **exactly one** instruction.
* **e. Natives (`0x54`):** **25,194 / 25,194** `call_ext` operands resolve to **840** distinct native names, each with one `stack_delta` stored in its `0x54` record (so it is the same at every call site by construction; the evidence that the stored deltas are right is check **g**).
* **f. Variables (`0x4C`):** **66,465 / 66,465** variable operands (`0x00`, `0x01`, `0x06`, `0x07`, `0x08`, `0x2A`) are valid (**66,415** `< table_4c_count`, **50** negative `i16` slots `-8..-1`).
* **g. Stack consistency:** **5,903 / 5,934** (99.48%) function ranges pass fixed-point CFG stack-depth analysis.

### Tables `0x4C` (variables) and `0x54` (native imports)
* **`0x4C` (`table_4c_count × 12 B`):** `u32 name_ptr` (self-relative), `u16 kind`, `u16 array_len`, `i32 scope`.
  Arrays are flat: element `i` of variable `w` is slot `w + i` (exe `0x57f975`), and `array_len` counts
  down over the array's consecutive entries ✅.
* **`0x54` (`table_54_count × 16 B`):** `u32 name_ptr` (self-relative), `u32 name_hash`, `u32 reserved` (`0` in all 7,302 records), `i32 stack_delta` (`pushes - pops`, or `0x1000` for the 4 variadic natives `sprintf`, `BufferSize`, `PackBuffer`, `UnpackBuffer`, which pop `argc + 1` and push `1`).

### Line/debug table (`0x44`) finding
Each `u16` code word `w` has one 8-byte record `(file_ptr: u32, line: u32)` at `s44 + w * 8`. When `line > 0`, `file_ptr` resolves (via `rec_off + 1 + file_ptr`) to the source `.sla` filename string; compiler-generated epilogues (`ret`) have `(0, 0)`. Multi-word instructions share the same `(file_ptr, line)` across their opcode and operand words, so `0x44` maps words to `.sla` source lines rather than marking instruction boundaries.

### Opcode table (48 observed opcodes)
Instructions are 1, 2, or 3 `u16` words (`[op]`, `[op, imm16]`, or `[op, hi16, lo16]`):

| Opcode | Len | Stack (`-pop/+push`) | Operand | Count | Meaning / Confidence / Evidence |
| --- | --- | --- | --- | --- | --- |
| `0x00` | 2 | `-0/+1` | `var` | 34,461 | `load_var` (proven: indexes `0x4C` or negative slot) |
| `0x01` | 2 | `-1/+1` | `var` | 1,024 | `load_array` (stack effect proven by **g**; name: high confidence) |
| `0x02` | 3 | `-0/+1` | `i32` | 36,829 | `push_i32` (proven: `(hi << 16) \| lo`) |
| `0x03` | 3 | `-0/+1` | `f32` | 7,159 | `push_f32` (proven: IEEE-754 bits) |
| `0x04` | 2 | `-0/+1` | `str` | 19,903 | `push_str` (proven: `< string_count`) |
| `0x05` | 1 | `-1/+0` | — | 1,786 | `pop` (proven: discards assignment/call result) |
| `0x06` | 2 | `-1/+0` | `var` | 30,145 | `store_var` (proven: pops value into `0x4C` var/param) |
| `0x07` | 2 | `0/0` | `var` | 12 | `store_keep` (proven from the exe, R1 K4a): assigns the top value to the variable and leaves it on the stack (`a = b = v`, `(n = F()) > 0`) |
| `0x0A` | 2 | `0/0` | `u16` | 42 | `swap` (E17, proven): exchanges the values at the two stack depths packed in the operand (high byte, low byte). `0x0001` (21×) swaps the top two, `0x0102` (19×) the next two. Used by `a[i] += x` and `a[i]++`-as-a-value so `store_array` finds the index on top; with it, stack analysis goes from 5,903 to 5,920 consistent functions |
| `0x08` | 2 | `-2/+1` | `var` | 458 | `store_array` (proven: always followed by `0x05` `pop`) |
| `0x09` | 1 | `-1/+2` | — | 516 | `dup` (stack effect proven by **g**; name: high confidence, seen in `i++`) |
| `0x0B` | 1 | `-0/+1` | — | 5,175 | `push_self` (high: first arg to `AttachComponent`, etc.) |
| `0x0C..0x11` | 1 | `-2/+1` | — | 9,285 | `<`, `<=`, `>`, `>=`, `==`, `!=` (E17 fix: `0x0D` is `<=` and `0x0E` is `>`, they were swapped). Proven by a counting loop `for (i = 47; i 0x0D 52; i++)` that only runs if `0x0D` is `<=`, and by `GetHealth() 0x0D 0` guarding "don't play / abort when dead" code. Frequencies fit too: strict `<` / `>` are common (1,674 / 1,500), non-strict `<=` / `>=` rare (282 / 551) |
| `0x12..0x16` | 1 | `-2/+1` | — | 2,547 | `+`, `-`, `*`, `/`, `%` (`0x16` int-only; `0x12` in `i++`) |
| `0x17`, `0x18` | 1 | `-1/+1` | — | 1,019 | `neg` (`-x`, 141×), `abs` (878×). E24 K10 fix: `0x18` is `abs`, not int→float. Proven by `abs(AngleDelta(a, b)) > 2°` in MiniSentry.sx and `abs(angle) < 10` in Prometheus.sx, where the operand is already a float and can be negative; it is also applied to speeds and `a - b` differences |
| `0x19`, `0x1E..0x20` | 1 | `-2/+1` | — | 335 | `shl` (2×), `bit_and` (`& ~0x80`), `bit_or` (`\| 0x80`), `bit_xor` (`^ 1`) |
| `0x1B`, `0x1C`, `0x1D` | 1 | `-2/+1`, `-2/+1`, `-1/+1` | — | 4,864 | In the exe (R1 K4a) `0x1B` is logical AND and `0x1C` logical OR of the top two, with `0x24`/`0x25` only peeking. Our VM's equivalent model: `to_bool` (ends each `&&` chain: 2,290 = 2,290 `jz_and`), `or_bool` (ends each `\|\|` chain: 704 = 704 `jnz_or`), `lnot` (`!`). E17 fix: `0x1C` only converts to 0/1; it is **not** a negation (proven: every `\|\|` chain lands just after it, so a negation would give different answers on the short-circuit and fall-through paths) |
| `0x22..0x25` | 2 | `-1/+0` | `word` | 14,614 | `jcc_22` (24×), `jz` (11,596×), `jnz_or` (704×), `jz_and` (2,290×) |
| `0x26` | 2 | `0/0` | `word` | 13,367 | `jmp` (proven: unconditional jump within script) |
| `0x27` | 2 | callee | `word` | 7,911 | `call` (proven: targets `0x5C` function entries) |
| `0x28` | 2 | `0x54` | `u16` | 25,194 | `call_ext` (proven: `< table_54_count`) |
| `0x29` | 1 | `0/0` | — | 7,392 | `return` (high confidence: ends a path, leaves the return value) |
| `0x2A` | 2 | `-1/+0` | `word` | 365 | `switch` (proven, E22: pops a value; operand = header index in `table_60`, see below) |
| `0x2B..0x2D` | 2/1/1 | `0/0` | `word`/— | 366 | guarded block (proven from the exe, R1 K4a): `guard_begin cleanup` / `guard_end` / `cleanup_end`. A state change inside the body runs the cleanup first (see exe-notes.md) |
| `0x2E` | 1 | `0/0` | — | 346 | `ret` (script/function epilogue, `(0,0)` in `0x44`) |
| `0x2F`, `0x32` | 1 | `-1/+0`, `0/0` | — | 4,632 | `wait(t)` + `yield` (always adjacent, 2,316 pairs). In the exe `0x2F` sets the timer and yields; `0x32` is a no-op (R1 K4a) |
| `0x30` | 1 | `-(argc+1)/+0` | — | 269 | `debug_log` (variadic trace/assert) |

### Gameplay map (high-confidence native categories)
* **Spawning / placing characters & items:** `ActorCreateFromParameterSet` (27 calls, 13 scripts), `ActorCreateFromParameterSetWithScale` (4), `BugLarvae_Spawn` (8), `SpawnBugEnergy` (4), `SpawnPickups` (3), `RegisterSpawnedActor` (2).
* **Doors / moving platforms:** `StartMotion` (574), `StopMotion` (212), `MoveToPoint` (38), `MoveToWithSpeed` (6), `MoveTo` (5), `PathFollower_Go` (4), `PathFollower_PlaceActor` (4).
* **Triggers / volumes / messaging:** `SendMessageToAll` (537), `SendMessageToActor` (382), `RouteMessageToFunction` (231), `TriggerBox_GetActor` (9), `ReleaseTrigger` (9), `TriggerBox_ActorCount` (7), `PullTrigger` (6).
* **Level transitions / warping:** `GetWorldName` (57), `LevelId_GetCurrent` (16), `TeleporterMenu_AddItem` (8), `Players_SetLevelWarpPoint` (1, `warptrigger.sx`: `SendMessageToAll("SwitchLevel", level)`), `Teleporter_TeleportActor` (1).
* **Cutscenes:** `IsCutScenePlaying` (20 calls / 16 scripts, polled in `wait(0); yield;` loops or checked before starting), `PlayCutScene` (9 calls / 7 scripts, signature `(path, flag)` where `flag` is `1` in 7 sites and `0` in `a2_magma`/`a2_magma_interior`). No `Movie`/`Bink`/`Letterbox`/`Subtitle` natives exist. 10/12 script-referenced `.cut` paths exist in `data/cutscene/`; `guardian.sx` references two absent files (`guardian_bighit.cut`, `guardian_defeated.cut`).
* **Sounds:** `SfxPlay` (414), `AieSfxPlay` (192), `SfxStop` (111), `SfxInit` (51), `SfxPlayOnActor` (26), `SfxChangeVolume` (19).
* **Mission / objective state:** `SetPersistentGlobalData` (535), `GetPersistentGlobalData` (304), `MissionTaskComplete` (93), `StartMission` (19), `RestoreMissionStates` (11), `GetMissionState` (1).

**Still open:**
* Native argument vs. return counts: only the net `stack_delta` is stored and proven. The split into
  arity and return values in `mtr sx natives` / `--pretty` is a heuristic (e.g. net `+2` is shown as
  3 return values); confirm each native's signature before implementing it in the VM (E13).
* Exact semantics of the 14/5,934 functions where linear stack-depth analysis hit a mismatch. (Opcodes `0x07`, `0x2B..0x2D`, `0x21`: settled from the exe in R1 K4a; see [exe-notes.md](exe-notes.md).)
* Meaning of `0x50` (`table_50`) and `0x58`/`0x60` tables.

---

## ✅ Sound — `.dba` banks (`0x0302`), `0x600` emitters, `0x601` zones

Reader: `crates/mtr-formats/src/sound.rs`. `mtr sound scan` parses all **29 / 29** `.dba` banks
in `data_dx/sound/` (**4,132** waves, **12,377** cues, **2,790** sounds, **0** problems) and
decodes every wave to 16-bit PCM. The owner listened to three exported WAVs (`metal_explode`,
`ant_glass_land`, `dahit`): the decoding and name lookup are correct.
`mtr sound emitters` parses all **24 / 24** `0x600` chunks (**1,113** emitters) and **21 / 21**
`0x601` chunks (**263** zones) across the 27 levels with **0** problems.

### `.dba` container and `DOMS` header

Each `.dba` file is a `.dbl` bundle (`platform = "DB"`) holding one chunk of kind `0x0302`
(`version = 10`). Its payload begins with a `DOMS` header:

```text
DOMS header (0x28 bytes at chunk payload + 0x00)
0x00  char[4]  magic           "DOMS"
0x04  u32      version         0x1005 in all 29 banks
0x08  u32      wave_count
0x0C  u32      cue_count
0x10  u32      sound_count
0x14  u32      unk5            0x37 in menu.dba
0x18  u32      cue_rel         relative offset to cue section
0x1C  u32      sound_rel       relative offset to sound section
0x20  u32      wave_data_rel   offset from DOMS start to wave audio block
0x24  u32      wave_data_size  byte size of wave audio block
```

- **Self-relative pointers:** every pointer inside `DOMS` resolves as `(field_offset + 1) + delta`
  (`delta` is signed `i32`). Low-bit flagging was ruled out because pointer deltas have both even
  and odd values matching string lengths; **35,959 / 35,959** (100%) pointers across all 29 banks
  land exactly on a NUL-terminated string start (**15,167**) or a table entry (**20,792**).
- **Tables:**
  - Wave table at `DOMS + 0x48`: `wave_count × 16` bytes (`0x00 u32 unk`, `0x04 u32 offset`,
    `0x08 u32 size`, `0x0C u32 looping != 0`). Each wave at `DOMS + wave_data_rel + offset` starts
    with a 20-byte `WAVEFORMATEX` header (all 4,132 waves are uncompressed 16-bit mono PCM at
    8000 / 11025 / 22050 / 44100 / 48000 Hz) followed by `size - 20` PCM bytes.
  - Cue table (`cue_count × 20` bytes): `0x00 i32 name_ptr`, `0x04 i32 wave_field_ptr` (points to
    `wave_entry + 0x04`), `0x08 u32 flags`, `0x0C u32 pitch_or_pan`, `0x10 u32 unk`.
  - Sound table (`sound_count × 20` bytes): `0x00 i32 name_ptr`, `0x04 u32 cue_count`,
    `0x08 u32 flags1`, `0x0C u32 flags2`, `0x10 i32 cue_list_ptr`. Scripts pass either sound names
    or cue names to `SfxPlay`.

### Ambient emitters (`0x600`) and sound zones (`0x601`)

Both chunks start with an 8-byte header (`0x00 u16 count`, `0x02 u16 version`, `0x04 u32 rec_size`):

```text
0x600 Emitter (0x80 bytes)                 0x601 Sound zone (0xC0 bytes)
0x00  u32      0                           0x00  u32      0
0x04  char[32] sound_name (NUL-term)       0x0C  f32[3]   half_extents
0x2C  f32[3]   position                    0x18  f32[3]   position
0x38  f32      radius                      0x24  f32[9]   rotation (3x3 row-major)
0x44  f32      volume                      0x48  char[32] zone_name (NUL-term)
0x48  f32      min_distance
```

---

## ✅ Camera paths — `.dbl` chunks `0x203` and `0x210`

Reader: `crates/mtr-formats/src/campath.rs`. `mtr campath scan` parses all **24 / 24** `0x203`
chunks (**317** polylines) and **24 / 24** `0x210` chunks (**317** splines) across the 27 levels with
**0** problems. Every `0x210` spline has a `0x203` polyline of the same name (**317 / 317**).

Both chunks start with `u16 count`, `u16 version`, then `u32 offset[count]` (record offsets from the
chunk start).

`0x203` record (one per path):

| Offset | Type | Field |
|---|---|---|
| `0x00` | `char[64]` | name, NUL-terminated |
| `0x40` | `u32` | point count `N` |
| `0x44` | `u32` | 0 |
| `0x48` | `f32[3]` × `N` | points |

`0x210` record (one per path):

| Offset | Type | Field |
|---|---|---|
| `0x00` | `u32` | low 5 bits: degree. Bit `0x20`: periodic (closed) curve |
| `0x04` | `u32` | control-point count `n` |
| `0x08` | `u32` | knot count `K` |
| `0x0C` | 20 bytes | zero in all 317 records |
| `0x20` | `f32[3]` × `n` | control points |
| then | `f32` × `K` | knots |
| then | `char[]` | name, NUL-terminated |

- **First word.** Seen values: 3 (272 records), `0x23` (43), 1 (1), 2 (1). The 43 `0x23` records
  are all degree 3 with the `0x20` bit set. That bit marks **periodic** curves: in every one of
  them the last 3 control points repeat the first 3, the knots are uniform and unclamped (e.g. `-0.25,
  -0.125, …, 1.25`), and the matching `0x203` polyline is closed (**43 / 43**). Examples:
  `PATH_CamBot_*` (security-camera patrols), `gm_intropath` (the Prometheus intro camera),
  `GP_ANTPATROLPATH*`. Reading the whole word as the degree (35) was a bug.
- **Knots.** `K = n + degree − 1` in all 317 records: the usual B-spline knot vector (`n + degree +
  1`) without its first and last knot, which never affect the curve inside its domain
  `[knot[degree], knot[n]]`. `PathSpline::eval` uses de Boor's algorithm over that domain.
- **`0x203` is the same curve as cubic Bézier segments.** For the 315 cubic pairs, the polyline has
  `3 × spans + 1` points (`+ 3` for periodic curves: one extra span that returns to the start).
  Every third point is a span end, and **3,361 / 3,361** of them lie on the `0x210` B-spline at the
  matching knot (largest gap 0.1 mm). So both chunks describe one curve, and the
  B-spline evaluator is exact at every span boundary. The scan checks this. Verified by eye: the
  `a1_subbasement2` top-down `--collision` view (`--at NPC_CamBotSecret`) draws `0x210` in magenta and
  `0x203`-as-Bézier in cyan; they trace the same closed loops inside the CamBot room.
- 🔍 **The handles between span ends** don't come from the B-spline. In **5,440 / 6,178** cases
  (245 / 315 curves exact), each handle is a third of the chord between the span ends, pointing
  along the difference of the neighbouring span ends (clamped at the curve ends). That looks like an
  exporter's Catmull-Rom-style smoothing. The misses are the periodic curves' first handle and a few
  curves with unclamped knots but no periodic bit (e.g. `GM_patrolpath3a`, knots `-2 … 10`), off by
  a few cm to 2.6 m. Which of the two shapes the game's runtime follows is ❓. The viewer and the
  `Path_*` natives use the B-spline.
- ❓ The two non-cubic paths, `R5_Camera1_path` (degree 2) and `curve2` (degree 1), have polylines
  that don't follow this layout. They are not compared.

### ✅ Camera data (`.AP` volumes, actors, and `.sx` natives)

Surveyed across all 27 levels via `mtr camera survey`:

- **Camera volumes (`cameravolume.sx`):** **63** instances across **9** levels (`a1_sciencefair`: 21, `a2_oldtown2`: 14, `a2_magma_interior`: 7, `a1_egypt`: 6, `a2_altfuture`: 6, `a1_robinsonhouse_ext`: 5, `a2_altfuture_warehouse2`: 2, `a1_subbasement`: 1, `a2_prometheus`: 1).
  - `.AP` keys: `ai/distance` (59×, `1.00..12.00` — metres behind Wilbur, guess), `ai/distance_enable` (59× true), `ai/pitch` (54×, `-3.00..60.00` — degrees, guess), `ai/pitch_enable` (54× true), `ai/speed_threshhold` (19×, `0.50`), `ai/speed_threshhold_enable` (19× true), `ai/sticky` (63×: 13 true, 50 false), `player_included` (63× true), `ai/strMsgEnter` (63×), `ai/strMsgExit` (63×).
- **Named camera actors (non-volume):** **258** instances across the 27 levels, **258 / 258** have a `0x60` scene node giving position and orientation (`pathfollowercam.sx`: 200, `walkintrigger.sx`: 21, `Spawner.sx`: 13, `class:compactor`: 11, `camerabot2.sx`: 9, others: 4). Examples: `MR_Camera3`, `CAM_transmog`, `cannon_introcam`, `TRIG_KitchenCam`.
- **Path follower cameras (`pathfollowercam.sx`, 200 instances):** the `.AP` key `cam_radio`
  splits them exactly. **60 / 60** `cam_radio_path` cameras have a `path_name` and the keys
  `path_speed` (1–15), `path_accel`, `path_decel`, `path_end_delay`. **140 / 140**
  `cam_radio_stationary` cameras have no `path_name` and a `path_time` instead (1.5–10 s, and
  10000). The script's Init only configures the camera (`SetPathCamTimeActive`, `SetPathCamTarget`
  or `SetPathCamTargetPoint` per `target_behavior_id` 1 actor / 2 player / 3 named point). The
  camera takes over only when its `ai/activateMsg` arrives (`HandleD_Go` →
  `ActorActivatePathFollowerCam(self)`), and it gives the view back through
  `ActorDeactivatePathFollowerCam` (message `EndPathFollowerCam`). The viewer follows that: a
  stationary camera sits at its own node for `path_time` seconds; a path camera travels its
  curve from the start at `path_speed` m/s and finishes `path_end_delay` s after the end.
  ❓ How `path_accel` / `path_decel` shape the speed (ignored for now).
- **Path references:** **243 / 317** `0x203`/`0x210` paths are referenced by name in `.AP` parameters (e.g. `ai/path_name`, `st1/path_name`, `st1/orien_path`).
- 🔍 **Ladder paths:** **16** paths in 9 levels have names starting `ladder` (any case: `Ladder_room2`, `ladder_1`, `ladder_PipeClimbA_NoFlAsrt1`, …). Every one runs straight up (horizontal drift ≤ 0.02 m over 3.5–15 m) along the middle of a ladder model (`a1_egypt` `Ladder_room2`: x 160.82, z -128.96, y 1.31 → 6.47, inside `Sand_Ladder`'s box). None is named in any `.AP` and **0 / 16** stand on `SurfType` `ladder` collision, so the engine must find ladders by this name. The viewer climbs them (S1); checked in `a1_egypt` only. How the original picks which side Wilbur faces is unknown: the viewer uses the wall the ladder leans on, else the side he comes from.
- **Camera & path natives:** **63+** distinct `Camera*`/`Cam*`/`Path*` natives in `.sx` scripts, including `SetMainCameraByName` (6 calls, `delta=-2`), `SetGeneralCamPositionAndTarget` (4 calls, `delta=-8`), `CameraSetBossCamTarget` / `CameraSetBossCamSourceDistance` (2 calls each, `delta=-2`), `CameraGetPosition` / `CameraGetFacingVector` (`delta=+3`), `CameraShake` (`delta=-6`), `CameraShakeSimple` (`delta=-3`), `SetPathCamTarget` / `SetPathCamProperties`, `Path_GetPathByName`, `Path_Length`, `Path_PointFromT`, `Path_PointFromDistance`, `Path_NearestDistance`, `Path_TangentFromT`, and `PathFollower_*`.

---

## ✅ Game data tables (`crates/mtr-formats/src/tables.rs`, F15)

Decoded in `crates/mtr-formats/src/tables.rs` and verified across the whole install via `mtr tables scan` (**0 problems**):

| File / Archive | Format | Count | Notes |
|---|---|---|---|
| `data/inventoryInfo/inventoryInfo.sca` | Plain text `[Item]` blocks | `23` items | UI inventory definitions (`icon`, `displayName`, etc.) |
| `data/scannerMissionInfo/scannerMissionInfo.sca` | Plain text `[Mission]` blocks | `21` missions | Scanner mission metadata |
| `data/transmogrifierInfo/transmogrifierInfo.sca` | Plain text `[Blueprint]` blocks | `44` blueprints | Transmogrifier recipes |
| `data/collect.hog` (`COLLECTIBLES.COL`) | Plain text table | `143` / `5000` slots | Collectible definitions |
| `data/mission.hog` (`*.MISSION`) | Plain text mission/task files | `6` missions (`77` tasks) | Mission & task progression tables |
| `data/scanner.hog` (`SCANNER.SCA`) | Plain text table | `148` / `5000` slots | Scannable object entries |
| `data/tables/SurfType.tbl`, `SurfSurf.tbd` | Plain text tables | `64` + `315` entries | Surface types and interaction pairs |
| `data/WorldDatabase.txt` | Plain text `[World]` blocks | `57` entries | Level music, `maxparticles`, `particlesN` |
| `data/playerdb.txt`, `data/trackdb.txt` | Text configs | — | Not used by the port; `trackdb.txt` is a leftover track list. Whether the game reads `playerdb.txt` is ❓ |

* **Cross-reference (`mtr tables scan`):** `.AP` `inventoryName` resolves **0/11** against `inventoryInfo.sca` because `.AP` scripts use free-form progression tokens (`TP_wroom`, `TP_diningroom`, `TP_yard`, `*doorkey`, `skeleton_alloy`, etc.) rather than UI inventory definitions; `.sx` string tables match `inv=42`, `mission=13` table entries.
* **`*.MISSION` task keys (S2):** the 77 task sections across 6 files use `owner`, `reportto`,
  `requireditem` and `sayext` (77 each), `levelname` (64), `requireditemtocomplete` (61) with
  `requireditemcount` (56), flags `inventoryupdate` (60) and `talkto` (22), `cutscene` (47),
  `endcutscene` (34) and `earneditemaftertalk` (17). Item lists are comma-separated, and a count
  lines up with the item at the same position. The exe's parser also reads
  `side`, `missionitem`, `donttalkto`, `missionrequired`, `complete`, `graphic` and `avi`. How
  the engine uses the tasks is read from `Wilbur.exe` (`docs/exe-notes.md` § R5): a sub task
  starts when its `requireditem` is held. An `inventoryupdate` task completes when every
  `requireditemtocomplete` is held; it then grants `earneditem` once, plays `endcutscene` and
  broadcasts `<name>_go`. `talkto` tasks complete through the NPC talk code, which is behind
  SecuROM (🔍 in the port). `levelname`, `sayext`, `missionx/y/z` and `encourage`/`greeting`
  are parsed or kept but not used yet.
* **`transmogrifierInfo.sca` costs:** all 44 blueprints have `metal`, `synth`, `org`, `rare`; 2
  also have `item1`, 1 has `item2`. Reading `metal`/`synth`/`org` as costs in the
  `metallic`/`synthetic`/`organic` pickups is 🔍 (it matches the Mission 0 "gather 10/10/10"
  task). How `rare` is spent is ❓.
* **`.sx` switch tables (`table_60`):** `0x002A` (`switch`) indexes into `table_60` (`align_up(s60, 4)`), stored as `(count, default_word)` followed by `count` `(case_val, target_word)` pairs. Checked (K7) on all **365** `0x2A` sites in **85** scripts: 2,372 cases, every target word inside the switch's own function, every record used exactly once, 0 bad. `default_word = 0xFFFF_FFFF` means no default (fall through to the next instruction, which the compiler makes a `jmp` past the case bodies). Case bodies come *before* the switch; the pattern is `cases…; load value; switch #n; jmp end`.

## ✅ Localisation — `data/lang/*.dct` (`DICT`) and `*.chars`

Reader: `crates/mtr-formats/src/lang.rs`; CLI: `mtr lang list|get|scan`. Checked with
`mtr lang scan`: all 3 `.dct` files (13,308 entries, 1,188 attribute rows) and 4 `.chars` files,
**0 problems**.

- **Files:** `<LANGUAGE>_<PLATFORM>.dct` holds the text (`ENGLISH_WIN32`, `ENGLISH_UK_WIN32`,
  byte-identical in this install). `StringIDs_WIN32.dct` has the **same hash table**, but its strings
  are the IDs (lower case). Joining the two by hash maps an ID to its text, so
  `LevelName_a1_egypt` (from `WorldDatabase.txt`) resolves case-insensitively. The **hash
  function is ❓**: CRC-32, FNV-1/1a, djb2, sdbm, ELF, one-at-a-time and ×31/×65599 variants
  (raw, lower case, upper case) all fail. It isn't needed: `StringIDs` supplies ID → hash.
- **Pointers** are self-relative: target = field offset + `i32` value + 1.
- **Header** (0x20): `"DICT"`; `0x04` = 0x2000; `0x08` = 0x2d35bc3a; `0x0C` = 19 (all three ❓,
  the same in every file); `0x10` slot count (5,324); `0x14` = 1 ❓; `0x18` ptr → first table
  descriptor; `0x1C` table count (1).
- **Slots** (12 bytes from 0x20): `u32 hash` (0 = empty; 888 empty), `ptr text`, `ptr link`
  (0 = none). An entry sits at `hash % slot_count`, or after it by forward linear probing
  (every entry reachable; max probe distance 66).
- **Attribute table**, after the slots:
  - Column records of 8 bytes (`ptr name`, `u32 kind`: 1 = `i32`, 3 = string pointer).
  - Then 24-byte table descriptors: `ptr name`, `u32 column count`, `ptr columns`, `ptr rows`,
    `u32 row size`, `u32 row count`.
  - The only table is `SubTitle`, with columns `key` (string), `sequenceName` (string) and
    `lineSequenceNum` (int); 12-byte rows, 594 of them.
- **Link records** (6 bytes, right after the descriptors): `u16` always 1 (🔍 row count?), `u16`
  always 0 (🔍 table index?), `u16 row`. Each of the 594 linked slots points to its own record,
  and every row is linked exactly once.
- **Rows**, then the **string blob**: a leading NUL, then NUL-terminated UTF-8.
- **Voice lines:** the 594 linked entries are spoken lines. `key` is the line's ID in upper case
  and names a clip in `data_dx/stream/english.hog`: **593 / 594** `<KEY>.OGG` exist (missing:
  `BH004_ALT`). `sequenceName` groups lines into conversations (empty for 349 standalone lines),
  and `lineSequenceNum` orders them (🔍 from the names and values).
- **`StringIDs` quirk:** link records and rows are left out (594 × 18 bytes), but its pointers
  into the string blob were not moved, so they all point 10,692 bytes too far. The reader detects
  this by checking which shift makes every slot pointer land on a string start.
- **Glyph codes:** bytes 0x0E–0x1F in the text are button/icon glyphs (🔍: they lead the `.chars`
  lists and sit alone or inline in prompts).
- **`.chars`:** UTF-16LE BOM + the characters the font needs (105). `_all` and `_default` are
  identical here. Every character the English text uses (except space and line breaks) is in
  `ENGLISH_WIN32_all.chars`.
- **Uses in data:** 51 / 56 `WorldDatabase.txt` `displayname`s are IDs. The 5 that aren't are
  debug and holo levels: `LevelName_action_figure_viewer`, `_holocharacter`, `_holobri2`,
  `_holodave`, `_holodeep`. 75 of 32,439 `.sx` string constants are IDs (51 distinct).
- **Not decoded:** `*.gfg` is the localisation tool's XML config (language, build and platform
  lists); `*.bld` holds just a build name (`PC_EU`). The game doesn't need either to show text.

## ✅ Fonts — `data_dx/fonts/*.fnt` (`fnt2`) + atlas `.DBL`

Reader: `crates/mtr-formats/src/font.rs`; CLI: `mtr font list|render|scan`. `mtr font scan`: all
**15 fonts** (Fiesta, Ash94, Arial "system" × English/French/German/Italian/Spanish), 1,610 glyphs,
270 button specials, 525 properties, **0 problems**.

- **Header** (0x44): `"fnt2"`, `u32` version 1, `u32` file size (= length in all 15), `u32` =
  property offset, `u32` metrics offset. Then (offset, count) pairs: strings, a 33-word block,
  the char map, glyphs (44 B), specials (12 B), properties. Every section ends where the next
  begins.
- **Metrics:** 5 × 16.16 fixed. `[0]` = line height, equal to every glyph's `line_height`
  (Fiesta 43, Ash94 24, Arial 17). `[1..4]` ❓.
- **Strings:** `fonts/CtrlBtns.DBL` (button atlas), font name, charset, style, source `.chars`
  path, character spec (`#32-#126,#160-#255` for Arial), and the Windows source face in the 10
  Fiesta/Ash94 fonts.
- **Char map:** `i16` per character starting at **U+000E**. `v > 0` → glyph `v − 1`; `0` = none;
  `v < 0` → special `−v − 1`. Checked: every value in range, every glyph used, every special
  maps back to its own character. Fiesta and Ash94 map lower case to the upper-case (Fiesta) or
  small-capital (Ash94) glyphs.
- **Glyph:** `i32 x0, y0, x1, y1` atlas rectangle (all inside the atlas), then 16.16 `a`, `top`,
  `b`, `line_height`, `c`, then two words that are 0 in all fonts. `a`/`b`/`c` are Windows ABC
  widths, so the advance is `a + b + c`. The cell is about 4–5 px wider than `b` (outline +
  padding), and `top` is the cell's offset below the line top. 🔍 **Checked by eye**:
  `mtr font render` draws each cell centred on its ink box `[pen + a, pen + a + b]` at
  `line top + top`. With that, Fiesta, Ash94 and Arial text has even spacing and one shared
  baseline (lower case included).
- **Specials** (18 per font): `u32` character (U+000E–U+001F), `u32` texture index in
  `CtrlBtns.DBL` (18 button pictures: face buttons, shoulders, start/select, sticks, d-pad),
  16.16 scale (1.0). These are the button glyphs the text embeds as bytes 0x0E–0x1F (see
  Localisation). Property 19 repeats them as `(char | texture << 16, 0, 1)`.
- **Properties:** `u16 size, u16 id, values…`, ending exactly at end of file. Ids 7 and 8 equal
  the atlas width and height (checked on all 15). Id 5 is an RGB triple (255, 255, 255). The
  rest look like font-tool settings ❓.
- **Block** (33 × `u32`): word 0 holds the first and last character (`0x0E`, then `0xE9` or `0xFF`)
  🔍; the other 32 words are `0x00FFFFFF` (except the last in Arial) ❓.
- **Atlas:** the `.DBL` with the same stem holds one texture (256×256 or 256×128).
- **Coverage:** the English fonts have glyphs for 101 of the 105 characters in
  `ENGLISH_WIN32_all.chars`. The other 4 (`’ “ ” …`) aren't in any font (they're outside
  Latin-1). `font::fallback` draws them as `' " " ...`; what the game does with them is ❓.
- ❓ **Ash94 line spacing:** its line height (24) is smaller than its cells (~30 px), so stacked
  lines nearly touch. Whether the game uses `metrics[1]` (35.2) for spacing is unknown.

## 🔍 UI screens — `data/screens/` (survey only)

Not decoded yet; this is what a first look shows (41 screen sets):

- `.h`: C `#define NAME (id)` for every screen and element (IDs start at 256).
- `.sdt`: plain XML (`<SevenUpDictionaryData>`): 102 `<Screen>`s with 579 `<TextSprite>`s, each
  with ID, string `Key`, `Font`, position/size/scale/origin (640×480 space 🔍), text height and
  spacing. 213 of 214 distinct keys resolve with `mtr lang get`. Fonts named: `fiesta` (388),
  `impact4` (188, which has **no `.fnt`** in the install ❓), `ash94` (3).
- `.sct`: text list of `#$Key#%` lines (the screen's string keys).
- `.sc` (41, 1.6 MB): binary, two `5b3c fecd …` headers, then texture paths
  (`u:\frontend\…\*.tga`). Presumably the full layout: image sprites, menus, animation ❓.
- `.sc7` (41): binary with the same header, then data that looks like 128×128 textures
  with palettes ❓.

## ✅ Compiled `.var` libraries — `data/var/weapons/weapons.lib` (`VLIB`, F16)

Reader: `crates/mtr-formats/src/varlib.rs`; CLI: `mtr varlib list|scan`. Checked with `mtr varlib scan`: **1** `VLIB` file (`weapons.lib`, 37,658/37,658 bytes accounted for), **210** records, **4,027** fields, **319** keys, **0 problems**.

- ✅ **Header (`0x18` bytes):** `b"VLIB"`, `u32 version` (`0x100`), `u32 record_count` (`210`), `u32 records_size` (`33,546`), `u32 key_count` (`319`), `u32 keys_size` (`4,088`). `0x18 + records_size + keys_size == file_size`.
- ✅ **Records (`0x18..0x8322`):** each starts with `u16 record_len` (bytes after `u16`), NUL-terminated `path` (e.g. `var/weapons/weapon0.var`, `proj*.var`, `expfx*.var`), then packed `(u16 tag, value)` fields until `record_end`.
- 🔍 **Tag & value types (`tag & 0x0FFF` = key index into key table; `tag >> 12` = value type):**
  - `0` → `u8` (1,754 fields: bools/small ints), `1` → `i16` (129 fields), `3` → `f32` (406 fields), `4` → NUL-terminated string (1,545 fields), `6` → `[u8; 3]` RGB (115 fields), `7` → `[u8; 4]` RGBA (62 fields), `8` → `[f32; 3]` Vec3 (16 fields).
- ✅ **Key table (`0x8322..0x931A`):** 319 NUL-terminated ASCII/Latin-1 key names (`0..318`).
- **Projectile `widget` records (S3):** `launchSpeed` is a vector whose third part is the forward speed, `lifetime` is in seconds, and `inAirModel` names a model in `data_dx/weapons/`. Read by the port; checked in play only on the meatball cannons 🔍.

## ✅ Navigation mesh — chunk `0x0284` (E24 K2)

Reader: `crates/mtr-formats/src/navmesh.rs`; CLI: `mtr navmesh list|scan`. Checked with `mtr navmesh scan`: **18** level `.DBL`s, **138** `0x0284` chunks, **10,099** triangles, **7,074** vertices, **531,106 / 532,576** bytes accounted (the remaining 1,470 bytes are alignment padding after odd-sized leaf arrays), **0 problems**. Verified visually by drawing `0x0284` triangle edges over `--collision` on `a2_oldtown.DBL`: green navmesh triangles align cleanly with the walkable street floor.

- ✅ **Header (`0x20` bytes):** `u32 off_tris` (`0x20`), `u32 off_verts` (`off_tris + tri_count * 16`), `u32 off_tree` (`off_verts + vert_count * 12`), `u16 tri_count`, `u16 vert_count`, `4 × f32` bounding sphere `(cx, cy, cz, r)`.
- ✅ **Triangles (`off_tris..off_verts`, 16 B each):** `u32 flags`, `[u16; 3] neighbors` (`0xFFFF` = boundary edge, else `< tri_count`), `[u16; 3] verts` (`< vert_count`).
- ✅ **Vertices (`off_verts..off_tree`, 12 B each):** `[f32; 3]` world-space positions (Y-up).
- 🔍 **Spatial tree (`off_tree..len`, 36 B nodes):** internal nodes (`tag != 0x80000000`, 8 × `i32` child offsets / `-1`) and leaf nodes (`tag == 0x80000000`, `nt`, `ne`, `off_tri_list` → `u16[nt]`, `off_edge_tris` → `u8[ne]`, `off_edge_mask` → `u8[ne]`).
- **Still open:** exact bit meanings of `NavMeshTri::flags` and the quadtree split axes/edge mask semantics.
