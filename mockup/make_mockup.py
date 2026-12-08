#!/usr/bin/env python3
"""Draws the Matrix canvas mockup: logs.sh, a script with two rows.

Row 1 is DESIGN.md's running example: Read -> Keep lines -> Count lines, whose count
goes to the script's output. Row 2 runs right now: Find files hands a list to a For each
loop that compresses each log and moves it to archive/ (round 2 of 3).

Writes mockup.svg next to this file. Render it with:
  resvg --use-font-file JetBrainsMono-Variable.ttf -w 3520 mockup.svg mockup.png
"""
from pathlib import Path
from xml.sax.saxutils import escape

W, H = 1760, 940
TOP, HINT = 64, 884             # the bar's bottom edge, the hint line's top edge
CANVAS_R = 1356                 # the canvas's right edge; the Inspector is to its right

# RAM's colors
BG = "#0a100d"
PANEL = "#0c1510"
BODY = "#101a14"
INSET = "#0b130f"
LINE = "#1f3027"
EDGE = "#22352a"
FG = "#c8f7d3"
MUTED = "#9fc7aa"
DIM = "#6f9a7e"
CODE = "#8fb39a"
WHITE = "#e8efe9"
RED = "#ff6b6b"
FONT = "JetBrains Mono, Menlo, monospace"

# what a cable carries (ports and cables)
STREAM, VALUE, LIST, STATUS = "#6fe3d3", "#ffb547", "#dfe9e2", "#ff8fd1"
# node families (header and icon)
SOURCES, FILTERS, MATH, FLOW, FILES, IO = "#6ec1ff", "#7ee2a0", "#f5e27a", "#b48cff", "#ff9f6b", "#c8f7d3"

LAYERS = ("base", "frames", "shadows", "cables", "nodes", "text", "ports", "over", "ui")
layers = {k: [] for k in LAYERS}


def add(layer, s):
    layers[layer].append(s)


def text(x, y, s, size=13, fill=FG, weight=400, anchor="start", opacity=1.0, layer="text"):
    add(layer, f'<text x="{x:.1f}" y="{y:.1f}" font-family="{FONT}" font-size="{size}" '
               f'font-weight="{weight}" fill="{fill}" fill-opacity="{opacity:.2f}" '
               f'text-anchor="{anchor}">{escape(s)}</text>')


def rect(x, y, w, h, rx=8, fill="none", stroke="none", sw=1.0, fo=1.0, so=1.0, extra="", layer="nodes"):
    add(layer, f'<rect x="{x:.1f}" y="{y:.1f}" width="{w:.1f}" height="{h:.1f}" rx="{rx}" '
               f'fill="{fill}" fill-opacity="{fo:.2f}" stroke="{stroke}" stroke-opacity="{so:.2f}" '
               f'stroke-width="{sw}" {extra}/>')


def path(d, stroke="none", sw=1.6, fill="none", opacity=1.0, extra="", layer="text"):
    add(layer, f'<path d="{d}" fill="{fill}" stroke="{stroke}" stroke-width="{sw}" '
               f'stroke-opacity="{opacity:.2f}" fill-opacity="{opacity:.2f}" stroke-linecap="round" '
               f'stroke-linejoin="round" {extra}/>')


def circle(cx, cy, r, fill="none", fo=1.0, stroke="none", sw=1.0, layer="ports", extra=""):
    add(layer, f'<circle cx="{cx:.1f}" cy="{cy:.1f}" r="{r}" fill="{fill}" fill-opacity="{fo:.2f}" '
               f'stroke="{stroke}" stroke-width="{sw}" {extra}/>')


def width_of(s, size):
    return len(s) * size * 0.6   # JetBrains Mono: every glyph is 0.6 em wide


def mix(c1, c2, t):
    a = [int(c1[i:i + 2], 16) for i in (1, 3, 5)]
    b = [int(c2[i:i + 2], 16) for i in (1, 3, 5)]
    return "#" + "".join(f"{round(a[k] + (b[k] - a[k]) * t):02x}" for k in range(3))


# ---------- icons, drawn as shapes ----------
def icon_page(x, y, c, layer="text"):          # Read: a page with a folded corner
    path(f"M {x} {y - 7} L {x + 6} {y - 7} L {x + 10} {y - 3} L {x + 10} {y + 7} L {x} {y + 7} Z "
         f"M {x + 6} {y - 7} L {x + 6} {y - 3} L {x + 10} {y - 3}", c, 1.5, layer=layer)
    path(f"M {x + 2.5} {y + 1} L {x + 7.5} {y + 1} M {x + 2.5} {y + 4} L {x + 7.5} {y + 4}", c, 1.2, layer=layer)


def icon_find(x, y, c, layer="text"):          # Find files: a magnifier
    circle(x + 4, y - 1, 4.6, stroke=c, sw=1.6, layer=layer)
    path(f"M {x + 7.4} {y + 2.4} L {x + 11} {y + 6}", c, 1.8, layer=layer)


def icon_funnel(x, y, c, layer="text"):        # Keep lines: a funnel
    path(f"M {x} {y - 6} L {x + 12} {y - 6} L {x + 7.5} {y} L {x + 7.5} {y + 6} L {x + 4.5} {y + 7.5} "
         f"L {x + 4.5} {y} Z", c, 1.5, layer=layer)


def icon_count(x, y, c, layer="text"):         # Count lines: #
    path(f"M {x + 3.5} {y - 7} L {x + 2} {y + 7} M {x + 9} {y - 7} L {x + 7.5} {y + 7} "
         f"M {x} {y - 2.5} L {x + 11} {y - 2.5} M {x - 0.5} {y + 2.5} L {x + 10.5} {y + 2.5}", c, 1.5, layer=layer)


def icon_loop(x, y, c, layer="text"):          # For each: a turning arrow
    path(f"M {x + 11} {y - 1} A 5.5 5.5 0 1 0 {x + 8.5} {y + 4.5}", c, 1.6, layer=layer)
    path(f"M {x + 8} {y - 4.5} L {x + 11.2} {y - 1} L {x + 13.5} {y - 4.8}", c, 1.5, layer=layer)


def icon_squeeze(x, y, c, layer="text"):       # Compress: two arrows meeting
    path(f"M {x} {y - 5} L {x + 4} {y} L {x} {y + 5} M {x + 12} {y - 5} L {x + 8} {y} L {x + 12} {y + 5} "
         f"M {x + 6} {y - 7} L {x + 6} {y + 7}", c, 1.5, layer=layer)


def icon_move(x, y, c, layer="text"):          # Move: a folder with an arrow
    path(f"M {x} {y - 5} L {x + 4} {y - 5} L {x + 5.5} {y - 3} L {x + 12} {y - 3} L {x + 12} {y + 6} "
         f"L {x} {y + 6} Z", c, 1.5, layer=layer)
    path(f"M {x + 3} {y + 1.5} L {x + 8.5} {y + 1.5} M {x + 6.5} {y - 0.5} L {x + 8.5} {y + 1.5} "
         f"L {x + 6.5} {y + 3.5}", c, 1.3, layer=layer)


def icon_check(x, y, c, s=1.0):
    path(f"M {x - 4 * s} {y} L {x - 1.2 * s} {y + 3 * s} L {x + 4.5 * s} {y - 3.5 * s}", c, 1.8)


def icon_pin(x, y, c):           # a pushpin standing on a cable
    path(f"M {x} {y + 4} L {x} {y + 13}", c, 1.4, layer="over")
    path(f"M {x - 5} {y + 4} L {x + 5} {y + 4}", c, 1.6, layer="over")
    path(f"M {x - 3} {y - 6} L {x + 3} {y - 6} L {x + 2.5} {y + 4} L {x - 2.5} {y + 4} Z", c, 1.2,
         fill=c, opacity=0.9, layer="over")


# ---------- parts ----------
def shadow(x, y, w, h, rx=12):
    rect(x, y + 8, w, h, rx, "#000", fo=0.55, extra='filter="url(#blur)"', layer="shadows")


def node(x, y, w, h, family, title, command, icon, selected=False, glow=None):
    shadow(x, y, w, h)
    if glow:
        rect(x - 4, y - 4, w + 8, h + 8, 16, glow, fo=0.32, extra='filter="url(#glow)"', layer="shadows")
    rect(x, y, w, h, 12, "url(#nodebody)", EDGE, 1.2)
    # header: a tint of the family's color, with its icon and the node's name
    add("nodes", f'<path d="M {x} {y + 30} L {x} {y + 12} Q {x} {y} {x + 12} {y} L {x + w - 12} {y} '
                 f'Q {x + w} {y} {x + w} {y + 12} L {x + w} {y + 30} Z" fill="{family}" fill-opacity="0.15"/>')
    icon(x + 13, y + 15, family)
    text(x + 33, y + 20, title, 14, FG, 700)
    text(x + 13, y + 49, command, 12, CODE)
    if selected:
        rect(x - 4, y - 4, w + 8, h + 8, 15, "none", WHITE, 2, layer="over")


def field(x, y, w, label, value):
    text(x, y + 16, label, 11, DIM)
    vx = x + width_of(label, 11) + 10
    rect(vx, y + 2, x + w - vx, 22, 6, INSET, LINE, 1)
    text(vx + 8, y + 17, value, 12, FG)


def switch(x, y, w, label, on=True, color=FILTERS):
    text(x, y + 16, label, 11, DIM)
    sx = x + w - 30
    rect(sx, y + 4, 30, 16, 8, color if on else INSET, color if on else LINE, 1, fo=0.85 if on else 1)
    circle(sx + (22 if on else 8), y + 12, 5.5, BG if on else DIM, layer="text")


NOTE = "#e4d3a0"   # notes: text that lives only in Matrix


def tab(x, y, kind, s):
    """A comment or a note, on top of its node like a tab. A comment is part of the bash,
    so it has the code's colors and a #. A note lives only in Matrix and has its own color."""
    tx, th = x + 12, 24
    top = y - th
    tw = width_of(s, 12) + (39 if kind == "note" else 35)
    d = (f"M {tx} {y + 1.5} L {tx} {top + 8} Q {tx} {top} {tx + 8} {top} L {tx + tw - 8} {top} "
         f"Q {tx + tw} {top} {tx + tw} {top + 8} L {tx + tw} {y + 1.5}")
    add("nodes", f'<path d="{d} Z" fill="{BODY}"/>')
    if kind == "note":
        add("nodes", f'<path d="{d} Z" fill="{NOTE}" fill-opacity="0.1"/>')
        add("nodes", f'<path d="{d}" fill="none" stroke="{NOTE}" stroke-opacity="0.5" stroke-width="1.2"/>')
        bx, by = tx + 10, top + 6.5
        add("text", f'<path d="M {bx} {by + 2} Q {bx} {by} {bx + 2} {by} L {bx + 10} {by} Q {bx + 12} {by} '
                    f'{bx + 12} {by + 2} L {bx + 12} {by + 7} Q {bx + 12} {by + 9} {bx + 10} {by + 9} L {bx + 5} '
                    f'{by + 9} L {bx + 2.5} {by + 11.5} L {bx + 2.5} {by + 9} Q {bx} {by + 9} {bx} {by + 7} Z" '
                    f'fill="none" stroke="{NOTE}" stroke-width="1.3" stroke-linejoin="round"/>')
        text(tx + 29, top + 16.5, s, 12, NOTE)
    else:
        add("nodes", f'<path d="{d}" fill="none" stroke="{EDGE}" stroke-width="1.2"/>')
        text(tx + 11, top + 16.5, "#", 12, DIM, 700)
        text(tx + 25, top + 16.5, s, 12, CODE)


def badge(x, y, s, color, layer=None):
    w = width_of(s, 11) + 16
    rect(x, y, w, 20, 10, color, color, 1, fo=0.12, so=0.45, layer=layer or "nodes")
    text(x + w / 2, y + 14, s, 11, color, 600, anchor="middle", layer=layer or "text")


def port(x, y, color, connected=True):
    if connected:
        circle(x, y, 6.5, color)
        circle(x, y, 2.6, BG)
    else:
        circle(x, y, 5.5, BODY, stroke=color, sw=1.6)


def bez(x1, y1, x2, y2):
    dx = max(36.0, abs(x2 - x1) * 0.5)
    return f"M {x1} {y1} C {x1 + dx} {y1}, {x2 - dx} {y2}, {x2} {y2}", (x1, y1, x1 + dx, y1, x2 - dx, y2, x2, y2)


def bez_at(pts, t):
    x1, y1, c1x, c1y, c2x, c2y, x2, y2 = pts
    u = 1 - t
    return (u ** 3 * x1 + 3 * u * u * t * c1x + 3 * u * t * t * c2x + t ** 3 * x2,
            u ** 3 * y1 + 3 * u * u * t * c1y + 3 * u * t * t * c2y + t ** 3 * y2)


def streak(pts, color, t0=0.12, t1=0.88, n=28):
    """Data moving along a cable right now: brighter and wider toward where it's going."""
    for i in range(n):
        a, b = t0 + (t1 - t0) * i / n, t0 + (t1 - t0) * (i + 1) / n
        (xa, ya), (xb, yb) = bez_at(pts, a), bez_at(pts, b)
        k = (i + 1) / n
        add("cables", f'<line x1="{xa:.1f}" y1="{ya:.1f}" x2="{xb:.1f}" y2="{yb:.1f}" '
                      f'stroke="{mix(color, WHITE, 0.6 * k)}" stroke-opacity="{0.15 + 0.8 * k:.2f}" '
                      f'stroke-width="{2.6 + 2.2 * k:.2f}" stroke-linecap="round"/>')
    hx, hy = bez_at(pts, t1)
    circle(hx, hy, 3.2, WHITE, 0.95, layer="cables")


def cable(x1, y1, x2, y2, kind, hovered=False, flowing=False, items=3):
    """Every kind of data has its own color and line: streams thick, values medium,
    lists beaded (item by item), statuses dashed."""
    d, pts = bez(x1, y1, x2, y2)
    color = {"stream": STREAM, "value": VALUE, "list": LIST, "status": STATUS}[kind]
    add("cables", f'<path d="{d}" fill="none" stroke="{color}" stroke-width="10" stroke-opacity="0.06" '
                  f'stroke-linecap="round"/>')
    if hovered:
        for wdt, op in ((16, 0.07), (10, 0.12), (6, 0.2)):
            add("cables", f'<path d="{d}" fill="none" stroke="{color}" stroke-width="{wdt}" '
                          f'stroke-opacity="{op}" stroke-linecap="round"/>')
    if kind == "stream":
        add("cables", f'<path d="{d}" fill="none" stroke="{color}" stroke-width="{4.2 if hovered else 3.6}" '
                      f'stroke-opacity="{1.0 if hovered else 0.85}" stroke-linecap="round"/>')
    elif kind == "value":
        add("cables", f'<path d="{d}" fill="none" stroke="{color}" stroke-width="2.6" stroke-opacity="0.9" '
                      f'stroke-linecap="round"/>')
    elif kind == "list":
        add("cables", f'<path d="{d}" fill="none" stroke="{color}" stroke-width="1.4" stroke-opacity="0.6"/>')
        for i in range(items):                  # one bead per item
            bx, by = bez_at(pts, (i + 1) / (items + 1))
            circle(bx, by, 4.6, color, 0.95, stroke=BG, sw=1.6, layer="cables")
    else:
        add("cables", f'<path d="{d}" fill="none" stroke="{color}" stroke-width="1.8" stroke-opacity="0.85" '
                      f'stroke-dasharray="6 5" stroke-linecap="round"/>')
    if flowing:   # data moving along it right now
        streak(pts, color)
    return pts


# ---------- document ----------
add("base", f'<rect width="{W}" height="{H}" fill="{BG}"/>')
add("base", f'<rect x="0" y="{TOP}" width="{CANVAS_R}" height="{HINT - TOP}" fill="url(#dots)"/>')
add("base", f'<rect x="0" y="{TOP}" width="{CANVAS_R}" height="{HINT - TOP}" fill="url(#vignette)"/>')

# ======== row 1: the doc's example, already run ========
Y1 = 232                                       # where row 1's main ports sit
# the script's input, on the left edge (nothing uses it in this script)
rect(36, 196, 52, 128, 14, PANEL, EDGE, 1.2)
text(62, 222, "in", 12, DIM, 600, anchor="middle")
port(88, 248, LIST, connected=False)
port(88, 290, STREAM, connected=False)

node(140, 176, 232, 158, SOURCES, "Read", "cat 'my logs'/*.log", icon_page)
tab(140, 176, "note", "copied here every night")      # only in Matrix
field(153, 246, 206, "files", "my logs/*.log")
badge(153, 290, "3 files", SOURCES)
port(372, Y1, STREAM)
port(372, 300, STATUS, connected=False)

node(462, 176, 252, 178, FILTERS, "Keep lines", "grep -i 'error'", icon_funnel, selected=True)
circle(693, 191, 8.5, BODY, stroke=MUTED, sw=1.4, layer="text")
text(693, 195, "?", 11, FG, 700, anchor="middle")
field(475, 246, 226, "text", "error")
switch(475, 278, 226, "ignore case", on=True)
badge(475, 316, "42 of 1,280", FILTERS)
port(462, Y1, STREAM)
port(714, Y1, STREAM)
port(714, 322, STATUS, connected=False)

node(808, 190, 172, 132, MATH, "Count lines", "wc -l", icon_count)
text(894, 296, "42", 30, FG, 700, anchor="middle")
port(808, Y1, STREAM)
port(980, Y1, STREAM)
port(980, 300, STATUS, connected=False)

# the script's output, on the right edge
rect(1268, 196, 52, 128, 14, PANEL, EDGE, 1.2)
text(1294, 222, "out", 12, DIM, 600, anchor="middle")
port(1268, 248, STREAM)
port(1268, 290, STATUS, connected=False)

c1 = cable(372, Y1, 462, Y1, "stream")
icon_pin(417, Y1 - 24, FG)
badge(392, Y1 + 12, "1,280", STREAM)
c2 = cable(714, Y1, 808, Y1, "stream", hovered=True)
cable(980, Y1, 1268, 248, "stream")
icon_check(20, Y1, FILTERS, 1.1)            # row 1 finished

# ======== row 2: running now, round 2 of 3 ========
FX, FY, FW, FH = 462, 496, 790, 206          # the For each frame
Y2 = FY + 96                                 # where row 2's main ports sit
node(140, FY + 40, 232, 168, SOURCES, "Find files", "'my logs'/*.log", icon_find)
tab(140, FY + 40, "comment", "archive the logs")      # written into logs.sh
field(153, FY + 110, 206, "in", "my logs")
field(153, FY + 140, 206, "match", "*.log")
badge(153, FY + 176, "3 files", SOURCES)
port(372, Y2, LIST)

# For each: a frame around the nodes it repeats
add("frames", f'<rect x="{FX}" y="{FY}" width="{FW}" height="{FH}" rx="18" fill="{FLOW}" fill-opacity="0.045" '
              f'stroke="{FLOW}" stroke-opacity="0.55" stroke-width="1.4"/>')
add("frames", f'<path d="M {FX} {FY + 30} L {FX} {FY + 18} Q {FX} {FY} {FX + 18} {FY} L {FX + FW - 18} {FY} '
              f'Q {FX + FW} {FY} {FX + FW} {FY + 18} L {FX + FW} {FY + 30} Z" fill="{FLOW}" fill-opacity="0.13"/>')
icon_loop(FX + 14, FY + 15, FLOW)
text(FX + 36, FY + 20, "For each", 14, FG, 700)
TX = FX + FW - 16 - width_of("60 s", 12)
text(FX + FW - 16, FY + 20, "60 s", 12, FLOW, 600, anchor="end")
circle(TX - 12, FY + 15.5, 6, stroke=FLOW, sw=1.4, layer="text")
path(f"M {TX - 12} {FY + 12} L {TX - 12} {FY + 15.5} L {TX - 9.5} {FY + 17}", FLOW, 1.4)
port(FX, Y2, LIST)
# the item this round is working on (the glob's order: api.log, app.log, worker.log)
rect(FX + 22, Y2 - 14, 122, 28, 14, VALUE, VALUE, 1, fo=0.12, so=0.5, layer="nodes")
text(FX + 22 + 61, Y2 + 4.5, "app.log", 12, VALUE, 600, anchor="middle")
port(FX + 144, Y2, VALUE)

NY = FY + 50
node(650, NY, 232, 112, FILES, "Compress", 'gzip -k -- "$f"', icon_squeeze)
switch(663, NY + 64, 206, "keep original", on=True, color=FILES)
icon_check(862, NY + 15, FILTERS)            # done this round
port(650, Y2, VALUE)
port(882, Y2, VALUE)
port(882, NY + 90, STATUS, connected=False)

node(992, NY, 232, 112, FILES, "Move", 'mv -- "$f.gz" archive/', icon_move, glow=FILES)
field(1005, NY + 64, 206, "to", "archive/")
add("text", f'<path d="M 1206 {NY + 9} A 6 6 0 1 1 1199.5 {NY + 15}" fill="none" stroke="{FILES}" '
            f'stroke-width="2" stroke-linecap="round"/>')   # working on it
port(992, Y2, VALUE)
port(1224, NY + 90, STATUS, connected=False)

cable(372, Y2, FX, Y2, "list")
cable(FX + 144, Y2, 650, Y2, "value")
cable(882, Y2, 992, Y2, "value")
badge(937 - (width_of("app.log.gz", 11) + 16) / 2, Y2 + 12, "app.log.gz", VALUE)   # the file Compress made

# the loop's backward cable, around the bottom of its frame, with the round counter
LY = FY + FH + 34
add("cables", f'<path d="M {FX + FW} {FY + FH - 36} C {FX + FW + 44} {FY + FH - 36}, {FX + FW + 44} {LY}, '
              f'{FX + FW - 40} {LY} L {FX + 40} {LY} C {FX - 44} {LY}, {FX - 44} {FY + FH - 36}, '
              f'{FX - 8} {FY + FH - 36}" fill="none" stroke="{FLOW}" stroke-width="1.8" stroke-opacity="0.7" '
              f'stroke-linecap="round"/>')
for ax in (FX + FW * 0.24, FX + FW * 0.76):
    path(f"M {ax + 4} {LY - 5} L {ax - 2} {LY} L {ax + 4} {LY + 5}", FLOW, 1.8, layer="cables")
path(f"M {FX - 14} {FY + FH - 42} L {FX - 6} {FY + FH - 36} L {FX - 14} {FY + FH - 30}", FLOW, 2,
     layer="cables")
rect(FX + FW / 2 - 34, LY - 13, 68, 26, 13, BG, FLOW, 1.4, layer="over")
text(FX + FW / 2, LY + 4.5, "2 / 3", 13, FLOW, 700, anchor="middle", layer="over")
add("frames", f'<rect x="12" y="{FY + 6}" width="4" height="{FH - 12}" rx="2" fill="{FILTERS}" '
              f'fill-opacity="0.9" filter="url(#softer)"/>')   # the row running now

# ======== hover: the data on the cable under the pointer ========
CX, CY = bez_at(c2, 0.5)
HX, HY, HW, HH = 640, 80, 284, 92
rect(HX, HY + 6, HW, HH, 10, "#000", fo=0.5, extra='filter="url(#blur)"', layer="over")
rect(HX, HY, HW, HH, 10, PANEL, STREAM, 1.2, so=0.6, layer="over")
text(HX + 14, HY + 22, "42 lines", 12, STREAM, 700, layer="over")
for i, line in enumerate(["12:00:04 ERROR db timeout", "12:03:10 Error: queue full", "12:07:44 error: 502 upstream"]):
    text(HX + 14, HY + 44 + i * 17, line, 12, MUTED, layer="over")
add("over", f'<path d="M {CX:.1f} {CY - 8:.1f} L {CX:.1f} {HY + HH:.1f}" stroke="{STREAM}" stroke-width="1" '
            f'stroke-opacity="0.5" stroke-dasharray="2 3"/>')
add("over", f'<path d="M {CX + 4:.1f} {CY - 2:.1f} l 0 20 l 5 -5 l 4 9 l 3 -1.5 l -4 -9 l 7 0 z" '
            f'fill="{WHITE}" stroke="{BG}" stroke-width="1.2"/>')

# ======== zoom control, bottom right of the canvas ========
ZX, ZY = 1172, HINT - 54
rect(ZX, ZY, 168, 32, 16, PANEL, EDGE, 1.2, layer="ui")
path(f"M {ZX + 14} {ZY + 16} L {ZX + 24} {ZY + 16}", FG, 1.8, layer="ui")
text(ZX + 62, ZY + 21, "100%", 12, MUTED, anchor="middle", layer="ui")
path(f"M {ZX + 98} {ZY + 16} L {ZX + 108} {ZY + 16} M {ZX + 103} {ZY + 11} L {ZX + 103} {ZY + 21}", FG, 1.8,
     layer="ui")
add("ui", f'<line x1="{ZX + 120}" y1="{ZY + 7}" x2="{ZX + 120}" y2="{ZY + 25}" stroke="{EDGE}"/>')
text(ZX + 144, ZY + 21, "Fit", 12, FG, anchor="middle", layer="ui")

# ======== the bar, across the top ========
rect(0, 0, W, TOP, 0, PANEL, layer="ui")
add("ui", f'<line x1="0" y1="{TOP}" x2="{W}" y2="{TOP}" stroke="#1c2b22"/>')
for i in range(3):
    for j in range(3):
        circle(26 + i * 9, 23 + j * 9, 2.6, FILTERS, (0.35, 1.0, 0.6)[(i + j) % 3], layer="ui")
text(64, 39, "logs.sh", 16, FG, 700, layer="ui")
text(64 + width_of("logs.sh", 16) + 12, 39, "~/scripts", 13, DIM, layer="ui")
BX, BW = 400, 720
rect(BX, 13, BW, 38, 10, INSET, "#2a4033", 1.2, layer="ui")
path(f"M {BX + 18} {32 - 5} L {BX + 23} {32} L {BX + 18} {32 + 5}", FILTERS, 2, layer="ui")
text(BX + 38, 37, "Type a word or a bash line", 14, DIM, layer="ui")
rect(BX + BW - 34, 22, 22, 20, 5, PANEL, EDGE, 1, layer="ui")
text(BX + BW - 23, 36, "a", 12, MUTED, 600, anchor="middle", layer="ui")
# a run is going: a spinner and the stop button
add("ui", f'<path d="M 1666 24 A 8 8 0 1 1 1658 32" fill="none" stroke="{FILTERS}" stroke-width="2.2" '
          f'stroke-linecap="round"/>')
rect(1690, 15, 48, 34, 9, RED, RED, 1.2, fo=0.1, so=0.7, layer="ui")
rect(1707, 25, 14, 14, 2.5, RED, layer="ui")

# ======== the Inspector: Keep lines ========
IX = CANVAS_R
rect(IX, TOP, W - IX, HINT - TOP, 0, PANEL, layer="ui")
add("ui", f'<line x1="{IX}" y1="{TOP}" x2="{IX}" y2="{HINT}" stroke="#1c2b22"/>')
L, R = IX + 24, W - 24
icon_funnel(L, 106, FILTERS, layer="ui")
text(L + 26, 113, "Keep lines", 20, FG, 700, layer="ui")
rect(R - 22, 103, 22, 18, 4, "none", MUTED, 1.4, layer="ui")
add("ui", f'<line x1="{R - 8}" y1="104" x2="{R - 8}" y2="120" stroke="{MUTED}" stroke-width="1.4"/>')
badge(R - 34 - width_of("filters", 11) - 16, 102, "filters", FILTERS, layer="ui")


def section(y, label, right=None, color=DIM):
    text(L, y, label, 12, DIM, layer="ui")
    if right:
        text(R, y, right, 12, color, 600, anchor="end", layer="ui")


section(166, "fields")
text(L, 196, "text", 13, MUTED, layer="ui")
rect(L + 110, 178, R - L - 110, 28, 7, INSET, LINE, 1, layer="ui")
text(L + 122, 197, "error", 13, FG, layer="ui")
text(L, 236, "ignore case", 13, MUTED, layer="ui")
rect(R - 36, 222, 36, 20, 10, FILTERS, FILTERS, 1, fo=0.85, layer="ui")
circle(R - 10, 232, 7, BG, layer="ui")

IN_LINES = ["12:00:01 started", "12:00:02 worker 1 ready", "12:00:04 ERROR db timeout",
            "12:00:05 retry 1", "12:00:07 db ok", "12:01:30 GET /api 200"]
OUT_LINES = [("12:00:04 ERROR db timeout", "ERROR"), ("12:03:10 Error: queue full", "Error"),
             ("12:07:44 error: 502 upstream", "error"), ("12:15:02 ERROR disk 91%", "ERROR"),
             ("12:21:39 error: retry 3 failed", "error"), ("12:30:11 Error: cert expires", "Error")]
BOX = 16 + 19 * len(IN_LINES)

y = 286
section(y, "in", "1,280 lines", STREAM)
rect(L, y + 10, R - L, BOX, 8, INSET, LINE, 1, layer="ui")
for i, line in enumerate(IN_LINES):
    text(L + 12, y + 32 + i * 19, line, 12, MUTED, layer="ui")

y += BOX + 42
section(y, "out", "42 lines", STREAM)
rect(L, y + 10, R - L, BOX, 8, INSET, LINE, 1, layer="ui")
for i, (line, word) in enumerate(OUT_LINES):
    at = line.index(word)
    rect(L + 12 + width_of(line[:at], 12) - 1, y + 20 + i * 19, width_of(word, 12) + 2, 17, 3, FILTERS,
         fo=0.22, layer="ui")
    text(L + 12, y + 32 + i * 19, line, 12, FG, layer="ui")

y += BOX + 42
section(y, "bash")
rect(L, y + 10, R - L, 38, 8, INSET, LINE, 1, layer="ui")
text(L + 12, y + 34, "grep -i 'error'", 14, CODE, layer="ui")

y += 82
section(y, "last run")
circle(L + 9, y + 29, 9, FILTERS, 0.16, stroke=FILTERS, sw=1.2, layer="ui")
path(f"M {L + 5} {y + 29} L {L + 8} {y + 32} L {L + 13.5} {y + 25.5}", FILTERS, 1.8, layer="ui")
text(L + 26, y + 34, "found lines", 13, FG, layer="ui")
text(R, y + 34, "exit 0 · 4 ms", 12, DIM, anchor="end", layer="ui")

# ======== hint line ========
rect(0, HINT, W, H - HINT, 0, PANEL, layer="ui")
add("ui", f'<line x1="0" y1="{HINT}" x2="{W}" y2="{HINT}" stroke="#1c2b22"/>')
text(24, HINT + 34, "stream · 42 lines from Keep lines to Count lines", 13, MUTED, layer="ui")
text(W - 24, HINT + 34, "click  show in Inspector", 13, VALUE, anchor="end", layer="ui")

# ---------- write it ----------
defs = f'''<linearGradient id="nodebody" x1="0" y1="0" x2="0" y2="1">
<stop offset="0" stop-color="#14211a"/><stop offset="1" stop-color="#0e1813"/></linearGradient>
<pattern id="dots" width="26" height="26" patternUnits="userSpaceOnUse">
<circle cx="13" cy="13" r="1.1" fill="#1d3026"/></pattern>
<radialGradient id="vignette" cx="0.45" cy="0.45" r="0.75">
<stop offset="0.55" stop-color="#000" stop-opacity="0"/><stop offset="1" stop-color="#000" stop-opacity="0.45"/>
</radialGradient>
<filter id="blur" x="-20%" y="-20%" width="140%" height="160%"><feGaussianBlur stdDeviation="9"/></filter>
<filter id="glow" x="-30%" y="-30%" width="160%" height="160%"><feGaussianBlur stdDeviation="10"/></filter>
<filter id="soft" x="-10%" y="-200%" width="120%" height="500%"><feGaussianBlur stdDeviation="4"/></filter>
<filter id="softer" x="-300%" y="-10%" width="700%" height="120%"><feGaussianBlur stdDeviation="2.5"/></filter>'''
svg = [f'<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{H}" viewBox="0 0 {W} {H}">',
       "<defs>", defs, "</defs>"]
DY = 24                                      # moves the canvas's content, not its background
for k in LAYERS:
    if k in ("frames", "shadows", "cables", "nodes", "text", "ports", "over"):
        svg += [f'<g transform="translate(0 {DY})">', *layers[k], "</g>"]
    else:
        svg += layers[k]
svg.append("</svg>")
Path(__file__).with_name("mockup.svg").write_text("\n".join(svg))
print("wrote", Path(__file__).with_name("mockup.svg"), f"{W}x{H}")
