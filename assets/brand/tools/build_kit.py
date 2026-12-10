import os, io, cairosvg
from PIL import Image
from theme import *

K = '/workspace/slabvolt-brand/kit'
SV, PN = f'{K}/svg', f'{K}/png'
BG, WHITE, RULE, ORANGE, RULED = '#060608', '#f4f4f6', '#4e4e54', '#ff5a14', '#26262a'
CHALKD = '#96969e'
for d in (SV, PN): os.makedirs(d, exist_ok=True)

def norm(items):
    b = bounds(items)
    return place_raw(items, -b[0], -b[1]), (b[2] - b[0], b[3] - b[1])

def body(items): return ''.join(poly(g, B[r]) for g, r in items if not g.is_empty)

def doc(w, h, inner, bg=None, title='Slabvolt'):
    r = f'<rect width="{w:.2f}" height="{h:.2f}" fill="{bg}"/>' if bg else ''
    return (f'<svg xmlns="http://www.w3.org/2000/svg" width="{w:.0f}" height="{h:.0f}" viewBox="0 0 {w:.2f} {h:.2f}">'
            f'<title>{title}</title>{r}{inner}</svg>')

def save(name, svg, widths=(), png_name=None, bg=None):
    """write svg/<name>.svg (given svg), and png/<name>... at output widths."""
    open(f'{SV}/{name}.svg', 'w').write(svg)
    return svg

def png(svg, path, width=None, height=None):
    cairosvg.svg2png(bytestring=svg.encode(), write_to=path, output_width=width, output_height=height)

def wm(): return norm(wordmark(sp=12, split_gap=10)[0])
def mk(kind='short', **kw): return norm(mark_C(kind, **kw))

# ============================================================ 1. mark
for name, kind in (('mark', 'full'), ('mark-compact', 'short'), ('mark-mini', 'none')):
    items, (w, h) = mk(kind, **({'t': 20, 'a': 74} if kind == 'none' else {}))
    pad = 20
    svg = doc(w + 2 * pad, h + 2 * pad, body(place_raw(items, pad, pad)), title=f'Slabvolt {name}')
    open(f'{SV}/slabvolt-{name}.svg', 'w').write(svg)
    # square canvas PNGs
    for size in (512, 1024):
        side = max(w, h) * 1.0
        s = (size * 0.84) / max(w, h)
        inner = f'<g transform="translate({(size - w*s)/2:.2f} {(size - h*s)/2:.2f}) scale({s:.5f})">{body(items)}</g>'
        png(doc(size, size, inner), f'{PN}/slabvolt-{name}-{size}-transparent.png')
        png(doc(size, size, inner, bg=BG), f'{PN}/slabvolt-{name}-{size}-dark.png')

# ============================================================ 2. app icon
def icon_svg(size, frac, t=20, a=74, bg=BG):
    items, (w, h) = mk('none', t=t, a=a)
    s = size * frac / w
    inner = f'<g transform="translate({(size-w*s)/2:.2f} {(size-h*s)/2:.2f}) scale({s:.5f})">{body(items)}</g>'
    return doc(size, size, inner, bg=bg, title='Slabvolt icon')
open(f'{SV}/slabvolt-icon.svg', 'w').write(icon_svg(512, 0.58))
png(icon_svg(512, 0.58), f'{PN}/slabvolt-icon-512.png')
png(icon_svg(512, 0.58), f'{PN}/slabvolt-icon-192.png', 192)
for sz, fr, t, a in ((64, 0.72, 24, 80), (32, 0.82, 30, 92), (16, 0.86, 40, 100), (48, 0.76, 26, 82)):
    png(icon_svg(sz, fr, t, a), f'{PN}/slabvolt-icon-{sz}.png')
open(f'{SV}/slabvolt-icon-small.svg', 'w').write(icon_svg(64, 0.80, 28, 84))
ims = [Image.open(f'{PN}/slabvolt-icon-{n}.png').convert('RGBA') for n in (48, 32, 16)]
ims[0].save(f'{PN}/favicon.ico', sizes=[(16, 16), (32, 32), (48, 48)], append_images=ims[1:])
png(icon_svg(180, 0.60), f'{PN}/apple-touch-icon.png')

# ============================================================ org avatar (square + circle-safe)
def org_svg(size):
    items, (w, h) = mk('none', t=20, a=74)
    s = size * 0.58 / w
    inner = f'<g transform="translate({(size-w*s)/2:.2f} {(size-h*s)/2:.2f}) scale({s:.5f})">{body(items)}</g>'
    return doc(size, size, inner, bg=BG, title='Slabvolt org avatar')
open(f'{SV}/slabvolt-org-avatar.svg', 'w').write(org_svg(1024))
png(org_svg(1024), f'{PN}/slabvolt-org-avatar-1024.png')
png(org_svg(1024), f'{PN}/slabvolt-org-avatar-500.png', 500)
im = Image.open(f'{PN}/slabvolt-org-avatar-1024.png').convert('RGBA')
from PIL import ImageDraw
mask = Image.new('L', (1024 * 4, 1024 * 4), 0); ImageDraw.Draw(mask).ellipse((0, 0, 4095, 4095), fill=255)
mask = mask.resize((1024, 1024), Image.LANCZOS)
prev = Image.new('RGBA', (1024 + 80, 1024 + 80), (60, 60, 66, 255))
out = Image.new('RGBA', im.size, (0, 0, 0, 0)); out.paste(im, (0, 0), mask)
prev.paste(out, (40, 40), out); prev.convert('RGB').resize((600, 600), Image.LANCZOS).save(f'{PN}/slabvolt-org-avatar-circle-preview.png')

# ============================================================ 3. horizontal lockup
def horizontal(pad=40, bg=None):
    mi, (mw, mh) = mk('short'); wi, (ww, wh) = wm()
    gap = 56
    W, H = mw + gap + ww + 2 * pad, mh + 2 * pad
    inner = body(place_raw(mi, pad, pad)) + body(place_raw(wi, pad + mw + gap, pad + (mh - wh) / 2))
    return doc(W, H, inner, bg=bg, title='Slabvolt horizontal lockup'), W, H
svg, W, H = horizontal()
open(f'{SV}/slabvolt-horizontal.svg', 'w').write(svg)
svgd, _, _ = horizontal(bg=BG)
open(f'{SV}/slabvolt-horizontal-dark.svg', 'w').write(svgd)
for k, wpx in (('1x', 640), ('2x', 1280)):
    png(svg, f'{PN}/slabvolt-horizontal-{k}-transparent.png', wpx)
    png(svgd, f'{PN}/slabvolt-horizontal-{k}-dark.png', wpx)

# ============================================================ 4. stacked lockup
def stacked(bg=None, S=1000):
    mi, (mw, mh) = mk('full'); wi, (ww, wh) = wm()
    sw_ = 860 / ww; sm = 0.0
    wi2, _ = place(wi, 0, 0, sw_)
    wh2 = wh * sw_
    ms = 310 / mh
    mi2, (mw2, mh2) = place(mi, 0, 0, ms)
    gap1, gap2, rh = 72, 54, 5
    total = mh2 + gap1 + wh2 + gap2 + rh
    y0 = (S - total) / 2
    parts = body(place_raw(mi2, (S - mw2) / 2, y0))
    parts += body(place_raw(wi2, (S - 860) / 2, y0 + mh2 + gap1))
    ry = y0 + mh2 + gap1 + wh2 + gap2
    x0 = (S - 860) / 2
    parts += (f'<rect x="{x0}" y="{ry}" width="100" height="{rh}" fill="{WHITE}"/>'
              f'<rect x="{x0+100}" y="{ry}" width="{860-100-190}" height="{rh}" fill="{RULE}"/>'
              f'<rect x="{x0+860-190}" y="{ry}" width="190" height="{rh}" fill="{ORANGE}"/>')
    return doc(S, S, parts, bg=bg, title='Slabvolt stacked lockup')
open(f'{SV}/slabvolt-stacked.svg', 'w').write(stacked())
open(f'{SV}/slabvolt-stacked-dark.svg', 'w').write(stacked(BG))
for wpx in (560, 1120):
    png(stacked(), f'{PN}/slabvolt-stacked-{wpx}.png', wpx)
    png(stacked(BG), f'{PN}/slabvolt-stacked-{wpx}-dark.png', wpx)

# ============================================================ 5. social preview
def social():
    Wd, Hd = 1280, 640
    wi, (ww, wh) = wm(); hh = 86; s = hh / wh
    wi2, (w2, h2) = place(wi, 0, 0, s)
    mi, (mw, mh) = mk('short'); ms = 1.42
    mi2, (mw2, mh2) = place(mi, 0, 0, ms)
    cy = Hd / 2
    wx, wy = 84, cy - h2 / 2 - 22
    parts = body(place_raw(wi2, wx, wy))
    ry = wy + h2 + 26
    parts += (f'<rect x="{wx}" y="{ry}" width="70" height="3" fill="{WHITE}"/>'
              f'<rect x="{wx+70}" y="{ry}" width="{w2-70-130}" height="3" fill="{RULE}"/>'
              f'<rect x="{wx+w2-130}" y="{ry}" width="130" height="3" fill="{ORANGE}"/>')
    parts += text('RUST ESP32 CIRCUIT SIMULATOR', wx, ry + 46, 26, CHALKD, spacing=0.12)
    parts += body(place_raw(mi2, 1280 - 84 - mw2 - 12, cy - mh2 / 2))
    parts += corner_brackets(32, 32, Wd - 64, Hd - 64, 28, 3, '#ececf0')
    return doc(Wd, Hd, parts, bg=BG, title='Slabvolt social preview')
open(f'{SV}/slabvolt-social-preview.svg', 'w').write(social())
png(social(), f'{PN}/slabvolt-social-preview.png')

# ============================================================ 6. README header
def header(hpx):
    mi, (mw, mh) = mk('none', t=22, a=76); wi, (ww, wh) = wm()
    # logical 24px height at 1x; geometry scaled
    H = hpx; ms = H / mh; mi2, (mw2, _) = place(mi, 0, 0, ms)
    wh2 = H * 0.58; wi2, (ww2, _) = place(wi, 0, 0, wh2 / wh)
    gap = H * 0.28; W = mw2 + gap + ww2
    inner = body(mi2) + body(place_raw(wi2, mw2 + gap, (H - wh2) / 2))
    return doc(W, H, inner, title='Slabvolt header'), W
hs, hw = header(48)
open(f'{SV}/slabvolt-header.svg', 'w').write(hs)
for n, hpx in ((1, 24), (2, 48), (3, 72)):
    s_, w_ = header(hpx); png(s_, f'{PN}/slabvolt-header-{n}x.png', int(round(w_)), hpx)
print('kit built')

# ============================================================ 8. brand sheet
def inner_of(svg):
    return svg[svg.index('</title>') + 8:-6]

def sheet():
    Wd, Hd = 1600, 1100
    o = []
    A = o.append
    CH, CHD = '#ececf0', CHALKD
    def panel(x, y, w, h, title):
        A(f'<rect x="{x+.5}" y="{y+.5}" width="{w-1}" height="{h-1}" fill="none" stroke="{RULED}" stroke-width="1"/>')
        A(corner_brackets(x, y, w, h, 14, 2, CH))
        A(text(title, x + 22, y + 32, 13, CHD, spacing=0.12))
    def place_inner(inner, bw, bh, x, y, s):
        return f'<g transform="translate({x:.2f} {y:.2f}) scale({s:.5f})">{inner}</g>'
    A(text('SLABVOLT', 40, 66, 32, WHITE, bold=1.2, spacing=0.04))
    A(text('BRAND SHEET  //  REV 01  //  CYBER-BRUTAL, SIGNAL ORANGE', 40, 92, 13, CHD, spacing=0.06))
    A(text('RUST ESP32 CIRCUIT SIMULATOR', Wd - 40, 66, 13, CHD, anchor='end', spacing=0.06))
    A(text('FORMERLY OHMFORGE', Wd - 40, 92, 13, CHD, anchor='end', spacing=0.06))
    A(f'<rect x="40" y="108" width="{Wd-80}" height="1" fill="{RULE}"/>')

    # ---- colours
    x, y, w, h = 40, 128, 740, 270
    panel(x, y, w, h, '01 / COLOUR')
    cols = [('INK', BG, 'BACKGROUND'), ('WHITE', WHITE, 'SLAB + CHROME'), ('RULE', RULE, '1PX RULES, PINS'), ('SIGNAL ORANGE', ORANGE, 'VOLT + BOLT, ONLY ACCENT')]
    cw = 164
    for i, (n, hx, use) in enumerate(cols):
        cx = x + 22 + i * (cw + 14)
        A(f'<rect x="{cx+.5}" y="{y+52.5}" width="{cw-1}" height="86" fill="{hx}" stroke="{RULE}" stroke-width="1"/>')
        A(text(n, cx, y + 162, 13, WHITE, spacing=0.06, bold=0.3))
        A(text(hx.upper(), cx, y + 182, 13, CHD, spacing=0.06))
        A(text(use, cx, y + 200, 10, CHD, spacing=0.04))
    A(f'<rect x="{x+22}" y="{y+216}" width="{w-44}" height="1" fill="{RULED}"/>')
    A(text('DATA ONLY:', x + 22, y + 246, 12, CHD, spacing=0.1))
    for i, (n, hx) in enumerate((('CYAN', '#19f0ff'), ('MAGENTA', '#ff2bd6'), ('ACID', '#b4ff1e'))):
        cx = x + 130 + i * 150
        A(f'<rect x="{cx}" y="{y+233}" width="16" height="16" fill="{hx}"/>')
        A(text(f'{n} {hx.upper()}', cx + 24, y + 246, 11, CHD, spacing=0.04))
    A(text('IN PLOTS + UI', x + w - 22, y + 246, 12, CHD, anchor='end', spacing=0.1))

    # ---- marks
    x, y, w, h = 810, 128, 750, 270
    panel(x, y, w, h, '02 / MARK  -  VOLT PART')
    cells = [('FULL', 'PIN LEADS  /  >=96PX', 'full', {}, 0.52), ('COMPACT', 'SHORT PINS  /  >=48PX', 'short', {}, 0.62),
             ('MINI', 'NO PINS  /  ICONS 16PX+', 'none', {'t': 20, 'a': 74}, 0.66)]
    for i, (n, sub, kind, kw, sc) in enumerate(cells):
        items, (mw_, mh_) = mk(kind, **kw)
        cx = x + 22 + i * 240
        s = sc
        cx_c = cx + 105
        A(place_inner(body(items), mw_, mh_, cx_c - mw_ * s / 2, y + 132 - mh_ * s / 2, s))
        A(text(n, cx, y + 222, 13, WHITE, spacing=0.08, bold=0.3))
        A(text(sub, cx, y + 242, 10, CHD, spacing=0.04))

    # ---- horizontal lockup
    x, y, w, h = 40, 418, 740, 300
    panel(x, y, w, h, '03 / HORIZONTAL LOCKUP')
    hz = inner_of(horizontal()[0]); _, hW, hH = horizontal()
    s = 620 / hW
    A(place_inner(hz, hW, hH, x + (w - hW * s) / 2, y + 160 - hH * s / 2 - 8, s))
    A(text('MARK + WORDMARK  /  MIN WIDTH 160PX', x + 22, y + h - 24, 11, CHD, spacing=0.06))

    # ---- clear space
    x, y, w, h = 810, 418, 750, 300
    panel(x, y, w, h, '04 / CLEAR SPACE')
    mi, (mw_, mh_) = mk('short'); wi, (ww_, wh_) = wm()
    gap = 56; LW = mw_ + gap + ww_; LH = mh_
    inner = body(mi) + body(place_raw(wi, mw_ + gap, (mh_ - wh_) / 2))
    s = 0.46; X = wh_ * s
    lx = x + (w - LW * s) / 2; ly = y + 152 - LH * s / 2
    ox, oy, ow, oh = lx - X, ly - X, LW * s + 2 * X, LH * s + 2 * X
    A(f'<rect x="{ox:.1f}" y="{oy:.1f}" width="{ow:.1f}" height="{oh:.1f}" fill="none" stroke="{RULE}" stroke-width="1" stroke-dasharray="5 4"/>')
    A(f'<rect x="{lx:.1f}" y="{ly:.1f}" width="{LW*s:.1f}" height="{LH*s:.1f}" fill="none" stroke="{RULED}" stroke-width="1"/>')
    A(place_inner(inner, LW, LH, lx, ly, s))
    for (qx, qy) in ((ox, oy), (ox + ow - X, oy), (ox, oy + oh - X), (ox + ow - X, oy + oh - X)):
        A(f'<rect x="{qx+.5:.1f}" y="{qy+.5:.1f}" width="{X-1:.1f}" height="{X-1:.1f}" fill="none" stroke="{RULE}" stroke-width="1"/>')
        A(text('X', qx + X / 2, qy + X / 2 + 5, 14, CHD, anchor='middle'))
    A(text('X = HEIGHT OF THE WORDMARK LETTERS. KEEP X CLEAR ON ALL SIDES.', x + 22, y + h - 24, 11, CHD, spacing=0.06))

    # ---- stacked
    x, y, w, h = 40, 738, 330, 322
    panel(x, y, w, h, '05 / STACKED')
    st = inner_of(stacked()); s = 0.27
    A(place_inner(st, 1000, 1000, x + (w - 270) / 2, y + 40, s))
    A(text('MIN WIDTH 120PX', x + 22, y + h - 24, 11, CHD, spacing=0.06))

    # ---- rules
    x, y, w, h = 400, 738, 640, 322
    panel(x, y, w, h, '06 / USAGE RULES')
    rules = ['SLAB IS WHITE, VOLT IS ORANGE. NEVER RECOLOUR THE WORDMARK.',
             'ORANGE IS THE ONE ACCENT. NO SECOND BRAND COLOUR.',
             'USE ON #060608 OR TRANSPARENT OVER NEAR-BLACK.',
             'NO GRADIENT, GLOW OR SHADOW. NO OUTLINE, STRETCH OR TILT.',
             'KEEP CLEAR SPACE X. DO NOT CROWD THE MARK.',
             'BELOW 48PX SWAP TO COMPACT OR MINI. NEVER SHRINK PINS.',
             'CYAN, MAGENTA, ACID: DATA IN PLOTS AND UI ONLY.']
    yy = y + 66
    for i, r_ in enumerate(rules):
        A(text(f'{i+1:02d}', x + 22, yy, 12, ORANGE, bold=0.4))
        A(text(r_, x + 58, yy, 12, '#ececf0', spacing=0.02))
        yy += 34
    # ---- type + files
    x, y, w, h = 1070, 738, 490, 322
    panel(x, y, w, h, '07 / TYPE + KIT')
    A(text('WORDMARK', x + 22, y + 72, 12, CHD, spacing=0.1))
    A(text('CUSTOM CHAMFERED POLYGON CAPITALS', x + 22, y + 94, 12, '#ececf0'))
    A(text('INTERFACE + LABELS', x + 22, y + 132, 12, CHD, spacing=0.1))
    A(text('JETBRAINS MONO, CAPS, TRACKED', x + 22, y + 154, 12, '#ececf0'))
    A(text('TAGLINE', x + 22, y + 192, 12, CHD, spacing=0.1))
    A(text('RUST ESP32 CIRCUIT SIMULATOR', x + 22, y + 214, 12, '#ececf0', spacing=0.1))
    A(text('FILES', x + 22, y + 252, 12, CHD, spacing=0.1))
    A(text('svg/  png/  tools/  README.md', x + 22, y + 274, 12, '#ececf0'))
    A(text('REBUILD: build_kit.py', x + 22, y + 296, 12, CHD))
    return doc(Wd, Hd, ''.join(o), bg=BG, title='Slabvolt brand sheet')

open(f'{SV}/slabvolt-brand-sheet.svg', 'w').write(sheet())
png(sheet(), f'{PN}/slabvolt-brand-sheet.png')
print('sheet built')
