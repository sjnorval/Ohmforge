from PIL import Image, ImageDraw, ImageFont
import math
W,H=1080,1350
INK=(6,6,8);PANEL=(10,10,12);RULE=(78,78,84);RULED=(38,38,42);CHALK=(236,236,240);CHD=(150,150,158)
CYAN=(0x19,0xf0,0xff);MAG=(0xff,0x2b,0xd6);ACID=(0xb4,0xff,0x1e);AY=(0xff,0xe6,0x1e);ORANGE=(0xff,0x5a,0x14)
im=Image.new('RGB',(W,H),INK);d=ImageDraw.Draw(im,'RGBA')
F=lambda s:ImageFont.truetype('JBM.ttf',s)
def frame(x0,y0,x1,y1,title=None,dot=None):
    d.rectangle((x0,y0,x1,y1),fill=PANEL,outline=RULE,width=1)
    L=14
    for (x,y,sx,sy) in [(x0,y0,1,1),(x1,y0,-1,1),(x0,y1,1,-1),(x1,y1,-1,-1)]:
        d.line((x,y,x+sx*L,y),fill=CHALK,width=3);d.line((x,y,x,y+sy*L),fill=CHALK,width=3)
    if title:
        tx=x0+22
        if dot: d.ellipse((tx,y0+22,tx+12,y0+34),fill=dot);tx+=24
        d.text((tx,y0+16),title,font=F(22),fill=CHALK)
logo=Image.open('../png/slabvolt-stacked-1120.png').convert('RGBA')
logo=logo.crop(logo.getbbox())
LW=560;logo=logo.resize((LW,round(logo.height*LW/logo.width)),Image.LANCZOS)
im.paste(logo,((W-LW)//2,125),logo)
t='ESP32 CIRCUIT SIMULATOR // RUST // OPEN SOURCE'
f=F(24);w=d.textlength(t,font=f);d.text(((W-w)/2,560),t,font=f,fill=CHD)
# scope
x0,y0,x1,y1=60,630,1020,960;frame(x0,y0,x1,y1,'SCOPE',CYAN)
px0,py0,px1,py1=x0+30,y0+66,x1-30,y1-30
for i in range(11):
    x=px0+(px1-px0)*i/10;d.line((x,py0,x,py1),fill=RULED)
for i in range(7):
    y=py0+(py1-py0)*i/6;d.line((px0,y,px1,y),fill=RULED)
for y in range(py0,py1,3): d.line((px0,y,px1,y),fill=(255,255,255,5))
lo,hi=py1-30,py0+30;per=(px1-px0)/3
sq=[];rc=[];v=0.0
for k in range(int(px1-px0)+1):
    x=px0+k;on=(k%per)<per/2;sq.append((x,hi if on else lo))
    tgt=1.0 if on else 0.0;v+= (tgt-v)*(1-math.exp(-1/38));rc.append((x,lo-(lo-hi)*v))
d.line(rc,fill=MAG,width=3);d.line(sq,fill=CYAN,width=3)
d.text((x1-330,y0+18),'CH1 GPIO4',font=F(20),fill=CYAN);d.text((x1-170,y0+18),'CH2 V(C1)',font=F(20),fill=MAG)
# facts
x0,y0,x1,y1=60,990,1020,1250;frame(x0,y0,x1,y1,'SPEC',ORANGE)
rows=[('FIRMWARE','real, unmodified'),('SOLVER','SPICE-grade, within 1% of ngspice'),('CLOCK','1 ps, deterministic runs'),('BOM','MPN, supplier links, ZAR prices')]
y=y0+64
for k,val in rows:
    d.line((x0+22,y-8,x1-22,y-8),fill=RULED)
    d.text((x0+30,y),k,font=F(26),fill=CHD);d.text((x0+250,y),val,font=F(26),fill=CHALK);y+=44
# pills
def pill(x,y,txt,col):
    f=F(20);w=d.textlength(txt,font=f)
    d.rectangle((x,y,x+w+44,y+34),outline=col,width=2);d.ellipse((x+12,y+11,x+24,y+23),fill=col);d.text((x+32,y+5),txt,font=f,fill=col);return x+w+60
x=pill(60,1272,'PRE-ALPHA 0.0.1',AY);pill(x,1272,'ESP32-C3 END TO END',ACID)
f=F(22);t='slabvolt.com';w=d.textlength(t,font=f);d.text((W-60-w,1278),t,font=f,fill=CHD)
im.save('../png/slabvolt-instagram-1080x1350.png')
