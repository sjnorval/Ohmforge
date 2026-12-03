#!/usr/bin/env python3
"""Generate the Ohmforge brand art: SVGs, PNG sizes and the Windows .ico.

Original vector artwork with hand-built geometry (no trace or embed of any
raster). The letters are built from polygons, so the SVGs need no font.

    python3 -m venv .venv && .venv/bin/pip install shapely cairosvg pillow
    .venv/bin/python assets/brand/tools/build_brand.py assets/brand

Writes ohmforge-{icon,mark,stacked,horizontal,splash}.svg, ohmforge.ico and
png/ under the brand folder. When the output directory is named `brand`
(the repo path `assets/brand`), also refreshes the web favicons,
`social-preview.png` (1280x640) in `assets/`, and the mdBook favicon in
`docs/theme/`. `shapely` is needed for the SVGs; `cairosvg` and `Pillow`
add the raster outputs. Licence: CC-BY-SA-4.0.
"""
import random
import sys
from pathlib import Path

from shapely.geometry import MultiPolygon, Polygon, box
from shapely.ops import unary_union
from shapely import affinity

MAGENTA = "#ff2bd6"
CYAN = "#19f0ff"
WHITE = "#f4f4f6"
INK = "#060608"

CAP = 66.0   # cap height of the wordmark glyphs
STEM = 16.0  # stem width
TRACK = 7.0  # letter gap


def octagon(w, h, c):
    return Polygon([(c, 0), (w - c, 0), (w, c), (w, h - c), (w - c, h), (c, h), (0, h - c), (0, c)])


def ring(w, h, c_out, c_in, stem=STEM):
    return octagon(w, h, c_out).difference(
        affinity.translate(octagon(w - 2 * stem, h - 2 * stem, c_in), stem, stem))


def glyph(ch):
    H = CAP
    s = STEM
    if ch == "O":
        w = 54
        return w, ring(w, H, 17, 7)
    if ch == "H":
        w = 52
        return w, unary_union([box(0, 0, s, H), box(w - s, 0, w, H), box(0, 25, w, 41)])
    if ch == "M":
        w = 72
        poly = Polygon([(0, H), (0, 0), (18, 0), (36, 33), (54, 0), (w, 0), (w, H),
                        (w - s, H), (w - s, 26), (42, 52), (30, 52), (s, 26), (s, H)])
        return w, poly
    if ch == "F":
        w = 46
        return w, unary_union([box(0, 0, s, H), box(0, 0, w, s), box(0, 25, w - 8, 41)])
    if ch == "R":
        w = 58
        bowl = ring(w, 44, 15, 6)
        bowl = bowl.difference(box(0, 0, 0, 0))
        stem_ = box(0, 0, s, H)
        leg = Polygon([(w - 2 * s + 2, 40), (w - s + 2, 40), (w, 50), (w, H), (w - s, H), (w - s, 52)])
        return w, unary_union([bowl, stem_, leg])
    if ch == "G":
        w = 54
        r = ring(w, H, 17, 7)
        r = r.difference(box(w / 2, s, w + 1, 31))
        bar = box(w / 2 - 2, 31, w, 31 + 15)
        return w, unary_union([r, bar])
    if ch == "E":
        w = 46
        return w, unary_union([box(0, 0, s, H), box(0, 0, w, s), box(0, 25, w - 6, 41), box(0, H - s, w, H)])
    raise KeyError(ch)


def poly_path(geom, ndigits=2):
    polys = list(geom.geoms) if isinstance(geom, MultiPolygon) else [geom]
    parts = []
    for p in polys:
        for ring_ in [p.exterior, *p.interiors]:
            pts = list(ring_.coords)[:-1]
            parts.append("M" + " L".join(f"{round(x, ndigits):g} {round(y, ndigits):g}" for x, y in pts) + " Z")
    return " ".join(parts)


def word(text, x0=0.0, y0=0.0, scale=1.0):
    """Return (list of (char, path d) in final coordinates, total width)."""
    x = 0.0
    out = []
    for ch in text:
        w, g = glyph(ch)
        g = affinity.translate(g, x, 0)
        g = affinity.scale(g, scale, scale, origin=(0, 0))
        g = affinity.translate(g, x0, y0)
        out.append((ch, poly_path(g)))
        x += w + TRACK
    return out, (x - TRACK) * scale


def word_width(text):
    return sum(glyph(c)[0] for c in text) + TRACK * (len(text) - 1)


# ---------------------------------------------------------------- the mark
# Drawn in a 256 x 256 box. Omega: chamfered arch, a centre cut, two feet.
ARCH_L = "M121 44 H86 L54 76 V152 L88 192 V212 H20"
ARCH_R = "M135 44 H170 L202 76 V152 L168 192 V212 H236"


def omega(stroke_w, color, dx=0.0, dy=0.0, extra=""):
    t = f' transform="translate({dx:g} {dy:g})"' if dx or dy else ""
    return (f'<g{t} fill="none" stroke="{color}" stroke-width="{stroke_w:g}" '
            f'stroke-linejoin="miter" stroke-miterlimit="4" stroke-linecap="butt"{extra}>'
            f'<path d="{ARCH_L}"/><path d="{ARCH_R}"/></g>')


def spine(sw=6, y0=14, y1=242, ring_y=104, ring_r=11, bg=INK):
    return (f'<path d="M128 {y0} V{ring_y - ring_r} M128 {ring_y + ring_r} V{y1}" '
            f'fill="none" stroke="{CYAN}" stroke-width="{sw:g}"/>'
            f'<circle cx="128" cy="{ring_y}" r="{ring_r}" fill="none" stroke="{MAGENTA}" stroke-width="{sw:g}"/>')


def brackets(sw=6, n=26, inset=6, m_len=None):
    a, b = inset, 256 - inset
    tl = f"M{a} {a + n} V{a} H{a + n}"
    tr = f"M{b - n} {a} H{b} V{a + n}"
    bl = f"M{a} {b - n} V{b} H{a + n}"
    br = f"M{b - n} {b} H{b} V{b - n}"
    return (f'<g fill="none" stroke-width="{sw:g}" stroke-linecap="butt">'
            f'<path d="{tl} {tr}" stroke="{CYAN}"/><path d="{bl} {br}" stroke="{MAGENTA}"/></g>')


def traces():
    """Thin circuit traces off the right side and left foot (full mark only)."""
    return (
        f'<g fill="none" stroke-width="4" stroke-linecap="butt" stroke-linejoin="miter">'
        f'<path d="M206 108 H224 L236 96 H244" stroke="{CYAN}"/><circle cx="249" cy="96" r="4.5" stroke="{CYAN}"/>'
        f'<path d="M200 136 H228 L236 144 H244" stroke="{MAGENTA}"/><circle cx="249" cy="144" r="4.5" stroke="{MAGENTA}"/>'
        f'<path d="M50 130 H30 L20 120 H12" stroke="{MAGENTA}"/><circle cx="7" cy="120" r="4.5" stroke="{MAGENTA}"/>'
        f'<path d="M54 100 H34 L24 90 H12" stroke="{CYAN}"/><circle cx="7" cy="90" r="4.5" stroke="{CYAN}"/>'
        f'</g>')


def mark_group(detail=True, bg=INK):
    """Mark artwork in the 256 box (no tile). detail=False drops traces/brackets."""
    g = []
    if detail:
        g.append(brackets(sw=5, n=22, inset=2))
        g.append(traces())
    g.append(omega(31, MAGENTA, 9, 9))
    g.append(omega(31, WHITE))
    g.append(spine(sw=6 if detail else 8, bg=bg, ring_r=12, **({} if detail else dict(y0=28, y1=230))))
    return "\n  ".join(g)


def svg(w, h, body, title, vb=None, bg=None, extra_defs=""):
    vb = vb or f"0 0 {w:g} {h:g}"
    bgrect = f'\n  <rect width="100%" height="100%" fill="{bg}"/>' if bg else ""
    return (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{vb}" width="{w:g}" height="{h:g}" '
            f'role="img" aria-labelledby="t">\n  <title id="t">{title}</title>{extra_defs}{bgrect}\n  {body}\n</svg>\n')


def icon_svg():
    # Square app icon: tile + simplified mark scaled to sit inside it.
    body = (f'<rect width="256" height="256" rx="44" fill="{INK}"/>'
            f'<rect x="3" y="3" width="250" height="250" rx="41" fill="none" stroke="#26262c" stroke-width="3"/>'
            f'<g transform="translate(33 36) scale(0.72)">\n  '
            + mark_group(detail=False) + "\n</g>")
    return svg(256, 256, body, "Ohmforge icon")


def mark_svg():
    return svg(256, 256, mark_group(detail=True), "Ohmforge mark")


def wordmark(x, y, scale=1.0):
    """Two-colour word: OHM white, FORGE magenta. Returns (svg fragment, width)."""
    full = "OHMFORGE"
    chars, width = word(full, x, y, scale)
    parts = []
    for i, (ch, d) in enumerate(chars):
        fill = WHITE if i < 3 else MAGENTA
        parts.append(f'<path fill="{fill}" fill-rule="evenodd" d="{d}"/>')
    return '<g>' + "".join(parts) + '</g>', width


def stacked_svg():
    W, Hh = 560, 560
    mark_size = 300
    ms = mark_size / 256
    mx = (W - mark_size) / 2
    word_scale = 1.0
    ww = word_width("OHMFORGE") * word_scale
    wx = (W - ww) / 2
    wy = 372
    wm, _ = wordmark(wx, wy, word_scale)
    rule_y = wy + CAP + 26
    rule = (f'<g fill="none" stroke-width="3"><path d="M{wx:g} {rule_y} H{wx + ww:g}" stroke="#34343c"/>'
            f'<path d="M{wx:g} {rule_y} h56" stroke="{CYAN}"/>'
            f'<path d="M{wx + ww - 92:g} {rule_y} h92" stroke="{MAGENTA}"/></g>')
    body = (f'<g transform="translate({mx:g} 28) scale({ms:.4f})">\n  {mark_group(True)}\n</g>\n  {wm}\n  {rule}')
    return svg(W, Hh, body, "Ohmforge", bg=None)


def horizontal_svg(detail=False):
    """Header lockup: simplified mark left, word right; transparent background."""
    ph = 112.0                 # mark box height
    ms = ph / 256
    gap = 22.0
    word_scale = 0.92
    ww = word_width("OHMFORGE") * word_scale
    wh = CAP * word_scale
    W = ph + gap + ww
    wy = (ph - wh) / 2
    wm, _ = wordmark(ph + gap, wy, word_scale)
    body = f'<g transform="scale({ms:.4f})">\n  {mark_group(detail)}\n</g>\n  {wm}'
    return svg(round(W, 1), ph, body, "Ohmforge", vb=f"0 0 {W:.1f} {ph:g}")


def splash_svg(seed=7):
    W, Hh = 1280, 720
    rnd = random.Random(seed)
    rain = []
    for i in range(70):
        x = rnd.uniform(8, W - 8)
        y0 = rnd.uniform(-40, Hh * 0.7)
        ln = rnd.uniform(60, 340)
        op = rnd.uniform(0.18, 0.7)
        col = MAGENTA if rnd.random() < 0.85 else CYAN
        sw = rnd.choice([2, 2, 3, 4])
        dash = f"{rnd.choice([6, 10, 18])} {rnd.choice([4, 8, 14])}"
        rain.append(f'<path d="M{x:.0f} {y0:.0f} v{ln:.0f}" stroke="{col}" stroke-opacity="{op:.2f}" '
                    f'stroke-width="{sw}" stroke-dasharray="{dash}"/>')
    # lockup, centred
    ms = 1.0
    stack, _ = None, None
    ph = 270
    scale = ph / 256
    ww = word_width("OHMFORGE") * 1.6
    wx = (W - ww) / 2
    wy = 440
    wm, _ = wordmark(wx, wy, 1.6)
    glitch = ""
    # glitch slices: the word shifted in cyan / magenta, clipped to thin bands
    bands = [(wy + 6, 10, 14, CYAN), (wy + 40, 8, -18, MAGENTA), (wy + 70, 12, 10, CYAN)]
    defs = ["<defs>"]
    gl = []
    for i, (by, bh, dx, col) in enumerate(bands):
        defs.append(f'<clipPath id="g{i}"><rect x="0" y="{by:g}" width="{W}" height="{bh:g}"/></clipPath>')
        chars, _w = word("OHMFORGE", wx + dx, wy, 1.6)
        paths = "".join(f'<path fill-rule="evenodd" d="{d}"/>' for _c, d in chars)
        gl.append(f'<g clip-path="url(#g{i})" fill="{col}" fill-opacity="0.9">{paths}</g>')
    defs.append("</defs>")
    mx = (W - ph) / 2
    body = (f'<rect width="{W}" height="{Hh}" fill="{INK}"/>\n  '
            f'<g fill="none" stroke-linecap="butt">' + "".join(rain) + '</g>\n  '
            f'<rect width="{W}" height="{Hh}" fill="{INK}" fill-opacity="0.35"/>\n  '
            f'<g transform="translate({mx:g} 96) scale({scale:.4f})">\n  {mark_group(True)}\n</g>\n  {wm}\n  ' + "".join(gl))
    return svg(W, Hh, body, "Ohmforge splash", extra_defs="\n  " + "".join(defs))


ICON_SIZES = (16, 24, 32, 48, 64, 128, 256, 512)
ICO_SIZES = (16, 24, 32, 48, 64, 128, 256)
HEADER_DISPLAY_HEIGHT = 24  # logical px of the in-app header lockup; PNGs at 1x, 2x, 3x


def write_rasters(out):
    try:
        import cairosvg
        from PIL import Image
    except ImportError:
        print("cairosvg / Pillow missing: skipped PNG and .ico", file=sys.stderr)
        return
    png = out / "png"
    png.mkdir(exist_ok=True)
    frames = []
    for size in ICON_SIZES:
        dest = png / f"ohmforge-icon-{size}.png"
        cairosvg.svg2png(url=str(out / "ohmforge-icon.svg"), write_to=str(dest),
                         output_width=size, output_height=size)
        print("wrote", dest)
        if size in ICO_SIZES:
            frames.append(Image.open(dest).convert("RGBA"))
    frames.sort(key=lambda im: im.size[0], reverse=True)
    ico = out / "ohmforge.ico"
    frames[0].save(ico, format="ICO", sizes=[im.size for im in frames], append_images=frames[1:])
    print("wrote", ico)
    for k in (1, 2, 3):
        dest = png / f"ohmforge-header-{k}x.png"
        cairosvg.svg2png(url=str(out / "ohmforge-horizontal.svg"), write_to=str(dest),
                         output_height=HEADER_DISPLAY_HEIGHT * k)
        print("wrote", dest)
    dest = png / "ohmforge-stacked-560.png"
    cairosvg.svg2png(url=str(out / "ohmforge-stacked.svg"), write_to=str(dest), output_width=560)
    print("wrote", dest)


def social_preview_svg():
    """GitHub / README social preview: 1280x640, word left, full mark right."""
    W, Hh = 1280, 640
    word_scale = 1.35
    ww = word_width("OHMFORGE") * word_scale
    wh = CAP * word_scale
    wx, wy = 100, (Hh - wh) / 2 - 8
    wm, _ = wordmark(wx, wy, word_scale)
    rule_y = wy + wh + 32
    rule = (
        f'<g fill="none" stroke-width="3">'
        f'<path d="M{wx:g} {rule_y} H{wx + ww:g}" stroke="#34343c"/>'
        f'<path d="M{wx:g} {rule_y} h90" stroke="{CYAN}"/>'
        f'<path d="M{wx + ww - 140:g} {rule_y} h140" stroke="{MAGENTA}"/>'
        f"</g>"
    )
    mark_size = 400
    ms = mark_size / 256
    mx = W - mark_size - 80
    my = (Hh - mark_size) / 2
    body = (
        f'<rect width="{W}" height="{Hh}" fill="{INK}"/>\n  '
        f'{wm}\n  {rule}\n  '
        f'<g transform="translate({mx:g} {my:g}) scale({ms:.4f})">\n  {mark_group(True)}\n</g>'
    )
    return svg(W, Hh, body, "Ohmforge")


def _flatten_on_ink(im):
    """Composite an RGBA image onto the brand ink and return RGB (web favicons)."""
    from PIL import Image
    ink = Image.new("RGBA", im.size, (0x06, 0x06, 0x08, 255))
    return Image.alpha_composite(ink, im.convert("RGBA")).convert("RGB")


# Web / README sizes written next to assets/brand, in assets/.
WEB_PNGS = (
    ("favicon-16.png", 16),
    ("favicon-32.png", 32),
    ("apple-touch-icon.png", 180),
    ("icon-192.png", 192),
    ("icon-512.png", 512),
)
FAVICON_ICO_SIZES = (16, 32, 48)
SOCIAL_SIZE = (1280, 640)


def write_web_assets(assets, brand):
    """Favicons, app icons and the 1280x640 social preview, all from Logo D."""
    try:
        import cairosvg
        from PIL import Image
    except ImportError:
        print("cairosvg / Pillow missing: skipped favicons and social-preview", file=sys.stderr)
        return
    icon_svg_path = brand / "ohmforge-icon.svg"
    for name, size in WEB_PNGS:
        dest = assets / name
        tmp = dest.with_suffix(".rgba.png")
        cairosvg.svg2png(url=str(icon_svg_path), write_to=str(tmp),
                         output_width=size, output_height=size)
        _flatten_on_ink(Image.open(tmp)).save(dest, format="PNG", optimize=True)
        tmp.unlink(missing_ok=True)
        print("wrote", dest)
    frames = []
    for size in FAVICON_ICO_SIZES:
        tmp = assets / f".favicon-ico-{size}.png"
        cairosvg.svg2png(url=str(icon_svg_path), write_to=str(tmp),
                         output_width=size, output_height=size)
        frames.append(Image.open(tmp).convert("RGBA"))
        tmp.unlink(missing_ok=True)
    frames.sort(key=lambda im: im.size[0], reverse=True)
    ico = assets / "favicon.ico"
    frames[0].save(ico, format="ICO", sizes=[im.size for im in frames], append_images=frames[1:])
    print("wrote", ico)
    preview_svg = assets / "social-preview.svg"
    preview_svg.write_text(social_preview_svg(), encoding="utf-8", newline="\n")
    raw = assets / ".social-preview-raw.png"
    cairosvg.svg2png(url=str(preview_svg), write_to=str(raw),
                     output_width=SOCIAL_SIZE[0], output_height=SOCIAL_SIZE[1])
    dest = assets / "social-preview.png"
    _flatten_on_ink(Image.open(raw)).save(dest, format="PNG", optimize=True)
    raw.unlink(missing_ok=True)
    preview_svg.unlink(missing_ok=True)
    print("wrote", dest)
    # mdBook skeleton favicon, next to docs/book.toml
    docs_theme = assets.parent / "docs" / "theme"
    if docs_theme.parent.is_dir():
        docs_theme.mkdir(exist_ok=True)
        png32 = assets / "favicon-32.png"
        if png32.exists():
            (docs_theme / "favicon.png").write_bytes(png32.read_bytes())
            print("wrote", docs_theme / "favicon.png")
        src_icon = brand / "ohmforge-icon.svg"
        if src_icon.exists():
            (docs_theme / "favicon.svg").write_text(src_icon.read_text(encoding="utf-8"),
                                                    encoding="utf-8", newline="\n")
            print("wrote", docs_theme / "favicon.svg")


def main(out):
    out = Path(out)
    out.mkdir(parents=True, exist_ok=True)
    files = {
        "ohmforge-icon.svg": icon_svg(),
        "ohmforge-mark.svg": mark_svg(),
        "ohmforge-stacked.svg": stacked_svg(),
        "ohmforge-horizontal.svg": horizontal_svg(),
        "ohmforge-splash.svg": splash_svg(),
    }
    for name, text in files.items():
        (out / name).write_text(text, encoding="utf-8", newline="\n")
        print("wrote", out / name, len(text), "bytes")
    write_rasters(out)
    if out.name == "brand":
        write_web_assets(out.parent, out)


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else ".")
