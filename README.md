# ok_garouden_converter

Converts your own Garouden Breakblow: Fist or Twist disc (PlayStation 2, Japan, SLPS-25747) into standard files: fighters
with their motions, arenas, music, voices, sound effects, visual effects, pictures and movies, with an HTML5 viewer to
look through them. It is one of the converters of [OpenKumite](https://github.com/openkumite/openkumite), an open-source
3D fighting game engine, and reads discs through
[ok_converter_common](https://github.com/openkumite/ok_converter_common).

> **Unofficial.** ok_garouden_converter is not affiliated with, endorsed or sponsored by the makers or publishers of
> Garouden Breakblow. All trademarks belong to their owners. This repository contains no game data: you need your own
> legally obtained disc, which the converter reads on your computer. Do not ask for, or share, disc images or converted
> files.

To play it in OpenKumite, use [ok_garouden_pak_builder](https://github.com/openkumite/ok_garouden_pak_builder), which
makes a pak with this converter. The game's own move lists, hit data and computer play are not decoded: the pak has its
own rules.

## Usage

    cargo run --release -- "Garouden Breakblow - Fist or Twist (Japan).chd" converted
    cargo install --git https://github.com/openkumite/ok_converter_common --bin serve
    serve 8931 .                                # then open http://127.0.0.1:8931/viewer/

The disc may be a .chd, .iso or .bin/.cue, also inside a .zip or .7z (unpacked into a temporary file in the output folder).
Add any of `models arenas images vfx audio video` to convert only those again. Music and movies need `ffmpeg`. The viewer
reads `converted/` beside it; `viewer/?data=../other/` opens another folder.

| Folder | What |
|---|---|
| `models/fighters/` | 41 fighters as GLB: mesh, skeleton, every costume, about 450 to 530 motions each |
| `models/arenas/` | 25 arenas as GLB, their objects in place, with the clips that break them |
| `models/other/` | boxing gloves, menu scenes and the bone-break cut-in |
| `music/` | 45 songs, Ogg Opus |
| `sfx/` | 613 voices and 438 sound effects, WAV |
| `vfx/` | 15 textures, and `effects.json`: the game's particle tables |
| `images/` | 1726 textures and menu pictures, PNG |
| `video/` | the opening and two endings, H.264 MP4 |
| `*.json` | the lists the viewer reads |

In a fighter's GLB each costume is a node named `costume ...`: hide all but one. Clips are named `own/...` or `common/...`.
Units are metres.

## Limits

- The viewer's playback of the particle tables is an interpretation: the numbers are the game's, their exact use is not known.
- Arms are posed by solving the game's IK; the upper arm's roll can be some degrees off (16 in one reference pose).
- glTF has no additive or subtractive blending: those surfaces use alpha instead. Vertex colours brighter than neutral are cut.
- Not converted: the second texture layer (reflections), face and damage morphs, material colour animation and camera data.
  An arena's walls are in `arenas.json`.
- Four fighters (c90 to c93) and the arenas have no names that were found on the disc; the fighters' are taken from their
  textures.

## Development

`sh check.sh` runs formatting, clippy, the tests and cargo deny. The formats are described at the top of each file in `src/`.

## License

MIT ([LICENSE](LICENSE)). The viewer includes [three.js](https://threejs.org) (MIT, `viewer/vendor/three/LICENSE`).
