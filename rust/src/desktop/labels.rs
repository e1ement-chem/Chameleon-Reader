//! Text on our own Win32 controls. One grayscale coverage value per physical
//! pixel avoids ClearType fringes on layered windows. Never rasterize the
//! reader's document or sample the underlying desktop here.
use super::{Dib, Rect};
use std::{
    borrow::Cow, cell::RefCell, collections::VecDeque, mem::ManuallyDrop, ptr::null_mut, rc::Rc,
};
use windows::{Win32::Graphics::DirectWrite::*, core::w};
use windows_sys::Win32::Graphics::Gdi::*;

#[cfg(test)]
pub(super) mod checks;

pub(super) struct Caption<'a> {
    pub text: &'a str,
    pub size: i32,
    pub bold: bool,
    pub ink: u32,
    pub align: u32,
}

struct Mask {
    width: i32,
    height: i32,
    alpha: Vec<u8>,
}

impl Mask {
    // Font linking can give a single symbol a very different line box
    // from the neighbouring label. Centre the visible ink, not that box.
    fn trim(mut self) -> Option<Self> {
        let mut bounds = (self.width, self.height, 0, 0);
        for (y, row) in self.alpha.chunks_exact(self.width as usize).enumerate() {
            if let Some(first) = row.iter().position(|&a| a != 0) {
                let last = row.iter().rposition(|&a| a != 0).unwrap_or(first);
                bounds.0 = bounds.0.min(first as i32);
                bounds.1 = bounds.1.min(y as i32);
                bounds.2 = bounds.2.max(last as i32 + 1);
                bounds.3 = y as i32 + 1;
            }
        }
        let (x, y, end_x, end_y) = bounds;
        if end_x <= x || end_y <= y {
            return None;
        }
        let width = (end_x - x) as usize;
        if width != self.width as usize || y != 0 {
            for row in y..end_y {
                let start = (row * self.width + x) as usize;
                self.alpha
                    .copy_within(start..start + width, (row - y) as usize * width);
            }
        }
        self.width = end_x - x;
        self.height = end_y - y;
        self.alpha.truncate(width * self.height as usize);
        Some(self)
    }
}

struct UiFonts {
    factory: IDWriteFactory2,
    normal: IDWriteFontFace,
    strong: IDWriteFontFace,
}

impl UiFonts {
    fn open() -> Option<Self> {
        // Use only the native UI family. Opening a selector must not cause
        // an enumeration of installed or application-specific font files.
        // SAFETY: all interfaces are owned by the current UI thread.
        unsafe {
            let factory: IDWriteFactory2 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
            let mut fonts = None;
            factory.GetSystemFontCollection(&mut fonts, false).ok()?;
            let fonts = fonts?;
            let (mut index, mut found) = (0, Default::default());
            fonts
                .FindFamilyName(w!("Microsoft YaHei UI"), &mut index, &mut found)
                .ok()?;
            if !found.as_bool() {
                return None;
            }
            let family = fonts.GetFontFamily(index).ok()?;
            let font = |weight| {
                family
                    .GetFirstMatchingFont(
                        weight,
                        DWRITE_FONT_STRETCH_NORMAL,
                        DWRITE_FONT_STYLE_NORMAL,
                    )
                    .ok()?
                    .CreateFontFace()
                    .ok()
            };
            Some(Self {
                factory,
                normal: font(DWRITE_FONT_WEIGHT_NORMAL)?,
                strong: font(DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
            })
        }
    }

    fn render(&self, text: &str, size: i32, bold: bool) -> Option<Mask> {
        let face = if bold { &self.strong } else { &self.normal };
        let chars: Vec<u32> = text.chars().map(u32::from).collect();
        let count = chars.len() as u32;
        let mut ids = vec![0; chars.len()];
        let mut metrics = vec![DWRITE_GLYPH_METRICS::default(); chars.len()];
        let mut font = DWRITE_FONT_METRICS::default();
        // SAFETY: the codepoint, glyph ID and metrics slices have equal lengths.
        unsafe {
            face.GetMetrics(&mut font);
            face.GetGlyphIndices(chars.as_ptr(), count, ids.as_mut_ptr())
                .ok()?;
            face.GetDesignGlyphMetrics(ids.as_ptr(), count, metrics.as_mut_ptr(), false)
                .ok()?;
        }
        if font.designUnitsPerEm == 0 || ids.contains(&0) {
            return None;
        }
        let scale = size as f32 / f32::from(font.designUnitsPerEm);
        let advances: Vec<_> = metrics
            .iter()
            .map(|m| m.advanceWidth as f32 * scale)
            .collect();
        let mut run = DWRITE_GLYPH_RUN {
            fontFace: ManuallyDrop::new(Some(face.clone())),
            fontEmSize: size as f32,
            glyphCount: count,
            glyphIndices: ids.as_ptr(),
            glyphAdvances: advances.as_ptr(),
            ..Default::default()
        };
        // SAFETY: the borrowed glyph buffers and font reference stay alive
        // for the synchronous call. Release the clone even on failure.
        let analysis = unsafe {
            let result = self.factory.CreateGlyphRunAnalysis(
                &run,
                None,
                DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
                DWRITE_MEASURING_MODE_NATURAL,
                DWRITE_GRID_FIT_MODE_ENABLED,
                DWRITE_TEXT_ANTIALIAS_MODE_CLEARTYPE,
                0.,
                0.,
            );
            ManuallyDrop::drop(&mut run.fontFace);
            result.ok()?
        };
        let kind = DWRITE_TEXTURE_CLEARTYPE_3x1;
        let r = unsafe { analysis.GetAlphaTextureBounds(kind) }.ok()?;
        let width = r.right.checked_sub(r.left)?;
        let height = r.bottom.checked_sub(r.top)?;
        if !(1..=16384).contains(&width) || !(1..=256).contains(&height) {
            return None;
        }
        let mut samples = vec![0; (width * height * 3) as usize];
        // SAFETY: the 3x1 texture contains three bytes per physical pixel.
        unsafe { analysis.CreateAlphaTexture(kind, &r, &mut samples) }.ok()?;
        // Keep native vertical hinting. Integrate the three horizontal
        // coverage samples with a symmetric, centre-weighted filter, then
        // apply that same alpha to every channel. This works on BGR panels,
        // translucent surfaces and dark backgrounds without coloured edges.
        let alpha = samples
            .chunks_exact(3)
            .map(|c| ((u16::from(c[0]) + 4 * u16::from(c[1]) + u16::from(c[2]) + 3) / 6) as u8)
            .collect();
        Some(Mask {
            width,
            height,
            alpha,
        })
    }
}

/// A missing UI typeface or unsupported symbol can still use system font
/// linking. Supersample only this fallback on a private memory DC.
fn fallback(text: &str, size: i32, bold: bool) -> Option<Mask> {
    const SCALE: i32 = 3;
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut r = windows_sys::Win32::Foundation::RECT::default();
    let flags = DT_SINGLELINE | DT_NOPREFIX | DT_NOCLIP;
    let probe = Dib::compatible(null_mut(), 1, 1).ok()?;
    // SAFETY: restore the original font on both private DCs before deletion.
    let render = |dc, rect: &mut _, font, flags| unsafe {
        let old = SelectObject(dc, font);
        if old.is_null() {
            return false;
        }
        SetTextColor(dc, 0xffffff);
        SetBkMode(dc, TRANSPARENT as i32);
        let done = DrawTextW(dc, units.as_ptr(), units.len() as i32, rect, flags);
        SelectObject(dc, old);
        done != 0
    };
    let font = unsafe {
        CreateFontW(
            -size * SCALE,
            0,
            0,
            0,
            if bold { FW_SEMIBOLD } else { FW_NORMAL } as _,
            0,
            0,
            0,
            DEFAULT_CHARSET as _,
            0,
            0,
            ANTIALIASED_QUALITY as _,
            0,
            windows_sys::core::w!("Microsoft YaHei UI"),
        )
    };
    if font.is_null() {
        return None;
    }
    let result = (|| {
        if !render(probe.dc, &mut r, font, flags | DT_CALCRECT) {
            return None;
        }
        let w = (r.right + SCALE - 1) / SCALE;
        let h = (r.bottom + SCALE - 1) / SCALE;
        if !(1..=8192).contains(&w) || !(1..=256).contains(&h) {
            return None;
        }
        let mut tmp = Dib::compatible(null_mut(), w * SCALE, h * SCALE).ok()?;
        tmp.pixels_mut().fill(0);
        if !render(tmp.dc, &mut r, font, flags) || unsafe { GdiFlush() } == 0 {
            return None;
        }
        let mut alpha = vec![0u8; (w * h) as usize];
        for y in 0..h {
            for x in 0..w {
                let mut sum = 0;
                for j in 0..SCALE {
                    let offset = ((y * SCALE + j) * tmp.w + x * SCALE) as usize;
                    for &p in &tmp.pixels()[offset..offset + SCALE as usize] {
                        sum += p & 255;
                    }
                }
                alpha[(y * w + x) as usize] = ((sum + 4) / 9) as u8;
            }
        }
        Some(Mask {
            width: w,
            height: h,
            alpha,
        })
    })();
    unsafe {
        DeleteObject(font);
    }
    result
}

struct Entry {
    text: String,
    size: i32,
    bold: bool,
    mask: Rc<Mask>,
}

thread_local! {
    static TYPE: Option<UiFonts> = UiFonts::open();
    static CACHE: RefCell<VecDeque<Entry>> = const { RefCell::new(VecDeque::new()) };
}

fn mask(text: &str, size: i32, bold: bool) -> Option<Rc<Mask>> {
    if let Some(mask) = CACHE.with_borrow(|c| {
        c.iter()
            .find(|item| item.size == size && item.bold == bold && item.text == text)
            .map(|item| item.mask.clone())
    }) {
        return Some(mask);
    }
    let mask = TYPE
        .with(|font| font.as_ref()?.render(text, size, bold))
        .or_else(|| fallback(text, size, bold))?;
    let mask = Rc::new(mask.trim()?);
    const BUDGET: usize = 512 * 1024;
    if mask.alpha.capacity() <= BUDGET && text.len() <= 96 {
        CACHE.with_borrow_mut(|c| {
            let mut bytes =
                c.iter().map(|e| e.mask.alpha.capacity()).sum::<usize>() + mask.alpha.capacity();
            while c.len() >= 64 || bytes > BUDGET {
                if let Some(last) = c.pop_back() {
                    bytes -= last.mask.alpha.capacity();
                } else {
                    break;
                }
            }
            c.push_front(Entry {
                text: text.into(),
                size,
                bold,
                mask: mask.clone(),
            });
        });
    }
    Some(mask)
}

fn bounded(text: &str) -> Cow<'_, str> {
    if text.chars().nth(96).is_some() {
        Cow::Owned(text.chars().take(95).chain(['…']).collect())
    } else {
        Cow::Borrowed(text)
    }
}

pub(super) fn width(text: &str, size: i32) -> i32 {
    if text.is_empty() {
        return 0;
    }
    let text = bounded(text);
    let size = size.clamp(6, 100);
    mask(&text, size, false).map_or_else(|| text.chars().count() as i32 * size, |m| m.width)
}

impl Caption<'_> {
    pub fn draw(&self, bits: &mut [u32], stride: i32, rect: Rect) {
        if rect.w <= 0 || rect.h <= 0 || stride <= 0 || self.text.trim().is_empty() {
            return;
        }
        let mut size = self.size.clamp(6, 100);
        let mut label = bounded(self.text);
        let Some(mut m) = mask(&label, size, self.bold) else {
            return;
        };
        if m.width > rect.w || m.height > rect.h {
            size = (size * rect.w / m.width)
                .min(size * rect.h / m.height)
                .max(size * 4 / 5)
                .max(6);
            let Some(small) = mask(&label, size, self.bold) else {
                return;
            };
            m = small;
        }
        if m.width > rect.w {
            let n = label.chars().count();
            let mut left = 0;
            let mut right = n;
            while left + 1 < right {
                let mid = (left + right) / 2;
                let short = label.chars().take(mid).chain(['…']).collect::<String>();
                if mask(&short, size, self.bold).is_some_and(|v| v.width <= rect.w) {
                    left = mid;
                } else {
                    right = mid;
                }
            }
            label = Cow::Owned(label.chars().take(left).chain(['…']).collect());
            let Some(short) = mask(&label, size, self.bold) else {
                return;
            };
            m = short;
        }
        let x = rect.x
            + match self.align {
                DT_CENTER => (rect.w - m.width) / 2,
                DT_RIGHT => rect.w - m.width,
                _ => 0,
            };
        let y = rect.y + (rect.h - m.height) / 2;
        let bounds = Rect::new(0, 0, stride, (bits.len() / stride as usize) as i32);
        let area = Rect::new(x, y, m.width, m.height)
            .intersect(rect)
            .intersect(bounds);
        let src = (self.ink | 0xff000000).to_le_bytes();
        for py in area.y..area.bottom() {
            for px in area.x..area.right() {
                let a = u32::from(m.alpha[((py - y) * m.width + px - x) as usize]);
                if a == 0 {
                    continue;
                }
                let dest = &mut bits[(py * stride + px) as usize];
                let old = dest.to_le_bytes();
                *dest = u32::from_le_bytes(std::array::from_fn(|k| {
                    ((u32::from(src[k]) * a + u32::from(old[k]) * (255 - a) + 127) / 255) as u8
                }));
            }
        }
    }
}
