"""Turns the <text> elements of the README pictures into outlines.

GitHub shows SVGs as images, and images load no web fonts, so every glyph is
stored once as a path in <defs> and the text becomes <use> runs. Called by
build.mjs:

    python -I outline.py fonts-dir colours-json file.svg ...

The fonts folder holds KleeOne-Regular.ttf, KleeOne-SemiBold.ttf and
ZenMaruGothic-Bold.ttf from github.com/google/fonts (OFL).
"""
import json
import re
import sys
from pathlib import Path

from fontTools.pens.basePen import BasePen
from fontTools.ttLib import TTFont

Q = 4  # outlines on a grid of 4 font units


class RelPen(BasePen):
    def __init__(self, glyphset):
        super().__init__(glyphset)
        self.d, self.cur, self.start = [], (0, 0), (0, 0)

    def _rel(self, *pts):
        out, (cx, cy) = [], self.cur
        for x, y in pts:
            out.append(f"{round(x / Q) - cx} {round(y / Q) - cy}")
        return out, (round(pts[-1][0] / Q), round(pts[-1][1] / Q))

    def _moveTo(self, p):
        s, self.cur = self._rel(p)
        self.start = self.cur
        self.d.append("m" + s[0])

    def _lineTo(self, p):
        s, self.cur = self._rel(p)
        self.d.append("l" + s[0])

    def _qCurveToOne(self, p1, p2):
        s, self.cur = self._rel(p1, p2)
        self.d.append("q" + " ".join(s))

    def _curveToOne(self, p1, p2, p3):
        s, self.cur = self._rel(p1, p2, p3)
        self.d.append("c" + " ".join(s))

    def _closePath(self):
        self.d.append("z")
        self.cur = self.start

    def path(self):
        return "".join(self.d).replace(" -", "-")


class Face:
    def __init__(self, path, tag):
        f = TTFont(path, lazy=True)
        self.gs, self.cmap, self.hmtx = f.getGlyphSet(), f.getBestCmap(), f["hmtx"]
        self.upem = f["head"].unitsPerEm
        self.tag = tag

    def adv(self, ch):
        return self.hmtx[self.cmap[ord(ch)]][0]


class Typesetter:
    def __init__(self, faces):
        self.faces, self.ids, self.defs = faces, {}, []

    def glyph(self, face, ch):
        key = (face.tag, ch)
        if key not in self.ids:
            pen = RelPen(face.gs)
            face.gs[face.cmap[ord(ch)]].draw(pen)
            d = pen.path()
            gid = f"{face.tag}{len(self.ids):x}" if d.strip("z") else None
            self.ids[key] = gid
            if gid:
                self.defs.append(f'<path id="{gid}" d="{d}"/>')
        return self.ids[key]

    def run(self, s, x, y, size, fill, face, anchor, spacing, extra):
        f = self.faces[face]
        gap = spacing * f.upem
        w = (sum(f.adv(c) for c in s) + gap * (len(s) - 1)) * size / f.upem
        x -= w / 2 if anchor == "middle" else w if anchor == "end" else 0
        k = size * Q / f.upem
        out, ux = [], 0.0
        for c in s:
            gid = self.glyph(f, c)
            if gid:
                out.append(f'<use href="#{gid}" x="{ux / Q:.0f}"/>')
            ux += f.adv(c) + gap
        return (f'<g fill="{fill}"{extra} transform="translate({x:.1f} {y:.1f}) scale({k:.4f} -{k:.4f})">'
                + "".join(out) + "</g>")


TEXT = re.compile(r"<text([^>]*)>([^<]*)</text>")
ATTR = re.compile(r'([\w-]+)="([^"]*)"')
ENT = {"&amp;": "&", "&lt;": "<", "&gt;": ">", "&#39;": "'", "&quot;": '"'}


def convert(svg, ts, col):
    def one(m):
        a = dict(ATTR.findall(m.group(1)))
        s = m.group(2).strip()
        for e, c in ENT.items():
            s = s.replace(e, c)
        cls = a.get("class", "")
        style = dict(p.split(":", 1) for p in a.get("style", "").split(";") if ":" in p)
        if "kick" in cls:
            face, fill, spacing = "z", col["red"], 0.16
        else:
            face = "b" if a.get("font-weight") == "600" else "k"
            fill, spacing = col["soft" if "soft" in cls else "ink"], 0.0
        fill = style.get("fill", fill)
        extra = f' opacity="{style["opacity"]}"' if "opacity" in style else ""
        return ts.run(s, float(a["x"]), float(a["y"]), float(a["font-size"]), fill, face,
                      a.get("text-anchor", "start"), spacing, extra)

    body = TEXT.sub(one, svg)
    return body.replace("<defs>", "<defs>" + "".join(ts.defs), 1)


def main():
    fonts, col = Path(sys.argv[1]), json.loads(sys.argv[2])
    faces = {"k": Face(fonts / "KleeOne-Regular.ttf", "k"),
             "b": Face(fonts / "KleeOne-SemiBold.ttf", "b"),
             "z": Face(fonts / "ZenMaruGothic-Bold.ttf", "z")}
    for name in sys.argv[3:]:
        p = Path(name)
        p.write_text(convert(p.read_text(encoding="utf-8"), Typesetter(faces), col),
                     encoding="utf-8", newline="\n")


main()
