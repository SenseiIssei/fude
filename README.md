# fude

**A painting app for pen tablets that opens in a blink, keeps up with your pen and leaves your RAM alone.**

![fude with a painting open](docs/screenshot.png)

![A wave stroke being drawn with pen pressure](docs/stroke.gif)

*Fude (筆) is Japanese for brush. Both pictures were painted in fude by its own demo mode, which replays pen strokes with pressure through the normal brush engine.*

## Install

Download `fude.exe` from [Releases](https://github.com/SenseiIssei/fude/releases) and run it. One 11 MB file, no installer, Windows 10 and 11.

Or build it yourself with Rust:

```
cargo install --git https://github.com/SenseiIssei/fude
```

## Why another painting app

Krita and Clip Studio are great, but they are big. fude is for the moments when you just want to draw: it starts before you have put the pen down and it does not make an older laptop sweat.

Measured on Windows 11 with an RTX 4080, release build, against Krita 5.3.5:

| | fude | Krita |
|---|---|---|
| Main window on screen after launch | **25 ms** (about 0.1 s cold) | 4.6 s (13.9 s cold) |
| Memory, empty (private bytes) | **164 MB** | 505 MB |
| Memory, same 2400 x 1500 PSD with 15 layers | **420 MB** | 859 MB |
| CPU while idle | **0 %** | 0.2 to 0.8 % |
| Threads | 19 | 61 to 76 |
| Size on disk | **11 MB**, one file | 575 MB |

An empty DX12 window with nothing in it already takes about 150 MB on this driver, so fude's own share at start is around 14 MB. Private bytes on Windows include the layers held on the graphics card, which is why the number grows with the picture.

Every pen sample goes straight into the frame: compositing all layers plus the interface takes about 1 ms, and fude keeps at most one frame queued (mailbox present mode). When nothing changes, fude sleeps and uses no CPU at all.

## What it does

- **Brushes** with pressure and tilt: pencil, ink pen, fine liner, round, soft, airbrush, marker, calligraphy, chalk, watercolour, bristle paint, spray, smudge and blender. Tip shapes, paper grain, scatter and jitter, your own tip images, a stabiliser and a mirror mode.
- **Pen tablets** through Wintab (full pressure range, often 8192 levels) and Windows Ink, a pressure curve editor, a left-handed mode for tablets turned 180°, the pen button mapped to pan, eyedropper, eraser or rotate.
- **Layers** with groups, 14 blend modes, opacity, alpha lock, clipping masks and layer masks.
- **Tools**: fill, gradient, line and shapes, eyedropper, rectangle and ellipse selection, lasso, magic wand, grow, shrink and feather, free transform, perspective and warp, text (Japanese included), guides, vanishing point snapping and a navigator.
- **Filters and adjustments**: gaussian and motion blur, noise, unsharp mask, pixelate, gradient map, levels, curves, hue and saturation.
- **Files**: its own lossless `.fude` format, layered PSD in and out (groups, blend modes, clipping), PNG and JPEG export, image import, `.gpl` palettes. A recovery copy is written every few minutes while there are unsaved changes.
- **Smooth view**: zoom toward the pointer, rotate and mirror the canvas, a right-click palette for brushes and colours, every shortcut can be changed.
- **Undo** for everything, with a history panel.

## Tablet setup

Most drivers (Wacom, Huion, XP-Pen, GAOMON and others) offer Wintab, and fude uses it when it is there. Keep "Windows Ink" switched on in the driver as well, then both ways work and fude picks the better one. Help, Shortcuts and tablet setup in the app has the details and the full list of keys.

## Building

```
cargo build --release
```

The release profile uses fat LTO, one codegen unit and a stripped binary. `fude --selftest <folder>` drives the real app without a pen: it paints, fills, transforms, saves, loads and exports, checks the pixels and writes screenshots and a report. `cargo test` runs the unit tests.

If the graphics driver gives trouble, `FUDE_BACKEND=vulkan` switches to Vulkan and `FUDE_BACKEND=warp` to the slow software renderer.

## Status

This is the first public version. It has been used and tested on one machine with an NVIDIA card and one tablet, so reports from other tablets and graphics cards help a lot. If something breaks, fude writes `%LOCALAPPDATA%\Fude\crash.txt`; please attach it to an [issue](https://github.com/SenseiIssei/fude/issues).

Known limits:

- Windows only for now.
- The exe is not signed yet, so SmartScreen may ask once before the first start.
- Clipping masks in exported PSD files show up as normal layers in Krita.
- ZIP compressed PSD layers cannot be opened yet (RLE and uncompressed can).

## Support

fude is free and stays free. If it is useful to you, a coffee on [Ko-fi](https://ko-fi.com/senseiissei) keeps the evenings going.

## License

[MIT](LICENSE)
