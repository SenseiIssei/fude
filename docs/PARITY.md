# Feature parity with Photoshop and Krita

What people value most in Photoshop and Krita, and where fude stands today. The
"fude today" column was checked against the source, not guessed. Priority is ordered by
what painters working with a pen tablet miss first when they switch.

- **P1**: missed every day, next in line.
- **P2**: important for many, after P1.
- **P3**: nice to have, or mostly for photo work.
- **Done**: fude has it.
- **Not planned**: left out on purpose. fude has no AI features, not even with local models.

Every P1 item is done, and Linux and macOS are what is left of P2. "Done" means the feature
is there and in daily reach, not that every option of the other two programs is: what is
missing stands in the row.

There was no Photoshop at hand to try files in. What fude writes into PSD files follows
Adobe's format description and reads back in fude the way it was; Photoshop itself has not
opened adjustment layers, layer styles or fill layers from fude yet.

## Painting

| Feature | Photoshop | Krita | fude today | Priority |
|---|---|---|---|---|
| Pressure for size and flow, custom pressure curve | yes | yes | yes, size and flow pressure, bezier pressure curve | Done |
| Tilt (angle follows the pen) | yes | yes | yes, angle mode "Tilt" | Done |
| Stabiliser / smoothing | yes (smoothing, pulled string) | yes (basic, weighted, stabiliser with dead zone) | weighted smoothing, an averaging stabiliser over up to 200 pen points that catches up when the pen rests, and a pulled string (up to 80 pt, drawn while painting); the line finishes at the pen | Done |
| Brush tips: round, image tips, tip from selection | yes | yes | 6 built in tips (one of single hairs), picture tips, flipped tips, "define tip" from a selection | Done |
| Paper texture / grain | yes (texture) | yes (texture) | yes: 4 built in textures, texture from a selection, size, depth, invert and nine modes (multiply, subtract, darken, overlay, dodge, burn, linear burn, hard mix, height) | Done |
| Scatter, size and angle jitter | yes | yes | yes | Done |
| Sensors: settings that follow the pen, the stroke or chance | yes (control and jitter for each) | yes (sensors with curves) | yes: 12 settings (size, opacity, flow, angle, roundness, scatter, hardness, hue, saturation, brightness, background colour, flips) by 11 sensors (pressure, tilt, tilt direction, rotation, speed, stroke direction, distance, fade, time, chance per dab and per stroke), each link with strength, length and curve. Not there: Photoshop's wheel of an airbrush pen, spacing by a sensor | Done |
| Noise, wet edges, bristles, airbrush build-up | yes | airbrush and hairy brush | yes: specks in the soft parts, paint gathering at the rim, a tip of single hairs, dabs per second while the pen rests | Done |
| Smudge and blender brushes | yes | yes | yes, smudge mode on any brush | Done |
| Colour dynamics (hue / value jitter per dab) | yes | yes | yes: hue, saturation, brightness and towards the background colour, per dab, with the stroke's opacity, selection and lock alpha | Done |
| Opacity from pressure (separate from flow) | yes | yes | yes: each dab carries its own opacity, a light dab never builds up past it nor lightens a firmer one; also for the eraser and smudge | Done |
| Wet colour mixing (paint picks up colour) | yes (mixer brush) | yes (colour smudge) | yes: smudge brushes with a paint load; the brush colour mixes with the paint it drags along and runs out along the stroke ("Wet Mix" preset) | Done |
| Dual brush, texture per tip | yes | yes (masked brush) | yes: second tip with own size, hardness, spacing, scatter and mode, saved with the preset; the texture belongs to the first tip | Done |
| Brush presets, saved | yes | yes | yes, 24 brushes and 3 erasers, with search, tags, favourites, a real stroke as picture, last brush, discard changes, and files to pass on (`.fudebrushes`) | Done |
| ABR brush import | yes (native) | yes (sampled tips) | yes: sampled tips of versions 1, 2, 6 and 10 with names and spacing, as new presets (File menu or the Brush panel); from version 6 on also computed round brushes, size, angle, scatter, flow, opacity and colour dynamics, dual brush and texture with its pattern. Also fade, tilt and rotation control, roundness and flow jitter, flips, noise, wet edges and build-up; bristle tips become the hair tip with the same size, the wheel of an airbrush pen counts as pen rotation. Not taken over: erodible tips and the poses of the pen | Done |
| Krita presets (KPP) and bundles | no | native | import: the pixel and the colour smudge engine with sensors and curves, tips (PNG, GBR, first picture of GIH), texture, masked brush, airbrush, tags. The other engines, presets with a blend mode of their own, SVG tips and Krita's lightness maps are left out | Done |
| Symmetry painting | yes (paint symmetry) | yes (multibrush, many axes) | left/right and top/bottom mirror | Done |
| Radial symmetry, more than 2 axes | yes | yes | yes, 2 to 16 axes with a movable centre, together with mirror X/Y | Done |
| Wrap around mode for seamless textures | pattern preview | yes | tile mode: the view repeats, strokes of every brush, smudge, clone and heal wrap over the edges | Done |
| Pixel art: hard pixels, one pixel lines, pixel grid | yes (pencil, pixel grid) | yes (pixel brushes, pixel grid) | yes, one switch for all of it | Done |
| Line and shape tools | yes | yes | line, rectangle, ellipse, polygon and star, outline or filled, with rounded corners | Done |
| Perspective assistants with snapping | vanishing point filter | yes (assistants) | 1, 2 or 3 vanishing points, strokes snap | Done |
| Ellipse, curve and ruler assistants | no | yes | ruler, parallel lines, ellipse, concentric ellipses, curve; saved, undoable, snapping can be turned off | Done |
| Pop-up palette on the pen | no | yes | yes, ring with brushes and colour wheel | Done |
| Clone stamp / healing brush | yes | yes (clone, heal) | yes: Alt+click sets the source, aligned offset, the healing brush matches colour and light of the spot (classic, no AI) | Done |
| Liquify | yes | yes (liquify transform) | yes: push, twirl both ways, pinch, bloat, restore; live, one step on Apply, the grid (2 MB at most) only while the window is open | Done |
| Dodge, burn and sponge tools | yes | yes (as brush engines and blend modes) | yes, one tool (O): shadows, midtones or highlights with exposure, the sponge takes colour away or adds it; works with every tip, pressure and symmetry. Not yet: Photoshop's "protect tones" | Done |

## Fill and selection

| Feature | Photoshop | Krita | fude today | Priority |
|---|---|---|---|---|
| Bucket fill with tolerance, grow, sample all layers | yes | yes | yes | Done |
| Fill that closes gaps in line art | no | yes (close gap) | yes, "Close gaps" treats openings up to 32 px as closed | Done |
| Lasso fill / enclose and fill | no | yes (enclose and fill) | yes, "Lasso fill" tool (Shift+L), stays inside the selection | Done |
| Rectangle, ellipse, lasso selection | yes | yes | yes, with add, subtract, intersect | Done |
| Polygonal lasso | yes | yes | yes, click corners, double click or Enter closes; Alt in the freehand lasso | Done |
| Magic wand | yes | yes | yes, tolerance, connected, all layers | Done |
| Grow, shrink, feather, invert | yes | yes | yes | Done |
| Quick mask (paint the selection) | yes | yes (global selection mask) | yes, Q: brush and eraser paint the selection as a red film | Done |
| Colour range selection | yes | yes (select from colour range) | yes: sampled colours (add, remove), tolerance, shadows, midtones, highlights, single hues, invert, within or with the selection there is, preview in the window and on the canvas. No skin tones | Done |
| Save selections, channels | yes (alpha channels) | yes (selection masks) | yes: named, loaded in four ways, in `.fude` and as alpha channels in PSD | Done |
| Transform the selection, smooth, border, similar, grow by colour | yes | yes (no similar) | yes | Done |
| Refine edge for hair and fur | yes (Select and Mask, partly AI) | no | yes, classic: from the colours on both sides, with a brush, clean colours on a layer of its own | Done |
| Magnetic lasso | yes | yes | yes, width and contrast can be set | Done |
| Quick selection brush | yes | no | yes, "Selection brush", grows by colour and stops at edges | Done |
| Content aware fill, patch | yes (AI assisted) | no (smart patch as an extra tool) | yes, classic patch matching without AI: from around the selection or from a dragged place, matched to the edge, from all layers if wanted, in the background with cancel. No brush version and no turned or scaled pieces | Done |

## Layers

| Feature | Photoshop | Krita | fude today | Priority |
|---|---|---|---|---|
| Layers, groups, opacity, visibility | yes | yes | yes | Done |
| Blend modes | 27 | over 70 | 31: Photoshop's full list including hue / saturation / colour / luminosity and dissolve, kept in PSD both ways, and Krita's grain merge, grain extract, easy dodge and gamma dark, which a PSD gets the nearest mode for (grain merge looks the same there over opaque paint, weaker where nothing lies below it) | Done |
| Lock alpha, pixels, position, all | yes | yes (alpha, all) | yes, also on groups, kept in PSD | Done |
| Search, colour marks, preview size in the panel | yes | yes | yes: by name, kind and mark; seven marks, kept in PSD; three preview sizes | Done |
| Linked layers | yes | no | yes, move and transform together, kept in PSD | Done |
| Layer comps | yes | yes (compositions) | yes: visibility, opacity, blend mode and style of every layer, saved in Fude files. Not yet: positions, comps in PSD files | Done |
| Align, distribute, auto-select | yes | yes | yes: six edges and middles to the selection, each other or the canvas, even spacing of middles, auto-select of layer or group | Done |
| Stamp visible, stamp below | yes | yes (new layer from visible) | yes | Done |
| Several layers at once | yes | yes | yes: picked with Ctrl and Shift, then moved, sorted, grouped, copied, deleted, merged, transformed together, with one undo step each | Done |
| Clipping masks | yes | yes | yes | Done |
| Layer masks | yes | yes | yes, add from selection, invert, apply | Done |
| Adjustment layers (non destructive levels, curves, hue) | yes | yes (filter layers, masks) | yes: levels, curves, hue / saturation, brightness / contrast, invert, posterize, threshold, gradient map, exposure, vibrance, channel mixer, selective colour, black and white with six colours and a tint, hue ranges and colorize, colour lookup from .cube, colour balance, photo filter; with masks, clipping, blend modes; 1 KB each until painted on | Done |
| Filters as layers | smart filters | yes (filter layers) | yes: Gaussian blur, unsharp mask and high pass as adjustment layers with mask, clipping, opacity and blend mode, without a picture of their own. PSD files leave them out | Done |
| Fill layers (colour, gradient, pattern) | yes | yes | yes, with masks, clipping, blend modes and layer styles; five gradient shapes, patterns built in, from a file or from the selection; worked out while drawing, no pixels stored. PSD: colour and gradient fills without a mask, others as pixels; every other format gets pixels | Done |
| Layer styles | yes | yes | yes: stroke (also gradient and pattern), drop shadow, outer and inner glow, inner shadow, bevel and emboss, satin, colour, gradient and pattern overlay, several of a kind, presets; live while painting, copy and paste, hide, rasterize, read and written in PSD. On groups they follow the outline of the whole group. Not yet: contours, a texture in the bevel, stroke emboss and gradients that follow the outline; OpenRaster gets the finished pixels | Done |
| Smart objects / file layers | yes | yes (file layers) | yes: layers become an object, are transformed without loss, edited as a picture of their own, exchanged, exported, separated from their copies; embedded smart objects of PSD files both ways. File layers: a linked PNG, JPEG, TIFF or WebP that loads again when it changes. Both with masks and styles, rasterize. Not yet: filters on them, smart objects in PSD files with filters, a linked file or a bent mesh finer than 4 x 4 (those open as pixels) | Done |
| Vector layers | yes (shape layers) | yes | shape layers: lines, rectangles, ellipses, polygons, stars and curves with line and fill, edited with the path tool, transformed without loss, with masks and styles, rasterize; unite, subtract, intersect, exclude; dashes, line ends, arrow heads, width along the line. Other formats get their pixels | Done |
| Paths | yes | yes | path to selection and back, fill, draw along with the brush and simulated pressure, add, delete and convert points | Done |
| SVG | no (export only) | yes | place as shape layers: paths, basic shapes, groups, transforms, style sheets with simple selectors, lines with dashes. Export of shape and text layers. Not taken over and named: gradients (first colour), text, pictures, clipping paths, masks, filters | Done |
| Merge down, merge visible, flatten | yes | yes | yes | Done |

## Canvas and view

| Feature | Photoshop | Krita | fude today | Priority |
|---|---|---|---|---|
| Rotate the view | yes | yes | yes, eased, 15 degree steps | Done |
| Mirror the view | yes | yes | yes, F | Done |
| Navigator | yes | yes (overview) | yes | Done |
| Rulers, guides, grid | yes | yes | yes, with snapping, guides follow crop, resize and turns and are saved in `.fude` | Done |
| Reference images beside the canvas | no (place as a layer) | yes (reference images tool) | yes, a "Reference" tab in the dock (View, Panels, Tool windows), click to pick colours | Done |
| Second view of the same document | yes | yes | yes, two panes side by side with their own zoom and rotation, one composite | Done |
| Canvas only mode | yes | yes | yes, Tab hides the UI | Done |

## Image editing

| Feature | Photoshop | Krita | fude today | Priority |
|---|---|---|---|---|
| Free transform, perspective, warp | yes | yes | yes, with number fields, reference point and "Transform again" | Done |
| Cage, mesh and puppet warp | mesh, puppet | cage, mesh | all three; the mesh has an adjustable grid, the puppet has pins (as rigid as possible) | Done |
| Content-aware scale | yes | no | yes (seam carving), whole picture or one layer, a saved selection protects | Done |
| Interpolation when transforming | yes | yes (more filters) | nearest neighbour, bilinear, bicubic, Lanczos | Done |
| Image size, canvas size, crop, rotate, flip | yes | yes | yes | Done |
| Crop tool: ratio, straighten, perspective, guides, trim | yes | partly (no straightening or perspective) | yes | Done |
| Levels, curves, hue / saturation, brightness / contrast | yes | yes | yes | Done |
| Blur, motion blur, sharpen, unsharp mask, noise, pixelate | yes | yes | yes | Done |
| Spin, zoom, lens and surface blur, high pass, median, dust and scratches, reduce noise | yes | partly | yes, in bands, so large radii on big pictures do not stall the driver | Done |
| Find edges, emboss, oil paint, halftone, clouds, glow, vignette | yes | yes | yes | Done |
| Lens correction, colour fringes, waves, twirl, sphere, polar coordinates, displace, offset | yes | partly | yes | Done |
| White to transparent for line art | no | yes (colour to alpha) | yes, black lines or with their colours | Done |
| Auto tone, contrast and colour, shadows / highlights | yes | partly | yes | Done |
| Last filter again, fade, before and after | yes | partly | yes | Done |
| Gradient map | yes | yes | yes, 6 presets | Done |
| Gradient tool | yes | yes | yes: linear, radial, angle, reflected and diamond, repeated, up to 255 colours with an editor and a collection; imports `.grd` (version 5) and `.ggr`. Midpoints between colours are not kept | Done |
| Text | yes | yes | text layers written on the canvas: installed fonts with search and preview, look per letter, frames, justified, vertical, on a path, outline, input method, to shapes. Photoshop text opens as text (not bent text and text on a path); PSD files get the pixels. Not yet: OpenType features by hand, hyphenation, furigana, coloured emoji | Done |
| Comic panels, balloons, lines, screentone | no | comic manager, no panels | panels as groups that mask their layers, cut with a line and gutter or as a grid; balloons that grow with the text; focus and speed lines; screentone with density | Done |
| Colour management / ICC profiles, soft proofing | yes | yes | profiles kept in every picture format (a GIF becomes sRGB), assign and convert (styles, fills and shapes included), matrix and table profiles (v2, v4), shown through the monitor's profile, soft proof with gamut warning | Done |
| 16 bit and 32 bit float per channel | yes | yes | yes, chosen per document, 8 bit is the standard. Masks and selections are 8 bit, the edges of text and shapes too, animations are exported in 8 bit | Done |
| CMYK | yes | yes | as a way out: flat TIFF and PSD for a printer profile; CMYK TIFF and PSD open as sRGB. No editing in CMYK | Done |

## Animation

| Feature | Photoshop | Krita | fude today | Priority |
|---|---|---|---|---|
| Frame animation with timeline | yes | yes | yes: animated layers and masks on one timeline, in 8, 16 and 32 bit, holds, range, frame rate, loop, names and colour marks, several frames at once (move, copy, paste, reverse, hold). Fill, file and shape layers stand still until rasterized | Done |
| Onion skin, light table | onion skin | onion skin, filtered by colour mark | yes, per layer: number and tint for before and after, opacity; any frames can lie on the light table | Done |
| Animation export | GIF, image sequence, video | image sequence, GIF, video with FFmpeg | MP4 (H.264, through Windows), GIF, animated PNG, PNG sequence, sprite sheet with JSON | Done |
| Motion with keyframes | yes: position, opacity, style, transform of smart objects | yes: transform masks and opacity, with curves | position, rotation, size and opacity of a layer, with curves; not for groups, no handles on the canvas, numbers in the timeline | Done |
| Camera | no | no | pan, zoom and rotation for the export, shown as a frame on the canvas | Done |
| Sound track | yes | yes | one file (WAV, MP3, M4A, AAC, WMA, FLAC) with waveform, heard while playing and scrubbing, written into the MP4 | Done |
| Import animations | GIF, video, image sequences | GIF, image sequences, video with FFmpeg | GIF, animated PNG, image sequences, MP4 and MOV as far as Windows can decode them | Done |
| Time lapse recording | no | yes (recorder, keeps pictures) | yes, off until started: keeps the strokes, up to 64 MB, and paints them again as MP4, GIF, animated PNG or PNG sequence. Layers moved by keyframes stay where they were painted | Done |

## Files and workflow

| Feature | Photoshop | Krita | fude today | Priority |
|---|---|---|---|---|
| Open and save PSD with layers and groups | yes | yes | yes, RLE, raw and ZIP compressed layers, 8, 16 and 32 bit | Done |
| Clipping masks in PSD files | yes | no, Krita 5.3 neither reads nor writes the clipping flag | yes, read and written as in Photoshop's files | Done |
| Adjustment layers in PSD files | yes | no, Krita 5.3 shows fude's without effect | yes, read and written with their masks; kinds fude does not have are named as left out, and so are filter layers when writing. Not tried in Photoshop itself, whose formulas differ a little for some kinds | Done |
| Layer masks in PSD files | yes | yes | yes, read and written, also switched off ones, on groups too | Done |
| Own lossless format with masks | PSD | KRA | `.fude` | Done |
| PNG, JPEG export | yes | yes | yes | Done |
| OpenRaster (ORA) | no | yes | yes, read and write: layers, groups, all blend modes, opacity, visibility; masks, clipping, layer styles and fill layers baked into the pixels. OpenRaster has no adjustment layers: they are left out and named, only the flat picture in the file shows them | Done |
| Krita files (KRA) | no | native | read: layers, groups, blend modes, opacity, transparency masks, 8 and 16 bit RGBA and grey; filter, fill and vector layers are named as left out | Done |
| TIFF | yes | yes | yes, read (1 to 32 bit, RGB, grey, palette, CMYK through its profile; not JPEG or fax compressed, BigTIFF, Lab or YCbCr) and write (8 bit, lossless, transparency, CMYK for print) | Done |
| WebP | yes | yes | yes, read lossy and lossless, write lossless with transparency; no lossy export, animated files open with their first frame | Done |
| Crash recovery | yes | yes | yes, recovery copy every few minutes, offered on the next start, crash report | Done |
| Histogram panel | yes | yes | yes: brightness, colours, each channel, mean, middle and clipped share, of the picture or the selection, from up to 512 x 512 evenly spaced pixels | Done |
| Undo history panel | yes | yes | yes, with a name per step | Done |
| Blend mode shortcuts | Shift+Alt+letter, Shift+Plus / Minus | Shift+Alt+letter, Shift+Alt+Plus / Minus | both, by shortcut set | Done |
| Custom shortcuts | yes | yes | yes, every command can be bound and is in the command palette, see [SHORTCUTS.md](SHORTCUTS.md) | Done |
| Shortcut profile like Photoshop | native | yes (profile) | yes, the default set | Done |
| Shortcut profile like Krita | yes (profile) | native | yes, switch under Preferences, Shortcuts | Done |
| Palettes | yes (swatches, .aco, .ase) | yes (.gpl, .aco, .ase and more) | `.gpl`, `.aco` and `.ase` in and out, from a picture or what is selected | Done |
| Colour models in the sliders | yes | yes | HSV, HSL, OKLCH, RGB, CMYK (plain conversion, no profile) | Done |
| Harmonies, gamut mask, shades | harmonies (Color Themes) | gamut mask, shade selector | all three | Done |
| Mixing pad | no | yes (digital colour mixer, scratchpad) | yes, with the real brushes | Done |
| Plugins / scripting | yes | yes (Python) | no | P3 |
| Linux and macOS | macOS | yes | Windows only | P2 |

## Pen and tablet

| Feature | Photoshop | Krita | fude today | Priority |
|---|---|---|---|---|
| Windows Ink | yes | yes | yes | Done |
| Wintab with full pressure range | yes | yes | yes, every level the driver offers, often 8192 | Done |
| Left handed mode without the driver | no | no | yes | Done |
| Pen button actions | driver | yes | pan, eyedropper, eraser, rotate or pop-up palette | Done |
| Eraser end of the pen | yes | yes | yes | Done |
| Touch gestures with palm rejection | yes | yes | one, two and three fingers; tested without a touch screen so far | Done |
| Hold a stroke to straighten it | no | no (yes in Procreate and Clip Studio) | line, arc, ellipse, circle, rectangle, square | Done |
| Size and hardness with Alt and the right button | yes | size only (Shift+drag) | yes, with preview | Done |

## Deliberately not in fude

fude has no AI features, not even with local models. Classic algorithms are fine.

| Feature | Photoshop | Krita | fude today | Priority |
|---|---|---|---|---|
| Generative fill and generative expand | yes | no | no | Not planned |
| Select subject, select sky, object selection (AI) | yes | no | no | Not planned |
| Neural filters (skin smoothing, colourise, style transfer) | yes | no | no | Not planned |
| Remove tool and AI healing | yes | no | no | Not planned |
| AI upscaling (super resolution) | yes | no | no | Not planned |
| Sky replacement | yes | no | no | Not planned |
