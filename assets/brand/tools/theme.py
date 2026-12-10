from lib import *

B = dict(name='B', bg='#060608', primary='#f4f4f6', accent='#ff5a14', dim='#4e4e54', rule='#4e4e54',
         ruledim='#26262a', chalk='#ececf0', chalkdim='#96969e', outline=None)
C = dict(name='C', bg='#ece7da', card='#d2cec3', primary='#fffdf7', accent='#ffe400', dim='#0b0b0b',
         ink='#0b0b0b', cobalt='#2f4bff', outline=4, off=6, chalkdim='#55524a')

def render(items, th, sw=None, off=None):
    out = []
    if th['outline']:
        sw = sw or th['outline']
        off = off or th['off']
        for g, r in items:
            if r != 'dim':
                out.append(poly(affinity.translate(g, off, off), th['ink'], th['ink'], sw))
            out.append(poly(g, th[r], th['ink'], sw))
    else:
        for g, r in items:
            out.append(poly(g, th[r]))
    return ''.join(out)
