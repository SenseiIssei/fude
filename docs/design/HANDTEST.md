# Hand test

What the self test cannot do, because it needs the real window in front, a mouse and a pen. Takes about ten minutes. Tick what works, note what does not.

## Window frame

- [ ] Drag the window by the empty part of the title bar.
- [ ] Double-click the empty title bar: maximizes, double-click again restores.
- [ ] Hover the maximize button: the snap layouts flyout of Windows 11 appears; pick a layout.
- [ ] Win+Up, Win+Down, Win+Left, Win+Right snap and restore as in other apps.
- [ ] Alt+Space opens the system menu; right-click on the empty title bar opens it too.
- [ ] Resize from all four edges and all four corners, including the top edge.
- [ ] Drag the window to the top or side of the screen: Aero Snap works.
- [ ] Maximized: nothing hangs over onto the next screen, the taskbar stays visible and usable.
- [ ] With the taskbar on auto-hide: maximized fude leaves a pixel so the taskbar still slides in.
- [ ] Minimize, maximize/restore and close react to the mouse; close turns red on hover.
- [ ] The window has rounded corners, a thin border and a shadow; maximized it has none.
- [ ] Move the window between screens with different scaling: title bar and buttons keep their size.

## Pen (left-handed, tablet rotated 180° in the driver)

- [ ] Tap minimize, maximize/restore and close with the pen.
- [ ] Drag the window by the title bar with the pen.
- [ ] Open a menu with a pen tap and pick an entry.
- [ ] Paint right below the title bar: the stroke starts where the pen touches.

## Look and layout

- [ ] Switch dark and light (sun/moon in the title bar): the window border follows; sun and moon look sharp.
- [ ] View menu on a small window at 150 %: it scrolls instead of being cut off (at 100 % it fits 700 pixels); ticked entries show a check mark. View, Panels holds workspaces, tool windows, dock and timeline.
- [ ] View > Theme > Like Windows, then switch Windows between light and dark (Settings > Personalization > Colors): fude follows at once.
- [ ] Workspaces Painting and Editing; save one of your own, switch, delete it.
- [ ] Focus mode F11: only the picture; Esc or F11 brings everything back.
- [ ] Preferences, interface size 100 to 200 %: the options bar wraps instead of being cut off.
- [ ] Tooltips show the name and the keys, e.g. "Brush   B".

## Keyboard

- [ ] Tap Alt (or F10): File in the title bar gets a blue outline; Left/Right move along the menus.
- [ ] Down or Enter opens the focused menu; arrows move inside, Enter runs the entry, Esc closes.
- [ ] Alt+F, Alt+E, Alt+I, Alt+L, Alt+S, Alt+V, Alt+H open the menus directly.
- [ ] Alt+Space still opens the system menu.
- [ ] F6 moves on: canvas, menu bar, tools, tool options, each dock group; Shift+F6 goes back.
- [ ] In the tools and dock: Tab moves on, Space or Enter presses, Esc returns to the canvas.
- [ ] Alt + click on the canvas still picks a colour and does not open the menu bar.
- [ ] Keyboard shortcuts (B, E, Ctrl+Z, ...) still work after Esc on the canvas.

## Selection and symmetry

- [ ] Polygon lasso (L twice): each click sets a corner, a rubber band follows the pointer.
- [ ] Double click, Enter or a click on the first corner closes it; Esc drops it; Backspace takes back a corner.
- [ ] Shift while clicking keeps the line to 45° steps; Shift or Alt on the first click adds or subtracts.
- [ ] Freehand lasso: hold Alt while drawing and let go of the button, click corners, let go of Alt to close.
- [ ] Q: the parts outside the selection turn red; black paints red on, white or the eraser takes it off.
- [ ] Q again: marching ants around what was left clear; Ctrl+Z inside quick mask takes strokes back.
- [ ] In quick mask, fill, gradient, shapes, move, filters and liquify say why they do not work.
- [ ] Radial in the brush options: 2 to 16 axes, dashed lines from the centre, every dab turned around it.
- [ ] Centre, then a click on the canvas moves the centre for radial and mirror X/Y; Reset brings it back.
- [ ] Ctrl+Z after a new selection, Deselect or Invert brings the earlier selection back; Ctrl+Shift+Z again.
- [ ] Paint in quick mask, press Q, then Ctrl+Z: the marching ants change back stroke by stroke.

## Second view

- [ ] View, Second view: the picture twice side by side, a line between the panes.
- [ ] Move the pointer over a pane: zoom, rotate, pan and paint work there, the other pane keeps its view.
- [ ] A stroke in one pane shows in the other at once.
- [ ] View, Second view again: one view, the active pane's zoom kept.

## Vulkan on NVIDIA cards

- [ ] Help, About names the card with "(Vulkan)".
- [ ] Paint fast strokes on the main screen, windowed and with F11: no tearing, no flicker, the line keeps up as with `FUDE_BACKEND=dx12`.
- [ ] Drag the window to another screen, let the PC sleep and wake: the picture is still there.

## Idle

- [ ] With fude in the background, moving the mouse over other windows does not show CPU for fude in Task Manager.

## Assistants and tile mode

- [ ] View, Guides and assistants, Ruler: a stroke anywhere lands on its line. Ellipse and curve the same; concentric ellipses follow the one through where the stroke starts.
- [ ] Drag a round handle: the shape changes; the square moves it; dropped off the picture it goes away. Ctrl+Z brings each change back.
- [ ] Save, close, open: guides, symmetry centre, assistants and the perspective guide are still there. Move a guide and close: fude asks to save.
- [ ] Set two guides and a perspective guide on something in the picture, then crop, turn and mirror: they stay on it, also with Ctrl+Z.
- [ ] View, Tile mode: the picture repeats around itself; a stroke over the right edge comes in on the left.

## Wintab only once the pen is there (real tablet)

- [ ] Start fude with `--wakes` and the pen away from the tablet: no "wintab load" line, and in Process Explorer wintab32.dll is not in the fude process.
- [ ] Bring the pen near the tablet without touching: a "wintab load after PenSeen" line within a moment, fude does not stutter.
- [ ] First stroke right after picking up the pen: no jump, no doubled first dab, pressure from the start. The next stroke reports 8192 levels (Pen panel).
- [ ] Touch down without hovering first (pen straight onto the tablet): the stroke is whole, Wintab only loads after it.
- [ ] Preferences, Tablet, Wintab off and on again: no reload while the pen is away; after it comes back, Wintab works again.
- [ ] In the driver, switch Windows Ink off and start fude: Wintab loads at start or after the first click on the canvas, the strokes after that have pressure.
