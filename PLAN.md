# fude: Plan bis v0.1 (Stand 09.12.2026)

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
