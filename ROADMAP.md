# fude roadmap

The goal: everything Photoshop and Krita can do for painting and image editing, and more,
free and open (MIT). fude stays the app that opens in a blink, keeps up with the pen and
sleeps when nothing happens.

[docs/PARITY.md](docs/PARITY.md) lists every feature next to Photoshop and Krita with a
priority. This file says in which order they come.

Every feature has to:

- cost nothing while it is not used (loaded when needed, freed afterwards)
- be covered by `fude --selftest`
- be measured before and after: start time, memory empty and with a test PSD, CPU while idle

fude has no AI features, not even with local models. Classic algorithms are fine. See
"Deliberately not in fude" in PARITY.md.

## 0.2: a calm workspace and the first gaps

Interface in a clean IDE style:

- [x] One accent colour, 1 px lines, 4/8 px spacing, own line icons, dark and light theme
- [x] Dock with tab groups that can be dragged, folded and hidden; the layout is kept
- [x] Command palette (Ctrl+Shift+P) over every command, tool and filter
- [x] Status bar with size, colour space, memory, rotation and zoom
- [x] Own title bar and window frame with menu, search and window buttons, keeping snap,
      resize and the Windows 11 shadow
- [x] Start screen, dialogs, pop-up palette and tooltips in the same style, shortcuts in tooltips
- [x] Workspaces (save and load a layout), focus mode
- [x] Interface scale from 100 to 200 %

Painting and files:

- [x] Fill that closes gaps in line art
- [x] Reference image in the dock, click to pick colours
- [x] Pulled string stabiliser
- [x] Lasso fill (enclose and fill)
- [x] Clipping masks in exported PSD checked in other apps and fixed if needed
  (the file is right; Krita 5.3 does not read the clipping flag from any PSD)
- [x] ZIP compressed PSD layers can be opened

## 0.3: layers that stay editable, colour, files and animation

Painting:

- [x] ABR brush import, with dynamics, dual brush and textures
- [x] Opacity from pressure, separate from flow
- [x] Colour dynamics (hue and value jitter per dab)
- [x] Wet colour mixing (paint picks up colour)
- [x] Dual brush and texture modes
- [x] Radial symmetry with 2 to 16 axes, centre can be moved
- [x] Ellipse, curve and ruler assistants, wrap around mode
- [x] Clone stamp and healing brush
- [x] Dodge, burn and sponge
- [x] Liquify
- [x] Polygonal lasso, quick mask, colour range selection
- [x] Content aware fill with classic patch matching
- [x] Second view of the same document
- [x] More than 30 filters with live preview, last filter again, fade, automatic levels
- [x] Shortcut profile like Krita (every command bindable, Photoshop and Krita sets)

Layers:

- [x] Adjustment layers: levels, curves, hue / saturation, gradient map, with masks
- [x] The rest of the usual adjustments, colour lookup from .cube files, filter layers (blur, unsharp mask, high pass)
- [x] Hue, saturation, colour and luminosity blend modes, then the rest of Photoshop's list
- [x] Layer styles: stroke, drop shadow, glow, inner shadow, colour overlay
- [x] Fill layers: colour, gradient, pattern
- [x] File layers: linked pictures that follow their file
- [x] Shape layers: lines, shapes and curves edited with the path tool
- [x] Several layers at once, also in one transform
- [x] Masks and layer styles on groups
- [x] The rest of the layer effects: bevel, satin, gradient and pattern overlay, presets
- [x] Objects: layers inside a layer, and Photoshop's embedded smart objects
- [x] Search, colour marks, locks, links and layer comps in the layers panel
- [x] Align and distribute layers, auto-select with the move tool, stamps
- [x] Text layers that stay text: written on the canvas, frames, vertical, on a path

Paths and comic pages:

- [x] Joining shapes, dashes, line ends, width along the line, polygons and stars
- [x] Path to selection and back, brush along a path, SVG in and out
- [x] Panels with gutters, speech balloons, focus and speed lines, screentone
- [ ] OpenType features by hand, furigana, text layers written into PSD files

Colour and files:

- [x] Adjustment layers and layer masks in PSD files
- [x] Colour management with ICC profiles, soft proofing
- [x] 16 and 32 bit per channel
- [x] CMYK export and import
- [x] ORA and KRA, TIFF and WebP

Animation:

- [x] Frame animation with a timeline, onion skin
- [x] Export as GIF, animated PNG and PNG sequence
- [x] Time lapse recording (replays the strokes, so it needs almost no memory)

## Next: selection, transform and colour in depth

- [x] Saved selections, transform selection, refine edge, magnetic lasso, selection brush
- [x] Cage, mesh and puppet warp, content-aware scale, choice of interpolation
- [x] Crop tool with straightening and perspective, crop to content
- [x] Colour sliders in five models, harmonies, gamut masks, shades, mixing pad
- [x] Gradients with any number of colours, more shapes, `.grd` and `.ggr`; `.aco` and `.ase` palettes
- [x] Quick shapes, touch gestures, pixel art mode

## Next: a fuller brush engine

- [x] Sensors with curves for size, opacity, flow, angle, roundness, scatter, hardness and colour
- [x] Noise, wet edges, hair tips, flipped tips, airbrush build-up while the pen rests
- [x] Averaging stabiliser
- [x] Brush list with search, tags, favourites and real strokes, brush files to pass on
- [x] Krita presets and bundles

## Next: animation and film

- [x] MP4 export of animations and time lapses, sprite sheets
- [x] Several frames at once, names, colour marks, light table
- [x] Motion with keyframes, a camera
- [x] Animated masks, animation in 16 and 32 bit
- [x] Sound track
- [x] Import of GIF, animated PNG, films and image sequences
## Later

- [ ] Fixes from tablet and graphics card reports
- [ ] PSD files with adjustment layers, styles and fills checked in Photoshop itself
- [ ] Linux and macOS
- [ ] Scripting
- [ ] Installer or winget, file association, code signing
- [ ] Translations

Ideas and reports are welcome as [issues](https://github.com/SenseiIssei/fude/issues).
