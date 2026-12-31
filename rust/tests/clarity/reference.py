"""Independent 8x Edge coverage target. Called by tools/clarity.py --verify-edge."""

import base64
import io

from PIL import Image
from playwright.sync_api import sync_playwright

SCRIPT = """({row,c,w,h})=>{
    const n=8;
    const d=document.createElement('canvas');
    d.width=w*n; d.height=h*n;
    const ctx=d.getContext('2d',{willReadFrequently:true});
    ctx.scale(n,n);
    ctx.fillStyle='#000';
    // A nonexistent family follows the same documented YaHei fallback as
    // the reader. All faces here are system fonts, supplied by the fixture.
    ctx.font=c.weight+' '+row.size+'px "'+row.family+'", "Microsoft YaHei"';
    ctx.textRendering='geometricPrecision';
    Array.from(c.text).forEach((ch,j)=>{
        ctx.save();ctx.translate(row.pens[j],row.baseline);
        ctx.scale(row.scales[j]??1,1);
        ctx.fillText(ch,0,0);
        ctx.restore();
    });
    const a=ctx.getImageData(0,0,d.width,d.height).data;
    const canvas=document.createElement('canvas');
    canvas.width=w; canvas.height=h;
    const out=canvas.getContext('2d'), o=out.createImageData(w,h);
    for(let y=0;y<h;y++)for(let x=0;x<w;x++){
        let sum=0;
        for(let j=0;j<n;j++)for(let i=0;i<n;i++)sum+=a[4*((n*y+j)*d.width+n*x+i)+3];
        const p=4*(y*w+x);
        o.data[p]=o.data[p+1]=o.data[p+2]=Math.round(sum/(n*n));
        o.data[p+3]=255;
    }
    out.putImageData(o,0,0); d.width=0;
    return canvas.toDataURL().split(',')[1]
}"""


def reference(rows, layout):
    w, h = layout["width"], layout["height"]
    image = Image.new("L", (w, h * len(rows)))
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(channel="msedge", headless=True)
        page = browser.new_page()
        for i, (case, row) in enumerate(zip(rows, layout["rows"], strict=True)):
            png = page.evaluate(SCRIPT, dict(c=case, row=row, w=w, h=h))
            tile = Image.open(io.BytesIO(base64.b64decode(png))).convert("L")
            image.paste(tile, (0, i * h))
        version = browser.version
        browser.close()
    return image, version
