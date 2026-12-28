<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/readme/banner-dark.svg">
    <img src="docs/readme/banner-light.svg" alt="fude, a painting app for pen tablets" width="100%">
  </picture>
</p>

<p align="center">English | <a href="README.zh-CN.md">简体中文</a></p>

<p align="center"><b>A painting app for pen tablets that opens in a blink, keeps up with your pen and leaves your RAM alone.</b></p>

<p align="center">
  <a href="https://github.com/SenseiIssei/fude/releases/latest"><img src="docs/readme/download.svg" alt="Download fude for Windows" width="340"></a>
</p>

<p align="center">
  <a href="https://github.com/SenseiIssei/fude/releases/latest"><img src="https://img.shields.io/github/v/release/SenseiIssei/fude?style=flat-square&color=e5533f&label=release" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/SenseiIssei/fude?style=flat-square&color=2b4a78" alt="MIT license"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-24344f?style=flat-square" alt="Windows 10 and 11">
  <a href="https://github.com/SenseiIssei/fude/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/SenseiIssei/fude/ci.yml?style=flat-square&label=tests" alt="Tests"></a>
</p>

<p align="center">
  <img src="docs/stroke.gif" alt="A painting of Mount Fuji, the sun and the sea being drawn stroke by stroke in fude" width="100%">
  <br><sub><i>Fude (筆) is Japanese for brush. This picture was painted by fude's own demo mode, which replays pen strokes with pressure through the normal brush engine.</i></sub>
</p>

## Why fude

I wanted a painting app I can open the moment an idea shows up. Krita and Clip Studio are great, but they are big, and on an older laptop you feel it. fude starts before you have put the pen down, and when you stop to think it stops too.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/readme/compare-dark.svg">
  <img src="docs/readme/compare-light.svg" alt="fude next to Krita 5.3.5: window on screen after 30 ms instead of 4.6 s, 103 MB of memory instead of 505 MB, 15 MB on disk instead of 575 MB" width="100%">
</picture>

<details>
<summary>All measurements and how they were taken</summary>

Windows 11, RTX 4080, release build of fude 0.3.1, against Krita 5.3.5:

| | fude | Krita |
|---|---|---|
| Main window on screen after launch | **30 ms** (about 0.1 s cold) | 4.6 s (13.9 s cold) |
| Memory, empty (private bytes) | **103 MB** | 505 MB |
| CPU while idle | **0 %** | 0.2 to 0.8 % |
| Threads | 21 | 61 to 76 |
| Size on disk | **15 MB**, one file | 575 MB |

On NVIDIA cards fude runs on Vulkan, because the driver needs less memory for it. With DirectX 12, which fude uses on all other cards, the same PC shows 167 MB. The very first start of a freshly downloaded exe takes about 135 MB, because the graphics driver prepares the shaders then and keeps that memory until fude closes. Every later start is back at 103 MB. Private bytes on Windows include the layers held on the graphics card, which is why the number grows with the picture: with a 2400 x 1500 PSD of 17 layers open, fude uses 420 MB.

Every pen sample goes straight into the frame: from the input event to the finished frame takes 1.1 ms on a simple 2400 x 1500 picture and 1.4 ms in that PSD (median, 95 % under 2.1 ms and 2.3 ms), and fude keeps at most one frame queued (mailbox present mode). When nothing changes, fude sleeps and uses no CPU at all.

</details>

## What it does

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/readme/features-dark.svg">
  <img src="docs/readme/features-light.svg" alt="Pressure and tilt, your pen tablet, layers and masks, PSD in and out, select and transform, quiet when idle" width="100%">
</picture>

- **Brushes** with pressure, tilt and pen rotation: pencil, ink pen, fine liner, round, soft, airbrush, marker, calligraphy, chalk, watercolour, bristle paint, dry paint, spray, smudge, blender, wet mixing and more. Size, opacity, flow, angle, scatter, hardness and colour can each follow the pen's pressure, tilt, speed, direction, distance or chance, along a curve of your own. Tip shapes with single hairs, wet edges, noise, dual brushes, paper textures with nine modes, your own tip images, and three ways to steady a line. Brushes from Photoshop (`.abr`) and Krita (`.kpp`, `.bundle`) can be imported, and your own kept in files to pass on. The brush list has a search, tags and favourites.
- **Symmetry and guides**: mirror and radial symmetry with up to 16 axes, tile mode for seamless textures, perspective guides, and rulers, ellipses and curves that strokes follow. Hold a stroke still at its end and it becomes a clean line, arc, ellipse or rectangle.
- **Pen tablets** through Wintab (full pressure range, often 8192 levels) and Windows Ink, a pressure curve editor, a left-handed mode for tablets turned 180°, the pen button mapped to pan, eyedropper, eraser, rotate or the pop-up palette. On touch screens fingers move, zoom and turn the view.
- **Layers** with groups, all 27 of Photoshop's blend modes and four of Krita's, opacity, locks, clipping masks and layer masks. Groups can have a mask and a style too. Several at once, linked, aligned, searched, marked with colours, and kept as layer comps.
- **Adjustment layers** that change nothing for good: levels, curves, hue and saturation with colour ranges and colorize, brightness and contrast, exposure, vibrance, colour balance, channel mixer, selective colour, black and white, photo filter, colour lookup from `.cube` files, gradient map, threshold, posterize and invert, and Gaussian blur, unsharp mask and high pass as filter layers, each with its own mask.
- **Tools**: fill that closes gaps in line art, lasso fill, gradients with any number of colours, line and shapes, eyedropper, clone stamp, healing brush, dodge, burn and sponge, content-aware fill and patch without AI, text that stays editable (Japanese included, also vertical and along a path), a navigator, a second view of the same picture and a reference image panel that picks colours on click.
- **Selections**: rectangle, ellipse, freehand, polygonal and magnetic lasso, magic wand, a selection brush, quick mask, colour range, and refine edge for hair and fur. They can be transformed, grown, smoothed, and saved with the picture.
- **Transform and crop**: free transform, perspective, warp, mesh, cage and puppet, liquify, content-aware scale, and a crop tool that straightens and corrects perspective. Pixels are read the way you choose, from nearest neighbour to Lanczos.
- **Colour**: a wheel with harmonies and a gamut mask, sliders in HSV, HSL, OKLCH, RGB and CMYK, a pad to mix paint on, palettes from pictures and from `.gpl`, `.aco` and `.ase` files, gradients from `.grd` and `.ggr`.
- **Pixel art mode**: hard pixels, one pixel lines without corners and a pixel grid.
- **Filters and adjustments**: over 30 filters with live preview, from Gaussian, lens, surface, spin and zoom blur over median, reduce noise, high pass, oil paint, halftone and clouds to twirl, displace and lens correction, every adjustment as a direct change, automatic levels, last filter again, fade, and a histogram panel.
- **Comic pages**: panels cut with a line, speech balloons that grow with their text, focus and speed lines, screentone. Shapes can be joined, and placed from and exported to SVG.
- **Fill, file and shape layers**: colours, gradients and patterns worked out while drawing, pictures that follow their file on disk, and lines, shapes and curves that stay editable with the path tool. All of them stay editable and can be rasterized.
- **Layer styles**: stroke, drop shadow, inner shadow, outer and inner glow, bevel and emboss, satin, colour, gradient and pattern overlay, live while you paint, with presets.
- **Objects**: layers put into one that is transformed without loss and edited as a picture of its own, Photoshop's embedded smart objects included.
- **Animation**: frame by frame on a timeline, or with keyframes for position, rotation, size and opacity, with a camera, holds, onion skin, a light table, animated masks and a sound track. Exported as MP4, GIF, animated PNG, a PNG sequence or a sprite sheet, and imported from GIF, animated PNG and films. A **time lapse** keeps the strokes instead of pictures of the screen and paints them again as a film.
- **16 bit and 32 bit float per channel** for each document, for soft gradients and light brighter than white. New pictures have 8 bit, which needs the least memory: 16 bit takes twice as much per layer, 32 bit four times.
- **Colour management**: ICC profiles in documents and files, assign and convert, display through the monitor's own profile, soft proof with gamut warning, and CMYK files for a printer profile.
- **Files**: its own lossless `.fude` format, layered PSD in and out (groups, blend modes, clipping, masks, adjustment layers, layer styles, smart objects, saved selections, colour and gradient fills), large documents (`.psb`) in, OpenRaster (`.ora`) in and out, Krita files (`.kra`) in, PNG, JPEG, TIFF and lossless WebP in and out, CMYK as TIFF and PSD. A recovery copy is written every few minutes while there are unsaved changes.
- **A calm workspace**: dark and light theme that follows Windows, docked panels you can rearrange, saved workspaces, a focus mode, interface size from 100 to 200 % and a command palette (Ctrl+Shift+P) that searches all commands.
- **Shortcuts like Photoshop or Krita**: every command (more than 400) can be bound, with a Photoshop set (default) and a Krita set. All of them are listed in [docs/SHORTCUTS.md](docs/SHORTCUTS.md).
- **Smooth view**: zoom toward the pointer, rotate and mirror the canvas, a right-click palette for brushes and colours.
- **Undo** for every change to the picture, its layers, selection and frames, with a history panel.

<p align="center">
  <img src="docs/screenshot.png" alt="fude in its dark theme with the Mount Fuji demo painting: a glow on the sun from the open layer style window, a boat animated over three frames with onion skin, the timeline below, colour, brushes and layers on the right" width="100%">
</p>

## Install

Download `fude.exe` from [Releases](https://github.com/SenseiIssei/fude/releases/latest) and run it. One 15 MB file, no installer, Windows 10 and 11.

Or build it yourself with Rust:

```
cargo install --git https://github.com/SenseiIssei/fude
```

## Tablet setup

Most drivers (Wacom, Huion, XP-Pen, GAOMON and others) offer Wintab, and fude uses it when it is there. Keep "Windows Ink" switched on in the driver as well, then both ways work and fude picks the better one. Help, Shortcuts and tablet setup in the app has the details and the full list of keys.

## Building

```
cargo build --release
```

The release profile uses fat LTO, one codegen unit and a stripped binary. `fude --selftest <folder>` drives the real app without a pen: it paints, fills, transforms, saves, loads and exports, checks the pixels and writes screenshots and a report. `cargo test` runs the unit tests.

If the graphics driver gives trouble, `FUDE_BACKEND=dx12` or `FUDE_BACKEND=vulkan` picks the other way to talk to the card, and `FUDE_BACKEND=warp` the slow software renderer.

The pictures in this README are drawn by `node docs/readme/src/build.mjs <fonts>` as SVG, with the text stored as outlines (fontTools, Klee One and Zen Maru Gothic).

## Status

Where fude is heading is in [ROADMAP.md](ROADMAP.md), and [docs/PARITY.md](docs/PARITY.md) compares it with Photoshop and Krita feature by feature. So far fude has been used and tested on one machine with an NVIDIA card and one tablet, so reports from other tablets and graphics cards help a lot. If something breaks, fude writes `%LOCALAPPDATA%\Fude\crash.txt`; please attach it to an [issue](https://github.com/SenseiIssei/fude/issues).

Known limits:

- Windows only for now.
- The exe is not signed yet, so SmartScreen may ask once before the first start.
- Krita does not read the clipping flag of PSD files, so clipping masks from fude show up there as normal layers. fude writes them as the PSD format describes.
- Adjustment layers, layer styles and fill layers in PSD files follow Photoshop's file format description, but have not been checked in Photoshop itself. Krita 5.3 shows adjustment layers without effect, and Photoshop's own formulas differ a little for some of them (brightness / contrast, hue / saturation), so colours there can be slightly different.
- Pattern fills, fills with a mask, file layers, shape layers and text stay editable only in `.fude` files, other formats get their pixels. Smart objects with filters or a linked file in PSD files open as pixels. OpenRaster has no adjustment layers and PSD no filter layers, so they are left out there, and fude says so.
- A document is always RGB: CMYK files become sRGB when they open, and CMYK is written as one flat picture.
- Films are written as MP4 (H.264) by Windows itself. Windows N needs the Media Feature Pack for that. Groups have no keyframes, only single layers do.
- In documents with more than 8 bits the masks, selections, edges of text and shapes, time lapses and exported animations are 8 bit, and only PNG (16 bit), PSD and `.fude` files keep the finer colours. Krita 5.3 does not open PSD files with 32 bit.
- TIFF files with JPEG or fax compression, BigTIFF, Lab and YCbCr colour do not open. WebP is written without loss only.
- A version of fude opens the `.fude` files of every older one. The other way round an older version leaves out what it does not know, or does not open the file at all.

## Support

fude is free and stays free. If it is useful to you, a coffee on [Ko-fi](https://ko-fi.com/senseiissei) keeps the evenings going.

## License

[MIT](LICENSE)
