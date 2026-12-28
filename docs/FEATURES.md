# What fude can do

The features of fude and what is still missing. Every line was checked against the source,
not guessed. Priority is ordered by what painters working with a pen tablet miss first.

- **P1**: missed every day, next in line.
- **P2**: important for many, after P1.
- **P3**: nice to have, or mostly for photo work.
- **Done**: fude has it.
- **Not planned**: left out on purpose. fude has no AI features, not even with local models.

Every P1 item is done, and Linux and macOS are what is left of P2. "Done" means the feature
is there and in daily reach, not that it has every option one could think of: what is
missing stands in the row.

What fude writes into PSD files follows the published description of the format and reads
back in fude the way it was. Adjustment layers, layer styles and fill layers have not been
opened in other programs yet.

## Painting

| Feature | fude today | Priority |
|---|---|---|
| Pressure for size and flow, custom pressure curve | yes, size and flow pressure, bezier pressure curve | Done |
| Tilt (angle follows the pen) | yes, angle mode "Tilt" | Done |
| Stabiliser / smoothing | weighted smoothing, an averaging stabiliser over up to 200 pen points that catches up when the pen rests, and a pulled string (up to 80 pt, drawn while painting); the line finishes at the pen | Done |
| Brush tips: round, image tips, tip from selection | 6 built in tips (one of single hairs), picture tips, flipped tips, "define tip" from a selection | Done |
| Paper texture / grain | yes: 4 built in textures, texture from a selection, size, depth, invert and nine modes (multiply, subtract, darken, overlay, dodge, burn, linear burn, hard mix, height) | Done |
| Scatter, size and angle jitter | yes | Done |
| Sensors: settings that follow the pen, the stroke or chance | yes: 12 settings (size, opacity, flow, angle, roundness, scatter, hardness, hue, saturation, brightness, background colour, flips) by 11 sensors (pressure, tilt, tilt direction, rotation, speed, stroke direction, distance, fade, time, chance per dab and per stroke), each link with strength, length and curve. Not there: the wheel of an airbrush pen, spacing by a sensor | Done |
| Noise, wet edges, bristles, airbrush build-up | yes: specks in the soft parts, paint gathering at the rim, a tip of single hairs, dabs per second while the pen rests | Done |
| Smudge and blender brushes | yes, smudge mode on any brush | Done |
| Colour dynamics (hue / value jitter per dab) | yes: hue, saturation, brightness and towards the background colour, per dab, with the stroke's opacity, selection and lock alpha | Done |
| Opacity from pressure (separate from flow) | yes: each dab carries its own opacity, a light dab never builds up past it nor lightens a firmer one; also for the eraser and smudge | Done |
| Wet colour mixing (paint picks up colour) | yes: smudge brushes with a paint load; the brush colour mixes with the paint it drags along and runs out along the stroke ("Wet Mix" preset) | Done |
| Dual brush, texture per tip | yes: second tip with own size, hardness, spacing, scatter and mode, saved with the preset; the texture belongs to the first tip | Done |
| Brush presets, saved | yes, 24 brushes and 3 erasers, with search, tags, favourites, a real stroke as picture, last brush, discard changes, and files to pass on (`.fudebrushes`) | Done |
| ABR brush import | yes: sampled tips of versions 1, 2, 6 and 10 with names and spacing, as new presets (File menu or the Brush panel); from version 6 on also computed round brushes, size, angle, scatter, flow, opacity and colour dynamics, dual brush and texture with its pattern. Also fade, tilt and rotation control, roundness and flow jitter, flips, noise, wet edges and build-up; bristle tips become the hair tip with the same size, the wheel of an airbrush pen counts as pen rotation. Not taken over: erodible tips and the poses of the pen | Done |
| Brush presets (`.kpp`) and bundles (`.bundle`) | import: the pixel and the colour smudge engine with sensors and curves, tips (PNG, GBR, first picture of GIH), texture, masked brush, airbrush, tags. The other engines, presets with a blend mode of their own, SVG tips and lightness maps are left out | Done |
| Symmetry painting | left/right and top/bottom mirror | Done |
| Radial symmetry, more than 2 axes | yes, 2 to 16 axes with a movable centre, together with mirror X/Y | Done |
| Wrap around mode for seamless textures | tile mode: the view repeats, strokes of every brush, smudge, clone and heal wrap over the edges | Done |
| Pixel art: hard pixels, one pixel lines, pixel grid | yes, one switch for all of it | Done |
| Line and shape tools | line, rectangle, ellipse, polygon and star, outline or filled, with rounded corners | Done |
| Perspective assistants with snapping | 1, 2 or 3 vanishing points, strokes snap | Done |
| Ellipse, curve and ruler assistants | ruler, parallel lines, ellipse, concentric ellipses, curve; saved, undoable, snapping can be turned off | Done |
| Pop-up palette on the pen | yes, ring with brushes and colour wheel | Done |
| Clone stamp / healing brush | yes: Alt+click sets the source, aligned offset, the healing brush matches colour and light of the spot (classic, no AI) | Done |
| Liquify | yes: push, twirl both ways, pinch, bloat, restore; live, one step on Apply, the grid (2 MB at most) only while the window is open | Done |
| Dodge, burn and sponge tools | yes, one tool (O): shadows, midtones or highlights with exposure, the sponge takes colour away or adds it; works with every tip, pressure and symmetry. Not yet: protected tones | Done |

## Fill and selection

| Feature | fude today | Priority |
|---|---|---|
| Bucket fill with tolerance, grow, sample all layers | yes | Done |
| Fill that closes gaps in line art | yes, "Close gaps" treats openings up to 32 px as closed | Done |
| Lasso fill / enclose and fill | yes, "Lasso fill" tool (Shift+L), stays inside the selection | Done |
| Rectangle, ellipse, lasso selection | yes, with add, subtract, intersect | Done |
| Polygonal lasso | yes, click corners, double click or Enter closes; Alt in the freehand lasso | Done |
| Magic wand | yes, tolerance, connected, all layers | Done |
| Grow, shrink, feather, invert | yes | Done |
| Quick mask (paint the selection) | yes, Q: brush and eraser paint the selection as a red film | Done |
| Colour range selection | yes: sampled colours (add, remove), tolerance, shadows, midtones, highlights, single hues, invert, within or with the selection there is, preview in the window and on the canvas. No skin tones | Done |
| Save selections, channels | yes: named, loaded in four ways, in `.fude` and as alpha channels in PSD | Done |
| Transform the selection, smooth, border, similar, grow by colour | yes | Done |
| Refine edge for hair and fur | yes, classic: from the colours on both sides, with a brush, clean colours on a layer of its own | Done |
| Magnetic lasso | yes, width and contrast can be set | Done |
| Quick selection brush | yes, "Selection brush", grows by colour and stops at edges | Done |
| Content aware fill, patch | yes, classic patch matching without AI: from around the selection or from a dragged place, matched to the edge, from all layers if wanted, in the background with cancel. No brush version and no turned or scaled pieces | Done |

## Layers

| Feature | fude today | Priority |
|---|---|---|
| Layers, groups, opacity, visibility | yes | Done |
| Blend modes | 31: the full list of the PSD format including hue / saturation / colour / luminosity and dissolve, kept in PSD both ways, and grain merge, grain extract, easy dodge and gamma dark, which a PSD gets the nearest mode for (grain merge looks the same there over opaque paint, weaker where nothing lies below it) | Done |
| Lock alpha, pixels, position, all | yes, also on groups, kept in PSD | Done |
| Search, colour marks, preview size in the panel | yes: by name, kind and mark; seven marks, kept in PSD; three preview sizes | Done |
| Linked layers | yes, move and transform together, kept in PSD | Done |
| Layer comps | yes: visibility, opacity, blend mode and style of every layer, saved in Fude files. Not yet: positions, comps in PSD files | Done |
| Align, distribute, auto-select | yes: six edges and middles to the selection, each other or the canvas, even spacing of middles, auto-select of layer or group | Done |
| Stamp visible, stamp below | yes | Done |
| Several layers at once | yes: picked with Ctrl and Shift, then moved, sorted, grouped, copied, deleted, merged, transformed together, with one undo step each | Done |
| Clipping masks | yes | Done |
| Layer masks | yes, add from selection, invert, apply | Done |
| Adjustment layers (non destructive levels, curves, hue) | yes: levels, curves, hue / saturation, brightness / contrast, invert, posterize, threshold, gradient map, exposure, vibrance, channel mixer, selective colour, black and white with six colours and a tint, hue ranges and colorize, colour lookup from .cube, colour balance, photo filter; with masks, clipping, blend modes; 1 KB each until painted on | Done |
| Filters as layers | yes: Gaussian blur, unsharp mask and high pass as adjustment layers with mask, clipping, opacity and blend mode, without a picture of their own. PSD files leave them out | Done |
| Fill layers (colour, gradient, pattern) | yes, with masks, clipping, blend modes and layer styles; five gradient shapes, patterns built in, from a file or from the selection; worked out while drawing, no pixels stored. PSD: colour and gradient fills without a mask, others as pixels; every other format gets pixels | Done |
| Layer styles | yes: stroke (also gradient and pattern), drop shadow, outer and inner glow, inner shadow, bevel and emboss, satin, colour, gradient and pattern overlay, several of a kind, presets; live while painting, copy and paste, hide, rasterize, read and written in PSD. On groups they follow the outline of the whole group. Not yet: contours, a texture in the bevel, stroke emboss and gradients that follow the outline; OpenRaster gets the finished pixels | Done |
| Smart objects / file layers | yes: layers become an object, are transformed without loss, edited as a picture of their own, exchanged, exported, separated from their copies; embedded smart objects of PSD files both ways. File layers: a linked PNG, JPEG, TIFF or WebP that loads again when it changes. Both with masks and styles, rasterize. Not yet: filters on them, smart objects in PSD files with filters, a linked file or a bent mesh finer than 4 x 4 (those open as pixels) | Done |
| Vector layers | shape layers: lines, rectangles, ellipses, polygons, stars and curves with line and fill, edited with the path tool, transformed without loss, with masks and styles, rasterize; unite, subtract, intersect, exclude; dashes, line ends, arrow heads, width along the line. Other formats get their pixels | Done |
| Paths | path to selection and back, fill, draw along with the brush and simulated pressure, add, delete and convert points | Done |
| SVG | place as shape layers: paths, basic shapes, groups, transforms, style sheets with simple selectors, lines with dashes. Export of shape and text layers. Not taken over and named: gradients (first colour), text, pictures, clipping paths, masks, filters | Done |
| Merge down, merge visible, flatten | yes | Done |

## Canvas and view

| Feature | fude today | Priority |
|---|---|---|
| Rotate the view | yes, eased, 15 degree steps | Done |
| Mirror the view | yes, F | Done |
| Navigator | yes | Done |
| Rulers, guides, grid | yes, with snapping, guides follow crop, resize and turns and are saved in `.fude` | Done |
| Reference images beside the canvas | yes, a "Reference" tab in the dock (View, Panels, Tool windows), click to pick colours | Done |
| Second view of the same document | yes, two panes side by side with their own zoom and rotation, one composite | Done |
| Canvas only mode | yes, Tab hides the UI | Done |

## Image editing

| Feature | fude today | Priority |
|---|---|---|
| Free transform, perspective, warp | yes, with number fields, reference point and "Transform again" | Done |
| Cage, mesh and puppet warp | all three; the mesh has an adjustable grid, the puppet has pins (as rigid as possible) | Done |
| Content-aware scale | yes (seam carving), whole picture or one layer, a saved selection protects | Done |
| Interpolation when transforming | nearest neighbour, bilinear, bicubic, Lanczos | Done |
| Image size, canvas size, crop, rotate, flip | yes | Done |
| Crop tool: ratio, straighten, perspective, guides, trim | yes | Done |
| Levels, curves, hue / saturation, brightness / contrast | yes | Done |
| Blur, motion blur, sharpen, unsharp mask, noise, pixelate | yes | Done |
| Spin, zoom, lens and surface blur, high pass, median, dust and scratches, reduce noise | yes, in bands, so large radii on big pictures do not stall the driver | Done |
| Find edges, emboss, oil paint, halftone, clouds, glow, vignette | yes | Done |
| Lens correction, colour fringes, waves, twirl, sphere, polar coordinates, displace, offset | yes | Done |
| White to transparent for line art | yes, black lines or with their colours | Done |
| Auto tone, contrast and colour, shadows / highlights | yes | Done |
| Last filter again, fade, before and after | yes | Done |
| Gradient map | yes, 6 presets | Done |
| Gradient tool | yes: linear, radial, angle, reflected and diamond, repeated, up to 255 colours with an editor and a collection; imports `.grd` (version 5) and `.ggr`. Midpoints between colours are not kept | Done |
| Text | text layers written on the canvas: installed fonts with search and preview, look per letter, frames, justified, vertical, on a path, outline, input method, to shapes. Text in PSD files opens as text (not bent text and text on a path); PSD files get the pixels. Not yet: OpenType features by hand, hyphenation, furigana, coloured emoji | Done |
| Comic panels, balloons, lines, screentone | panels as groups that mask their layers, cut with a line and gutter or as a grid; balloons that grow with the text; focus and speed lines; screentone with density | Done |
| Colour management / ICC profiles, soft proofing | profiles kept in every picture format (a GIF becomes sRGB), assign and convert (styles, fills and shapes included), matrix and table profiles (v2, v4), shown through the monitor's profile, soft proof with gamut warning | Done |
| 16 bit and 32 bit float per channel | yes, chosen per document, 8 bit is the standard. Masks and selections are 8 bit, the edges of text and shapes too, animations are exported in 8 bit | Done |
| CMYK | as a way out: flat TIFF and PSD for a printer profile; CMYK TIFF and PSD open as sRGB. No editing in CMYK | Done |

## Animation

| Feature | fude today | Priority |
|---|---|---|
| Frame animation with timeline | yes: animated layers and masks on one timeline, in 8, 16 and 32 bit, holds, range, frame rate, loop, names and colour marks, several frames at once (move, copy, paste, reverse, hold). Fill, file and shape layers stand still until rasterized | Done |
| Onion skin, light table | yes, per layer: number and tint for before and after, opacity; any frames can lie on the light table | Done |
| Animation export | MP4 (H.264, through Windows), GIF, animated PNG, PNG sequence, sprite sheet with JSON | Done |
| Motion with keyframes | position, rotation, size and opacity of a layer, with curves; not for groups, no handles on the canvas, numbers in the timeline | Done |
| Camera | pan, zoom and rotation for the export, shown as a frame on the canvas | Done |
| Sound track | one file (WAV, MP3, M4A, AAC, WMA, FLAC) with waveform, heard while playing and scrubbing, written into the MP4 | Done |
| Import animations | GIF, animated PNG, image sequences, MP4 and MOV as far as Windows can decode them | Done |
| Time lapse recording | yes, off until started: keeps the strokes, up to 64 MB, and paints them again as MP4, GIF, animated PNG or PNG sequence. Layers moved by keyframes stay where they were painted | Done |

## Files and workflow

| Feature | fude today | Priority |
|---|---|---|
| Open and save PSD with layers and groups | yes, RLE, raw and ZIP compressed layers, 8, 16 and 32 bit | Done |
| Clipping masks in PSD files | yes, read and written as the format describes | Done |
| Adjustment layers in PSD files | yes, read and written with their masks; kinds fude does not have are named as left out, and so are filter layers when writing. Other programs may work some kinds out a little differently | Done |
| Layer masks in PSD files | yes, read and written, also switched off ones, on groups too | Done |
| Own lossless format with masks | `.fude` | Done |
| PNG, JPEG export | yes | Done |
| OpenRaster (ORA) | yes, read and write: layers, groups, all blend modes, opacity, visibility; masks, clipping, layer styles and fill layers baked into the pixels. OpenRaster has no adjustment layers: they are left out and named, only the flat picture in the file shows them | Done |
| `.kra` files | read: layers, groups, blend modes, opacity, transparency masks, 8 and 16 bit RGBA and grey; filter, fill and vector layers are named as left out | Done |
| TIFF | yes, read (1 to 32 bit, RGB, grey, palette, CMYK through its profile; not JPEG or fax compressed, BigTIFF, Lab or YCbCr) and write (8 bit, lossless, transparency, CMYK for print) | Done |
| WebP | yes, read lossy and lossless, write lossless with transparency; no lossy export, animated files open with their first frame | Done |
| Crash recovery | yes, recovery copy every few minutes, offered on the next start, crash report | Done |
| Histogram panel | yes: brightness, colours, each channel, mean, middle and clipped share, of the picture or the selection, from up to 512 x 512 evenly spaced pixels | Done |
| Undo history panel | yes, with a name per step | Done |
| Blend mode shortcuts | both, by shortcut set | Done |
| Custom shortcuts | yes, every command can be bound and is in the command palette, see [SHORTCUTS.md](SHORTCUTS.md) | Done |
| Shortcut sets | two, switch under Preferences, Shortcuts | Done |
| Palettes | `.gpl`, `.aco` and `.ase` in and out, from a picture or what is selected | Done |
| Colour models in the sliders | HSV, HSL, OKLCH, RGB, CMYK (plain conversion, no profile) | Done |
| Harmonies, gamut mask, shades | all three | Done |
| Mixing pad | yes, with the real brushes | Done |
| Plugins / scripting | no | P3 |
| Linux and macOS | Windows only | P2 |

## Pen and tablet

| Feature | fude today | Priority |
|---|---|---|
| Windows Ink | yes | Done |
| Wintab with full pressure range | yes, every level the driver offers, often 8192 | Done |
| Left handed mode without the driver | yes | Done |
| Pen button actions | pan, eyedropper, eraser, rotate or pop-up palette | Done |
| Eraser end of the pen | yes | Done |
| Touch gestures with palm rejection | one, two and three fingers; tested without a touch screen so far | Done |
| Hold a stroke to straighten it | line, arc, ellipse, circle, rectangle, square | Done |
| Size and hardness with Alt and the right button | yes, with preview | Done |

## Deliberately not in fude

fude has no AI features, not even with local models. Classic algorithms are fine.

| Feature | fude today | Priority |
|---|---|---|
| Generative fill and generative expand | no | Not planned |
| Select subject, select sky, object selection (AI) | no | Not planned |
| Neural filters (skin smoothing, colourise, style transfer) | no | Not planned |
| Remove tool and AI healing | no | Not planned |
| AI upscaling (super resolution) | no | Not planned |
| Sky replacement | no | Not planned |
