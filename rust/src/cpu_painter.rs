//! Rasterize egui's tessellated, premultiplied sRGBA meshes into a top-down
//! Windows DIB. The glyph atlas is a coverage plane. Larger image textures
//! share egui's Arc until the first subimage update.
use anyhow::{Result, ensure};
use eframe::egui::{
    self, Color32, ColorImage, ImageData, TextureFilter, TextureId, TextureOptions,
    TextureWrapMode,
    epaint::{ImageDelta, Primitive, Vertex},
};
use std::{collections::HashMap, sync::Arc};

#[derive(Default)]
pub struct Painter {
    textures: HashMap<TextureId, Texture>,
}

impl Painter {
    pub fn paint(
        &mut self,
        pixels: &mut [u32],
        size: [usize; 2],
        clear: Color32,
        ppp: f32,
        primitives: &[egui::ClippedPrimitive],
        textures: &egui::TexturesDelta,
    ) -> Result<()> {
        for (id, d) in &textures.set {
            if let Some([x, y]) = d.pos {
                let t = self
                    .textures
                    .get_mut(id)
                    .ok_or_else(|| anyhow::anyhow!("Missing texture {id:?} for update"))?;
                t.update(x, y, d)?;
            } else {
                self.textures.insert(*id, Texture::new(d)?);
            }
        }
        let result = if size.contains(&0) {
            Ok(())
        } else {
            Frame {
                pixels,
                stride: size[0],
                height: size[1],
                ppp,
            }
            .draw(clear, primitives, &self.textures)
        };
        for id in &textures.free {
            self.textures.remove(id);
        }
        result
    }
}

enum Data {
    Atlas(Vec<u8>),
    Image(Arc<ColorImage>),
}

struct Level {
    w: usize,
    h: usize,
    data: Data,
}

fn dimensions(image: &ImageData) -> Result<[usize; 2]> {
    let [w, h] = image.size();
    let len = match image {
        ImageData::Color(c) => c.pixels.len(),
        ImageData::Font(f) => f.pixels.len(),
    };
    ensure!(
        len > 0 && w.checked_mul(h) == Some(len),
        "Invalid image size {w}x{h}"
    );
    Ok([w, h])
}

impl Level {
    fn new(image: &ImageData) -> Result<Self> {
        let [w, h] = dimensions(image)?;
        let data = match image {
            ImageData::Color(c) => Data::Image(Arc::clone(c)),
            ImageData::Font(f) => Data::Atlas(f.srgba_pixels(None).map(|c| c.a()).collect()),
        };
        Ok(Self { w, h, data })
    }
    #[inline(always)]
    fn get(&self, x: usize, y: usize) -> [u8; 4] {
        let i = y * self.w + x;
        match &self.data {
            Data::Atlas(a) => [a[i]; 4],
            Data::Image(c) => c.pixels[i].to_array(),
        }
    }
    // Mip levels are requested for scene thumbnails only, never for 1:1 previews.
    fn reduced(&self) -> Self {
        let w = (self.w / 2).max(1);
        let h = (self.h / 2).max(1);
        let mut pixels = Vec::with_capacity(w * h);
        for y in 0..h {
            for x in 0..w {
                let x0 = x * 2;
                let x1 = (x0 + 1).min(self.w - 1);
                let y0 = y * 2;
                let y1 = (y0 + 1).min(self.h - 1);
                let a = self.get(x0, y0);
                let b = self.get(x1, y0);
                let c = self.get(x0, y1);
                let d = self.get(x1, y1);
                let [r, g, b, a] = std::array::from_fn(|i| {
                    ((u32::from(a[i]) + u32::from(b[i]) + u32::from(c[i]) + u32::from(d[i]) + 2)
                        / 4) as u8
                });
                pixels.push(Color32::from_rgba_premultiplied(r, g, b, a));
            }
        }
        Self {
            w,
            h,
            data: Data::Image(Arc::new(ColorImage {
                size: [w, h],
                pixels,
            })),
        }
    }
}

struct Texture {
    base: Level,
    mips: Vec<Level>,
    options: TextureOptions,
}

impl Texture {
    fn new(d: &ImageDelta) -> Result<Self> {
        let mut t = Self {
            base: Level::new(&d.image)?,
            mips: Vec::new(),
            options: d.options,
        };
        t.remip();
        Ok(t)
    }
    fn remip(&mut self) {
        self.mips.clear();
        if self.options.mipmap_mode.is_some() {
            loop {
                let last = self.mips.last().unwrap_or(&self.base);
                if last.w == 1 && last.h == 1 {
                    break;
                }
                self.mips.push(last.reduced());
            }
        }
    }
    fn update(&mut self, x: usize, y: usize, d: &ImageDelta) -> Result<()> {
        let [w, h] = dimensions(&d.image)?;
        let stride = self.base.w;
        ensure!(
            x <= stride && w <= stride - x && y <= self.base.h && h <= self.base.h - y,
            "Texture update exceeds bounds"
        );
        let offset = y * stride + x;
        match (&mut self.base.data, &d.image) {
            (Data::Image(c), ImageData::Color(patch)) => {
                let pixels = &mut Arc::make_mut(c).pixels;
                for (row, line) in patch.pixels.chunks_exact(w).enumerate() {
                    let i = offset + row * stride;
                    pixels[i..i + w].copy_from_slice(line);
                }
            }
            (Data::Atlas(a), ImageData::Font(f)) => {
                let mut src = f.srgba_pixels(None);
                for row in 0..h {
                    let i = offset + row * stride;
                    for (target, c) in a[i..i + w].iter_mut().zip(&mut src) {
                        *target = c.a();
                    }
                }
            }
            _ => anyhow::bail!("Changed texture format in a subimage update"),
        }
        self.options = d.options;
        self.remip();
        Ok(())
    }

    fn sampler(&self, texels_per_pixel: f32) -> Sampler<'_> {
        let level = |index: usize| {
            if index == 0 {
                &self.base
            } else {
                &self.mips[index - 1]
            }
        };
        let minify = texels_per_pixel > 1.00001;
        let filter = if minify {
            self.options.minification
        } else {
            self.options.magnification
        };
        let (first, next) = if minify && !self.mips.is_empty() {
            let lod = texels_per_pixel.log2().min(self.mips.len() as f32);
            if self.options.mipmap_mode == Some(TextureFilter::Linear) && lod.fract() > 0. {
                (
                    level(lod as usize),
                    Some((level(lod as usize + 1), weight(lod.fract()))),
                )
            } else {
                (level(lod.round() as usize), None)
            }
        } else {
            (&self.base, None)
        };
        Sampler {
            first,
            next,
            filter,
            wrap: self.options.wrap_mode,
        }
    }
}

struct Sampler<'a> {
    first: &'a Level,
    next: Option<(&'a Level, u32)>,
    filter: TextureFilter,
    wrap: TextureWrapMode,
}
#[inline]
fn weight(t: f32) -> u32 {
    (t * 256. + 0.5) as u32
}
#[inline]
fn mix(a: [u8; 4], b: [u8; 4], t: u32) -> [u8; 4] {
    // Pair the non-neighbouring channels in two 16-bit accumulators.
    // For 8-bit samples even 255 * 256 + 128 cannot carry into the next lane.
    let (a, b) = (u32::from_le_bytes(a), u32::from_le_bytes(b));
    let mix2 = |x: u32, y: u32| {
        let mask = 0x00ff_00ff;
        (((x & mask) * (256 - t) + (y & mask) * t + 0x0080_0080) >> 8) & mask
    };
    (mix2(a, b) | (mix2(a >> 8, b >> 8) << 8)).to_le_bytes()
}
impl Sampler<'_> {
    #[inline]
    fn address(&self, i: isize, n: usize) -> usize {
        if (i as usize) < n {
            return i as usize;
        }
        let n = n as isize;
        match self.wrap {
            TextureWrapMode::ClampToEdge => i.clamp(0, n - 1) as usize,
            TextureWrapMode::Repeat => i.rem_euclid(n) as usize,
            TextureWrapMode::MirroredRepeat => {
                let p = i.rem_euclid(2 * n);
                p.min(2 * n - 1 - p) as usize
            }
        }
    }
    #[inline]
    fn sample_level(&self, l: &Level, u: f32, v: f32) -> [u8; 4] {
        let x = u * l.w as f32;
        let y = v * l.h as f32;
        if self.filter == TextureFilter::Nearest {
            return l.get(
                self.address(x.floor() as isize, l.w),
                self.address(y.floor() as isize, l.h),
            );
        }
        let x = x - 0.5;
        let y = y - 0.5;
        let x0 = x.floor();
        let y0 = y.floor();
        let tx = weight(x - x0);
        let ty = weight(y - y0);
        let a = self.address(x0 as isize, l.w);
        let b = self.address((x0 as isize).saturating_add(1), l.w);
        let c = self.address(y0 as isize, l.h);
        let d = self.address((y0 as isize).saturating_add(1), l.h);
        let top = mix(l.get(a, c), l.get(b, c), tx);
        if ty == 0 {
            return top;
        }
        mix(top, mix(l.get(a, d), l.get(b, d), tx), ty)
    }
    #[inline]
    fn sample(&self, u: f32, v: f32) -> [u8; 4] {
        let a = self.sample_level(self.first, u, v);
        if let Some((other, t)) = self.next {
            mix(a, self.sample_level(other, u, v), t)
        } else {
            a
        }
    }
}

#[inline]
fn bgr([r, g, b, _]: [u8; 4]) -> u32 {
    u32::from_le_bytes([b, g, r, 0])
}
#[inline]
fn tint(c: [u8; 4], m: [u8; 4]) -> [u8; 4] {
    std::array::from_fn(|k| ((u32::from(c[k]) * u32::from(m[k]) + 127) / 255) as u8)
}
#[inline]
fn over(dst: &mut u32, src: [u8; 4]) {
    if src[3] == 255 {
        *dst = bgr(src);
        return;
    }
    if src == [0; 4] {
        return;
    }
    let k = 255 - u32::from(src[3]);
    let [b, g, r, _] = dst.to_le_bytes();
    // Saturation also handles additive glows (RGB > alpha).
    let blend = |s: u8, d: u8| s.saturating_add(((u32::from(d) * k + 127) / 255) as u8);
    *dst = u32::from_le_bytes([blend(src[2], b), blend(src[1], g), blend(src[0], r), 0]);
}
#[inline]
fn span(dst: &mut [u32], src: [u8; 4]) {
    if src[3] == 255 {
        dst.fill(bgr(src));
    } else if src != [0; 4] {
        for p in dst {
            over(p, src);
        }
    }
}

#[derive(Clone, Copy)]
struct Bounds {
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
}
impl Bounds {
    fn empty(self) -> bool {
        self.x0 >= self.x1 || self.y0 >= self.y1
    }
}

// Signed subpixel edges with the top-left inclusion rule. Adjacent triangles
// cover every pixel centre along the common diagonal exactly once.
const STEP: i64 = 256;
const HALF: i64 = STEP / 2;
fn fixed(x: f32) -> i64 {
    (x * STEP as f32).round().clamp(-536870912., 536870912.) as i64
}
fn first_center(x: i64) -> usize {
    ((x + HALF - 1) >> 8).max(0) as usize
}

#[derive(Clone, Copy)]
struct Point {
    i: i64,
    j: i64,
}
impl Point {
    fn new(v: &Vertex, ppp: f32) -> Self {
        Self {
            i: fixed(v.pos.x * ppp),
            j: fixed(v.pos.y * ppp),
        }
    }
}

#[derive(Clone, Copy)]
struct Edge {
    at: i64,
    dx: i64,
    dy: i64,
    bias: i64,
}
impl Edge {
    fn between(a: Point, b: Point, origin: Point) -> Self {
        let x = b.i - a.i;
        let y = b.j - a.j;
        Self {
            at: x * (origin.j - a.j) - y * (origin.i - a.i),
            dx: -y * STEP,
            dy: x * STEP,
            bias: if y < 0 || (y == 0 && x > 0) { 0 } else { -1 },
        }
    }
    #[inline]
    fn clip(self, low: &mut i64, high: &mut i64) {
        let start = self.at + self.bias;
        if self.dx > 0 {
            if start < 0 {
                *low = (*low).max((-start + self.dx - 1) / self.dx);
            }
        } else if start < 0 {
            *high = 0;
        } else if self.dx < 0 {
            *high = (*high).min(start / (-self.dx) + 1);
        }
    }
}

struct Frame<'a> {
    pixels: &'a mut [u32],
    stride: usize,
    height: usize,
    ppp: f32,
}

impl Frame<'_> {
    fn draw(
        &mut self,
        clear: Color32,
        primitives: &[egui::ClippedPrimitive],
        textures: &HashMap<TextureId, Texture>,
    ) -> Result<()> {
        ensure!(self.ppp.is_finite() && self.ppp > 0., "Invalid scale");
        ensure!(
            self.stride.checked_mul(self.height) == Some(self.pixels.len()),
            "DIB length does not match dimensions"
        );
        self.pixels.fill(bgr(clear.to_array()));
        for job in primitives {
            let egui::ClippedPrimitive {
                clip_rect: r,
                primitive,
            } = job;
            let bound = |v: f32, limit| ((v * self.ppp).round() as usize).min(limit);
            let clip = Bounds {
                x0: bound(r.min.x, self.stride),
                x1: bound(r.max.x, self.stride),
                y0: bound(r.min.y, self.height),
                y1: bound(r.max.y, self.height),
            };
            if clip.empty() {
                continue;
            }
            let Primitive::Mesh(mesh) = primitive else {
                anyhow::bail!("GPU paint callbacks are not supported on a DIB");
            };
            if mesh.indices.is_empty() {
                continue;
            }
            ensure!(
                mesh.is_valid() && mesh.indices.len().is_multiple_of(3),
                "Invalid egui mesh"
            );
            let tex = textures.get(&mesh.texture_id);
            ensure!(
                tex.is_some() || mesh.texture_id == TextureId::default(),
                "Missing texture {:?}",
                mesh.texture_id
            );
            let verts = &mesh.vertices;
            let mut indices = mesh.indices.as_slice();
            while let [a, b, c, rest @ ..] = indices {
                let va = &verts[*a as usize];
                let vb = &verts[*b as usize];
                let vc = &verts[*c as usize];
                indices = rest;
                if let [next, other, d, more @ ..] = rest
                    && c == next
                    && b == other
                    && self.quad(clip, tex, [va, vb, vc, &verts[*d as usize]])
                {
                    indices = more;
                    continue;
                }
                self.triangle(clip, tex, [va, vb, vc]);
            }
        }
        Ok(())
    }

    fn fill(&mut self, r: Bounds, color: [u8; 4]) {
        let mut start = r.y0 * self.stride;
        for _ in r.y0..r.y1 {
            span(&mut self.pixels[start + r.x0..start + r.x1], color);
            start += self.stride;
        }
    }

    // The standard two-triangle quad covers each glyph, screenshot and icon.
    // Validate both position and UV at all four corners before merging it.
    fn quad(&mut self, clip: Bounds, tex: Option<&Texture>, [a, b, c, d]: [&Vertex; 4]) -> bool {
        if a.pos.x != c.pos.x
            || b.pos.x != d.pos.x
            || a.pos.y != b.pos.y
            || c.pos.y != d.pos.y
            || a.pos.x >= b.pos.x
            || a.pos.y >= c.pos.y
            || a.uv.x != c.uv.x
            || b.uv.x != d.uv.x
            || a.uv.y != b.uv.y
            || c.uv.y != d.uv.y
            || a.color != b.color
            || a.color != c.color
            || a.color != d.color
        {
            return false;
        }
        let p = Point::new(a, self.ppp);
        let q = Point::new(d, self.ppp);
        let r = Bounds {
            x0: first_center(p.i).max(clip.x0),
            x1: first_center(q.i).min(clip.x1),
            y0: first_center(p.j).max(clip.y0),
            y1: first_center(q.j).min(clip.y1),
        };
        if r.empty() {
            return true;
        }
        let color = a.color.to_array();
        let Some(tex) = tex else {
            self.fill(r, color);
            return true;
        };
        if a.uv == d.uv {
            let flat = tint(color, tex.sampler(0.).sample(a.uv.x, a.uv.y));
            self.fill(r, flat);
            return true;
        }
        // Compute from the unclipped origin so scissoring cannot shift a glyph.
        let du = (d.uv.x - a.uv.x) * STEP as f32 / (q.i - p.i) as f32;
        let dv = (d.uv.y - a.uv.y) * STEP as f32 / (q.j - p.j) as f32;
        let u0 = a.uv.x + du * (r.x0 as f32 + 0.5 - p.i as f32 / STEP as f32);
        let v0 = a.uv.y + dv * (r.y0 as f32 + 0.5 - p.j as f32 / STEP as f32);
        let sx = tex.base.w as f32;
        let sy = tex.base.h as f32;
        let w = r.x1 - r.x0;
        let h = r.y1 - r.y0;
        let x = u0 * sx - 0.5;
        let y = v0 * sy - 0.5;
        let xi = x.round() as usize;
        let yi = y.round() as usize;
        if (du * sx - 1.).abs() * (w as f32) < 0.003
            && (dv * sy - 1.).abs() * (h as f32) < 0.003
            && (x - xi as f32).abs() < 0.003
            && (y - yi as f32).abs() < 0.003
            && xi.saturating_add(w) <= tex.base.w
            && yi.saturating_add(h) <= tex.base.h
        {
            self.native(r, &tex.base, [xi, yi], color);
            return true;
        }
        let sampler = tex.sampler((du * sx).abs().max((dv * sy).abs()));
        // For a resized preview each scanline has the same horizontal taps.
        // Cache only those, keeping scratch storage proportional to its width.
        if color == [255; 4]
            && w * h >= 1024
            && sampler.next.is_none()
            && let Data::Image(image) = &sampler.first.data
        {
            let [tw, th] = image.size;
            let line = |y: usize| &image.pixels[y * tw..(y + 1) * tw];
            if sampler.filter == TextureFilter::Nearest {
                let columns: Vec<_> = (0..w)
                    .map(|i| {
                        sampler.address(((u0 + i as f32 * du) * tw as f32).floor() as isize, tw)
                    })
                    .collect();
                for j in 0..h {
                    let start = (r.y0 + j) * self.stride + r.x0;
                    let src = line(
                        sampler.address(((v0 + j as f32 * dv) * th as f32).floor() as isize, th),
                    );
                    for (dst, &i) in self.pixels[start..start + w].iter_mut().zip(&columns) {
                        over(dst, src[i].to_array());
                    }
                }
            } else {
                let axis = |p: f32, n: usize| {
                    let x = p * n as f32 - 0.5;
                    let left = x.floor();
                    let i = left as isize;
                    (
                        sampler.address(i, n),
                        sampler.address(i.saturating_add(1), n),
                        weight(x - left),
                    )
                };
                let columns: Vec<_> = (0..w).map(|i| axis(u0 + i as f32 * du, tw)).collect();
                for j in 0..h {
                    let start = (r.y0 + j) * self.stride + r.x0;
                    let (y0, y1, ty) = axis(v0 + j as f32 * dv, th);
                    let (top, bottom) = (line(y0), line(y1));
                    for (dst, &(a, b, tx)) in self.pixels[start..start + w].iter_mut().zip(&columns)
                    {
                        let t = mix(top[a].to_array(), top[b].to_array(), tx);
                        let b = mix(bottom[a].to_array(), bottom[b].to_array(), tx);
                        over(dst, mix(t, b, ty));
                    }
                }
            }
            return true;
        }
        for row in 0..h {
            let start = (r.y0 + row) * self.stride + r.x0;
            let line = &mut self.pixels[start..start + w];
            let v = v0 + row as f32 * dv;
            for (i, dst) in line.iter_mut().enumerate() {
                let u = u0 + i as f32 * du;
                let sample = sampler.sample(u, v);
                over(
                    dst,
                    if color == [255; 4] {
                        sample
                    } else {
                        tint(sample, color)
                    },
                );
            }
        }
        true
    }

    fn native(&mut self, r: Bounds, t: &Level, [x, y]: [usize; 2], color: [u8; 4]) {
        let width = r.x1 - r.x0;
        for j in 0..r.y1 - r.y0 {
            let offset = (r.y0 + j) * self.stride + r.x0;
            let line = &mut self.pixels[offset..offset + width];
            let src = (y + j) * t.w + x;
            match &t.data {
                Data::Atlas(atlas) => {
                    for (d, &a) in line.iter_mut().zip(&atlas[src..src + width]) {
                        if a != 0 {
                            over(d, if a == 255 { color } else { tint(color, [a; 4]) });
                        }
                    }
                }
                Data::Image(image) => {
                    let row = &image.pixels[src..src + width];
                    if color == [255; 4] {
                        for (d, c) in line.iter_mut().zip(row) {
                            over(d, c.to_array());
                        }
                    } else {
                        for (d, c) in line.iter_mut().zip(row) {
                            over(d, tint(c.to_array(), color));
                        }
                    }
                }
            }
        }
    }

    fn triangle(&mut self, clip: Bounds, tex: Option<&Texture>, [a, mut b, mut c]: [&Vertex; 3]) {
        let p = Point::new(a, self.ppp);
        let mut q = Point::new(b, self.ppp);
        let mut r = Point::new(c, self.ppp);
        let mut area = Edge::between(p, q, r).at;
        if area == 0 {
            return;
        }
        if area < 0 {
            std::mem::swap(&mut q, &mut r);
            std::mem::swap(&mut b, &mut c);
            area = -area;
        }
        let x0 = clip.x0.max(first_center(p.i.min(q.i).min(r.i)));
        let y0 = clip.y0.max(first_center(p.j.min(q.j).min(r.j)));
        let x1 = clip.x1.min(first_center(p.i.max(q.i).max(r.i)));
        let y1 = clip.y1.min(first_center(p.j.max(q.j).max(r.j)));
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let origin = Point {
            i: x0 as i64 * STEP + HALF,
            j: y0 as i64 * STEP + HALF,
        };
        let mut edges = [
            Edge::between(q, r, origin),
            Edge::between(r, p, origin),
            Edge::between(p, q, origin),
        ];
        let inv = 1. / area as f32;
        let ua = b.uv - a.uv;
        let ub = c.uv - a.uv;
        let sampler = tex.map(|t| {
            let scale = egui::vec2(t.base.w as f32, t.base.h as f32);
            let dx = (ua * edges[1].dx as f32 + ub * edges[2].dx as f32) * inv;
            let dy = (ua * edges[1].dy as f32 + ub * edges[2].dy as f32) * inv;
            t.sampler((scale * dx).length().max((scale * dy).length()))
        });
        let texel = if a.uv == b.uv && a.uv == c.uv {
            Some(
                sampler
                    .as_ref()
                    .map_or([255; 4], |s| s.sample(a.uv.x, a.uv.y)),
            )
        } else {
            None
        };
        let flat = a.color == b.color && b.color == c.color;
        let uniform = texel.filter(|_| flat).map(|c| tint(c, a.color.to_array()));
        let ca = a.color.to_array().map(f32::from);
        let cb = b.color.to_array().map(f32::from);
        let cc = c.color.to_array().map(f32::from);
        for row in y0..y1 {
            let mut left = 0;
            let mut right = (x1 - x0) as i64;
            for edge in &edges {
                edge.clip(&mut left, &mut right);
            }
            if left < right {
                let start = row * self.stride + x0;
                let dst = &mut self.pixels[start + left as usize..start + right as usize];
                if let Some(color) = uniform {
                    span(dst, color);
                } else {
                    let mut eb = edges[1].at + left * edges[1].dx;
                    let mut ec = edges[2].at + left * edges[2].dx;
                    for d in dst {
                        let v = eb as f32 * inv;
                        let w = ec as f32 * inv;
                        let vertex = if flat {
                            a.color.to_array()
                        } else {
                            std::array::from_fn(|i| {
                                (ca[i] + (cb[i] - ca[i]) * v + (cc[i] - ca[i]) * w + 0.5) as u8
                            })
                        };
                        let sample = if let Some(color) = texel {
                            color
                        } else if let Some(s) = &sampler {
                            let uv = a.uv + ua * v + ub * w;
                            s.sample(uv.x, uv.y)
                        } else {
                            [255; 4]
                        };
                        over(
                            d,
                            if sample == [255; 4] {
                                vertex
                            } else {
                                tint(vertex, sample)
                            },
                        );
                        eb += edges[1].dx;
                        ec += edges[2].dx;
                    }
                }
            }
            for edge in &mut edges {
                edge.at += edge.dy;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{FontImage, Mesh, Rect, pos2, vec2};

    fn paint_quad(outer: Rect, uv: Rect, tint: Color32, id: TextureId) -> egui::ClippedPrimitive {
        let mut mesh = Mesh::with_texture(id);
        mesh.add_rect_with_uv(outer, uv, tint);
        egui::ClippedPrimitive {
            clip_rect: Rect::EVERYTHING,
            primitive: Primitive::Mesh(mesh),
        }
    }
    fn unit() -> Rect {
        Rect::from_min_max(pos2(0., 0.), pos2(1., 1.))
    }
    fn rect(w: f32, h: f32) -> Rect {
        Rect::from_min_size(egui::Pos2::ZERO, vec2(w, h))
    }
    fn delta(
        id: TextureId,
        data: impl Into<ImageData>,
        options: TextureOptions,
    ) -> egui::TexturesDelta {
        egui::TexturesDelta {
            set: vec![(id, ImageDelta::full(data, options))],
            free: vec![],
        }
    }

    #[test]
    fn native_preview_is_byte_exact_with_fractional_scale_and_scissors() -> Result<()> {
        let id = TextureId::Managed(19);
        let mut painter = Painter::default();
        let (w, h) = (329, 177);
        let source: Vec<_> = (0..w * h)
            .map(|i| Color32::from_rgb((i * 13) as u8, (i * 17) as u8, (i * 19) as u8))
            .collect();
        let mut pixels = vec![0; w * h];
        for scale in [1., 1.0625, 1.25, 1.5, 2.] {
            let image = ColorImage {
                size: [w, h],
                pixels: source.clone(),
            };
            let upload = delta(id, image, TextureOptions::NEAREST);
            painter.paint(&mut [], [0, 0], Color32::BLACK, scale, &[], &upload)?;
            let mut job = paint_quad(
                rect(w as f32 / scale, h as f32 / scale),
                unit(),
                Color32::WHITE,
                id,
            );
            job.clip_rect = Rect::from_min_max(
                pos2(7. / scale, 3. / scale),
                pos2((w - 11) as f32 / scale, (h - 5) as f32 / scale),
            );
            painter.paint(
                &mut pixels,
                [w, h],
                Color32::BLACK,
                scale,
                &[job],
                &Default::default(),
            )?;
            for (i, pixel) in pixels.iter().enumerate() {
                let src = source[i];
                let want = if (7..w - 11).contains(&(i % w)) && (3..h - 5).contains(&(i / w)) {
                    u32::from_le_bytes([src.b(), src.g(), src.r(), 0])
                } else {
                    0
                };
                assert_eq!(*pixel, want, "pixel {i} at {scale}");
            }
        }
        Ok(())
    }

    #[test]
    fn both_windings_and_diagonals_cover_centres_once() -> Result<()> {
        let mut painter = Painter::default();
        for indices in [
            [0, 1, 2, 2, 1, 3],
            [0, 1, 2, 1, 2, 3],
            [0, 3, 1, 0, 3, 2],
            [1, 3, 0, 2, 3, 0],
        ] {
            let mut job = paint_quad(
                rect(16., 16.),
                Rect::ZERO,
                Color32::from_rgba_premultiplied(90, 30, 5, 128),
                TextureId::default(),
            );
            let Primitive::Mesh(m) = &mut job.primitive else {
                unreachable!()
            };
            m.indices = indices.to_vec();
            let mut output = [0; 16 * 16];
            painter.paint(
                &mut output,
                [16, 16],
                Color32::WHITE,
                1.,
                &[job],
                &Default::default(),
            )?;
            assert_eq!(output, [u32::from_le_bytes([132, 157, 217, 0]); 16 * 16]);
        }
        Ok(())
    }

    #[test]
    fn partial_updates_do_not_mutate_the_original_and_free_after_paint() -> Result<()> {
        let id = TextureId::Managed(7);
        let mut painter = Painter::default();
        let source = Arc::new(ColorImage::new([3, 2], Color32::BLUE));
        painter.paint(
            &mut [],
            [0, 0],
            Color32::BLACK,
            1.,
            &[],
            &delta(
                id,
                ImageData::Color(source.clone()),
                TextureOptions::NEAREST,
            ),
        )?;
        let update = egui::TexturesDelta {
            set: vec![(
                id,
                ImageDelta::partial(
                    [1, 0],
                    ColorImage::new([1, 2], Color32::RED),
                    TextureOptions::LINEAR,
                ),
            )],
            free: vec![id],
        };
        let mut frame = [0; 6];
        painter.paint(
            &mut frame,
            [3, 2],
            Color32::WHITE,
            1.,
            &[paint_quad(rect(3., 2.), unit(), Color32::WHITE, id)],
            &update,
        )?;
        assert_eq!(frame, [255, 0xff0000, 255, 255, 0xff0000, 255]);
        assert_eq!(source.pixels[1], Color32::BLUE);
        assert!(painter.textures.is_empty());
        Ok(())
    }

    #[test]
    fn font_patch_uses_egui_coverage_gamma_and_premultiplied_tint() -> Result<()> {
        let id = TextureId::default();
        let mut painter = Painter::default();
        painter.paint(
            &mut [],
            [0, 0],
            Color32::BLACK,
            1.,
            &[],
            &delta(id, FontImage::new([3, 1]), TextureOptions::LINEAR),
        )?;
        let mut patch = FontImage::new([2, 1]);
        patch.pixels = vec![0.25, 1.];
        let a = patch.srgba_pixels(None).next().unwrap().a();
        let update = egui::TexturesDelta {
            set: vec![(
                id,
                ImageDelta::partial([1, 0], patch, TextureOptions::LINEAR),
            )],
            free: vec![],
        };
        let mut pixels = [0; 3];
        painter.paint(
            &mut pixels,
            [3, 1],
            Color32::WHITE,
            1.,
            &[paint_quad(rect(3., 1.), unit(), Color32::RED, id)],
            &update,
        )?;
        assert_eq!(
            pixels,
            [
                0xffffff,
                u32::from_le_bytes([255 - a, 255 - a, 255, 0]),
                0xff0000
            ]
        );
        Ok(())
    }

    #[test]
    fn interpolation_wrap_and_scene_minification() -> Result<()> {
        let tex = ColorImage {
            size: [2, 2],
            pixels: vec![
                Color32::BLACK,
                Color32::WHITE,
                Color32::WHITE,
                Color32::BLACK,
            ],
        };
        let linear = Texture::new(&ImageDelta::full(
            tex.clone(),
            TextureOptions::LINEAR_REPEAT,
        ))?;
        assert_eq!(linear.sampler(1.).sample(0., 0.), [128, 128, 128, 255]);
        assert_eq!(linear.sampler(1.).sample(-0.25, 0.25), [255; 4]);
        let mirrored = Texture::new(&ImageDelta::full(
            tex.clone(),
            TextureOptions::NEAREST_MIRRORED_REPEAT,
        ))?;
        assert_eq!(mirrored.sampler(1.).sample(-0.25, 0.25), [0, 0, 0, 255]);
        let mip = Texture::new(&ImageDelta::full(
            tex,
            TextureOptions::LINEAR.with_mipmap_mode(Some(TextureFilter::Linear)),
        ))?;
        assert_eq!(mip.sampler(2.).sample(0.25, 0.25), [128, 128, 128, 255]);
        Ok(())
    }

    #[test]
    fn scaled_fast_path_matches_two_triangles_with_wrap_and_alpha() -> Result<()> {
        let id = TextureId::Managed(8);
        let image = ColorImage {
            size: [32, 16],
            pixels: (0..32 * 16)
                .map(|i| {
                    Color32::from_rgba_unmultiplied(
                        (19 * i) as u8,
                        (13 * i) as u8,
                        (21 * i) as u8,
                        (37 * i) as u8,
                    )
                })
                .collect(),
        };
        let uv = Rect::from_min_max(pos2(-0.25, -0.5), pos2(1.5, 1.25));
        let mut painter = Painter::default();
        for options in [
            TextureOptions::NEAREST,
            TextureOptions::LINEAR,
            TextureOptions::NEAREST_REPEAT,
            TextureOptions::LINEAR_MIRRORED_REPEAT,
        ] {
            let job = paint_quad(rect(64., 32.), uv, Color32::WHITE, id);
            let mut split = job.clone();
            let Primitive::Mesh(mesh) = &mut split.primitive else {
                unreachable!()
            };
            mesh.indices = vec![1, 2, 0, 2, 3, 1];
            let mut quad = vec![0; 64 * 32];
            let mut triangles = quad.clone();
            painter.paint(
                &mut quad,
                [64, 32],
                Color32::GRAY,
                1.,
                &[job],
                &delta(id, image.clone(), options),
            )?;
            painter.paint(
                &mut triangles,
                [64, 32],
                Color32::GRAY,
                1.,
                &[split],
                &Default::default(),
            )?;
            assert_eq!(quad, triangles);
        }
        Ok(())
    }
    #[test]
    fn mesh_fringe_interpolates_coverage_in_premultiplied_space() -> Result<()> {
        let mut job = paint_quad(
            rect(4., 4.),
            Rect::ZERO,
            Color32::TRANSPARENT,
            TextureId::default(),
        );
        let Primitive::Mesh(mesh) = &mut job.primitive else {
            unreachable!()
        };
        mesh.vertices[1].color = Color32::WHITE;
        mesh.vertices[3].color = Color32::WHITE;
        let mut dst = [0; 16];
        Painter::default().paint(
            &mut dst,
            [4, 4],
            Color32::BLACK,
            1.,
            &[job],
            &Default::default(),
        )?;
        for scanline in dst.chunks(4) {
            assert_eq!(scanline, &[0x202020, 0x606060, 0x9f9f9f, 0xdfdfdf]);
        }
        Ok(())
    }
}
