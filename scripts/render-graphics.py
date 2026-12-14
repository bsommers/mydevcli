#!/usr/bin/env python3
"""Render the hand-laid diagrams in docs/diagrams (SVG plus PNG).

architecture mirrors docs/diagrams/architecture.mmd: when that file changes,
change the layout here too (the script fails if a node or edge label is missing).
"""
import re
import shutil
import subprocess
import sys
import xml.etree.ElementTree as ET
from pathlib import Path
from xml.sax.saxutils import escape

OUT = Path(__file__).resolve().parent.parent / "docs" / "diagrams"
SANS = "system-ui, -apple-system, 'Segoe UI', Roboto, 'Noto Sans', sans-serif"
MONO = "ui-monospace, Menlo, Consolas, 'Noto Sans Mono', monospace"
INK, DIM, LINE = "#1f2933", "#616e7c", "#52606d"


class Svg:
    def __init__(self, w, h, title):
        self.w, self.h = w, h
        self.parts = [
            f'<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">',
            f"<title>{escape(title)}</title>",
            '<defs><marker id="a" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="9" '
            'markerHeight="9" markerUnits="userSpaceOnUse" orient="auto">'
            f'<path d="M0,0 L10,5 L0,10 z" fill="{LINE}"/></marker></defs>',
            f'<rect width="{w}" height="{h}" fill="#ffffff"/>',
        ]

    def rect(self, x, y, w, h, fill="#ffffff", stroke=LINE, dash=False, rx=8, sw=1.5):
        d = ' stroke-dasharray="6 4"' if dash else ""
        self.parts.append(
            f'<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="{rx}" fill="{fill}" '
            f'stroke="{stroke}" stroke-width="{sw}"{d}/>')

    def text(self, x, y, s, size=14, fill=INK, anchor="middle", bold=False, mono=False):
        weight = ' font-weight="600"' if bold else ""
        self.parts.append(
            f'<text x="{x}" y="{y}" font-family="{MONO if mono else SANS}" font-size="{size}" '
            f'fill="{fill}" text-anchor="{anchor}"{weight} xml:space="preserve">{escape(s)}</text>')

    def arrow(self, points, dash=False):
        d = "M" + " L".join(f"{x},{y}" for x, y in points)
        extra = ' stroke-dasharray="6 4"' if dash else ""
        self.parts.append(
            f'<path d="{d}" fill="none" stroke="{LINE}" stroke-width="1.8" '
            f'marker-end="url(#a)"{extra}/>')

    def render(self):
        return "\n".join(self.parts + ["</svg>"]) + "\n"


def architecture():
    s = Svg(1280, 700, "mcli architecture: built and planned components")

    def node(x, y, w, h, lines, planned=False, mono=False):
        s.rect(x, y, w, h, "#f6f6f6" if planned else "#e3f1e8",
               "#7b8794" if planned else "#2f7d4f", planned)
        top = y + h / 2 - (len(lines) - 1) * 9 + 5
        for i, line in enumerate(lines):
            s.text(x + w / 2, top + i * 18, line, fill="#444444" if planned else INK, mono=mono)

    # groups
    s.rect(20, 20, 930, 580, "#fbfcfd", "#9aa5b1", rx=12)
    s.text(40, 48, "Developer workstation (Rust)", 17, anchor="start", bold=True)
    s.rect(1010, 20, 250, 390, "#fbfcfd", "#9aa5b1", rx=12)
    s.text(1135, 46, "Upstream services", 16, bold=True)
    s.text(1135, 66, "(Go, optional)", 13, DIM)

    # request path
    node(45, 100, 180, 64, ["git and assistant", "shims [04]"])
    node(385, 100, 170, 64, ["mcli-agent", "daemon [03]"], False)
    node(605, 100, 130, 64, ["rule engine", "[06]"], True)
    node(785, 100, 145, 64, ["packs and", "mcli.lock [07]"], True)
    node(1040, 100, 190, 64, ["pack registry [18]"], True)
    node(1040, 222, 190, 64, ["MCP Forge [19]"], True)
    node(1040, 322, 190, 64, ["mediator [20]"], True)

    s.arrow([(225, 132), (385, 132)])
    s.text(305, 122, "IF-06 unix socket", 13)
    s.arrow([(555, 132), (605, 132)], True)
    s.arrow([(735, 132), (785, 132)], True)
    s.arrow([(930, 132), (1040, 132)], True)
    s.text(980, 122, "IF-02", 13)
    # nested elbows: the lower target leaves the agent further left, so no crossing
    s.arrow([(500, 164), (500, 254), (1040, 254)], True)
    s.text(770, 245, "IF-03", 13)
    s.arrow([(440, 164), (440, 354), (1040, 354)], True)
    s.text(770, 345, "IF-04", 13)

    node(150, 205, 200, 54, ["mcli-telemetry [05]"])
    s.arrow([(405, 164), (405, 232), (350, 232)])

    # built crates
    node(150, 462, 160, 46, ["mcli CLI"])
    node(390, 462, 160, 46, ["mcli-core"])
    node(630, 462, 170, 46, ["mcli-contracts"])
    node(630, 530, 170, 46, ["mcli-conformance"])
    node(1020, 453, 228, 64, ["mcli-mock: registry,", "MCP Forge, mediator"])
    s.arrow([(310, 485), (390, 485)])
    s.arrow([(630, 485), (550, 485)])
    s.arrow([(715, 530), (715, 508)])
    s.arrow([(1020, 485), (800, 485)])

    # legend
    s.text(40, 650, "Legend", 14, anchor="start", bold=True)
    s.rect(115, 632, 44, 26, "#e3f1e8", "#2f7d4f", rx=5)
    s.arrow([(170, 645), (215, 645)])
    s.text(225, 650, "solid: built", anchor="start")
    s.rect(360, 632, 44, 26, "#f6f6f6", "#7b8794", True, rx=5)
    s.arrow([(415, 645), (460, 645)], True)
    s.text(470, 650, "dashed: planned (plan number in brackets)", anchor="start")
    s.text(820, 650, "arrows point from the user of a thing to the thing used", 13, DIM, "start")
    return s


def developer_experience():
    s = Svg(1200, 800, "mcli developer experience (design, mostly not built yet)")
    s.text(40, 46, "What a developer sees with mcli", 24, anchor="start", bold=True)
    s.rect(760, 20, 400, 40, "#fff4d6", "#b7791f", True)
    s.text(960, 46, "Design: most of this is not built yet", 15, "#7c4a03", bold=True)

    cols = [40, 425, 810]
    w = 350
    s.text(40, 92, "What you do", 15, DIM, "start", True)
    actions = [
        ("1. Install once", "mcli bootstrap", True),
        ("2. Write code", "with an AI assistant or your IDE", False),
        ("3. Commit", "git commit", True),
    ]
    for x, (head, sub, mono) in zip(cols, actions):
        s.rect(x, 104, w, 86, "#e8f0fb", "#2b6cb0")
        s.text(x + w / 2, 138, head, 18, bold=True)
        s.text(x + w / 2, 168, sub, 15, mono=mono)
    s.arrow([(390, 147), (425, 147)])
    s.arrow([(775, 147), (810, 147)])

    # everyday actions feed one check, which has three outcomes
    s.arrow([(600, 190), (600, 232)])
    s.arrow([(985, 190), (985, 211), (740, 211), (740, 232)])
    s.rect(425, 232, 350, 46, "#edf2f7", LINE, rx=23)
    s.text(600, 261, "mcli checks your change", 16, bold=True)
    s.arrow([(425, 255), (215, 255), (215, 338)])
    s.arrow([(600, 278), (600, 338)])
    s.arrow([(775, 255), (985, 255), (985, 338)])

    s.text(40, 320, "What you get back", 15, DIM, "start", True)
    outcomes = [
        ("Clean", "#e3f1e8", "#2f7d4f", "Nothing happens."),
        ("Fixable", "#fff4d6", "#b7791f", "You get a diff you can apply."),
        ("Dangerous", "#fde8e8", "#c53030", "Blocked, with the reason."),
    ]
    for x, (head, fill, stroke, sub) in zip(cols, outcomes):
        s.rect(x, 338, w, 166, fill, stroke, sw=2)
        s.text(x + w / 2, 370, head, 19, bold=True)
        s.text(x + w / 2, 396, sub, 15)
    s.text(215, 456, "You carry on working.", 14, DIM)
    s.rect(445, 416, 310, 70, "#ffffff", "#d9c48f", rx=4, sw=1)
    s.text(460, 436, "example", 12, DIM, "start")
    s.text(460, 456, "- ...id = '\" + id + \"'\")", 13, "#9b2c2c", "start", mono=True)
    s.text(460, 475, "+ ...id = $1\", [id])", 13, "#276749", "start", mono=True)
    s.rect(830, 416, 310, 70, "#ffffff", "#e5a5a5", rx=4, sw=1)
    s.text(845, 436, "example", 12, DIM, "start")
    s.text(845, 456, "blocked: assistant read of .env", 13, "#9b2c2c", "start", mono=True)
    s.text(845, 475, "why: it holds secrets", 13, INK, "start", mono=True)

    # behind the scenes (muted)
    s.rect(40, 548, 1120, 222, "#f7f8f9", "#cbd2d9", True, rx=12)
    s.text(60, 578, "Behind the scenes (you do not have to think about these)", 15, DIM, "start", True)
    chips = [
        ["signed packs", "rules", "ontology", "approved MCP tools"],
        ["architecture guidance", "telemetry and lineage", "AICL mediation"],
    ]
    for row, names in enumerate(chips):
        cw, gap = 250, 20
        x0 = 600 - (len(names) * cw + (len(names) - 1) * gap) / 2
        for i, name in enumerate(names):
            x = int(x0 + i * (cw + gap))
            y = 600 + row * 76
            s.rect(x, y, cw, 56, "#ffffff", "#cbd2d9", True)
            s.text(x + cw // 2, y + 33, name, 14, DIM)
    return s


def check_against_mmd(svg):
    """Every node and edge label of architecture.mmd must appear in the SVG."""
    source = (OUT / "architecture.mmd").read_text()
    drawn = " ".join(t.text or "" for t in ET.fromstring(svg).iter()
                     if t.tag.endswith("}text"))
    labels = re.findall(r'\["(.*?)"\]', source) + re.findall(r'-\. (?:"(.*?)"|(\S+)) \.->', source)
    for label in labels:
        label = label if isinstance(label, str) else label[0] or label[1]
        if label not in drawn:
            sys.exit(f"architecture.mmd label not drawn: {label!r}")


def rasterize(svg, png, width):
    px = str(width * 2)
    commands = {
        "rsvg-convert": ["-w", px, "-o", str(png), str(svg)],
        "resvg": ["-w", px, str(svg), str(png)],
        "inkscape": [str(svg), "--export-type=png", f"--export-width={px}",
                     f"--export-filename={png}"],
        "magick": ["-density", "192", str(svg), "-strip", str(png)],
    }
    for tool, args in commands.items():
        if shutil.which(tool):
            subprocess.run([tool, *args], check=True, capture_output=True)
            if not png.read_bytes().startswith(b"\x89PNG\r\n\x1a\n"):
                sys.exit(f"{tool} did not write a PNG: {png}")
            return
    sys.exit("need one of: " + ", ".join(commands))


def main():
    for name, build in (("architecture", architecture),
                        ("developer-experience", developer_experience)):
        canvas = build()
        data = canvas.render()
        ET.fromstring(data)
        if name == "architecture":
            check_against_mmd(data)
        svg = OUT / f"{name}.svg"
        svg.write_text(data)
        rasterize(svg, OUT / f"{name}.png", canvas.w)
        print(f"wrote {svg} and .png")


if __name__ == "__main__":
    main()
