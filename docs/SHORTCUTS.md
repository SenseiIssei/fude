# Keyboard shortcuts

Every command listed here can be given keys under Preferences, Shortcuts, and is in the
command palette (Ctrl+Shift+P, also Ctrl+F or, in the Krita set, Ctrl+Enter). A few switches
are only in the menus and panels, for example the snapping options, the choice between a
layer's mask and its pixels, and deleting a time lapse. fude comes with two sets of keys:

- **Photoshop** (the default): Photoshop's key for each command; where Photoshop has none,
  Krita's; where neither has one, fude's own.
- **Krita**: Krita's key for each command; where Krita has none, the Photoshop set's key,
  as long as it does not clash.

Switching the set drops keys you changed yourself. No key does two things in either set,
and the self test checks that.

Where the columns differ from the original programs, the reason is a clash with a more
common command:

- Mirror view is F in the Photoshop set. Photoshop's F cycles screen modes; fude's focus mode
  is on F11. Krita's M for mirroring is the rectangle select in Photoshop.
- Rotate view is Alt+Left / Alt+Right in the Photoshop set, because Ctrl+[ and Ctrl+] move
  layers in Photoshop. The Krita set rotates with 4 and 6, and Ctrl+[ / Ctrl+], as Krita does.
- The polygon and magnetic lasso have no keys of their own: L while the lasso is active goes
  through freehand, polygon and magnetic, in both sets, close to Photoshop's Shift+L cycling (Shift+L is the
  lasso fill in fude). Alt while drawing with the freehand lasso gives straight lines, as in
  Photoshop.
- The Krita set has no keys for opacity by digits (Krita uses 1, 2, 4, 5, 6 for the view).
  Clone stamp, healing brush, dodge and burn, magic wand, path and text have none either:
  Krita has none for them, or uses the key for something else (J is the ellipse select, O
  raises the opacity, W is the tile mode, P the eyedropper, T moves).

## Keys fude keeps

| Key | What it does |
|---|---|
| Wheel | Zoom toward the pointer |
| Space + drag, middle mouse | Pan |
| Ctrl+Space + drag | Zoom |
| Shift+Space + drag, R + drag | Rotate view |
| Alt + click | Pick a colour; with the clone stamp and healing brush, set the source |
| Shift / Alt with a selection tool | Add to / take away from the selection |
| Ctrl+Alt + drag | Brush size |
| Shift + click | Straight line from the last stroke |
| Right click | Pop-up palette |
| Alt+right drag | Brush size to the sides, hardness up and down |
| Hold a stroke still at its end | Straightens it into a line, arc, ellipse or rectangle |
| One finger | Move the view |
| Two fingers | Move, zoom and turn the view; a tap undoes |
| Tap with three fingers | Redo |
| Ctrl + click on a layer | Select its pixels |
| Enter / Esc | Apply / cancel |
| Alt, F10 | Menu bar; Alt+letter opens a menu |
| F6 | Next area (menus, tools, dock, canvas) |

On a German keyboard the brush keys work with AltGr+8 and AltGr+9 for [ and ].

## Commands

The columns Photoshop and Krita are the programs' own default keys on Windows.
"-" means no default key.


### File

| Command | Photoshop | Krita | fude, Photoshop set | fude, Krita set |
|---|---|---|---|---|
| New | Ctrl+N | Ctrl+N | Ctrl+N | Ctrl+N |
| Open | Ctrl+O | Ctrl+O | Ctrl+O | Ctrl+O |
| Save | Ctrl+S | Ctrl+S | Ctrl+S | Ctrl+S |
| Save as | Ctrl+Shift+S | Ctrl+Shift+S | Ctrl+Shift+S | Ctrl+Shift+S |
| Place image as layer | - | - | - | - |
| Place SVG as shapes | - | - | - | - |
| Export SVG (shapes) | - | - | - | - |
| Import brushes | - | - | - | - |
| Export the brushes in the list | - | - | - | - |
| Export PNG | Ctrl+Alt+Shift+W (Export As) | - | Ctrl+Alt+Shift+W | Ctrl+Alt+Shift+W |
| Export JPEG | Ctrl+Alt+Shift+S (Save for Web) | - | Ctrl+Alt+Shift+S | Ctrl+Alt+Shift+S |
| Export Photoshop PSD | Ctrl+S (PSD is its own format) | - | - | - |
| Export OpenRaster ORA | - | - | - | - |
| Export TIFF | - | - | - | - |
| Export WebP | - | - | - | - |
| Export for print (CMYK) | - | - | - | - |
| Export animation | - | - | - | - |
| Import animation | - | - | - | - |
| Start or stop recording the time lapse | - | - | - | - |
| Export time lapse | - | - | - | - |
| Close | Ctrl+W | Ctrl+W | Ctrl+W | Ctrl+W |
| Preferences | Ctrl+K | - | Ctrl+K | Ctrl+K |
| Quit | Ctrl+Q | Ctrl+Q | Ctrl+Q | Ctrl+Q |

### Edit

| Command | Photoshop | Krita | fude, Photoshop set | fude, Krita set |
|---|---|---|---|---|
| Undo | Ctrl+Z | Ctrl+Z | Ctrl+Z | Ctrl+Z |
| Redo | Ctrl+Shift+Z | Ctrl+Shift+Z | Ctrl+Shift+Z | Ctrl+Shift+Z |
| Cut | Ctrl+X | Ctrl+X | Ctrl+X | Ctrl+X |
| Copy | Ctrl+C | Ctrl+C | Ctrl+C | Ctrl+C |
| Copy merged | Ctrl+Shift+C | Ctrl+Shift+C | Ctrl+Shift+C | Ctrl+Shift+C |
| Paste | Ctrl+V | Ctrl+V | Ctrl+V | Ctrl+V |
| Free transform | Ctrl+T | Ctrl+T | Ctrl+T | Ctrl+T |
| Clear | Delete, Backspace | Delete | Delete, Backspace | Delete |
| Transform again | Ctrl+Shift+T | - | Ctrl+Shift+T | Ctrl+Shift+T |
| Transform again on a copy | Ctrl+Alt+Shift+T | - | Ctrl+Alt+Shift+T | Ctrl+Alt+Shift+T |
| Perspective transform | - | - | - | - |
| Warp transform | - | - | - | - |
| Mesh transform | - | - | - | - |
| Cage transform | - | - | - | - |
| Puppet transform | - | - | - | - |
| Fill with foreground colour | Alt+Delete, Alt+Backspace | Shift+Backspace | Alt+Delete, Alt+Backspace | Shift+Backspace |
| Content-aware fill | Shift+F5 | - | Shift+F5 | Shift+F5 |
| Fill with background colour | Ctrl+Delete, Ctrl+Backspace | Backspace | Ctrl+Delete, Ctrl+Backspace | Backspace |
| Define pattern | - | - | - | - |
| Assign colour profile | - | - | - | - |
| Convert to colour profile | - | - | - | - |

### Layer

| Command | Photoshop | Krita | fude, Photoshop set | fude, Krita set |
|---|---|---|---|---|
| New layer | Ctrl+Shift+N | Insert | Ctrl+Shift+N | Insert |
| New adjustment layer: Levels | - | - | - | - |
| New adjustment layer: Curves | - | - | - | - |
| New adjustment layer: Hue / Saturation | - | - | - | - |
| New adjustment layer: Brightness / Contrast | - | - | - | - |
| New adjustment layer: Invert | - | - | - | - |
| New adjustment layer: Posterize | - | - | - | - |
| New adjustment layer: Gradient map | - | - | - | - |
| New adjustment layer: Black and white | - | - | - | - |
| New adjustment layer: Colour balance | - | - | - | - |
| New adjustment layer: Photo filter | - | - | - | - |
| New adjustment layer: Threshold | - | - | - | - |
| New adjustment layer: Exposure | - | - | - | - |
| New adjustment layer: Vibrance | - | - | - | - |
| New adjustment layer: Channel mixer | - | - | - | - |
| New adjustment layer: Selective colour | - | - | - | - |
| New adjustment layer: Colour lookup | - | - | - | - |
| New adjustment layer: Gaussian blur | - | - | - | - |
| New adjustment layer: Unsharp mask | - | - | - | - |
| New adjustment layer: High pass | - | - | - | - |
| Adjustment layer settings | double-click the layer | double-click the layer | - | - |
| New fill layer: Colour | - | - | - | - |
| New fill layer: Gradient | - | - | - | - |
| New fill layer: Pattern | - | - | - | - |
| Fill layer settings | double-click the layer | double-click the layer | - | - |
| Place image as file layer | - | - | - | - |
| File layer: open the file | double-click the layer | double-click the layer | - | - |
| File layer: load again | - | - | - | - |
| File layer: choose another file | - | - | - | - |
| Rasterize layer | - | - | - | - |
| Path to selection | Ctrl+Enter | - | Ctrl+Enter | - |
| Selection to path | - | - | - | - |
| Draw along path with brush | - | - | - | - |
| Fill path | - | - | - | - |
| Round corners of a shape | - | - | - | - |
| Unite shapes | - | - | - | - |
| Subtract shapes | - | - | - | - |
| Intersect shapes | - | - | - | - |
| Exclude overlapping shapes | - | - | - | - |
| Text or lines to shapes | - | - | - | - |
| Path point: corner or curve | - | - | - | - |
| Delete path point | - | - | - | - |
| Speech balloon: Oval | - | - | - | - |
| Speech balloon: Rounded box | - | - | - | - |
| Speech balloon: Box | - | - | - | - |
| Speech balloon: Thought | - | - | - | - |
| Speech balloon: Shout | - | - | - | - |
| Focus lines | - | - | - | - |
| Speed lines | - | - | - | - |
| Settings of focus or speed lines | - | - | - | - |
| New fill layer: Screentone | - | - | - | - |
| Panel grid | - | - | - | - |
| Layer style | double-click the layer | - | - | - |
| Copy layer style | - | - | - | - |
| Paste layer style | - | - | - | - |
| Clear layer style | - | - | - | - |
| Show or hide layer style | - | - | - | - |
| Rasterize layer style | - | - | - | - |
| Duplicate layer | Ctrl+J | Ctrl+J | Ctrl+J | Ctrl+J |
| Delete layer | - | Shift+Delete | Shift+Delete | Shift+Delete |
| Merge down | Ctrl+E | Ctrl+E | Ctrl+E | Ctrl+E |
| Merge visible | Ctrl+Shift+E | - | Ctrl+Shift+E | - |
| Flatten image | - | Ctrl+Shift+E | - | Ctrl+Shift+E |
| Group | Ctrl+G | Ctrl+G (quick group) | Ctrl+G | Ctrl+G |
| Ungroup | Ctrl+Shift+G | Ctrl+Alt+G (quick ungroup) | Ctrl+Shift+G | Ctrl+Alt+G |
| Clipping mask | Ctrl+Alt+G | Ctrl+Shift+G (quick clipping group) | Ctrl+Alt+G | Ctrl+Shift+G |
| Move layer up | Ctrl+] | Ctrl+PageUp | Ctrl+] | Ctrl+PageUp |
| Move layer down | Ctrl+[ | Ctrl+PageDown | Ctrl+[ | Ctrl+PageDown |
| Select all layers | Ctrl+Alt+A | - | Ctrl+Alt+A | Ctrl+Alt+A |
| Align left edges | - | - | - | - |
| Align horizontal centres | - | - | - | - |
| Align right edges | - | - | - | - |
| Align top edges | - | - | - | - |
| Align vertical centres | - | - | - | - |
| Align bottom edges | - | - | - | - |
| Distribute layers horizontally | - | - | - | - |
| Distribute layers vertically | - | - | - | - |
| Link layers | - | - | - | - |
| Unlink layers | - | - | - | - |
| Lock or unlock the pixels of a layer | - | - | - | - |
| Lock or unlock the position of a layer | - | - | - | - |
| Lock or unlock a layer | Ctrl+/ | - | Ctrl+/ | Ctrl+/ |
| Stamp visible into a new layer | Ctrl+Alt+Shift+E | - | Ctrl+Alt+Shift+E | Ctrl+Alt+Shift+E |
| Stamp this layer and all below into a new layer | - | - | - | - |
| New layer comp | - | - | - | - |
| Show the next layer comp | - | - | - | - |
| Convert layers to an object | - | - | - | - |
| Object: edit contents | - | - | - | - |
| Object: keep the changes and close | - | - | - | - |
| Object: close without the changes | - | - | - | - |
| Object: replace contents | - | - | - | - |
| Object: export contents | - | - | - | - |
| Object: separate from its copies | - | - | - | - |
| Place image or document as object | - | - | - | - |
| Select layer above | Alt+] | PageUp | Alt+] | PageUp |
| Select layer below | Alt+[ | PageDown | Alt+[ | PageDown |
| Flip layer horizontally | - | - | - | - |
| Flip layer vertically | - | - | - | - |
| Add layer mask | - | - | - | - |
| Delete layer mask | - | - | - | - |
| Apply layer mask | - | - | - | - |
| Invert layer mask | - | - | - | - |

### Blend mode

The blend mode of the active layer.

| Command | Photoshop | Krita | fude, Photoshop set | fude, Krita set |
|---|---|---|---|---|
| Next blend mode | Shift+Plus | Alt+Shift+Plus | Shift+Plus, Shift+= | Alt+Shift+Plus, Alt+Shift+= |
| Previous blend mode | Shift+- | Alt+Shift+- | Shift+- | Alt+Shift+- |
| Normal | Alt+Shift+N | Alt+Shift+N | Alt+Shift+N | Alt+Shift+N |
| Dissolve | Alt+Shift+I | Alt+Shift+I | Alt+Shift+I | Alt+Shift+I |
| Darken | Alt+Shift+K | Alt+Shift+K | Alt+Shift+K | Alt+Shift+K |
| Multiply | Alt+Shift+M | Alt+Shift+M | Alt+Shift+M | Alt+Shift+M |
| Color Burn | Alt+Shift+B | Alt+Shift+B | Alt+Shift+B | Alt+Shift+B |
| Gamma Dark | - | - | - | - |
| Linear Burn | Alt+Shift+A | Alt+Shift+A | Alt+Shift+A | Alt+Shift+A |
| Darker Color | - | - | - | - |
| Lighten | Alt+Shift+G | Alt+Shift+G | Alt+Shift+G | Alt+Shift+G |
| Screen | Alt+Shift+S | Alt+Shift+S | Alt+Shift+S | Alt+Shift+S |
| Color Dodge | Alt+Shift+D | Alt+Shift+D | Alt+Shift+D | Alt+Shift+D |
| Easy Dodge | - | - | - | - |
| Add (Linear Dodge) | Alt+Shift+W | Alt+Shift+W | Alt+Shift+W | Alt+Shift+W |
| Lighter Color | - | - | - | - |
| Overlay | Alt+Shift+O | Alt+Shift+O | Alt+Shift+O | Alt+Shift+O |
| Soft Light | Alt+Shift+F | Alt+Shift+F | Alt+Shift+F | Alt+Shift+F |
| Hard Light | Alt+Shift+H | Alt+Shift+H | Alt+Shift+H | Alt+Shift+H |
| Vivid Light | Alt+Shift+V | Alt+Shift+V | Alt+Shift+V | Alt+Shift+V |
| Linear Light | Alt+Shift+J | Alt+Shift+J | Alt+Shift+J | Alt+Shift+J |
| Pin Light | Alt+Shift+Z | Alt+Shift+Z | Alt+Shift+Z | Alt+Shift+Z |
| Hard Mix | Alt+Shift+L | Alt+Shift+L | Alt+Shift+L | Alt+Shift+L |
| Grain Merge | - | - | - | - |
| Difference | Alt+Shift+E | Alt+Shift+E | Alt+Shift+E | Alt+Shift+E |
| Exclusion | Alt+Shift+X | Alt+Shift+X | Alt+Shift+X | Alt+Shift+X |
| Subtract | - | - | - | - |
| Divide | - | - | - | - |
| Grain Extract | - | - | - | - |
| Hue | Alt+Shift+U | Alt+Shift+U | Alt+Shift+U | Alt+Shift+U |
| Saturation | Alt+Shift+T | Alt+Shift+T | Alt+Shift+T | Alt+Shift+T |
| Color | Alt+Shift+C | Alt+Shift+C | Alt+Shift+C | Alt+Shift+C |
| Luminosity | Alt+Shift+Y | Alt+Shift+Y | Alt+Shift+Y | Alt+Shift+Y |

### Image

| Command | Photoshop | Krita | fude, Photoshop set | fude, Krita set |
|---|---|---|---|---|
| Image size | Ctrl+Alt+I | Ctrl+Alt+I | Ctrl+Alt+I | Ctrl+Alt+I |
| Canvas size | Ctrl+Alt+C | Ctrl+Alt+C | Ctrl+Alt+C | Ctrl+Alt+C |
| Crop to selection | - | - | - | - |
| Crop to content | - | - | - | - |
| Content-aware scale | Ctrl+Alt+Shift+C | - | Ctrl+Alt+Shift+C | Ctrl+Alt+Shift+C |
| Rotate image 90° clockwise | - | - | - | - |
| Rotate image 90° counter-clockwise | - | - | - | - |
| Rotate image 180° | - | - | - | - |
| Flip image horizontally | - | - | - | - |
| Flip image vertically | - | - | - | - |
| Convert to 8 bit | - | - | - | - |
| Convert to 16 bit | - | - | - | - |
| Convert to 32 bit float | - | - | - | - |
| Levels | Ctrl+L | Ctrl+L | Ctrl+L | Ctrl+L |
| Colour balance | Ctrl+B | Ctrl+B | Ctrl+B | Ctrl+B |
| Photo filter | - | - | - | - |
| Auto tone | Ctrl+Shift+L | - | Ctrl+Shift+L | Ctrl+Shift+L |
| Auto contrast | Ctrl+Alt+Shift+L | - | Ctrl+Alt+Shift+L | Ctrl+Alt+Shift+L |
| Auto colour | Ctrl+Shift+B | - | Ctrl+Shift+B | Ctrl+Shift+B |
| Black and white mix | Ctrl+Alt+Shift+B | - | Ctrl+Alt+Shift+B | Ctrl+Alt+Shift+B |
| Threshold | - | - | - | - |
| Exposure | - | - | - | - |
| Vibrance | - | - | - | - |
| Channel mixer | - | - | - | - |
| Selective colour | - | - | - | - |
| Colour lookup | - | - | - | - |
| Curves | Ctrl+M | Ctrl+M | Ctrl+M | Ctrl+M |
| Hue / saturation | Ctrl+U | Ctrl+U (HSV adjustment) | Ctrl+U | Ctrl+U |
| Brightness / contrast | - | - | - | - |
| Posterize | - | - | - | - |
| Invert | Ctrl+I | Ctrl+I | Ctrl+I | Ctrl+I |
| Desaturate | Ctrl+Shift+U | Ctrl+Shift+U | Ctrl+Shift+U | Ctrl+Shift+U |
| Gradient map | - | - | - | - |
| Liquify | Ctrl+Shift+X | - (a mode of the transform tool) | Ctrl+Shift+X | Ctrl+Shift+X |

### Filter

| Command | Photoshop | Krita | fude, Photoshop set | fude, Krita set |
|---|---|---|---|---|
| Last filter again | Ctrl+Alt+F | Ctrl+F | Ctrl+Alt+F | Ctrl+F |
| Fade the last filter | Ctrl+Shift+F | - | Ctrl+Shift+F | - |
| Gaussian blur | - | - | - | - |
| Motion blur | - | - | - | - |
| Spin blur | - | - | - | - |
| Zoom blur | - | - | - | - |
| Lens blur | - | - | - | - |
| Surface blur | - | - | - | - |
| Sharpen | - | - | - | - |
| Unsharp mask | - | - | - | - |
| High pass | - | - | - | - |
| Median | - | - | - | - |
| Dust and scratches | - | - | - | - |
| Reduce noise | - | - | - | - |
| Add noise | - | - | - | - |
| Find edges | - | - | - | - |
| Emboss | - | - | - | - |
| Oil paint | - | - | - | - |
| Halftone | - | - | - | - |
| Pixelate | - | - | - | - |
| Glow | - | - | - | - |
| Vignette | - | - | - | - |
| Clouds | - | - | - | - |
| Lens correction | - | - | - | - |
| Colour fringes | - | - | - | - |
| Waves | - | - | - | - |
| Twirl | - | - | - | - |
| Sphere | - | - | - | - |
| Polar coordinates | - | - | - | - |
| Displace | - | - | - | - |
| Offset | - | - | - | - |
| White to transparent | - | - | - | - |
| Shadows / Highlights | - | - | - | - |

### Select

| Command | Photoshop | Krita | fude, Photoshop set | fude, Krita set |
|---|---|---|---|---|
| Select all | Ctrl+A | Ctrl+A | Ctrl+A | Ctrl+A |
| Deselect | Ctrl+D | Ctrl+Shift+A | Ctrl+D | Ctrl+Shift+A |
| Invert selection | Ctrl+Shift+I | Ctrl+Shift+I | Ctrl+Shift+I | Ctrl+Shift+I |
| Quick mask | Q | - | Q | Q |
| Layer pixels | Ctrl+click on the thumbnail | - | - | - |
| Colour range | - | - | - | - |
| Grow selection | - | - | - | - |
| Shrink selection | - | - | - | - |
| Feather selection | Shift+F6 | Shift+F6 | Shift+F6 | Shift+F6 |
| Smooth selection | - | - | - | - |
| Selection border | - | - | - | - |
| Refine edge | Ctrl+Alt+R | - | Ctrl+Alt+R | Ctrl+Alt+R |
| Grow selection by colour | - | - | - | - |
| Similar colours | - | - | - | - |
| Transform selection | - | - | - | - |
| Selection from layer mask | Ctrl+click on the mask | - | - | - |
| Saved selections | - | - | - | - |

### View

| Command | Photoshop | Krita | fude, Photoshop set | fude, Krita set |
|---|---|---|---|---|
| Fit to window | Ctrl+0 | 2 | Ctrl+0 | 2 |
| Actual pixels | Ctrl+1 | 1, Ctrl+0 | Ctrl+1 | 1, Ctrl+0 |
| Zoom in | Ctrl++, Ctrl+= | Ctrl+=, Ctrl++ | Ctrl+Plus, Ctrl+= | Ctrl+Plus, Ctrl+= |
| Zoom out | Ctrl+- | Ctrl+- | Ctrl+- | Ctrl+- |
| Rotate view left | - | 4, Ctrl+[ | Alt+Left | 4, Ctrl+[ |
| Rotate view right | - | 6, Ctrl+] | Alt+Right | 6, Ctrl+] |
| Reset rotation | Esc in the Rotate View tool | 5 | Shift+R | 5 |
| Mirror view | - | M | F | M |
| Hide all panels | Tab | Tab (canvas only) | Tab | Tab |
| Focus mode | F (screen modes) | Ctrl+Shift+F | F11 | Ctrl+Shift+F, F11 |
| Command palette | Ctrl+F (Search) | Ctrl+Enter (search actions) | Ctrl+Shift+P, Ctrl+F | Ctrl+Enter, Ctrl+Shift+P |
| Show or hide the dock | - | - | Ctrl+Shift+D | Ctrl+Shift+D |
| Show grid | Ctrl+' | Ctrl+Shift+' | Ctrl+' | Ctrl+Shift+' |
| Show guides | Ctrl+; | - | Ctrl+; | Ctrl+; |
| Proof setup | - | - | - | - |
| Proof colours | Ctrl+Y | Ctrl+Y | Ctrl+Y | Ctrl+Y |
| Gamut warning | Ctrl+Shift+Y | Ctrl+Shift+Y | Ctrl+Shift+Y | Ctrl+Shift+Y |
| Monitor colours | - | - | - | - |
| Show rulers | Ctrl+R | - | Ctrl+R | - |
| Clear guides | - | - | - | - |
| Navigator | - | - | - | - |
| Second view | - | - | - | - |
| Pixel grid | - | - | - | - |
| Reference image | - | - | - | - |
| Perspective guide off | - | - | - | - |
| Perspective guide, one point | - | - | - | - |
| Perspective guide, two point | - | - | - | - |
| Perspective guide, three point | - | - | - | - |
| Assistant: ruler | - | - | - | - |
| Assistant: parallel lines | - | - | - | - |
| Assistant: ellipse | - | - | - | - |
| Assistant: concentric ellipses | - | - | - | - |
| Assistant: curve | - | - | - | - |
| Remove assistants | - | - | - | - |
| Tile mode | - | W | - | W |
| Dark theme | - | - | - | - |
| Light theme | - | - | - | - |
| Theme like Windows | - | - | - | - |
| Workspace: Painting | - | - | - | - |
| Workspace: Editing | - | - | - | - |
| Save workspace as | - | - | - | - |

### Tools

| Command | Photoshop | Krita | fude, Photoshop set | fude, Krita set |
|---|---|---|---|---|
| Brush | B | B | B | B |
| Eraser | E | E (eraser mode) | E | E |
| Clone stamp | S | - (clone brush preset) | S | - |
| Healing brush | J | - | J | - |
| Dodge, burn, sponge | O, Shift+O cycles | - | O (again for the next) | - |
| Fill | G (shared with Gradient) | F | G | F |
| Gradient | G, Shift+G cycles | G | Shift+G | G |
| Eyedropper | I | P | I | P |
| Move | V | T | V | T |
| Rectangle select | M | Ctrl+R | M | Ctrl+R |
| Ellipse select | M, Shift+M cycles | J | Shift+M | J |
| Lasso | L | - | L | L |
| Polygon lasso | L, Shift+L cycles | - | - (L twice) | - (L twice) |
| Crop | C | - | C | C |
| Magnetic lasso | L | - | - (L three times) | - (L three times) |
| Selection brush | W | - | - (W twice) | - |
| Lasso fill | - | - | Shift+L | Shift+L |
| Magic wand | W | - | W | - |
| Line and shapes | U | - | U | U |
| Path | P | - | P | - |
| Text | T | - | T | - |
| Comic panels | - | - | - | - |
| Hand | H | - | H | H |
| Zoom | Z | - | Z | Z |

### Colour

| Command | Photoshop | Krita | fude, Photoshop set | fude, Krita set |
|---|---|---|---|---|
| Swap colours | X | X | X | X |
| Black and white | D | D | D | D |
| Save palette | - | - | - | - |
| Import palette | - | - | - | - |
| Export palette | - | - | - | - |
| Palette from this picture | - | - | - | - |
| Edit gradients | - | - | - | - |
| Import gradients | - | - | - | - |

### Brush

| Command | Photoshop | Krita | fude, Photoshop set | fude, Krita set |
|---|---|---|---|---|
| Last brush | - | / | - | / |
| Discard changes to the brush | - | - | - | - |
| Store as preset | - | - | - | - |
| New preset | - | - | - | - |
| Add the built-in presets that are missing | - | - | - | - |
| Define brush tip from selection | - | - | - | - |
| Define paper texture from selection | - | - | - | - |
| Radial symmetry | - | - | - | - |
| Pixel art mode | - | - | - | - |
| Move the symmetry centre | - | - | - | - |
| Brush smaller | [ | [ | [ | [ |
| Brush bigger | ] | ] | ] | ] |
| Brush softer | Shift+[ | - | Shift+[ | Shift+[ |
| Brush harder | Shift+] | - | Shift+] | Shift+] |
| Less opacity | - | I | - | I |
| More opacity | - | O | - | O |
| Opacity 10% | 1 | - | 1 | - |
| Opacity 20% | 2 | - | 2 | - |
| Opacity 30% | 3 | - | 3 | - |
| Opacity 40% | 4 | - | 4 | - |
| Opacity 50% | 5 | - | 5 | - |
| Opacity 60% | 6 | - | 6 | - |
| Opacity 70% | 7 | - | 7 | - |
| Opacity 80% | 8 | - | 8 | - |
| Opacity 90% | 9 | - | 9 | - |
| Opacity 100% | 0 | - | 0 | - |

### Animation

Neither program ships keys for these: Krita leaves them empty, Photoshop has them only while
its timeline panel is active.

| Command | Photoshop | Krita | fude, Photoshop set | fude, Krita set |
|---|---|---|---|---|
| Show or hide the timeline | - | - | F9 | F9 |
| Play or stop the animation | - | - | K | K |
| Next frame | - | - | Right | Right |
| Previous frame | - | - | Left | Left |
| Next drawing | - | - | Shift+Right | Shift+Right |
| Previous drawing | - | - | Shift+Left | Shift+Left |
| First frame | - | - | Home | Home |
| Last frame | - | - | End | End |
| Play in a loop | - | - | - | - |
| New frame | - | - | F7 | F7 |
| Duplicate frame | - | - | F8 | F8 |
| Delete frame | - | - | Shift+F7 | Shift+F7 |
| Hold frame longer | - | - | F5 | F5 |
| Hold frame shorter | - | - | Ctrl+F5 | Ctrl+F5 |
| Move frame earlier | - | - | Ctrl+Shift+Left | Ctrl+Shift+Left |
| Move frame later | - | - | Ctrl+Shift+Right | Ctrl+Shift+Right |
| Onion skin of the layer | - | - | Shift+F9 | Shift+F9 |
| Animate the layer, or stop animating it | - | - | - | - |
| Animate the mask, or stop animating it | - | - | - | - |
| Copy frames | - | - | - | - |
| Cut frames | - | - | - | - |
| Paste frames | - | - | - | - |
| Select all frames of the layer | - | - | - | - |
| Select all frames | - | - | - | - |
| Reverse the selected frames | - | - | - | - |
| Delete the selected frames | - | - | - | - |
| Delete the selected frames and close the gap | - | - | - | - |
| Move the selected frames to the left | - | - | - | - |
| Move the selected frames to the right | - | - | - | - |
| Hold the selected frames longer | - | - | - | - |
| Hold the selected frames shorter | - | - | - | - |
| Name frames | - | - | - | - |
| Light table for the selected frames | - | - | - | - |
| Keyframe for motion, or take it away | - | - | - | - |
| Show motion, or layers as they were painted | - | - | - | - |
| Add or delete the camera | - | - | - | - |
| Sound file | - | - | - | - |
| Mute the sound | - | - | - | - |

In the timeline, with the mouse, as in Krita:

| Key | What it does |
|---|---|
| Click, Shift + click, Ctrl + click | Select one frame, a range, one more or one less |
| Drag a frame | Move the selected frames |
| Ctrl or Alt + drag | Copy them |
| Shift + drag | Move them with everything after them |
| Drag from an empty place | Select with a box |
| Drag the edge of a frame | Hold it longer or shorter |

### Help

| Command | Photoshop | Krita | fude, Photoshop set | fude, Krita set |
|---|---|---|---|---|
| Shortcuts and tablet setup | F1 | F1 | F1 | F1 |
| About Fude | - | - | - | - |

## Sources

- Krita: the files Krita 5.3.5 ships (`share/krita/actions/*.action`,
  `shortcuts/krita_default.shortcuts`, `input/kritadefault.profile`). Tool keys that Krita
  sets in its code rather than in these files (for example the line tool) are shown as "-".
- Photoshop: Photoshop's default keys on Windows, cross-checked against Krita's
  `photoshop_compatible.shortcuts`. Adobe no longer publishes the full table on its help
  pages, so this column was not compared line by line with an Adobe document.
