"""Draw the two original book illustrations for the reader's empty state."""
from pathlib import Path
import math
import random

from PIL import Image, ImageDraw, ImageFilter, ImageColor
import numpy as np

BASE = Path(__file__).resolve().parents[1] / "assets"
W, H, AA = 460, 224, 6

def rgb(value):
    return ImageColor.getrgb("#" + value)

def draw(night):
    rng = random.Random(1711)
    w, h = W*AA, H*AA
    im = Image.new("RGBA",(w,h))
    pen = ImageDraw.Draw(im)
    def c(day,dark=None,opacity=255):
        return (*rgb(dark if night and dark else day),opacity)
    def points(coords):
        return [(round(x*AA),round(y*AA)) for x,y in coords]
    def shape(p, color):
        pen.polygon(points(p), fill=color)
    def stroke(p,color,width=1):
        pen.line(points(p), fill=color,width=round(AA*width),joint="curve")
    def oval(x,y,a,b,color):
        pen.ellipse(points([(x-a,y-b),(x+a,y+b)]),fill=color)
    def bezier(p0,p1,p2,p3):
        out=[]
        for k in range(41):
            t=k/40
            out.append(tuple((1-t)**3*a + 3*(1-t)**2*t*b + 3*(1-t)*t*t*d + t**3*e for a,b,d,e in zip(p0,p1,p2,p3)))
        return out
    def gradient(poly,tone1,tone2,y0,y1):
        mask=Image.new("L",im.size)
        ImageDraw.Draw(mask).polygon(points(poly),fill=255)
        stripe=Image.new("RGBA",(1,h))
        for y in range(h):
            v=max(0,min(1,(y/AA-y0)/(y1-y0)))
            stripe.putpixel((0,y), tuple(round(a*(1-v)+b*v) for a,b in zip(tone1,tone2)))
        im.paste(stripe.resize(im.size),mask=mask)

    # Rounded mountain shapes taper into the folds of the book.
    def ridge(p,amp):
        out=[]
        for (ax,ay),(bx,by) in zip(p,p[1:]):
            n=max(2,int(abs(bx-ax)*1.1))
            for i in range(n):
                t=i/n
                x=ax+(bx-ax)*t
                f=t*(1-t)
                out.append((x,ay+(by-ay)*t + amp*f*(math.sin(.37*x)+math.sin(.117*x)*2.7 +rng.uniform(-1.4,1.4))))
        return out+[p[-1]]
    def fir(x,y,height,color):
        lean=rng.uniform(-.085,.085)
        stroke([(x,y),(x+height*lean,y-height)],color,max(.47,height*.025))
        for j in range(2,12):
            f=j/13
            sy=y-height*(1-f)
            px=x+height*(1-f)*lean
            reach=height*f**.86*.24*rng.uniform(.68,1.13)
            for side in (-1,1):
                dx=reach*rng.uniform(.68,1.18)*side
                shape([(px,sy-height*.16),(px+dx*.55,sy-height*.02),(px+dx,sy+height*.035),
                       (px+dx*.29,sy+height*.025),(px,sy+height*.08)],color)
    shade=Image.new("RGBA",im.size)
    ImageDraw.Draw(shade).ellipse(points([(70,177),(390,201)]),fill=c("3C6159","000000",36 if not night else 115))
    im.alpha_composite(shade.filter(ImageFilter.GaussianBlur(AA*8)))
    # Light halo behind the ridges.
    oval(235,111,95,95,c("F1F6F0","212D2E"))
    oval(235,111,79,79,c("E8F1E9","263735"))
    oval(269,65,21,21,c("EFBF80","E1B77D"))
    for x,y,r in [(281,61,31),(292,66,16),(262,73,22),(133,76,37),(156,72,14)]:
        stroke([(x-r,y),(x+r,y)],c("FAFBF5","394744"),.7)
    p=ridge([(49,133),(77,126),(111,101),(120,99),(151,76),(169,90),(183,82),(199,93),
             (220,70),(230,65),(244,83),(262,96),(280,87),(299,72),(330,95),(348,101),(379,130),(406,138)],1.55)
    gradient(p+[(371,152),(88,152)], c("A9CCC3","43625F"),c("F1F8F3","2C3D3B"),62,136)
    p=ridge([(46,133),(88,111),(97,115),(124,98),(150,115),(185,86),(219,111),(229,113),
             (249,102),(275,110),(298,98),(321,91),(353,117),(370,120),(416,136)],1.6)
    gradient(p+[(388,151),(81,156)],c("649E92","5E9386"),c("E7F3EA","283E3E"),85,138)
    p=ridge([(65,138),(119,116),(142,130),(166,111),(180,114),(190,109),(213,121),(245,130),
              (269,121),(288,119),(331,103),(356,121),(380,133)],1.05)
    gradient(p+[(350,155),(103,151)],c("5F9D8C","3F766A"),c("BEDDCF","385451"),106,137)
    # Faint lake. Long glints interrupt the usual straight page rules.
    gradient([(55,134),(398,134),(302,164),(153,162)],c("EEF6EF","243B3C"),c("CDE6DC","496E65"),133,162)
    for _ in range(42):
        y=rng.uniform(135,152);x=rng.uniform(158,293)
        stroke([(x,y),(x+rng.uniform(5,36),y)],rng.choice([c("B4D9CD","63867A"),c("FCFCF7","73958A")]),.55)
    for mirror in (False,True):
        def flip(p):
            return [(460-x if mirror else x,y)for x,y in p]
        p=([(47,140),(88,128),(109,113),(140,115),(163,123),(204,142)] if not mirror else
           [(41,139),(83,131),(97,122),(113,121),(129,116),(152,127),(188,143)])
        gradient(flip(ridge(p,1)+[(145,166),(94,163)]),c("367765","326156"),c("77A99A","497E6D"),112,147)
        for x,y,height in [(94,130,18),(108,123,32),(118,128,23),(133,125,14),(140,130,18),(158,134,11),(178,139,8)]:
            fir(460-x if mirror else x,y,height*(.72 if mirror else 1.),c("357464","245348"))
        p=[(58,142),(79,134),(95,130),(109,132),(165,145),(201,155),(135,166),(73,159)]
        shape(flip(p),c("1E604F","1C493F"))
        for x in range(82,158,4):
            fir(460-x if mirror else x,141+(x-119)*.15,rng.uniform(7,15),c("215F50","1C493F"))
    shape([(248,142),(253,146),(271,146),(276,142)],c("5A756C","BFC7B5"))
    stroke([(261,120),(261,143)],c("345E55","CCD3BB"),.8)
    shape([(260,121),(249,140),(260,140)],c("F4C689","E5C18A"))
    shape([(263,125),(270,140),(263,140)],c("FFFAED","EDDFC3"))
    for x,y,s in [(193,49,1.13),(175,59,.67),(219,42,.72),(206,62,.48)]:
        bird=bezier((-9,-3),(-6,-3),(-2,-2),(0,1))+bezier((0,1),(1,-2),(4,-4),(8,-5))
        stroke([(x+a*s,y+b*s)for a,b in bird],c("446F65","A8BAAA"),max(1,1.5*s))

    def page(top,side,crease,end,left,right,throat):
        return (bezier((side,top),(side+49,top+2),(189,crease-17),(230,crease))
                +bezier((230,crease),(277,crease-17),(460-side-35,top+1),(460-side,top))
                +bezier((460-end,right),(323,right-1),(287,throat-18),(230,throat))
                +bezier((230,throat),(174,throat-18),(137,left),(end,left)))
    # Binding, several sheets, and a ribbon disappearing behind the paper.
    shape(page(152,57,172,57,181,181,202),c("195B50","1B443C"))
    oval(230,196,19,7,c("195B50","1B443C"))
    shape(page(150,60,169,60,177,177,198),c("96BDAE","45796B"))
    shape(page(147,63,168,66,174,174,195),c("FFFDF2","BED1BF"))
    shape(page(146,66,169,71,171,171,193),c("BDD9CA","5D8375"))
    shape(page(143,70,166,74,168,168,191),c("F8F9F1","A6C0AC"))
    shape(page(141,73,164,78,164,164,188),c("C9DFD3","577C6F"))
    leaf=page(136,78,163,80,161,161,185)
    gradient(leaf,c("FCFCF5","E2E9D8"),c("E5F1E7","9BB9A6"),134,186)
    stroke(leaf[:82],c("FDFDF5","E2E9D8"),1.25)
    for d in [6,10,14]:
        for m in (1,-1):
            strand=bezier((100,139+d),(140,144+d),(180,144+d),(215,158+d))
            stroke([(230+m*(230-x),y) for x,y in strand],c("C3D9CE","99B5A2"),.65)
    stroke([(230,164),(230,185)],c("B1CFC1","779A8B"),.85)
    shape([(288,164),(301,162),(306,202),(298,197),(291,204)],c("DCA667","D4A269"))
    stroke([(289,164),(302,162)],c("EDD2A5","E1BE85"),2.)
    # A restrained paper texture only on opaque artwork.
    a=np.array(im.resize((W*3,H*3),Image.Resampling.LANCZOS))
    mask=a[:,:,3]>220
    noise=np.random.default_rng(40).normal(0,1.65,mask.shape)
    for channel in range(3):
        a[:,:,channel][mask]=np.clip(a[:,:,channel][mask]+noise[mask],0,255).astype('uint8')
    return Image.fromarray(a)

if __name__=='__main__':
    for night in (False,True):
        draw(night).save(BASE/("shore-dark.png" if night else "shore.png"),optimize=True)
