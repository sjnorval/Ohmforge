"""Slabvolt logo geometry + SVG helpers. Everything is polygons / font outlines -> exact."""
from shapely.geometry import Polygon, MultiPolygon, box
from shapely.ops import unary_union
from shapely import affinity
from fontTools.ttLib import TTFont
from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen

# ------------------------------------------------------------------ geometry
def chamfer(g, c, ci=None):
    """Chamfer convex corners by c (and concave corners by ci)."""
    g = g.buffer(-c, join_style=2).buffer(c, join_style=3)
    if ci:
        g = g.buffer(ci, join_style=2).buffer(-ci, join_style=3)
    return g

def U(*gs):
    return unary_union(gs)

def letter(ch, h=110, t=22, w=76, c=8, ci=None):
    """Chunky geometric capital on a 'w' x 'h' cell, stroke t, octagonal chamfers c."""
    m = h / 2
    if ch == 'S':
        g = U(box(0, 0, w, t), box(0, 0, t, m + t / 2), box(0, m - t / 2, w, m + t / 2),
              box(w - t, m - t / 2, w, h), box(0, h - t, w, h))
        g = chamfer(g, c)
    elif ch == 'L':
        g = chamfer(U(box(0, 0, t, h), box(0, h - t, w, h)), c)
    elif ch == 'A':
        g = U(box(0, 0, t, h), box(w - t, 0, w, h), box(0, 0, w, t), box(0, m - t / 2 + 6, w, m + t / 2 + 6))
        g = chamfer(g, c)
        k = 18
        g = g.difference(Polygon([(-1, -1), (k, -1), (-1, k)])).difference(Polygon([(w + 1, -1), (w - k, -1), (w + 1, k)]))
    elif ch == 'B':
        g = U(box(0, 0, t, h), box(0, 0, w, t), box(0, m - t / 2, w, m + t / 2), box(0, h - t, w, h),
              box(w - t, 0, w, h))
        g = chamfer(g, c)
        n = 10
        g = g.difference(Polygon([(w + 1, m - n - 1), (w - n, m), (w + 1, m + n + 1)]))
    elif ch == 'V':
        s = t * 1.15
        g = Polygon([(0, 0), (s, 0), (w / 2, h * 0.64), (w - s, 0), (w, 0), (w - s * 0.9, h), (s * 0.9, h)])
        g = chamfer(g, c * 0.8)
    elif ch == 'O':
        g = box(0, 0, w, h).difference(box(t, t, w - t, h - t))
        g = chamfer(g, c, ci=c * 0.6)
    elif ch == 'T':
        g = chamfer(U(box(0, 0, w, t), box(w / 2 - t / 2 - 2, 0, w / 2 + t / 2 + 2, h)), c)
    else:
        raise ValueError(ch)
    return g

WIDTHS = dict(S=76, L=64, A=76, B=76, V=84, O=76, T=76)

def wordmark(h=110, t=22, c=8, sp=10, split_gap=None, roles=('primary', 'accent')):
    """SLAB / VOLT as list of (geom, role). Returns items, (w,h)."""
    items, x = [], 0
    k = h / 110
    word = 'SLABVOLT'
    for i, ch in enumerate(word):
        w = WIDTHS[ch] * k
        g = letter(ch, h=h, t=t, w=w, c=c)
        items.append((affinity.translate(g, x, 0), roles[0] if i < 4 else roles[1]))
        x += w + sp
        if i == 3 and split_gap:
            x += split_gap
    return items, (x - sp, h)

BOLT = [(50, 0), (6, 68), (40, 68), (24, 120), (94, 40), (58, 40), (86, 0)]

def bolt(height, cx=0, cy=0):
    g = Polygon(BOLT)
    g = affinity.scale(g, height / 120, height / 120, origin=(0, 0))
    b = g.bounds
    return affinity.translate(g, cx - (b[0] + b[2]) / 2, cy - (b[1] + b[3]) / 2)

def mark_A():
    """Slab block, bolt cut through it. 200x150 slab, bolt overshoots."""
    W, H = 210, 150
    slab = chamfer(box(0, 0, W, H), 20)
    b = bolt(H + 56, W / 2, H / 2)
    cut = b.buffer(9, join_style=2)
    pieces = slab.difference(cut)
    return [(pieces, 'primary'), (b, 'accent')]

def mark_B():
    """Stacked blocky S over V."""
    W, H, t, gap = 160, 104, 26, 12
    S = chamfer(letter('S', h=H, t=t, w=W, c=1), 12)
    V = Polygon([(0, 0), (44, 0), (W / 2, H * 0.68), (W - 44, 0), (W, 0), (W - 52, H), (52, H)])
    V = chamfer(V, 9)
    V = affinity.translate(V, 0, H + gap)
    return [(S, 'primary'), (V, 'accent')]

def mark_C(pins='full', t=16, a=70):
    """Volt symbol in four corner brackets with schematic pins."""
    S = 220
    br = []
    for (x, y, sx, sy) in [(0, 0, 1, 1), (S, 0, -1, 1), (0, S, 1, -1), (S, S, -1, -1)]:
        l = U(box(0, 0, a, t), box(0, 0, t, a))
        l = affinity.scale(l, sx, sy, origin=(0, 0))
        br.append(affinity.translate(l, x, y))
    brackets = U(*br)
    pl = {'full': 60, 'short': 30, 'none': 0}[pins]
    pins_ = []
    for y in (S * 0.40, S * 0.60) if pl else ():
        pins_.append(box(-pl, y - 4, 24, y + 4))
        pins_.append(box(S - 24, y - 4, S + pl, y + 4))
        pins_.append(box(-pl - 14, y - 8, -pl, y + 8))
        pins_.append(box(S + pl, y - 8, S + pl + 14, y + 8))
    bl = bolt(S * 0.74, S / 2, S / 2)
    return [(brackets, 'primary'), (U(*pins_) if pins_ else Polygon(), 'dim'), (bl, 'accent')]

def bounds(items):
    g = unary_union([i[0] for i in items])
    return g.bounds

def place(items, x, y, scale=1.0, anchor='lt'):
    """Scale about origin of bounds, put bounds left/top at (x,y)."""
    b = bounds(items)
    out = []
    for g, r in items:
        g2 = affinity.translate(g, -b[0], -b[1])
        g2 = affinity.scale(g2, scale, scale, origin=(0, 0))
        out.append((affinity.translate(g2, x, y), r))
    return out, ((b[2] - b[0]) * scale, (b[3] - b[1]) * scale)

def fit(items, x, y, w, h, align='c'):
    """Fit items inside box (x,y,w,h), centred."""
    b = bounds(items)
    bw, bh = b[2] - b[0], b[3] - b[1]
    s = min(w / bw, h / bh)
    out, (pw, ph) = place(items, 0, 0, s)
    return place_raw(out, x + (w - pw) / 2, y + (h - ph) / 2), s, (pw, ph)

def place_raw(items, dx, dy):
    return [(affinity.translate(g, dx, dy), r) for g, r in items]

# ------------------------------------------------------------------ svg
def path_d(g):
    polys = [g] if isinstance(g, Polygon) else list(g.geoms) if hasattr(g, 'geoms') else []
    parts = []
    for p in polys:
        if not isinstance(p, Polygon) or p.is_empty:
            continue
        for ring in [p.exterior, *p.interiors]:
            pts = list(ring.coords)[:-1]
            parts.append('M' + ' L'.join(f'{x:.2f} {y:.2f}' for x, y in pts) + ' Z')
    return ' '.join(parts)

def poly(g, fill, stroke=None, sw=0):
    d = path_d(g)
    if not d:
        return ''
    s = f' stroke="{stroke}" stroke-width="{sw}" stroke-linejoin="miter" stroke-miterlimit="10"' if stroke else ''
    return f'<path d="{d}" fill="{fill}" fill-rule="evenodd"{s}/>'

_font = TTFont('/workspace/slabvolt-brand/JBM.ttf')
_gs = _font.getGlyphSet()
_cmap = _font.getBestCmap()

def text(s, x, y, size, fill, anchor='start', spacing=0.0, bold=0.0):
    """Text as outlines. y = baseline. spacing in em. bold = extra stroke width (px)."""
    k = size / 1000
    adv = lambda ch: _font['hmtx'][_cmap[ord(ch)]][0] * k + spacing * size
    total = sum(adv(ch) for ch in s) - spacing * size
    if anchor == 'middle':
        x -= total / 2
    elif anchor == 'end':
        x -= total
    ds = []
    for ch in s:
        gn = _cmap[ord(ch)]
        pen = SVGPathPen(_gs)
        _gs[gn].draw(TransformPen(pen, (k, 0, 0, -k, x, y)))
        ds.append(pen.getCommands())
        x += adv(ch)
    st = f' stroke="{fill}" stroke-width="{bold}" stroke-linejoin="miter"' if bold else ''
    return f'<path d="{" ".join(ds)}" fill="{fill}"{st}/>'

def text_w(s, size, spacing=0.0):
    k = size / 1000
    return sum(_font['hmtx'][_cmap[ord(ch)]][0] * k + spacing * size for ch in s) - spacing * size

def svg_doc(w, h, body, bg):
    return (f'<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">'
            f'<rect width="{w}" height="{h}" fill="{bg}"/>{body}</svg>')

def corner_brackets(x, y, w, h, a, t, color):
    g = []
    for (cx, cy, sx, sy) in [(x, y, 1, 1), (x + w, y, -1, 1), (x, y + h, 1, -1), (x + w, y + h, -1, -1)]:
        l = U(box(0, 0, a, t), box(0, 0, t, a))
        l = affinity.translate(affinity.scale(l, sx, sy, origin=(0, 0)), cx, cy)
        g.append(poly(l, color))
    return ''.join(g)
