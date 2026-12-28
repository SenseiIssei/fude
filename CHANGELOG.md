# Changelog

## Unreleased

### Layers

- Several layers at once: Ctrl+click and Shift+click pick them in the layers panel, Ctrl+Alt+A
  picks all. They move, change order, go into a group, are duplicated, deleted and merged
  (Ctrl+E) together, and blend mode, opacity, lock and clip change for all of them, each in
  one undo step. Ctrl+click on the thumbnail loads a layer as a selection.
- Free transform works on several layers and on whole groups at once, in all three modes.
- Layer masks move and transform along with their layer.
- Groups can have a mask and a layer style. The style follows the outline of everything in
  the group together. Both are kept in Fude and PSD files; other formats get the finished look.
- More layer effects: bevel and emboss, satin, gradient overlay, pattern overlay, and strokes
  with a gradient or a pattern. An effect can be there several times, such as two strokes.
  All of them are read and written in PSD files. Styles can be saved as presets, and six come
  with fude.
- Objects: Layer, Convert to object puts the selected layers into one layer that is scaled,
  turned and bent without loss. A double click opens what is in it as a picture of its own,
  and saving that brings every copy up to date. A PNG, PSD or Fude file can be put into one or taken
  out of it. Photoshop's embedded smart objects open as objects and are written as such;
  those with smart filters or linked files keep their pixels, and fude says so.
- Photoshop's large document format (.psb) opens.
- The layers panel can search by name, kind and colour mark. A right click on a layer has its
  commands, colour marks, locks and the size of the previews.
- Lock the pixels, the position or all of a layer, and link layers that should move together.
  Marks, locks and links are kept in Fude and PSD files.
- Layer comps keep which layers show, with their opacity, blend mode and style, and bring it
  back with a click. They are saved in the `.fude` file.
- Align layers with each other, the selection or the canvas, and spread them evenly. The move
  tool can pick the layer or group it is put on (Auto-select, Ctrl turns it around).
- Stamp visible (Ctrl+Alt+Shift+E) makes a new layer with the picture of all layers, Stamp this
  and below only of those up to the active one.
- Four of Krita's blend modes: Grain Merge and Grain Extract for textures, Easy Dodge for soft
  light and Gamma Dark for shadows. A PSD file gets the nearest of Photoshop's modes instead,
  and fude names them.

### Filters and adjustments

- New adjustment layers, each also as a direct change of the pixels: threshold, exposure,
  vibrance, channel mixer, selective colour and colour lookup from `.cube` files. Black and
  white has six colour sliders and a tint, hue / saturation has colorize and its colour
  ranges. PSD files hold all of them, and threshold and colorize open as what they are and
  no longer as gradient maps.
- Filter layers: Gaussian blur, unsharp mask and high pass as adjustment layers over
  everything below, with mask, opacity and blend mode. They hold no pictures of their own.
  PSD files have no such layers: they are left out there, the merged picture keeps the look.
- 25 new filters: spin and zoom blur, lens blur with blades and shining lights, surface blur,
  high pass, median, dust and scratches, reduce noise, find edges, emboss, oil paint,
  halftone, glow, vignette, clouds, lens correction, colour fringes, waves, twirl,
  sphere, polar coordinates, displace by another layer, offset around the edges for
  seamless patterns, white to transparent for scanned line art, shadows / highlights.
- Auto tone, auto contrast and auto colour.
- Every filter window has a Preview tick for before and after, opens with the values used
  last, and takes the centre of a spin, twirl or vignette from a click on the picture.
- Last filter again (Ctrl+Alt+F, Krita keys Ctrl+F) and Fade (Ctrl+Shift+F) to mix what a
  filter or adjustment did with the pixels from before, with opacity and blend mode.
- Filters run in bands. A blur of 1000 pixels works on 8000 x 8000 pixels without stalling
  the driver, what is on screen comes first, and a filter needs less memory than before.
- Motion blur goes in the direction the window shows.
- The command palette lists names that begin with what you type first.

### Text

- Text stays text: the Text tool writes on the canvas, with caret, selection, copy and paste,
  undo while writing and the input method for Japanese. A click on a finished text goes on
  writing in it, Escape or a click beside it ends that. One edit is one undo step.
- Every installed font with all its styles, found by name and shown in its own letters. A
  font is opened when a text needs it and closed again after; only the list of names stays.
- Font, style, size, colour, letter spacing, kerning, baseline, underline and strikethrough
  for any part of a text; line spacing, alignment and justified text for all of it.
- Drag a box for a text frame that breaks the lines. Vertical text in columns for Japanese,
  with Latin letters turned. Text along a path: click on the path of a shape layer. An
  outline around the letters.
- Free transform keeps text sharp and editable. Layer, Paths and shapes, "Text or lines to
  shapes" makes shape layers of it, Rasterize layer pixels.
- Text layers of Photoshop files open as text. What is written into a PSD are the pixels.

### Paths and shapes

- Shape layers can be united, subtracted, intersected and joined without the overlap.
- Polygons, stars and rounded corners; dashed lines, line ends, arrow heads, and a line width
  that changes along the line, for the whole path or point by point.
- Path to selection, selection to path, fill a path, and draw along a path with the current
  brush, on request with thin ends like a pen.
- SVG: place a file as shape layers (File menu or drop it on the picture) and export shape and
  text layers. What SVG or fude does not know is named.

### Comic pages

- Comic panels (new tool): drag a frame, cut it with a line and leave a gutter, or make a grid.
  Each panel is a group that masks its layers.
- Speech balloons around a text that grow with it: oval, rounded box, box, thought, shout, with
  tails to drag.
- Focus lines and speed lines that stay editable.
- Screentone: the pattern fill has dots and lines with a density from 1 to 99 %.

### Selection

- Selections can be named and saved with the picture, and loaded again to replace, add,
  subtract or intersect. They are kept in `.fude` files and as alpha channels in PSD files,
  and follow crop, resize and turns.
- Transform the selection itself with the same handles as the picture, or drag its inside
  with a selection tool to move it.
- Smooth, border, similar and adjacent colours. Ctrl+click on a layer selects its pixels,
  with Shift adds, with Alt takes away and with both intersects.
- Refine edge: finds hair and fur along the edge from the colours on both sides, with a
  brush for the places that need it, and gives a selection, a mask or a layer with clean
  colours.
- Magnetic lasso that follows edges, and a selection brush that grows over what looks alike
  and stops at edges.
- Colour range: single hues (reds to magentas) and a preview on the canvas.

### Transform and crop

- Free transform has number fields, a reference point that can be moved, and "Transform
  again" for the last one.
- Cage, mesh with an adjustable grid, and puppet warp with pins.
- Content-aware scale: narrows or widens the picture or one layer where little is lost, with
  a saved selection as protection. It works in the background and can be cancelled.
- How pixels are read when something is scaled or turned can be chosen: nearest neighbour,
  bilinear, bicubic or Lanczos. The same choice is in the image size window.
- Crop tool (C) with aspect ratio, size, straightening along a line, turning, perspective
  crop and guides for thirds, golden ratio, grid and diagonals. "Crop to content" cuts off
  what is empty.

### Colour

- Sliders in HSV, HSL, OKLCH, RGB and CMYK, each showing the colours it leads to.
- A disc of hue and saturation with a gamut mask that can be turned and reshaped, colour
  harmonies on both wheels, and rows of shades next to the current colour.
- A mixing pad to mix colours on with the real brushes. It is in video memory only while its
  tab shows.
- Gradients with up to 255 colours: an editor on a bar, a collection of your own, import of
  `.grd` (Photoshop 6 and later) and `.ggr` files. The gradient tool draws angle, reflected
  and diamond gradients too, repeated or there and back.
- Palettes from `.aco` and `.ase` files and from pictures, and export as `.gpl`, `.aco` and
  `.ase`. The recent colours go back further.

### Painting

- Quick shapes: hold a stroke still at its end and it becomes a line, arc, ellipse or
  rectangle that follows the pen until it lifts (Preferences, Canvas).
- Touch: one finger moves the view, two move, zoom and turn it, a tap with two undoes and
  with three redoes. Fingers do nothing while the pen is near.
- Alt and the right button change the brush size sideways and the hardness up and down, with
  the brush shown on the canvas.
- Pixel art mode (View): hard brushes of whole pixels, one pixel lines without corners, a
  pixel grid and nearest neighbour when transforming.

### Brushes

- Dynamics: size, opacity, flow, angle, roundness, scatter, hardness, hue, saturation,
  brightness, the mix with the background colour and flipping the tip can each follow pen
  pressure, tilt, tilt direction, pen rotation, speed, stroke direction, distance, dabs
  (fade), time, or chance per dab and per stroke. Every link has its own strength and a curve
  to bend, several on one setting work together. Brushes from before paint exactly as they did.
- New in the Paint part of a brush: a tip of single hairs that leaves streaks (the hardness
  says how many touch), noise, wet edges, flipped tips, and an airbrush that keeps painting
  while the pen rests.
- Averaging stabiliser next to the pulled string (tool settings): the brush follows the
  average of up to 200 pen points and catches up when the pen rests.
- The brush list has a search field, tags and favourites (right click on a brush), shows the
  stroke each brush really paints and marks a changed brush with a star behind its name.
  With favourites the pop-up palette shows those.
- Discard changes, Store as preset, New preset and Last brush (/ in the Krita set) are
  commands now and can have keys.
- Brush files: Export writes the brushes in the list with their tips and textures to a
  `.fudebrushes` file, Import reads it back.
- Krita presets (`.kpp`) and bundles (`.bundle`) can be imported: pixel and colour smudge
  brushes with their sensors, curves, tips, texture, masked brush, airbrush and tags.
  Presets of the other engines or with a blend mode are left out, and fude says how many.
- Photoshop brushes (`.abr`) bring more along: fade, tilt, rotation and wheel control,
  roundness and flow jitter, flips, noise, wet edges, build-up and bristle tips.
- Eight new brushes: Tilt Shader, Speed Ink, Fade Out Ink, Dry Bristles, Wet Wash, Spray Can,
  Foliage and Ribbon. They are added once behind the brushes you have. "Factory presets",
  which replaced the whole list, is now "Built-in presets" and only adds what is missing.

### Animation

- Animations and time lapses as MP4 video (H.264) with a frame rate, size and quality of
  your choice, written by Windows itself. See-through parts get a background colour. Windows
  N without the Media Feature Pack has no encoder, and fude says so.
- Several frames at once in the timeline: click one, Shift+click a range, Ctrl+click for
  more, or drag a box from an empty place. They move, copy (Ctrl+drag), take everything
  after them along (Shift+drag), reverse, change their hold, and can be cut, copied and
  pasted, also into another picture. Each is one undo step.
- Frames can have names and colour marks.
- Dragging along the ruler keeps up with the pointer in large pictures. It holds at most 64 MB
  of ready frames and lets go of them afterwards.
- Motion with keyframes: position, rotation, size and opacity of a layer, with curves in
  between. Only the numbers are stored, no pictures. The layer's mask, clipping and style go
  along. "Show motion" puts layers back to where they were painted, to paint on them.
- A camera with pan, zoom and rotation for the exported film. Its frame shows on the canvas.
- Animated masks: a layer mask can have its own drawing for every frame.
- Animation in 16 and 32 bit documents. Changing the depth takes the frames along.
- Light table: show any frames you pick, however far away. The colours of the onion skin and
  the light table can be chosen, or switched off.
- A sound track: a WAV, MP3, M4A, AAC, WMA or FLAC file with its waveform in the timeline.
  You hear it while playing and while dragging the playhead, and it goes into the MP4. The
  document remembers where the file is, it does not contain it.
- Sprite sheets for games: every drawing in one PNG, with a JSON file in the form Aseprite and
  TexturePacker write.
- Import animated GIF and PNG files, films and numbered pictures as an animated layer (File,
  Import animation). GIF files and films also open directly.

## 0.3.1 (24 December 2026)

- Guides, vanishing points and the symmetry centre stay on the picture when it is cropped,
  resized, turned or mirrored, and come back with undo. A guide set after a crop is kept
  when the crop is undone. After a quarter turn the horizon of the perspective guide stands
  upright and strokes snap to it that way.
- Guides and the symmetry centre are saved in the `.fude` file. Older files open as before,
  and 0.3.0 opens the new ones without them.
- Moving a guide, a vanishing point or the symmetry centre and switching tile mode now count
  as unsaved changes, so closing asks and the recovery copy has them.
- Less memory on NVIDIA cards: fude runs on Vulkan there. With nothing open it takes 103 MB
  instead of 167 MB, with a 2400 x 1500 PSD of 17 layers 420 MB instead of 488 MB (RTX 4080).
  Strokes show as quickly as before. Other cards stay with DirectX 12, and so does NVIDIA when
  Vulkan is missing or has no mailbox mode. `FUDE_BACKEND=dx12` switches back.
- A steep perspective in 32 bit could leave pixels without a value on its horizon, and fude
  could close when it converted them.

## 0.3.0 (23 December 2026)

### Painting and editing

- Polygonal lasso: press L again to switch between freehand and polygon. Alt in the freehand
  lasso draws straight lines, as in Photoshop.
- Quick mask (Q): paint the selection as a red film, Q again gives the selection back.
- Radial symmetry with 2 to 16 axes and a movable centre, also for the mirror modes.
- Import Photoshop brushes (File menu or the Brush panel): the brushes of an .abr file, old
  and new versions, become brush presets. Newer files bring their dynamics (size, angle,
  scatter, flow, opacity, colour), dual brush and texture with its pattern along.
- Opacity from pressure, separate from flow (Brush settings, "Pressure: opacity"): a light
  touch paints lighter and does not build up when you go over the same spot, and it never
  lightens what a firmer touch painted in the same stroke.
- Colour dynamics (Brush settings, "Colour: ..."): every dab gets its own colour, with hue,
  saturation and brightness jitter and a mix towards the background colour.
- Wet colour mixing: smudge brushes get a paint load. The brush colour mixes with the paint
  it drags along and runs out along the stroke, like a mixer brush. New preset "Wet Mix"
  (saved presets keep theirs; Factory presets brings it in).
- Drawing assistants (View, Guides and assistants): ruler, parallel lines, ellipse, concentric
  ellipses and curve. A stroke follows the assistant nearest to where it starts. Round
  handles shape them, the square moves them, a handle dropped off the picture removes
  one. They are saved in the .fude file with the perspective guide, and every change can
  be undone. "Strokes follow perspective and assistants" turns snapping off.
- Tile mode (View menu, W in the Krita keys) for seamless textures: the picture repeats on
  every side and strokes wrap over the edges, with every brush, dual brushes, smudging,
  the clone stamp and the healing brush too. Fill, magic wand and colour picker work in the
  repeated pictures as well. The magic wand has no key in the Krita set now, as in Krita.
- Second view (View menu): the picture twice side by side, each pane with its own zoom,
  rotation and position. The pane under the pointer takes the tools. No copy of the layers.
- Selection changes are undo steps: new, added, inverted and dropped selections, and
  strokes painted in quick mask, also after leaving it. Undoing a crop, another picture or
  canvas size, a turn or a free transform brings the selection back too.
- Clone stamp (S) and healing brush (J): Alt+click sets where to copy from, later strokes
  keep the same offset. The healing brush lets the copy take on the colour and light of the
  spot it covers, so a blemish disappears without a patch.
- Dodge, burn and sponge (O, again for the next one, Alt swaps dodge and burn): lighten or
  darken the shadows, midtones or highlights with an exposure of 1 to 100 %, or take colour
  away or add it at the same brightness. The number keys set the exposure.
- Dual brush (Brush settings, "Dual brush"): a second tip with its own size, spacing and
  scatter runs along the same line, and the brush paints only where both agree. New preset
  "Dry Paint".
- Brush textures cut in with one of nine modes, from Multiply to Height, and can be
  inverted. Height lets only the peaks take paint until you press harder.
- Select by colour range (Select menu): click one or more colours in the picture and set the
  tolerance, or take the shadows, midtones or highlights, with a preview.
- Content-aware fill (Shift+F5, Edit menu): fills the selection with matching pieces of what
  is around it, or patches it from a place you drag the outline to. Classic patch matching
  in the background, with progress and Cancel.
- Colour balance (Ctrl+B) and photo filter, on the layer or as adjustment layers, with the
  brightness kept if you like.
- Histogram panel: brightness, colours or one channel of the picture or the selection.

### Animation

- Frame by frame animation with a timeline (F9, closed by default). New frame (F7) turns the
  active layer into an animated one; every other layer stays as it is. Duplicate (F8), delete
  (Shift+F7), hold longer or shorter (F5, Ctrl+F5), move by dragging or with
  Ctrl+Shift+Left / Right, frame rate, range, and K to play, in a loop or once. Left and
  Right step through the frames, Shift jumps between drawings. Every step can be undone.
  Only the frame shown is a picture in memory, the others wait packed. A picture without
  animation pays nothing.
- Onion skin (Shift+F9, or the circles beside a layer in the timeline): the drawings before
  and after shine through below the layer, each side with its own number and tint, fainter
  the further away they are. On or off per layer. Export, colour picker and fill see only
  the picture itself.
- Export animation (File, Export, Animation): GIF, animated PNG or a folder of PNG files, at
  any size up to 100 %. Only one frame is in memory at a time. PNG files carry the document's
  colour profile, a GIF is turned into sRGB. Fude files keep the whole timeline; files from
  before open as they did.
- Time lapse (File, Time lapse, off by default): writes down the strokes and steps instead of
  pictures of the screen, about 10 KB for a long stroke, and stops at 64 MB. The export
  paints everything again, squeezed into the length you choose, as GIF, animated PNG or
  PNG sequence. Undo and redo are part of the film, and so are fill, file and shape layers.
  Fude files keep the recording.

### Layers

- All 27 of Photoshop's blend modes: hue, saturation, colour and luminosity, linear burn,
  linear light, vivid light, pin light, hard mix, divide, darker and lighter colour, and
  dissolve join the others. The menu follows Photoshop's order and groups, and PSD files
  keep every mode in both directions.
- Shortcuts for the blend modes: Shift+Alt with Photoshop's letters (M is multiply, S is
  screen), Shift+Plus and Shift+Minus for the next and previous one. The Krita set steps with
  Shift+Alt+Plus and Minus, as Krita does. Every mode is in the command palette too.
- Layer styles (Layer, Layer style, or double click a layer beside its name): stroke, drop
  shadow, outer and inner glow, inner shadow and colour overlay. They follow the paint while
  you draw, the pixels stay as they are, and they can be hidden, copied to another layer,
  cleared or turned into pixels. Photoshop files keep them in both directions; bevel, satin
  and gradient or pattern effects are named when a file is opened. Only layers with a style
  take memory for it, and only as much as their paint and the effect cover.
- Fill layers (Layer menu and the half circle in the Layers panel): a colour, a gradient
  (linear, radial, angle, reflected, diamond, up to 16 stops with opacity) or a repeating
  pattern, with ten built in patterns, a picture file, or a pattern defined from the selection
  (Edit, Define pattern). Double click changes the settings, painting on one
  paints its mask, and they can be rasterized. They are worked out while drawing: a colour
  takes 4 bytes, a gradient 1 KB, a pattern one tile, whatever the size of the picture. Colour
  and gradient fills stay fill layers in Photoshop files, in both directions, as long as they
  have no mask.
- File layers (File, Place image as file layer): a layer that shows a picture file and
  follows it. When another program saves the file, the layer changes by itself; Windows
  reports the change, nothing is polled. Scaling, turning, perspective and warp always start
  from the file, so a layer made small and big again is as sharp as before, and nothing is cut
  off outside the canvas. Double click opens the file in its own program. The document keeps
  the last picture, finds a file that moved along with it, and says when one is missing.
- Shape layers: lines, rectangles, ellipses and free paths with a line and a fill that stay
  editable. The shape tool makes them with "Shape layer" ticked; the new path tool (P) draws
  them point by point and changes them later: drag points, handles and whole paths (Shift),
  click an edge to add a point, Delete removes one, Alt+click switches between corner and
  curve, a click on the end of an open path goes on drawing. Width, colours, pointed or round
  corners and holes are in the options bar. Free transform, picture size and flips move the
  points, so edges stay sharp. A layer holds pixels only as large as its shape.
  Dragging a point draws only the strips that change, so large shapes follow the pen.
- Free transform averages more pixels when it makes something much smaller, so fine detail
  no longer flickers. Undoing an image size change after idle layers were shrunk in memory
  puts every layer back where it was.

### Files

- OpenRaster (.ora) opens and exports: layers, groups, all blend modes, opacity and
  visibility, so pictures move between fude, Krita, MyPaint and GIMP. Masks and clipping
  are baked into the layer's pixels on export, and so are layer styles and fill layers.
  Adjustment layers have no place in the format: they are left out, and fude says so.
- Krita files (.kra) open with their layers, groups, blend modes, opacity and transparency
  masks, 8 and 16 bit. Filter, fill and vector layers are named in the status line as
  left out.
- TIFF opens and exports. Export is lossless and keeps transparency; opening reads 1 to 32
  bit pictures in RGB, grey, palette and CMYK, and TIFF pictures can be reference images.
- WebP opens (lossy and lossless) and exports without loss, with transparency. Of an animated
  file the first frame opens, and the status line says so.
- PSD files keep adjustment layers and layer masks in both directions: levels, curves, hue /
  saturation, brightness / contrast, invert, posterize, gradient map, black and white, colour
  balance and photo filter. Threshold and colorize open as gradient maps. What fude does
  not have is named in the status line. Written by Adobe's format description and not yet
  tried in Photoshop itself.
- The `.fude` format is now version 5, or 6 for pictures with more than 8 bits. Older files open as before; files saved by this
  version do not open in 0.2.
- Colour profiles: PNG, JPEG, WebP, PSD, OpenRaster, Krita and .fude files keep their ICC
  profile. A document can be sRGB (the default), Display P3, compatible with Adobe RGB, or
  use any installed RGB profile or one from a file, chosen in the New dialog. Edit, Assign
  colour profile keeps the numbers, Convert to colour profile keeps the look; both are undo
  steps. Converting reaches layer styles, fill layers and shapes too, and file layers are
  read from their file again. Placed and pasted pictures are converted, and every export
  says which colours it holds.
- The canvas, its small pictures and the colour swatches are shown through the monitor's
  own profile from Windows, per monitor, also after the window moved or the profile
  changed. On a monitor set to sRGB nothing is converted. View, Monitor colours turns it
  off.
- Soft proof: View, Soft proof, Proof colours (Ctrl+Y) shows the picture as a printer would
  print it, Gamut warning (Ctrl+Shift+Y) turns colours grey that it cannot reach. Proof setup
  picks an installed CMYK or printer profile or one from a file, the intent, and whether
  the paper's white shows. Redo is Ctrl+Shift+Z only now, as in Photoshop and Krita.
- 16 bit and 32 bit float per channel, chosen in the New dialog (which says how much video
  memory a layer takes) or with Image, Bit depth as one undo step. New pictures stay at 8 bit,
  which costs nothing extra. Brushes, gradients, filters, corrections, blend modes and layer
  styles work at the depth of the picture, and 32 bit keeps colours brighter than white
  (corrections and blend modes other than Normal cut them off at white). PNG opens and
  exports with 16 bits, linked files too, PSD with 16 and 32, .fude keeps every bit. TIFF,
  OpenRaster and Krita files open in 8 bit, and JPEG, WebP, TIFF and OpenRaster exports are
  8 bit. Text, shapes, patterns, masks and time lapses are 8 bit too (recording says so), and
  animation only works in 8 bit documents. Fude files from before open as they did.
- CMYK: File, Export, For print (CMYK) writes the flat picture as TIFF or PSD in the inks of
  a printer profile, which is stored in the file. CMYK files in both formats open through
  their own profile and become sRGB; PSD files keep their layers. The document stays RGB.

### Interface

- Shorter menus: File has an Export submenu, Image has Adjustments and Filters, View has
  Symmetry, Guides and assistants, Panels (workspaces, tool windows, dock, timeline) and
  Theme, and fits a window 700 pixels high. Mirror and radial symmetry share one
  Symmetry menu in the brush options, so the options fit a window 1100 pixels wide.
- A long message in the status bar is cut to the room it has instead of running under the
  zoom and the picture size.
- The tool bar takes two or three columns when the window is too short for all tools in
  one, so the colours under it stay in sight at 1100 x 700, also at 150 %.

### Fixed

- Damaged and cut off files (.fude, PSD, OpenRaster, Krita, TIFF, WebP, PNG, brushes,
  palettes, colour profiles) are refused with a message. A size that cannot be true no
  longer makes fude ask for gigabytes of memory. A damaged time lapse plays without the
  steps that are broken.
- Opening a picture smaller than 16 x 16 pixels, or a document with a side over 16384
  pixels, closed the program. Small ones open now, too large ones are refused.
- .fude files with layers over 512 MB (about 11600 x 11600 pixels) open again.
- A window in the background no longer wakes up for every mouse move on the screen.
- Fully quiet when idle: the tablet driver's Wintab, which wakes the app every second while
  it is loaded, now loads only when the pen first shows up (hovering is enough). The
  first stroke may still come from Windows Ink, Wintab takes over between strokes. With
  Windows Ink switched off in the driver, Wintab loads at start or after the first click
  on the canvas, as needed.
- A smudge that started over the right or bottom edge of the picture could leave thin
  see-through stripes there.
- Redoing Flatten image, Merge visible and Ungroup and then undoing again puts the layers
  back in their old order, however often you go back and forth.
- A new picture no longer starts with the ruler guides, the perspective guide and the
  symmetry centre of the one before.
- Applying a mask to a layer without one, moving a layer that has no pixels, and filling
  outside the selection say why nothing happens.
- An export that finished while the document was still being saved allowed a second save to
  write to the same file at the same time. A save that ended after another picture was
  opened no longer counts for that one.

## 0.2.0 (17 December 2026)

A new, calmer interface, adjustment layers, a full set of shortcuts and a few tools that
painters miss first when they come from Krita or Photoshop.

### Interface

- New look in the style of an IDE: one accent colour, 1 px lines, crisp line icons that sit
  on whole pixels at every interface size.
- Dark and light theme. The theme follows Windows until you pick one.
- Own title bar with the menus, the command search and the window buttons. Resizing,
  snapping, snap layouts and the Windows 11 shadow stay as they were.
- Panels sit in a dock with tab groups. Tabs can be dragged to another group, groups fold,
  and the layout is kept. Ctrl+Shift+D hides the dock, Tab hides everything.
- Workspaces: "Painting", "Editing" and your own, plus a focus mode with only the picture (F11).
- Command palette (Ctrl+Shift+P or Ctrl+F) finds every command, tool, filter and menu entry.
- Status bar with canvas size, colour space, memory, rotation and zoom.
- New start screen, every dialog in one layout, tooltips that show the current shortcut.
- Interface size from 100 to 200 %, by default the size Windows uses.
- Keyboard: Alt or F10 opens the menus, Alt plus a letter opens one directly, F6 moves
  between canvas, menus, tools, tool options and the dock.

### Painting and editing

- Adjustment layers: levels, curves, hue and saturation, brightness and contrast, invert,
  posterize, gradient map and black and white. They change nothing for good, can be clipped
  to the layer below and have their own mask.
- Fill that closes gaps in line art up to 32 px.
- Lasso fill (Shift+L): fills what you draw around.
- Pulled string stabiliser: the brush only follows once the pen is a set distance away.
- Reference image panel; a click on the picture picks its colour.
- Liquify (Ctrl+Shift+X): push, twirl, pinch, bloat and reconstruct, drawn straight on the
  canvas; the layer stays untouched until you apply.

### Shortcuts

- Every command (more than 130) can be bound to a key, and all of them are in the command palette.
- Two sets in Preferences: Photoshop (default) and Krita. [docs/SHORTCUTS.md](docs/SHORTCUTS.md)
  lists every command next to Photoshop and Krita.
- Changed defaults to match Photoshop: Ctrl+] and Ctrl+[ move the layer up and down, the
  view rotates with Alt+Left and Alt+Right, merge visible is Ctrl+Shift+E, export PNG is
  Ctrl+Alt+Shift+W, F1 opens help.

### Files

- PSD files with ZIP compressed layers open.
- The `.fude` format is now version 4 and keeps adjustment layers. Older files open as
  before; files saved by 0.2 do not open in 0.1.

### Fixes

- Shift+[ and Shift+] changed nothing on US keyboards.
- AltGr+8 and AltGr+9 ([ and ]) did nothing on German keyboards.
- Menus taller than the window were cut off; they scroll now.
- Check marks in menus showed as empty boxes.

### Numbers

Windows 11, RTX 4080, release build: window on screen after 30 ms, 172 MB private bytes on
the start screen (0.1: 164 MB), 0 % CPU while idle, 0.8 ms from input to finished frame
(median), 12 MB exe. The extra memory at start comes with the new interface and sits in the
graphics driver, not in fude's own heap.

## 0.1.0 (9 December 2026)

First public version.
