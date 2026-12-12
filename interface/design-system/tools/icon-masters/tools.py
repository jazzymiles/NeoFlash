"""Tools and tool modifiers."""
import math
from kit import icon, fmt, COLOR, FREE


def _both(name, tool=None):
    """Register one drawing as the general icon and as the 18 / 20 px Tools palette glyph."""
    def deco(fn):
        icon(name)(fn)
        if tool:
            icon(tool, sizes=(18, 20))(fn)
        return fn
    return deco


# ── pointers ─────────────────────────────────────────────────────────────────────────────────────
# Classic arrow: the left edge is vertical, the right edge runs at 45°.
ARROW = [(4.5, 2.5), (4.5, 12.5), (7, 10.25), (8.75, 14), (10.25, 13.25), (8.5, 9.6), (11.5, 9.5)]


@_both('select', 'tool-select')
def _(g):
    g.axis(8.5, 8.5)
    g.poly(ARROW, close=True)
    g.poly(ARROW, fill=True)


@_both('subselect', 'tool-subselect')
def _(g):
    g.axis(8.5, 8.5)
    g.poly(ARROW, close=True)


@_both('hand', 'tool-hand')
def _(g):
    if g.s == 12:
        with g.native():                          # same hand, fingers two pixels wide
            g.path([('M', 3.5, 6.5), ('L', 3.5, 3.5), ('A', 4.5, 3.5, 1, 180, 360),
                    ('L', 5.5, 2.5), ('A', 6.5, 2.5, 1, 180, 360),
                    ('L', 7.5, 3.5), ('A', 8.5, 3.5, 1, 180, 360),
                    ('L', 9.5, 7.5), ('C', 9.5, 9.6, 8.4, 10.5, 6.6, 10.5),
                    ('C', 5.1, 10.5, 4.1, 9.8, 3.3, 8.4), ('L', 2.3, 6.8),
                    ('C', 1.95, 6.2, 2.2, 5.7, 2.75, 5.6), ('C', 3.1, 5.5, 3.4, 5.8, 3.5, 6.2)])
            g.line(5.5, 3.5, 5.5, 6)
            g.line(7.5, 3.5, 7.5, 6)
        return
    if g.s == 18:
        # Keep equal fingertips and a continuous outline around the thumb.
        with g.native():
            g.path([('M', 6.5, 10.5), ('L', 6.5, 4.5), ('A', 7.5, 4.5, 1, 180, 360),
                    ('L', 8.5, 3.5), ('A', 9.5, 3.5, 1, 180, 360),
                    ('L', 10.5, 4.5), ('A', 11.5, 4.5, 1, 180, 360),
                    ('L', 12.5, 11), ('C', 12.5, 13.5, 11.5, 15.5, 9.5, 15.5),
                    ('C', 7.5, 15.5, 6, 14.5, 5, 12.5), ('L', 4, 10.5),
                    ('C', 3.6, 9.7, 3.85, 9, 4.5, 8.9), ('C', 5.15, 8.8, 5.6, 9.3, 6.5, 10.5)], close=True)
            g.line(8.5, 4.5, 8.5, 9)
            g.line(10.5, 4.5, 10.5, 9)
        return
    g.axis(8.5, 8.5)
    g.path([('M', 5.5, 8.5), ('L', 5.5, 4.5), ('A', 6.5, 4.5, 1, 180, 360),          # index
            ('L', 7.5, 3.5), ('A', 8.5, 3.5, 1, 180, 360),                            # middle
            ('L', 9.5, 4.5), ('A', 10.5, 4.5, 1, 180, 360),                           # ring
            ('L', 11.5, 10), ('C', 11.5, 12.75, 10.25, 14.5, 8.25, 14.5),             # palm
            ('C', 6.25, 14.5, 5, 13.4, 4 + FREE, 11.25), ('L', 3 + FREE, 9.25),
            ('C', 2.55, 8.45, 2.9, 7.75, 3.6, 7.6), ('C', 4.1, 7.5, 4.5, 7.8, 4.75, 8.25),
            ('L', 5.5, 9.5)])
    g.line(7.5, 4.5, 7.5, 8)
    g.line(9.5, 4.5, 9.5, 8)


def _lasso(g):
    with g.rotate(-14, 8.5, 7):
        g.ellipse(8.5, 7, 5.25, 3.9)
    g.path([('M', 5.1, 10.1), ('C', 4.8, 12.2, 5.8, 13.9, 7.9, 14.3)])


@icon('lasso')
def _(g): _lasso(g)


@icon('tool-lasso', sizes=(18, 20))
def _(g): _lasso(g)


# ── drawing tools (drawn upright, shown turned 45°) ──────────────────────────────────────────────
def _pencil(g):
    with g.rotate(45):
        g.poly([(6.5, 1.25), (9.5, 1.25), (9.5, 10.75), (8, 14.5), (6.5, 10.75)], close=True)
        g.line(6.5, 4.25, 9.5, 4.25)


@_both('pencil', 'tool-pencil')
def _(g): _pencil(g)


# Bristles: round shoulders, pointed tip (upright, tip down).
DROP = [('M', 8, 8.5), ('C', 9.7, 8.5, 10.1, 10, 9.7, 11.5), ('C', 9.35, 12.9, 8.7, 14, 8, 15),
        ('C', 7.3, 14, 6.65, 12.9, 6.3, 11.5), ('C', 5.9, 10, 6.3, 8.5, 8, 8.5)]


def _brush(g):
    with g.rotate(45):
        g.line(8, 0.5, 8, 8.5)
        g.path(DROP, close=True)


@_both('brush', 'tool-brush')
def _(g): _brush(g)


@icon('brushes')
def _(g):
    with g.rotate(45):
        g.rect(6.5, 0.5, 9.5, 7)
        g.path([('M', 6.5, 7), ('L', 9.5, 7), ('C', 10.6, 8.6, 10.6, 10.6, 10, 12), ('C', 9.5, 13.3, 8.8, 14.5, 8, 15.5),
                ('C', 7.2, 14.5, 6.5, 13.3, 6, 12), ('C', 5.4, 10.6, 5.4, 8.6, 6.5, 7)], close=True)


def _dropper(g):
    with g.rotate(45):
        g.rect(6.5, 0.5, 9.5, 4, 1.25)
        g.line(5.25, 4.25, 10.75, 4.25)
        g.poly([(6.5, 4.25), (6.5, 11.5), (8, 14.75), (9.5, 11.5), (9.5, 4.25)])


@_both('eyedropper', 'tool-eyedropper')
def _(g): _dropper(g)


@icon('eyedropper16', sizes=(12, 16))
def _(g): _dropper(g)


def _eraser(g):
    g.line(7.5, 13.5, 13.5, 13.5)
    with g.rotate(45, 7.5, 7.5):
        g.rect(4.5, 2, 10.5, 13, 1)
        g.line(4.5, 8.5, 10.5, 8.5)


@_both('eraser', 'tool-eraser')
def _(g): _eraser(g)


def _nib(g, cx, top, w, h):
    """Pen nib pointing down: shoulders at 42 % of the height, a slit from the hole to the tip."""
    mid = top + h * 0.42
    g.poly([(cx, top), (cx + w, mid), (cx, top + h), (cx - w, mid)], close=True)
    g.circle(cx, mid, 1)
    g.line(cx, mid + 1, cx, top + h)


@icon('pen')
def _(g):
    g.axis(8.5, 8)
    _nib(g, 8.5, 2.5, 4, 11.5)


@icon('tool-pen', sizes=(18, 20))
def _(g):
    g.axis(8.5, 8)
    _nib(g, 8.5, 1.5, 4, 10)
    g.line(6, 14.5, 11, 14.5)


def _small_nib(g):
    with g.rotate(-135, 6.5, 9.5):
        g.poly([(6.5, 15), (9.25, 10.5), (6.5, 4), (3.75, 10.5)], close=True)
        g.line(6.5, 4, 6.5, 9.5)
        g.circle(6.5, 10.5, 0.9)


@icon('tool-pen-add')
def _(g):
    _small_nib(g)
    g.plus(12.5, 3.5, 2)


@icon('tool-pen-remove')
def _(g):
    _small_nib(g)
    g.line(10.5, 3.5, 14.5, 3.5)


@icon('tool-pen-convert')
def _(g):
    # Convert anchor point: a point with its two handles on top of a corner.
    g.axis(8.5, 8)
    g.rect(7.5, 2.5, 9.5, 4.5)
    g.line(4.5, 3.5, 7.5, 3.5)
    g.line(9.5, 3.5, 12.5, 3.5)
    g.dot(3.5, 3.5, 1)
    g.dot(13.5, 3.5, 1)
    g.line(7.75, 4.5, 4.5, 13.5)
    g.line(9.25, 4.5, 12.5, 13.5)


def _bucket(g):
    with g.at(7, 8.5):
        g.poly([(2.5, 8.5), (7, 4), (11.5, 8.5), (7, 13)], close=True)
        g.line(2.5, 8.5, 11.5, 8.5)               # the paint level
    if g.s == 18:
        with g.native():
            g.path([('M', 15, 10.5), ('C', 13.7, 12.4, 13.6, 15.5, 15, 15.5),
                    ('C', 16.4, 15.5, 16.3, 12.4, 15, 10.5)], close=True)
        return
    g.path([('M', 13.5, 9.5), ('C', 12.2, 11.4, 12.1, 13.5, 13.5, 13.5), ('C', 14.9, 13.5, 14.8, 11.4, 13.5, 9.5)], close=True)


@_both('bucket', 'tool-bucket')
def _(g): _bucket(g)


def _wand(g):
    with g.rotate(45, 6.5, 9.5):
        g.rect(5.5, 4.5, 7.5, 14.5)
    g.plus(12.5, 3.5, 2)


@icon('wand')
def _(g): _wand(g)


@icon('mod-magic-wand')
def _(g):
    # Classic magic wand: the wand is one ray of the sparkle at its tip.
    g.line(2.5, 13.5, 10.4, 5.6)
    g.line(11.5, 1.5, 11.5, 3)
    g.line(11.5, 6, 11.5, 7.5)
    g.line(8.5, 4.5, 10, 4.5)
    g.line(13, 4.5, 14.5, 4.5)
    g.line(12.6, 3.4, 13.6, 2.4)
    g.line(10.4, 3.4, 9.4, 2.4)
    g.line(12.6, 5.6, 13.6, 6.6)


# ── pencil modes ─────────────────────────────────────────────────────────────────────────────────
def _straighten(g): g.poly([(2.5, 12.5), (6.5, 4.5), (9.5, 10.5), (13.5, 3.5)])


def _smooth(g):
    g.path([('M', 2.5, 10.5), ('C', 5, 2.5, 6.5, 2.5, 8, 8), ('C', 9.5, 13.5, 11, 13.5, 13.5, 5.5)])


@icon('pencil-straighten')
def _(g): _straighten(g)


@icon('tool-straighten')
def _(g): _straighten(g)


@icon('pencil-smooth')
def _(g): _smooth(g)


@icon('tool-smooth')
def _(g): _smooth(g)


@icon('pencil-ink')
def _(g):
    g.poly([(2.5, 10), (4, 7), (5.5, 10), (7, 6.5), (8.5, 10), (10, 6.5), (11.5, 10), (13.5, 7)])


@icon('tool-ink')
def _(g):
    # A tilted ink bottle releases a drop towards the stroke.
    with g.rotate(135, 6.5, 6.5):
        g.path([('M', 5, 4), ('L', 3.5, 5), ('L', 3.5, 9.5),
                ('A', 4.5, 9.5, 1, 180, 90), ('L', 8.5, 10.5),
                ('A', 8.5, 9.5, 1, 90, 0), ('L', 9.5, 5),
                ('L', 8, 4), ('L', 8, 2.5), ('L', 5, 2.5)], close=True)
        g.line(4.5, 2.5, 8.5, 2.5)
    with g.rotate(0):
        g.path([('M', 12.5, 7.5), ('C', 11.9, 8.6, 11.25, 9.5, 11.25, 10.25),
                ('A', 12.5, 10.25, 1.25, 180, 0), ('C', 13.75, 9.5, 13.1, 8.6, 12.5, 7.5)], fill=True)
    g.line(2.5, 13.5, 13.5, 13.5)


@icon('tool-spray')
def _(g):
    # A side nozzle directs a triangular fan above the can's shoulder.
    with g.native():
        left, top, right, bottom, neck, nozzle, jet, spread, radius = {
            12: (1.5, 5.5, 6.5, 10.5, 2, 6, 3.5, 2, 0.75),
            16: (2.5, 6.5, 8.5, 14.5, 3, 8, 4.5, 2.75, 0.95),
            18: (2.5, 7.5, 9.5, 15.5, 4, 9.5, 5.5, 3.5, 1),
            20: (3.25, 7.75, 10.75, 17.25, 4, 10.5, 5.25, 3.25, 1.1),
        }[g.s]
        cx = (left + right) / 2
        cap = neck / 2
        if g.s == 12:
            g.rect(left, top, right, bottom, 1)
        else:
            shoulder = top + (2.5 if g.s == 20 else 2)
            g.path([('M', left, shoulder), ('L', cx - cap, top), ('L', cx + cap, top),
                    ('L', right, shoulder), ('L', right, bottom - g.w),
                    ('A', right - g.w, bottom - g.w, g.w, 0, 90),
                    ('A', left + g.w, bottom - g.w, g.w, 90, 180)], close=True)
            g.line(left, shoulder, right, shoulder)
        g.rect(cx - cap, math.floor(jet), cx + cap, math.ceil(top), fill=True)
        g.line(cx, jet, nozzle, jet)
        far = g.s - left
        g.dot((nozzle + far) / 2, jet, radius)
        for y in (jet - spread, jet, jet + spread):
            g.dot(far, y, radius)


# ── skeleton, 3D, decorative ─────────────────────────────────────────────────────────────────────
def _edge(g, a, ra, b, rb):
    """Line between two circles, from rim to rim."""
    d = math.hypot(b[0] - a[0], b[1] - a[1])
    ux, uy = (b[0] - a[0]) / d, (b[1] - a[1]) / d
    g.line(a[0] + ux * ra, a[1] + uy * ra, b[0] - ux * rb, b[1] - uy * rb)


@icon('armature')
def _(g):
    a, b, c = (4, 12), (8.5, 4.5), (13, 11)
    for p in (a, b, c):
        g.circle(p[0], p[1], 1.5)
    _edge(g, a, 1.5, b, 1.5)
    _edge(g, b, 1.5, c, 1.5)


@icon('tool-bone')
def _(g):
    a, b = (4.5, 11.5), (12, 4)
    g.circle(a[0], a[1], 2)
    g.circle(b[0], b[1], 1.5)
    ax = math.atan2(b[1] - a[1], b[0] - a[0])
    tip = (b[0] - 1.5 * math.cos(ax), b[1] - 1.5 * math.sin(ax))
    for s in (1, -1):
        t = ax + s * math.radians(72)
        g.line(a[0] + 2 * math.cos(t), a[1] + 2 * math.sin(t), tip[0], tip[1])


@icon('tool-bind')
def _(g):
    # A joint attached to two vertices along the same contour.
    with g.rotate(0):
        g.circle(8, 5, 2.25)
        for side in (-1, 1):
            _edge(g, (8, 5), 2.25, (8 + 4 * side, 11.75), 1.25)
            g.dot(8 + 4 * side, 11.75, 1.25)
        g.path([('M', 2, 10.5), ('C', 6, 13.5, 10, 13.5, 14, 10.5)])


@icon('tool-puppet')
def _(g):
    # A centred warp pin pulling a flexible surface upwards.
    with g.rotate(0):
        g.circle(8, 5, 3)
        g.dot(8, 5, 0.9)
        g.path([('M', 1.75, 10.5), ('C', 5.25, 10.5, 5.5, 8, 8, 8),
                ('C', 10.5, 8, 10.75, 10.5, 14.25, 10.5)])
        g.path([('M', 1.75, 14), ('C', 5.25, 14, 5.5, 11.5, 8, 11.5),
                ('C', 10.5, 11.5, 10.75, 14, 14.25, 14)])


@icon('tool-deco')
def _(g):
    if g.s == 12:
        with g.native():
            g.dot(6, 6, 0.75)
            for x, y in ((6, 3), (9, 6), (6, 9), (3, 6)):
                g.circle(x, y, 1.5)
        return
    g.circle(8, 8, 1.5)
    for x, y in ((8, 4), (12, 8), (8, 12), (4, 8)):
        g.circle(x, y, 1.5)


@icon('tool-polystar')
def _(g):
    pts = []
    for i in range(10):
        r = 5.9 if i % 2 == 0 else 2.5
        a = math.radians(-90 + 36 * i)
        pts.append((8 + r * math.cos(a), 8.4 + r * math.sin(a)))
    g.poly(pts, close=True)


@icon('tool-3d-rotate')
def _(g):
    g.circle(8, 8, 5.5)                           # a ball, its equator and the direction it turns
    g.ellipse(8, 8, 5.5, 2)
    g.chevron(9.5, 10, 'r', 1.5)


@icon('tool-3d-translate')
def _(g):
    # Fit the hub once and rotate all three rays, including the vertical one.
    g.axis(8.5, 8.5)
    for deg in (0, 120, 240):
        with g.rotate(deg, 8.5, 9):
            g.arrow(8.5, 9, 8.5, 3, 2)


@icon('tool-razor')
def _(g):
    # The two pieces of the clip share a slanted cut, with a projecting blade between them.
    with g.native():
        c = g.s / 2
        edge, top, offset, gap = {12: (1.5, 3.5, 0.75, 2), 16: (2.5, 4.5, 1, 2.25),
                                  18: (2.5, 4.5, 1.25, 2.5), 20: (2.75, 5.25, 1.5, 3)}[g.s]
        bottom = g.s - top
        g.poly([(edge, top), (c - gap + offset, top),
                (c - gap - offset, bottom), (edge, bottom)], close=True)
        g.poly([(g.s - edge, top), (c + gap + offset, top),
                (c + gap - offset, bottom), (g.s - edge, bottom)], close=True)
        dx = offset * (c - edge) / (c - top)
        g.line(c + dx, edge, c - dx, g.s - edge)


@icon('tool-oval-primitive')
def _(g):
    g.ellipse(8, 8, 5.5, 4.5)
    g.dot(8, 8, 1)
    g.dot(13.5, 8, 1.25)


@icon('tool-rect-primitive')
def _(g):
    # Only the editable corner is rounded. Its control sits on the curve.
    with g.native():
        l, t, radius = {12: (1.5, 2.5, 3), 16: (2.5, 3.5, 4), 18: (2.5, 3.5, 4.5), 20: (3.25, 4.25, 5)}[g.s]
        r, b = g.s - l, g.s - t
        g.path([('M', l, t), ('A', r - radius, t + radius, radius, 270, 360),
                ('L', r, b), ('L', l, b)], close=True)
        inset = radius * (1 - 1 / math.sqrt(2))
        g.dot(r - inset, t + inset, g.s / 10)


@icon('tool-snap')
def _(g):
    g.path([('M', 3.5, 2.5), ('L', 3.5, 8), ('A', 8, 8, 4.5, 180, 0), ('L', 12.5, 2.5), ('L', 9.5, 2.5),
            ('L', 9.5, 8), ('A', 8, 8, 1.5, 0, 180), ('L', 6.5, 2.5)], close=True)
    g.line(3.5, 5.5, 6.5, 5.5)
    g.line(9.5, 5.5, 12.5, 5.5)


@icon('trace-bitmap')
def _(g):
    if g.s == 12:
        with g.native():
            g.rect(1.5, 1.5, 5.5, 5.5)
            g.plus(3.5, 3.5, 2)
            g.arc(10, 10, 4, 180, 270)
            g.dot(6, 10, 1)
            g.dot(10, 6, 1)
        return
    g.rect(2.5, 2.5, 8.5, 8.5)
    g.line(5.5, 2.5, 5.5, 8.5)
    g.line(2.5, 5.5, 8.5, 5.5)
    g.path([('A', 13.5, 13.5, 6, 180, 270)])
    g.dot(7.5, 13.5, 1.25)
    g.dot(13.5, 7.5, 1.25)


@icon('debug')
def _(g):
    g.axis(8.5, 8.5)
    g.rect(5.5, 5.5, 11.5, 13.5, 3)
    g.line(8.5, 7.5, 8.5, 13.5)
    for y, dx in ((8.5, 2.5), (11.5, 2)):
        g.line(5.5, y, 5.5 - dx, y)
        g.line(11.5, y, 11.5 + dx, y)
    g.line(6.5, 5.5, 5.5, 3.5)
    g.line(10.5, 5.5, 11.5, 3.5)


@icon('filter')
def _(g): g.poly([(2.5, 3.5), (13.5, 3.5), (9.5, 8.5), (9.5, 13), (6.5, 11.5), (6.5, 8.5)], close=True)


# ── tool modifiers ───────────────────────────────────────────────────────────────────────────────
# These follow the glyphs the editor paints for the same options (ui_icons.rs, ToolModifierGlyph),
# which are the classic Flash ones. The editor adds the menu corner itself.
@icon('mod-object-drawing')
def _(g):
    # An object in its bounding box.
    g.rect(2.5, 2.5, 13.5, 13.5)
    for x in (1, 12):
        for y in (1, 12):
            g.rect(x, y, x + 3, y + 3, fill=True)
    g.circle(8, 8, 3.5)


@icon('mod-gap-size')
def _(g):
    # A contour that is not closed: the gap the bucket may bridge.
    g.arc(8, 8, 5, -10, 280)


# Brush modes: a square object and a round blob of paint.
SQ = (2.5, 2.5, 10.5, 10.5)
BLOB = (10, 10, 3.5)


def _blob_outside(g, edge):
    """The part of the blob outside the square, cut along x = y = edge.

    10.5 is the outline's own axis (the blob slides under the line), 11 leaves the line as a clear channel.
    """
    d = edge - BLOB[0]
    a = math.degrees(math.atan2(math.sqrt(BLOB[2] ** 2 - d * d), d))
    with g.at(BLOB[0], BLOB[1]):
        g.path([('A', BLOB[0], BLOB[1], BLOB[2], -a, 90 + a), ('L', edge, edge)], fill=True)


def _blob_inside(g):
    """The quarter of the blob that lies on the square."""
    with g.at(BLOB[0], BLOB[1]):
        g.path([('M', 10, 10), ('L', 6.5, 10), ('A', BLOB[0], BLOB[1], BLOB[2], 180, 270)], fill=True)


@icon('mod-brush-normal')
def _(g):
    # Foreground paint obscures the corner and projects into the object.
    g.rect(*SQ)
    with g.at(9.5, 9.5):
        g.circle(9.5, 9.5, 4, fill=True)


@icon('mod-brush-paint-fills')
def _(g):
    # Paint covers fills, lines stay: the outline shows through the blob.
    g.poly([(10.5, 6), (10.5, 2.5), (2.5, 2.5), (2.5, 10.5), (6, 10.5)])
    _blob_inside(g)
    _blob_outside(g, 11)


@icon('mod-brush-paint-behind')
def _(g):
    # A clear channel around the corner makes its foreground position visible.
    with g.native():
        start, corner, radius = {12: (1.5, 7.5, 3), 16: (2.5, 10.5, 3.5), 18: (2.5, 11.5, 4), 20: (3.25, 12.75, 4.5)}[g.s]
        g.rect(start, start, corner, corner)
        offset = g.w * 1.5
        a = math.degrees(math.acos(offset / radius))
        g.path([('A', corner, corner, radius, -a, 90 + a),
                ('L', corner + offset, corner + offset)], fill=True)


def _brush_frame(g, selection=False):
    # Use one local centre on each grid for all object modes.
    c = g.s / 2
    l = {12: 1.5, 16: 2.5, 18: 2.5, 20: 3.25}[g.s]
    r = g.s - l
    if selection:
        g.dash_rect(l, l, r, r, 3)
    else:
        g.rect(l, l, r, r)
    return c, {12: 2, 16: 3, 18: 3, 20: 3.5}[g.s]


@icon('mod-brush-paint-selection')
def _(g):
    with g.native():
        c, r = _brush_frame(g, selection=True)
        g.circle(c, c, r, fill=True)


@icon('mod-brush-paint-inside')
def _(g):
    with g.native():
        c, r = _brush_frame(g)
        g.circle(c, c, r, fill=True)


@icon('mod-brush-size')
def _(g):
    if g.s == 18:
        with g.native():
            for x, r in ((3, 1), (7, 2), (13, 3)):
                g.dot(x, 9, r)
        return
    g.dot(3, 8, 1)
    g.circle(6.5, 8, 1.5, fill=True)
    g.circle(11.5, 8, 2.5, fill=True)


@icon('mod-brush-shape')
def _(g):
    g.circle(5, 8, 3, fill=True)
    g.rect(9, 5, 14, 11, fill=True)


@icon('mod-eraser-mode')
def _(g):
    # What the eraser removes: the outline and the fill of an object.
    with g.native():
        c, r = _brush_frame(g)
        g.rect(c - r, c - r, c + r, c + r, fill=True)


@icon('mod-eraser-shape')
def _(g):
    g.circle(5, 8, 2.5)
    g.rect(9.5, 5.5, 13.5, 10.5)


@icon('mod-eraser-size')
def _(g):
    g.circle(4, 8, 1.5)
    g.circle(10.5, 8, 3)


@icon('mod-faucet')
def _(g):
    if g.s == 18:
        with g.native():
            g.path([('M', 3.5, 5.5), ('A', 10.5, 9.5, 4, 270, 360), ('L', 14.5, 10.5),
                    ('L', 11.5, 10.5), ('L', 11.5, 8.5), ('L', 3.5, 8.5)], close=True)
            g.line(7.5, 5.5, 7.5, 2.5)
            g.line(5.5, 2.5, 9.5, 2.5)
            g.dot(13, 14.5, 1.25)
        return
    g.path([('M', 2.5, 4.5), ('L', 8.5, 4.5), ('A', 8.5, 7.5, 3, 270, 360), ('L', 11.5, 9.5), ('L', 8.5, 9.5),
            ('L', 8.5, 7.5), ('L', 2.5, 7.5)], close=True)
    g.line(5.5, 4.5, 5.5, 2.5)
    g.line(3.5, 2.5, 7.5, 2.5)
    g.dot(10, 12.5, 1)


@icon('mod-lasso-polygon')
def _(g):
    # Lasso drawn with straight segments.
    g.poly([(2.5, 11.5), (4.5, 3), (13, 4), (13.5, 10.5), (8, 13.5)], close=True)


@icon('mod-slice-merge-fills')
def _(g):
    # A diagonal slice releases a solid fragment from the outlined shape.
    g.poly([(2.5, 2.5), (9.5, 2.5), (5.5, 13.5), (2.5, 13.5)], close=True)
    g.poly([(12, 3), (14, 3), (14, 13), (8, 13)], fill=True)


@icon('mod-touch-selects')
def _(g):
    # A marquee that only touches a shape still selects it.
    g.rect(7.5, 2.5, 13.5, 8.5)
    g.dash_rect(2.5, 6.5, 9.5, 13.5, 3)


@icon('mod-settings')
def _(g):
    # Magic wand settings: the wand and two sliders.
    g.line(2.5, 12.5, 8.4, 6.6)
    g.line(9.5, 2.5, 9.5, 4)
    g.line(11, 5.5, 12.5, 5.5)
    g.line(6.5, 5.5, 8, 5.5)
    g.line(9.5, 7, 9.5, 8.5)
    g.line(8.5, 11.5, 14.5, 11.5)
    g.line(8.5, 13.5, 14.5, 13.5)
    g.dot(10.5, 11.5, 1)
    g.dot(12.5, 13.5, 1)


# ── gradient transform keeps its gradient fill ───────────────────────────────────────────────────
@icon('gradient-transform')
def _(g):
    l, t, r, b = g.X(2.5), g.Y(4.5), g.X(13.5), g.Y(11.5)
    x0, x1, y0, y1 = g.X(4.5), g.X(11.5), g.Y(2.5), g.Y(13.5)
    box = 'M %s %s L %s %s L %s %s L %s %s Z' % tuple(fmt(v) for v in (l, t, r, t, r, b, l, b))
    bars = 'M %s %s L %s %s M %s %s L %s %s' % tuple(fmt(v) for v in (x0, y0, x0, y1, x1, y0, x1, y1))
    gid = 'nf_gradient_transform_%d' % g.s
    g.raw('<path d="%s" fill="url(#%s)" stroke-width="%s" stroke-linecap="round" stroke-linejoin="round" stroke="%s"/>'
          % (box, gid, fmt(g.w), COLOR))
    g.raw('<path d="%s" stroke-width="%s" stroke-linecap="round" stroke-linejoin="round" stroke="%s"/>' % (bars, fmt(g.w), COLOR))
    g.raw('<defs>\n<linearGradient id="%s" x1="%s" y1="%s" x2="%s" y2="%s" gradientUnits="userSpaceOnUse">\n'
          '<stop stop-color="#5D677A"/>\n<stop offset="1" stop-color="#5D677A" stop-opacity="0.08"/>\n</linearGradient>\n</defs>'
          % (gid, fmt(l), fmt(t), fmt(r), fmt(t)))


# ── 18 / 20 px Tools palette glyphs that have no 16 px twin ───────────────────────────────────────────
@icon('tool-line', sizes=(18, 20))
def _(g):
    g.line(4.2, 11.8, 11.8, 4.2)
    g.dot(3.5, 12.5, 1.25)
    g.dot(12.5, 3.5, 1.25)


@icon('tool-oval', sizes=(18, 20))
def _(g): g.ellipse(8, 8, 5.5, 4.5)


@icon('tool-rect', sizes=(18, 20))
def _(g): g.rect(2.5, 3.5, 13.5, 12.5, 1)


@icon('tool-text', sizes=(18, 20))
def _(g):
    g.axis(8.5, 8.5)
    g.poly([(3.5, 4.5), (3.5, 3.5), (13.5, 3.5), (13.5, 4.5)])
    g.line(8.5, 3.5, 8.5, 13.5)
    g.line(6.5, 13.5, 10.5, 13.5)


@icon('tool-transform', sizes=(18, 20))
def _(g):
    g.rect(4.5, 4.5, 11.5, 11.5)
    for x in (3, 10):
        for y in (3, 10):
            g.rect(x, y, x + 3, y + 3, fill=True)
    g.circle(8, 8, 1)


@icon('tool-gradient', sizes=(18, 20))
def _(g):
    g.rect(2.5, 4.5, 10.5, 13.5, 1)
    g.line(4.5, 7, 4.5, 11)
    g.line(6.5, 9, 11.9, 3.6)
    g.circle(12.75, 2.75, 1.25, fill=True)
