# Meet the Robinsons (PC, 2007) — data format notes

Status key: ✅ decoded and tested · 🔍 partly understood · ❓ not started

## Engine overview (from Wilbur.exe imports)

| Subsystem | Original | Mac replacement (planned) |
|---|---|---|
| Graphics | Direct3D 8 (`d3d8.dll`) | `wgpu` → Metal |
| Input | DirectInput 8 | `winit` + `gilrs` |
| Audio | DirectSound | `kira` / `cpal` + `lewton` (Ogg) |
| Video | Bink (`binkw32.dll`, `.bik`) | ❓ |

`Wilbur.exe` is packed (sections `rr01`/`rr02`, almost no readable strings), so static
disassembly of this copy isn't practical. Work from the data first.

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
| 0x0023 | 190 | 96 | large; character/world geometry? |
| 0x0087 | 121 | 41 | large; animation? |
| 0x0060 | 27 | 36 | world-only; collision or scene data? |
| 0x0022 | 265 | 30 | meshes (contains Maya names like `polySurfaceShape1575`) |
| 0x0280 | 26 | 10 | world-only |
| 0x0067 / 0x0029 | 455 | <1 | materials? (`sand_file3`) |
| 0x0101 / 0x0103 | 1 | — | `objects/boneinfo.dbl` skeleton info |
| 0x0200–0x0210 | ~25 | — | world objects / instances (`instance_index`, `Ladder_room2`) |
| 0x0600 / 0x0601 | ~24 | — | world sound emitters? (`fire_loop`) |
| 0x0064–0x006D, 0x0084–0x008C | ≤39 | 2 | particle systems |

Run `mtr dbl scan <game dir>` for the full table.

## ✅ Texture set — `.dbl` chunk `0x82`

8,026 textures: 7,905 decode, 121 are animated placeholders, 0 errors.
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

Flags: `0x40` = animated (`*_atx.tga`, pixel_offset 0, frames stored elsewhere — not yet found);
`0x4000` = unknown, every case is 256×128.

Alpha uses the PS2 range: 0x80 = opaque. Decoders double it, clamped to 255.
Some textures are white with alpha only (e.g. blueprint line art), so they look blank in a viewer.
No mipmaps: pixel data is exactly w × h × bpp.

## ❓ Binary formats still to decode

- `.sx` (247): compiled scripts, magic `SLNG`, then `0x12345678` (byte-order marker?).
- `.dba` sound banks, `.mdb`, `.cut`, `.var`, `.sc`/`.sc7`/`.sct`/`.sdt`, `.fnt`.
