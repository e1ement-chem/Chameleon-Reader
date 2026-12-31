"""Build the three small artwork layers from the supplied Chameleon-source.
The application computes the two diagonal wipes itself. The source material
under assets/wave is never executed. Python needs numpy, OpenCV and Pillow.
"""
from pathlib import Path
import re
import cv2
import numpy as np
from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parents[1]
WAVE = ROOT / 'assets' / 'wave'
script = (WAVE / 'wave.js').read_text('utf8')
N = 512

def read(name):
    with Image.open(WAVE / name) as im:
        assert im.size == (N, N)
        return np.array(im.convert("RGB"), dtype=np.float32)

def blur(m, sigma):
    return cv2.GaussianBlur(m, (0, 0), sigma)

def shape(name, sigma, stroke=False):
    # The artist used only absolute quadratic/cubic curves and line segments.
    path = re.search(r"path '(M431[^']+)'",script) if stroke else re.search(
        rf"(?:let |const ){name}=mask\('([^']+)'",script)
    data = path.group(1)
    tokens = iter(re.findall(r"[A-Z]|\d+(?:\.\d+)?",data))
    def xy():
        return np.array([float(next(tokens)),float(next(tokens))])
    canvas = np.zeros((N*4,N*4),np.uint8)
    poly = []
    def flush():
        v = np.round(np.array(poly)*4).astype('int32')
        if stroke:
            cv2.polylines(canvas,[v],False,255,36,lineType=cv2.LINE_AA)
        else:
            cv2.fillPoly(canvas,[v],255,lineType=cv2.LINE_AA)
    for cmd in tokens:
        if cmd == 'M':
            poly = [xy()]
        elif cmd == 'Z':
            flush()
            poly = []
        elif cmd == 'L':
            poly.append(xy())
        elif cmd in 'HV':
            point = poly[-1].copy()
            point[int(cmd == 'V')] = float(next(tokens))
            poly.append(point)
        elif cmd in 'QC':
            a, b, c = poly[-1], xy(), xy()
            d = xy() if cmd == 'C' else None
            for t in np.linspace(0,1,65)[1:]:
                u=1-t
                poly.append(a*u*u+2*b*u*t+c*t*t if d is None else
                            a*u**3+3*b*u*u*t+3*c*u*t*t+d*t**3)
        else:
            raise ValueError(cmd)
    if poly:
        flush()
    return blur(cv2.resize(canvas,(N,N),interpolation=cv2.INTER_AREA),sigma).astype('float32')/255

def lettering():
    img = Image.new('L',(512,512))
    font = ImageFont.truetype(str(next((ROOT/'assets/fonts/notoserifsc').glob('*.ttf'))),65)
    if hasattr(font, 'set_variation_by_axes'):
        try:
            font.set_variation_by_axes([700])
        except (OSError,ValueError):
            pass
    ImageDraw.Draw(img).text((110,333),'如何摸鱼',font=font,anchor='ls',fill=255)
    img = img.rotate(3,center=(110,333),resample=Image.Resampling.BICUBIC)
    return np.asarray(img,dtype='float32')/255

def lerp(a,b,v):
    return a+(b-a)*v[:,:,None]

def build():
    base, yellow = read("base.png"),read("yellow.png")
    body=shape("body",1.)
    face=shape("face",0.55)
    erase=shape("erase",1.)
    tail=shape("swirl",0.5,True)
    cover=blur(cv2.dilate((body>0.2).astype('float32'),cv2.getStructuringElement(cv2.MORPH_ELLIPSE,(9,9))),0.8)
    feather=blur(cover,13)
    y,x=np.mgrid[:N,:N]
    temp=yellow.copy()
    yi,xi=np.where((erase*255>80)&(body*255>238))
    for _ in range(650):
        temp[yi,xi]=(temp[yi,xi-1]+temp[yi,xi+1]+temp[yi-1,xi]+temp[yi+1,xi])/4
    active=~((x>=316)&(y<=192))&((cover>0)|(feather>0))
    low=(base[:,:,0]<38)&(base[:,:,1]<58)&(x>22)&(y>53)
    a=np.where(low,np.maximum(cover,np.minimum(1.,feather*255/96)),cover)
    bg=base[203+y%42,386+x%35]+((215-y)*.019-4*np.clip((140-x)/66,0,1))[:,:,None]
    bg=lerp(base[257+y%22,np.minimum(x,66)],bg,np.clip((x-59)/24,0,1))
    bg=lerp(lerp(bg,[241,169,54],tail),[255,232,172],lettering())
    end=lerp(base,bg,active*a*(1-face))
    start=np.where(active[:,:,None],temp,yellow)
    green=lerp(start,np.maximum(0,[46,92,79]+(start[:,:,1:2]-180)*.37),body*(1-face))
    for key,src in [('start',start),('green',green),('end',end)]:
        im=Image.fromarray(np.rint(src).clip(0,255).astype(np.uint8))
        im.resize((224,224),Image.Resampling.LANCZOS).save(WAVE/(key+'.png'),optimize=True)

if __name__ == '__main__':
    build()
