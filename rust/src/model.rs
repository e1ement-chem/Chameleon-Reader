use image::{GrayImage, RgbImage};
use serde::{Deserialize, Serialize};

pub type Color = [u8; 3];
pub type Lut = [Color; 256];

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}
impl Rect {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
    pub fn image(src: &RgbImage) -> Self {
        Self::new(0, 0, src.width() as _, src.height() as _)
    }
    pub fn right(self) -> i32 {
        self.x + self.w
    }
    pub fn bottom(self) -> i32 {
        self.y + self.h
    }
    pub fn area(self) -> i32 {
        self.w * self.h
    }
    pub fn center(self) -> (i32, i32) {
        (self.x + self.w / 2, self.y + self.h / 2)
    }
    pub fn contains(self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }
    pub fn pad(self, dx: i32, dy: i32) -> Self {
        Self::new(self.x - dx, self.y - dy, self.w + 2 * dx, self.h + 2 * dy)
    }
    pub fn shifted(self, dx: i32, dy: i32) -> Self {
        Self::new(self.x + dx, self.y + dy, self.w, self.h)
    }
    pub fn intersect(self, b: Self) -> Self {
        let x = self.x.max(b.x);
        let y = self.y.max(b.y);
        Self::new(
            x,
            y,
            (self.right().min(b.right()) - x).max(0),
            (self.bottom().min(b.bottom()) - y).max(0),
        )
    }
    pub fn union(self, b: Self) -> Self {
        let x = self.x.min(b.x);
        let y = self.y.min(b.y);
        Self::new(
            x,
            y,
            self.right().max(b.right()) - x,
            self.bottom().max(b.bottom()) - y,
        )
    }
}

#[derive(Clone, Debug, Default)]
pub struct Reading {
    pub text: String,
    pub score: f64,
    pub centers: Vec<f64>,
    pub scores: Vec<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Face {
    pub family: String,
    pub size: f64,
    pub weight: i32,
    pub mode: i32,
}
impl Face {
    pub fn new(family: impl Into<String>, size: f64, weight: i32, mode: i32) -> Self {
        Self {
            family: family.into(),
            size,
            weight,
            mode,
        }
    }
    pub fn gdi(&self) -> bool {
        (20..=23).contains(&self.mode)
    }
    pub fn subpixel(&self) -> bool {
        self.outlined() || (matches!((self.mode % 100) & 7, 4 | 5) && !self.gdi())
    }
    pub fn outlined(&self) -> bool {
        (436..=544).contains(&self.mode) || (636..=744).contains(&self.mode)
    }
}
impl Default for Face {
    fn default() -> Self {
        Self::new("Microsoft YaHei", 16., 400, 12)
    }
}

#[derive(Clone, Debug)]
pub struct StyleRun {
    pub start: usize,
    pub end: usize,
    pub face: Face,
    pub dy: i32,
    pub lut: Lut,
    pub subpixel: bool,
}
#[derive(Clone, Debug)]
pub struct Fit {
    pub face: Face,
    pub x: f64,
    pub baseline: i32,
    pub tracking: f64,
    pub foreground: Color,
    pub background: Color,
    pub lut: Lut,
    pub positions: Vec<f64>,
    pub subpixel: bool,
    pub exact: f64,
    pub similarity: f64,
    pub error: f64,
    pub advance: f64,
    pub quality: f64,
    pub blend: Option<Lut>,
    pub shaped: bool,
    /// GDI-compatible logical size when metrics are hinted before browser scaling.
    /// Zero uses the face's ordinary advances.
    pub latin_ppem: u16,
    pub runs: Vec<StyleRun>,
    pub uniform_replacement: Option<StyleRun>,
}
impl Default for Fit {
    fn default() -> Self {
        Self {
            face: Face::default(),
            x: 0.,
            baseline: 0,
            tracking: 0.,
            foreground: [0; 3],
            background: [255; 3],
            lut: [[0; 3]; 256],
            positions: vec![],
            subpixel: false,
            exact: 0.,
            similarity: 0.,
            error: 255.,
            advance: 0.,
            quality: 0.,
            blend: None,
            shaped: false,
            latin_ppem: 0,
            runs: vec![],
            uniform_replacement: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Segment {
    pub start: usize,
    pub end: usize,
    pub percent: u16,
    pub transparent: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpanStyle {
    pub start: usize,
    pub end: usize,
    pub family: Option<String>,
    pub size: Option<f64>,
    pub weight: Option<i32>,
    pub color: Option<Color>,
    pub underline: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tuning {
    pub enabled: bool,
    /// Explicitly harmonize neighboring glyphs without losing script-specific faces.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub coherent: bool,
    /// A format brush can carry an independent Latin face on a single row.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latin: Option<Face>,
    pub limit: usize,
    pub dx: i32,
    pub dy: i32,
    pub width: i32,
    pub tracking: f64,
    pub family: String,
    pub size: f64,
    pub weight: i32,
    pub mode: i32,
    pub color: Option<Color>,
    pub align: Align,
    pub literal: Option<String>,
    pub segments: Vec<Segment>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub styles: Vec<SpanStyle>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cuts: Vec<usize>,
}
impl Tuning {
    /// Preserve explicit boundaries even when adjacent cells currently have
    /// the same appearance. Changing one side later must not select the other.
    pub fn separate(&mut self, start: usize, end: usize) {
        if start >= end {
            return;
        }
        self.cuts.extend([start, end]);
        self.cuts.sort_unstable();
        self.cuts.dedup();
    }
    /// Apply only the property that the user changed. Split old styles at
    /// both ends and carry unrelated formatting through mixed selections.
    pub fn style_range(
        &mut self,
        start: usize,
        end: usize,
        mut update: impl FnMut(&mut SpanStyle),
    ) {
        if start >= end {
            return;
        }
        self.separate(start, end);
        let mut edges = vec![start, end];
        for part in &self.styles {
            edges.extend([part.start, part.end])
        }
        edges.sort_unstable();
        edges.dedup();
        let mut out = Vec::new();
        for range in edges.windows(2) {
            let (a, b) = (range[0], range[1]);
            let mut style = self
                .styles
                .iter()
                .find(|s| s.start <= a && a < s.end)
                .cloned()
                .unwrap_or_default();
            if start <= a && a < end {
                update(&mut style)
            }
            style.start = a;
            style.end = b;
            if style.family.is_some()
                || style.weight.is_some()
                || style.size.is_some()
                || style.color.is_some()
                || style.underline.is_some()
            {
                out.push(style)
            }
        }
        self.styles = out
    }
    pub fn restore_range(&mut self, start: usize, end: usize) {
        self.style_range(start, end, |s| *s = SpanStyle::default());
        crate::reader::set_segment(
            self,
            Segment {
                start,
                end,
                percent: 100,
                transparent: false,
            },
        );
        self.cuts.retain(|&x| x < start || x > end);
    }
}
impl Default for Tuning {
    fn default() -> Self {
        Self {
            enabled: true,
            coherent: false,
            latin: None,
            limit: 0,
            dx: 0,
            dy: 0,
            width: 0,
            tracking: 0.,
            family: String::new(),
            size: 0.,
            weight: 0,
            mode: 0,
            color: None,
            align: Align::Left,
            literal: None,
            segments: Vec::new(),
            styles: vec![],
            cuts: vec![],
        }
    }
}
/// Fixed artwork between text runs. `at` is a Unicode scalar offset and
/// does not itself consume a character from the input book.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InlineIcon {
    pub at: usize,
    pub rect: Rect,
}

/// Source underline, with physical coordinates and a half-open text range.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Underline {
    pub start: usize,
    pub end: usize,
    pub rect: Rect,
    pub color: Color,
}

#[derive(Clone, Debug, Default)]
pub struct Line {
    pub ink: Rect,
    pub zone: Rect,
    pub bg: Color,
    pub fg: Color,
    pub erase: GrayImage,
    pub fill: RgbImage,
    pub reading: Reading,
    pub alternatives: Vec<Reading>,
    pub fit: Fit,
    pub tune: Tuning,
    pub manual: bool,
    pub review: crate::review::Evidence,
    pub icons: Vec<InlineIcon>,
    pub underlines: Vec<Underline>,
}
impl Line {
    pub fn text(&self) -> &str {
        &self.reading.text
    }
    pub fn face(&self) -> Face {
        let mut f = self.fit.face.clone();
        let t = &self.tune;
        if !t.family.is_empty() {
            f.family = t.family.clone();
        }
        if t.size > 0. {
            f.size = t.size;
        }
        if t.weight > 0 {
            f.weight = t.weight;
        }
        if t.mode > 0 {
            f.mode = t.mode;
        }
        f
    }
}
#[derive(Clone, Default)]
pub struct Document {
    pub source: RgbImage,
    pub lines: Vec<Line>,
    pub frames: Vec<Rect>,
    pub grid: GrayImage,
    pub holes: Vec<Rect>,
    pub icon_groups: Vec<Vec<Rect>>,
}

impl Document {
    pub fn icon_rects(&self) -> Vec<Rect> {
        let mut icons = vec![];
        for line in &self.lines {
            icons.extend(line.icons.iter().map(|icon| icon.rect));
            if !line.tune.enabled && line.review.reason == Some(crate::review::Reason::Artwork) {
                icons.push(line.ink);
            }
        }
        icons.retain(|b| b.area() > 0);
        icons.sort_by_key(|r| (r.y, r.x, r.h, r.w));
        icons.dedup();
        icons
    }
    pub fn icon_bounds(&self, member: Rect) -> Rect {
        self.icon_groups
            .iter()
            .find(|g| g.contains(&member))
            .and_then(|g| g.iter().copied().reduce(Rect::union))
            .unwrap_or(member)
    }
    pub fn icon_group(&self, area: Rect) -> Option<usize> {
        self.icon_groups
            .iter()
            .position(|g| g.iter().copied().reduce(Rect::union) == Some(area))
    }
    fn group_members(&mut self, mut members: Vec<Rect>) {
        members.sort_by_key(|r| (r.x, r.y));
        if members.is_empty() {
            return;
        }
        for g in &mut self.icon_groups {
            g.retain(|r| !members.contains(r))
        }
        self.icon_groups.retain(|g| !g.is_empty());
        self.icon_groups.push(members);
    }
    /// A selection box joins icons for editing. Pixels between them stay editable.
    pub fn protect_group(&mut self, area: Rect) {
        let members = self
            .icon_rects()
            .into_iter()
            .filter(|&b| b.intersect(area).area() * 2 >= b.area())
            .collect();
        self.group_members(members);
    }
    pub fn restore_icon_groups(&mut self, groups: &[Vec<Rect>], sx: f64, sy: f64) {
        self.icon_groups.clear();
        if groups.is_empty() {
            return;
        }
        let available = self.icon_rects();
        for group in groups {
            let mut members = vec![];
            for old in group {
                let old = Rect::new(
                    (old.x as f64 * sx).round() as _,
                    (old.y as f64 * sy).round() as _,
                    (old.w as f64 * sx).round() as _,
                    (old.h as f64 * sy).round() as _,
                );
                if let Some(&matched) = available
                    .iter()
                    .filter(|&&r| r.intersect(old).area() * 2 >= r.area().max(old.area()))
                    .max_by_key(|&&r| r.intersect(old).area())
                    && !members.contains(&matched)
                {
                    members.push(matched)
                }
            }
            self.group_members(members);
        }
    }
}

#[cfg(test)]
mod style_tests {
    use super::*;
    #[test]
    fn each_change_remains_local_to_its_own_attribute() {
        let mut t = Tuning::default();
        t.style_range(1, 9, |s| s.weight = Some(700));
        t.style_range(3, 5, |s| s.color = Some([21, 98, 120]));
        t.style_range(5, 7, |s| s.color = Some([21, 98, 120]));
        t.style_range(4, 6, |s| s.underline = Some(true));
        assert!(t.styles.iter().all(|s| s.weight == Some(700)));
        assert!(t.cuts.contains(&5));
        assert!(t.styles.windows(2).all(|p| p[0].end <= p[1].start));
        let mut back: Tuning = serde_json::from_str(&serde_json::to_string(&t).unwrap()).unwrap();
        assert_eq!(back, t);
        back.restore_range(3, 5);
        assert!(back.styles.iter().all(|s| s.end <= 3 || s.start >= 5));
        assert_eq!(
            back.styles.iter().find(|s| s.start == 5).unwrap().underline,
            Some(true)
        );
    }
}
