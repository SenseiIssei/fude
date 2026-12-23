# fude: Plan bis v0.1 (Stand 09.12.2026)

> Stand Dezember 2026: Wie es nach v0.1 weitergeht, steht in `ROADMAP.md`, der Vergleich mit
> Photoshop und Krita in `docs/PARITY.md`.

Ziel: fude so weit bringen, dass das Repo öffentlich gehen und ein erstes Release
(`fude.exe` für Windows) bekommen kann. Veröffentlichen, Release anlegen und posten
passiert erst nach ausdrücklicher Freigabe.

## Bestandsaufnahme

fude kann heute schon sehr viel, der Selbsttest (`fude --selftest <ordner>`) prüft 120
Punkte und alle sind grün, dazu 15 Unit-Tests (`cargo test --release`).

- **Malen:** Pinsel mit Druck und Neigung, Radierer, Wischfinger, Borsten-Spitzen mit
  Papierstruktur, Stabilisator, Spiegeln, Pinsel-Vorlagen, Pop-up-Palette (Rechtsklick).
- **Stift:** Windows Ink (WM_POINTER) und Wintab (volle Druckstufen, z. B. 8192),
  Linkshänder-Modus, Stifttaste mit Aktion, eigene Tastenbelegung.
- **Ebenen:** Gruppen, 14 Mischmodi, Deckkraft, Alpha sperren, Schnittmasken,
  Ebenenmasken, Zusammenfügen, Reduzieren.
- **Werkzeuge:** Füllen, Verlauf, Linie und Formen, Pipette, Auswahl (Rechteck, Ellipse,
  Lasso, Zauberstab, wachsen, schrumpfen, weiche Kante), Transformieren, Perspektive,
  Verzerren, Text (auch Japanisch), Hilfslinien, Fluchtpunkt, Navigator.
- **Filter:** Gaußscher und Bewegungsunschärfe, Rauschen, Unscharf maskieren, Verpixeln,
  Verlaufsumsetzung, Tonwerte, Gradationskurven.
- **Dateien:** eigenes `.fude` (verlustfrei, mit Masken), PSD laden und speichern mit
  Ebenen und Gruppen, PNG und JPEG exportieren, Bilder importieren, `.gpl`-Paletten,
  automatische Sicherung und Wiederherstellung.
- **Rückgängig:** voller Verlauf mit Namen je Schritt, auch für Transformieren, Filter,
  Bildgröße, Zuschneiden.

## Messwerte (RTX 4080, Windows 11, Release-Build)

| | fude | Krita 5.3.5 |
|---|---|---|
| Hauptfenster sichtbar nach Start | 25 ms (kalt rund 0,1 s) | 4,6 s (kalt 13,9 s) |
| Private Bytes, leer | 164 MB | 505 MB |
| Arbeitssatz, leer | 113 MB | 427 MB |
| Private Bytes, gleiche PSD offen (2400 x 1500, 15 Ebenen) | 420 MB | 859 MB |
| CPU im Leerlauf | 0 % (schläft ohne Eingabe) | 0,2 bis 0,8 % |
| Threads | 19 | 61 bis 76 |
| Programmgröße | 11 MB, eine Datei | über 500 MB Installation |

- Ein leeres DX12-Fenster mit wgpu ohne fude braucht schon 150 MB Private Bytes
  (Grafiktreiber). fude selbst legt auf dem Startbildschirm also nur rund 14 MB drauf.
- Private Bytes enthalten unter Windows auch den Speicher der Ebenen auf der Grafikkarte,
  darum steigt der Wert mit offenem Bild. Der Arbeitssatz bleibt bei rund 130 MB.
- Stift bis Pixel: ein voller Frame (alle Ebenen zusammensetzen plus Oberfläche) braucht
  1,1 ms. Dazu kommt die Bildwiederholung des Monitors, fude hält höchstens einen Frame
  in der Warteschlange (Mailbox). Eine echte Messung Stiftspitze bis Licht bräuchte eine
  Hochgeschwindigkeitskamera.

## Muss für v0.1 (alle erledigt, Branch `release-prep`)

1. Lizenz: MIT (`LICENSE`), passend dazu `Cargo.toml` (bisher "MIT OR Apache-2.0").
2. Sichtbare Fehler statt stiller Abbrüche: Meldung, wenn Fenster oder Grafikkarte nicht
   starten, Absturzbericht in `%LOCALAPPDATA%\Fude\crash.txt`. Als letzte Stufe der
   Software-Renderer von Windows (WARP), damit fude auch ohne passenden Treiber startet.
3. PSD-Export mit RLE-Kompression und ohne die ganze Datei doppelt im Speicher. Vorher
   wurde das Testbild 192 MB groß.
4. Hilfe > Über fude: Version, Lizenz, Links zu GitHub und Ko-fi.
5. README auf Englisch mit Bild und Strich-GIF oben, Installation in einer Zeile,
   Messzahlen, Ko-fi-Zeile. Bilder macht fude selbst (`--features demo`).
6. `.github/FUNDING.yml` mit `ko_fi: senseiissei`.
7. GitHub Actions: Tests bei jedem Push, `fude.exe` als Release-Entwurf bei einem Tag `v*`.
8. Prüfung: keine persönlichen Pfade, Schlüssel oder Namen im Repo und in der Historie.
9. Tablett-Texte in der App herstellerneutral (vorher auf ein GAOMON M10K zugeschnitten).

Ergebnisse dabei:

- PSD-Export: Testbild 192 MB vorher, 6 MB nachher. Krita liest alte und neue Datei
  bitgleich, also stimmt die Kompression.
- WARP: der ganze Selbsttest läuft auch im Software-Renderer grün, aber mit 385 ms je
  Frame. Reicht, damit fude startet und man speichern kann, mehr nicht.
- Fund beim Gegenlesen mit Krita: Schnittmasken aus fudes PSD zeigt Krita als normale
  Ebenen. Das war schon vorher so (nicht durch die Kompression), steht im README unter
  bekannten Grenzen. In Photoshop oder Photopea gegenprüfen.
- `fude --version` gibt die Version aus.

## Kann später

- Installer oder winget-Paket, Eintrag in "Öffnen mit" für `.fude` und `.psd`.
- Code-Signatur (ohne warnt SmartScreen beim ersten Start).
- ZIP-komprimierte PSD-Ebenen laden, OpenRaster (`.ora`), Krita (`.kra`).
- Pinsel aus Photoshop (`.abr`) laden.
- Linux und macOS (wgpu und winit können das, Stift-Eingabe und Dialoge fehlen).
- Übersetzungen (Deutsch, Japanisch), Animation und Zwiebelhaut, Zeitraffer-Aufnahme.
- `cargo install fude` über crates.io (bis dahin `cargo install --git`).

## Risiken

- **Tablett-Treiber:** Wintab verhält sich je Hersteller anders (Wacom, Huion, XP-Pen,
  Gaomon). Getestet ist bisher ein Tablett. fude prüft Wintab-Positionen gegen Windows
  Ink und schaltet Wintab bei Bedarf ab, das sollte mit mehreren Geräten geprüft werden.
- **Windows Ink:** nur 1024 Druckstufen, bei manchen Treibern abgeschaltet.
- **Grafikkarten:** gebaut und gemessen auf NVIDIA. Intel- und AMD-Grafik sind ungetestet,
  WARP ist nur eine Notlösung (langsam).
- **SmartScreen und Virenscanner:** eine unsignierte `.exe` löst Warnungen aus.
- **Support:** ein öffentliches Malprogramm bringt Fragen und Fehlerberichte. Issue-Vorlagen
  und klare Hinweise im README helfen.

## Neues Design im Stil von Visual Studio (Dezember 2026)

Was vorher unruhig wirkte (Bild: `docs/design/before.png`):

- Orange-roter Akzent auf fast allem (Werkzeug, Regler, Pinsel, Ebene, Verlauf), dazu
  runde Ecken von 6 bis 10 px und Kacheln mit Rahmen: viele Signale gleichzeitig.
- Die Seitenleiste war eine lange Rolle aus Farbe, Pinseln, Ebenen und Verlauf mit
  festen Anteilen. Pinsel- und Stifteinstellungen schwebten als eigene Fenster über
  dem Bild.
- Keine Suche über alle Befehle, viele Filter nur über das Menü erreichbar.
- Statusleiste mit Zoom-Regler und Grafikkartenname, aber ohne Größe, Farbraum und Speicher.
- Icons gemischt aus gefüllten Formen und Linien in verschiedenen Stärken.

Was jetzt gilt (`src/theme.rs`, Bilder `docs/design/after-dark.png`, `after-light.png`,
`command-palette.png`):

- Flächen wie in VS: Bildfläche am dunkelsten, Menü, Werkzeugleiste und Statusleiste eine
  Stufe heller, Werkzeugfenster noch eine Stufe heller, Eingaben und Zeilen darüber.
  1 px Linien statt Rahmen, ein Akzentblau (#0078D4, hell #005FB8), Ecken 3 px.
- Abstände auf 4/8 px, Segoe UI 13 px für Text und 12 px für Reiter und Statusleiste.
- Eigene Linien-Icons mit 1,5 px, alle in einer Datei, keine Icon-Bibliothek.
- Helles Theme als zweite Fassung: Ansicht > Light theme oder das Symbol oben rechts.
- Dock rechts mit drei Reitergruppen (Farbe/Navigator, Pinsel/Pinsel-Einstellungen/Stift,
  Ebenen/Verlauf). Reiter lassen sich auf eine andere Gruppe ziehen oder per Rechtsklick
  verschieben, Gruppen klappen ein, Breite, Anordnung und Zustand bleiben gespeichert.
  Strg+Umschalt+D blendet das Dock aus, Tab weiterhin alles.
- Befehlspalette mit Strg+Umschalt+P oder über das Suchfeld in der Menüleiste: alle
  Tastenbefehle, Werkzeuge, Filter und Menüpunkte, mit Pfeiltasten und Enter.
- Statusleiste: Meldung, Position, Druck links; rechts Größe, Farbraum (sRGB 8 bit),
  Speicher (Private Bytes, höchstens alle 2 s gelesen und nur, wenn ohnehin gezeichnet
  wird), Drehung, Spiegeln, Zoom.

Messung (gleiches Bild 1800 x 1100, Fenster 1600 x 950, Release-Build):

| | vorher | nachher |
|---|---|---|
| Private Bytes nach 75 s Ruhe | 227,1 MB | 227,3 MB |
| CPU in 30 s Ruhe | 31 ms (2 Timer-Ticks) | 62 ms (4 Timer-Ticks) |
| Programmgröße | 10,8 MB | 10,9 MB |
| Selbsttest | 120 von 120 | 123 von 123 |

Kein Neuzeichnen ohne Eingabe, keine neue Bibliothek. Der Selbsttest prüft zusätzlich
die Befehlspalette, das helle Theme und das Speichern der Dock-Anordnung.

### Zweite Runde: übrige Flächen, Arbeitsbereiche, Skalierung

- Alle Dialoge haben jetzt denselben Aufbau: Titelzeile mit 1 px Linie darunter,
  Felder im Raster, unten rechts die Knöpfe in Windows-Reihenfolge, der Hauptknopf in
  Akzentblau. Enter löst ihn aus, Esc bricht ab. Das gilt für Neues Bild, Bild- und
  Leinwandgröße, Auswahl ändern, Tonwerte, Kurven, alle Filter, Einstellungen,
  Text, Ungespeicherte Änderungen, Wiederherstellen und Über. Exportieren nutzt
  weiter den Dateidialog von Windows.
- Startbildschirm mit Kacheln wie im Startfenster von Visual Studio: Symbol, Titel,
  eine Zeile Beschreibung.
- Tooltips zeigen den Befehl und daneben gedämpft das Tastenkürzel.
- Pop-up-Palette und Zoom-Anzeige nehmen die Farben des Themes.
- Arbeitsbereiche unter Ansicht > Workspace: „Painting“ (Farbe und Pinsel vorne) und
  „Editing“ (Navigator, Verlauf und eine hohe Ebenenliste) sind dabei, eigene lassen
  sich unter einem Namen speichern und wieder löschen. Alle stehen auch in der
  Befehlspalette.
- Fokus-Modus mit F11: nur das Bild, randloses Vollbild. F11 oder Esc holt alles zurück.
- Oberflächengröße 100 bis 200 % in den Einstellungen, vorgegeben ist „wie Windows“.
  Eine feste Größe bleibt auch auf einem Bildschirm mit anderer Windows-Skalierung
  gleich. Alte Einstellungen werden übernommen. Zum Testen gibt es `--ui-scale 150`.

Der Selbsttest rendert dazu 1920 x 1080 bei 100 und 125 % sowie 2560 x 1440 bei
125, 150 und 200 % und prüft, dass alles passt und das Bild genug Platz behält.
Bilder in `docs/design/r2-*.png`, zusammen 200 KB.

Messung (Release-Build, Fenster 1600 x 950, eigene Einstellungsordner):

| | vorher (046a3d6) | nachher |
|---|---|---|
| Private Bytes Startbildschirm | 164,1 MB | 164,0 MB |
| Private Bytes mit Bild 1800 x 1100 | 226,9 MB | 226,9 MB |
| CPU in 20 bis 30 s Ruhe | 31 bis 94 ms | 0 bis 78 ms |
| Programmgröße | 10,89 MB | 10,94 MB |
| Selbsttest | 123 von 123 | 132 von 132 |

### Eigener Fensterrahmen

Der Windows-Rand ist weg: Logo, Menü und Befehlssuche sitzen in der Titelleiste, rechts
Minimieren, Maximieren/Wiederherstellen und Schließen in den Farben des Themes,
Schließen beim Darüberfahren rot.

Technik (src/frame.rs, nur windows-sys, kein neues Crate): Der Systemrahmen bleibt, nur
die Titelzeile wird per WM_NCCALCSIZE zur Client-Fläche. So bleiben Größe ziehen an
Kanten und Ecken, Aero Snap, Win+Pfeile, Schatten, runde Ecken und Systemmenü
Sache von Windows. WM_NCHITTEST meldet freie Stellen der Leiste als Titel (Ziehen,
Doppelklick, Rechtsklick), den Maximieren-Knopf als HTMAXBUTTON (Snap-Layouts von
Windows 11) und alles Bedienbare als Client. Die Rechtecke kommen aus dem letzten
egui-Frame, offene Menüs und Fenster über der Leiste zählen als bedienbar.
Maximiert füllt das Fenster genau den Arbeitsbereich des Bildschirms, bei
automatisch ausgeblendeter Taskleiste bleibt dort ein Pixel frei. Im Vollbild des
Fokus-Modus greift der Rahmen nicht. Der Windows-Rand folgt dem Theme (dunkler Modus
und Randfarbe über DWM).

Stift: Auf der Leiste und dem Maximieren-Knopf geht der Stift den normalen Weg von
Windows (Pen wird dort zur Maus), so funktionieren Tippen und Ziehen auch mit dem im
Treiber gedrehten Tablet. Kommt ein Tippen auf Maximieren über beide Wege an, zählt
es nur einmal.

Selbsttest über die echten Fensternachrichten: Ziehen-Bereich, Menü, Maximieren,
Schließen, obere Kante, Leinwand, Rand links/rechts/unten bleibt, maximiert genau der
Arbeitsbereich. Speicher und Ruhe-CPU unverändert (mit Bild 226,7 bis 227,6 MB,
leer 164 MB, Ruhe 0 bis 63 ms in 20 s).

### Optionsleiste bei großer Oberfläche

Passt die Werkzeugleiste nicht in eine Zeile (schmales Fenster, 150 % und mehr), werden
die Regler kürzer, bis 40 pt. Reicht das nicht, bricht die Leiste in eine zweite Zeile
um. Sie stellt sich in wenigen Frames ein und zeichnet danach nicht weiter. Die
Befehlssuche in der Titelleiste hält Abstand zu Dateiname und Fensterknöpfen.
Selbsttest: 1600 x 1000 und 1280 x 800 bei 150 % sowie die übrigen Größen, Leiste ohne
Überstand. Speicher und Ruhe-CPU unverändert gegenüber dem Stand davor.

### Runde 4: Tastatur, Handtest, Bildschirmfoto

- Menüleiste per Tastatur wie in Windows und VS: Alt allein oder F10 setzt den Fokus auf File, Links/Rechts wandern durch die Menüs, Runter oder Enter öffnet, Alt+Buchstabe öffnet direkt (File, Edit, Image, Layer, Select, View, Help). Im Menü führt egui selbst mit den Pfeiltasten, Enter wählt, Esc schließt.
- Alt zählt nur als Tipp, wenn dazwischen keine andere Taste und kein Klick oder Stift kam; Alt+Klick zum Farbe aufnehmen und Strg+Alt+Ziehen bleiben wie bisher. Beim Belegen einer Taste in den Einstellungen gehen alle Tasten an die Belegung.
- Windows bekommt SC_KEYMENU nicht mehr für Alt, F10 und Alt+Buchstabe, sonst würde das Systemmenü den nächsten Tastendruck schlucken. Alt+Leertaste öffnet das Systemmenü weiter.
- F6 und Umschalt+F6 wechseln wie in VS zwischen Leinwand, Menüleiste, Werkzeugen, Werkzeugoptionen und jeder Dock-Gruppe. Esc gibt den Fokus an die Leinwand zurück, dann wirken die Kürzel wieder.
- Eigene Bedienelemente zeigen den Tastaturfokus als 1 px Akzentrahmen: Werkzeuge, Dock-Reiter, Symbolknöpfe, Fensterknöpfe, Kacheln der Startseite.
- Der Selbsttest legt sein (verstecktes) Fenster ohne --window-pos auf einen Bildschirm, der nicht der Hauptbildschirm ist.
- docs/design/HANDTEST.md: kurze Liste zum Abhaken für alles, was nur von Hand geht (Rahmen, Stift, Tastatur).
- README zeigt docs/screenshot.png aus dem Demo-Modus, dunkel, 1200 x 750 mit 256 Farben (135 KB statt 720 KB).

### Runde 5: Bildschirmfoto, exe-Größe, Theme wie Windows

- docs/screenshot.png ohne Farbstufen: volle Farben, auf 6 Bit je Kanal gerundet, 1200 x 750, 205 KB. Bei 256 Farben hatten Farbrad und Bergflanke sichtbare Stufen.
- exe-Größe: kein Zuwachs von 0,56 MB. 8c5a87b hat 11.564.032 Byte (11,03 MiB), 7030b0b 11.590.656 Byte (11,59 MB dezimal, 11,05 MiB). Die Tastaturbedienung kostet 26 KB, Runde 5 noch 4 KB.
- Theme folgt Windows (AppsUseLightTheme), solange in den Einstellungen kein "theme" steht. Wechsel kommen über winits ThemeChanged, das aus WM_SETTINGCHANGE entsteht, ohne Abfragen. Wahl in Ansicht > Theme like Windows, in den Einstellungen "Windows / Dark / Light" und in der Befehlspalette. Sonne/Mond in der Titelleiste legt eine feste Wahl fest.
- Selbsttest und Demo starten immer dunkel, damit Bilder und Prüfungen gleich bleiben.

### Runde 6: Schärfe, Fehlerjagd, Latenz, Startspeicher

- Icons auf ganzen Pixeln: Strichstärke 1 px bei 100 %, 2 px bei 125 und 150 %, 3 px bei 200 % (`theme::crisp_width`), Mitte auf Pixelmitte oder Pixelkante je nach Stärke (`crisp_pos`). Gilt für alle Linien-Icons, Werkzeuge und die Fensterknöpfe. Sonne und Mond zeichnen in 16 statt 12 pt, die Strahlen enden auf dem Raster.
- Selbsttest-Durchlauf: 15 Dialoge, 7 Menüs, alle Dock-Reiter, dunkel und hell, 100 und 150 %, je Bild in sweep/ und die Prüfung, dass danach nichts mehr neu zeichnet (blinkende Schreibmarke ausgenommen). Dafür bekommen die Testbilder eine Uhr mit 60 Bildern je Sekunde, sonst enden Überblendungen nie.
- Gefunden und behoben: Ansicht-Menü bei 150 % auf 1000 px unten abgeschnitten (Menüs scrollen jetzt, wenn sie höher als das Fenster sind); Häkchen in Menüs fehlten (Segoe UI hat kein ✔, das Häkchen wird jetzt gezeichnet); Dialoge hatten unter den Knöpfen leeren Raum (die Knopfzeile nahm die ganze Resthöhe, Dialoge passen sich jetzt dem Inhalt an).
- Latenz: `fude --latency` misst vom ersten Zeiger- oder Stift-Ereignis bis nach present. Mit einem per PostMessage gesendeten Mausstrich (ohne Fokus): Median 0,8 ms, 95 % unter 1,8 ms, höchstens 3,5 ms; je Bild Oberfläche 0,25 ms, Zeichnen und Abschicken 0,45 ms, present 0,12 ms. Mailbox und frame latency 1 waren schon gesetzt.
- Startspeicher: je 5 Läufe (Median) r5 175,3 MB, mit K32GetProcessMemoryInfo statt psapi 175,2, ohne Speicheranzeige 174,6, ohne Segoe UI 173,8, ohne Icons 174,7. Keiner der drei Teile kostet die 8 MB. psapi.dll wird nicht mehr geladen.


## Runde 7

- Polygon-Lasso als eigenes Werkzeug (L zweimal wechselt zwischen Freihand und Polygon): Klick setzt Ecken, Doppelklick, Enter oder Klick auf die erste Ecke schließt, Esc bricht ab, Rücktaste nimmt eine Ecke zurück, Shift rastet auf 45°. Alt im Freihand-Lasso schaltet auf gerade Linien, Loslassen von Alt schließt.
- Maskierungsmodus (Q): der Pinsel malt direkt in die Auswahltextur, ohne Zusatzpuffer. Ein kleiner Durchgang zeichnet den roten Film über die Ansicht und mischt den laufenden Strich so ein, wie er eingebacken wird. Radierer nimmt Rot weg. Rückgängig je Strich, danach Lesen nur des Strichbereichs in die Auswahlkopie. Q zurück gibt Ameisen, alles ausgewählt wird zu keiner Auswahl. Die Pipeline entsteht erst beim ersten Q.
- Radiale Symmetrie mit 2 bis 16 Achsen und verschiebbarem Mittelpunkt (gilt auch für Mirror X/Y), Optionsleiste und Ansicht-Menü. Die Kopien entstehen in Canvas::add_stamps, brush.rs bleibt unberührt.
- Neue Logik in seltools.rs, quickmask.rs und shaders/quickmask.wgsl; app.rs und canvas.rs haben nur Einhängepunkte.
- Selbsttest 191/191 (12 neue Prüfungen), auch bei 1100x700. cargo test 32/32.
- Speicher leer, je 5 Läufe (Median): r7 176,5 MB, r6 174,8 MB (r6 noch ohne den fude-features-Stand von master). Leerlauf-CPU bei beiden 0 bis 400 ms in 20 s, Ausreißer in beiden.

## Runde 8

- Leerlauf: `--wakes` schreibt jedes Bild, Fensterereignis, Aufwachen der Schleife und jede Thread-Nachricht mit dem Modul eines Timer-Rückrufs. Ursache der Ausreißer: winit meldete Rohdaten von Maus und Tastatur (WM_INPUT) für jede Mausbewegung irgendwo auf dem Bildschirm, auch im Hintergrund, in einem Lauf 3300 Mal in 20 s. fude nutzt sie nicht: `DeviceEvents::Never`. Danach 0 WM_INPUT in allen Läufen.
- Rest: wintab32.dll (Tablettreiber) setzt einen Thread-Timer im Sekundentakt, der auch nach WTClose weiterläuft, etwa 7 M Takte je Aufruf. Mit Wintab rund 190 M Takte in 20 s, ohne (wintab=0) rund 50 M. Nicht geändert, da ohne Tablett nicht prüfbar; ein Laden erst bei Stiftkontakt wäre der Weg.
- Auswahl im Verlauf: Op::SelMask hält nur das geänderte Rechteck und die alten Umrisse. Q-Striche lassen sich auch nach Q zurücknehmen.
- Zweite Ansicht: zwei Bereiche nebeneinander, beide aus demselben Composite (eine zweite Uniform und ein Scissor-Rechteck), der Bereich unter dem Zeiger ist aktiv.

## Runde 9

- Assistenten (assist.rs): Lineal, parallele Linien, Ellipse, konzentrische Ellipse, Kurve. Gehören zum Dokument (Canvas.assists), jede Änderung ist ein Op::Assist. Ein Strich folgt dem Assistenten, der seinem Anfang am nächsten liegt. Gespeichert als Block "ASST" nach den Ebenen der .fude-Datei (Tag, Länge, Daten), zusammen mit Perspektive und Kachelmodus; ältere fude lesen ihn nicht. Ohne Assistenten, Perspektive und Kachelmodus wird nichts geschrieben.
- Kachelmodus (tile.rs): der View-Shader faltet die Koordinaten (paste.a = 2 als Schalter), jeder Tupfer über einer Kante bekommt Zwillinge auf der Gegenseite. Wischfinger und Formen wickeln nicht.

## Wintab erst beim Stift

- penload.rs entscheidet, pen.rs führt aus. Laden per eigener Nachricht (WM_APP), nie in einer Stiftnachricht und nie während eines Strichs; die Übergabe an Wintab bleibt an den Strichanfang gebunden (Route).
- Rückfall: Ink listet keinen Stift (GetPointerDevices) → sofort laden wie bisher; Ink listet einen, meldet ihn aber nie → erstes Loslassen einer Maustaste auf der Leinwand ohne Ink-Kennung (GetMessageExtraInfo) lädt.
- Leerlauf 20 s, je 4 Läufe: vorher 137 bis 156 M Takte, 27 bis 29 Timer-Nachrichten; nachher 51 bis 65 M Takte, keine.
