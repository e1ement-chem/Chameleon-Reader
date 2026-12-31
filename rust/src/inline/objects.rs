//! Artwork interrupting a text baseline. Keep the drawing in source
//! coordinates and close up only the OCR string, never the original pixels.
use super::*;
use crate::model::InlineIcon;
use crate::pixels::paint_runs_shaped;
use crate::raster::phase_at;
use image::{GrayImage, Luma};

pub(super) fn flat(l: &Line) -> bool {
    !l.manual
        && l.fit.blend.is_none()
        && l.fit.positions.len() == l.text().chars().count()
        && l.erase.dimensions() == (l.ink.w as _, l.ink.h as _)
        && l.fill.dimensions() == l.erase.dimensions()
        && l.fill.pixels().all(|p| p.0 == l.bg)
}

pub(super) fn style(f: &Fit, i: usize) -> (&Face, i32) {
    f.runs
        .iter()
        .find(|r| r.start <= i && i < r.end)
        .map_or((&f.face, 0), |r| (&r.face, r.dy))
}

fn runs(f: &Fit) -> Vec<StyleRun> {
    if !f.runs.is_empty() {
        return f.runs.clone();
    }
    vec![StyleRun {
        start: 0,
        end: f.positions.len(),
        face: f.face.clone(),
        dy: 0,
        lut: f.lut,
        subpixel: f.subpixel,
    }]
}

fn drawn(src: &RgbImage, l: &Line, area: Rect) -> RgbImage {
    let mut image = RgbImage::from_pixel(area.w as u32, area.h as u32, Rgb(l.bg));
    super::rules::render(src, &mut image, area, l, None, None, false);
    letters(&mut image, l, area);
    image
}

pub(super) fn letters(image: &mut RgbImage, l: &Line, area: Rect) {
    paint_runs_shaped(
        image,
        area,
        &l.text().chars().collect::<Vec<_>>(),
        &l.fit.positions,
        l.fit.baseline,
        &runs(&l.fit),
        None,
        false,
        l.fit.shaped,
    );
}

pub(super) fn score(source: &RgbImage, l: &mut Line) {
    let area = l
        .underlines
        .iter()
        .fold(l.ink.pad(3, 4), |r, u| r.union(u.rect))
        .intersect(l.zone)
        .intersect(Rect::image(source));
    if area.area() == 0 {
        return;
    }
    let blank = RgbImage::from_pixel(area.w as u32, area.h as u32, Rgb(l.bg));
    let mut reference = blank.clone();
    for (dx, dy, a) in l.erase.enumerate_pixels() {
        if a[0] == 0 {
            continue;
        }
        let (x, y) = (l.ink.x + dx as i32, l.ink.y + dy as i32);
        if area.contains(x, y) {
            reference.put_pixel(
                (x - area.x) as u32,
                (y - area.y) as u32,
                source[(x as u32, y as u32)],
            )
        }
    }
    for u in &l.underlines {
        let rect = u.rect.intersect(area);
        for y in rect.y..rect.bottom() {
            for x in rect.x..rect.right() {
                reference.put_pixel(
                    (x - area.x) as u32,
                    (y - area.y) as u32,
                    source[(x as u32, y as u32)],
                )
            }
        }
    }
    let mut image = drawn(source, l, area);
    super::rules::render(source, &mut image, area, l, None, None, true);
    let (exact, sim, err, n) = pixel_scores_image(&image, &reference, &blank);
    if n > 0 {
        l.fit.exact = exact;
        l.fit.similarity = sim;
        l.fit.error = err
    }
}

fn components(src: &RgbImage, l: &Line) -> Vec<Rect> {
    let em = l.fit.face.size.round() as i32;
    let band = l
        .ink
        .pad((em * 3).clamp(14, 120), (em / 4).max(2))
        .intersect(Rect::new(0, l.zone.y, src.width() as i32, l.zone.h))
        .intersect(Rect::image(src));
    if band.area() == 0 {
        return Vec::new();
    }
    let mut parts = Vec::<Rect>::new();
    let gap = (em / 4).max(4);
    for x in band.x..band.right() {
        let mut top = band.bottom();
        let mut bottom = band.y;
        for y in band.y..band.bottom() {
            let color = src[(x as u32, y as u32)].0;
            if (0..3).any(|c| color[c].abs_diff(l.bg[c]) > 2) {
                top = top.min(y);
                bottom = y + 1
            }
        }
        if top >= bottom {
            continue;
        }
        let col = Rect::new(x, top, 1, bottom - top);
        if let Some(prev) = parts.last_mut()
            && x - prev.right() < gap
        {
            *prev = prev.union(col);
        } else {
            parts.push(col)
        }
    }
    parts
}

fn looks_like_art(src: &RgbImage, l: &Line, r: Rect, body_lcd: &std::cell::OnceCell<bool>) -> bool {
    let h = l.ink.h;
    let em = l.fit.face.size.round() as i32;
    let centered = (r.center().1 - l.ink.center().1).abs() <= h.max(em) * 2 / 5;
    let dots = r.w >= em * 3 / 5 && r.h >= 2 && r.h * 3 <= em;
    if !centered
        || r.w < 3
        || r.w > 2 * em
        || r.h > em * 2
        || (!dots && (r.h * 2 < em || r.w * 5 < em))
    {
        return false;
    }
    let patch = crop(src, r);
    // A genuine LCD letter normally has coloured fringes. A vector icon
    // is generally one ink, even when its centre is transparent.
    if lcd_edges(&patch) {
        return false;
    }
    let fg = foreground(&patch, l.bg);
    let distinct = (0..3).any(|c| fg[c].abs_diff(l.fg[c]) >= 24);
    let square = r.w * 2 >= r.h && r.h * 2 >= r.w;
    let count = patch
        .pixels()
        .filter(|p| (0..3).any(|c| p[c].abs_diff(l.bg[c]) > 28))
        .count();
    // Some toolbars use precisely the body text colour for all SVG paths.
    // A flat antialiased contour next to LCD text supplies independent
    // evidence, even when the foreground colours cannot separate them.
    let contrasting_edges = || {
        *body_lcd.get_or_init(|| lcd_edges(&crop(src, l.ink)))
            && (count * 3 >= r.area() as usize * 2
                || patch
                    .pixels()
                    .filter(|p| {
                        (0..3).any(|c| p[c].abs_diff(l.bg[c]) >= 4 && p[c].abs_diff(fg[c]) >= 4)
                    })
                    .take(3)
                    .count()
                    == 3)
    };
    count >= 8 && (dots || square && (distinct || contrasting_edges()))
}

/// Preserve even the faintest anti-aliased edge of a validated icon.
/// A one-level RGB change was deliberately ignored when finding components.
fn include_fringe(src: &RgbImage, rect: Rect, bg: Color) -> Rect {
    let ring = rect.pad(1, 1).intersect(Rect::image(src));
    let mut extent = rect;
    for y in ring.y..ring.bottom() {
        for x in ring.x..ring.right() {
            if !rect.contains(x, y) && src[(x as u32, y as u32)].0 != bg {
                extent = extent.union(Rect::new(x, y, 1, 1));
            }
        }
    }
    extent
}

fn trim_ocr(l: &mut Line, a: usize, b: usize) {
    if a >= b {
        return;
    }
    let mut chars: Vec<_> = l.text().chars().collect();
    chars.drain(a..b);
    l.reading.text = chars.into_iter().collect();
    l.reading.centers.clear();
    l.reading.scores.clear();
    l.alternatives.clear();
    let adjust = |v: usize| v - v.clamp(a, b).saturating_sub(a);
    let f = &mut l.fit;
    f.positions.drain(a..b);
    for run in &mut f.runs {
        run.start = adjust(run.start);
        run.end = adjust(run.end)
    }
    f.runs.retain(|r| r.start < r.end);
    for icon in &mut l.icons {
        icon.at = adjust(icon.at)
    }
    if let Some(r) = &mut f.uniform_replacement {
        r.end = f.positions.len()
    }
}
fn clear_icon(l: &mut Line, r: Rect) {
    let band = r.intersect(l.ink);
    for y in band.y..band.bottom() {
        for x in band.x..band.right() {
            l.erase
                .put_pixel((x - l.ink.x) as u32, (y - l.ink.y) as u32, Luma([0]));
        }
    }
}

/// A row-wide fit can jump forward by one or two cells when OCR skips a
/// large drawing. Re-anchor the initial full-width syllables from the
/// measured left component, and verify every letter on both sides.
fn realign_prefix(src: &RgbImage, l: &mut Line, parts: &[Rect], index: usize, r: Rect) -> bool {
    if l.fit.exact >= 0.9 || !l.icons.is_empty() || index == 0 || index + 1 >= parts.len() {
        return false;
    }
    let em = l.fit.face.size;
    let left = parts[index - 1];
    let right = parts[index + 1];
    if em < 7.
        || (left.x - l.ink.x).abs() > 1
        || l.fit.x - (left.x as f64) < 0.5 * em
        || (r.x - left.right()).min(right.x - r.right()) < 3
    {
        return false;
    }
    let n = (left.w as f64 / em).round() as usize;
    if n < 2
        || n + 2 > l.fit.positions.len()
        || (left.w as f64 - em * n as f64).abs() > 2.
        || !l.text().chars().take(n).all(wide)
        || (l.fit.positions[n] - right.x as f64).abs() > 2.
    {
        return false;
    }
    let mut trial = l.clone();
    trial.reading.centers.clear();
    for (i, x) in trial.fit.positions[..n].iter_mut().enumerate() {
        *x = left.x as f64 + em * i as f64
    }
    trial.icons.push(InlineIcon { at: n, rect: r });
    clear_icon(&mut trial, r);
    let area = l
        .ink
        .pad(3, 4)
        .intersect(l.zone)
        .intersect(Rect::image(src));
    let blank = RgbImage::from_pixel(area.w as u32, area.h as u32, Rgb(l.bg));
    let mut reference = blank.clone();
    for (x, y, p) in trial.erase.enumerate_pixels() {
        let (x, y) = (l.ink.x + x as i32, l.ink.y + y as i32);
        if p[0] != 0 && area.contains(x, y) {
            reference[((x - area.x) as u32, (y - area.y) as u32)] = src[(x as u32, y as u32)];
        }
    }
    super::mixed::recover(&mut trial, area, &reference, &blank, true);
    score(src, &mut trial);
    if trial.fit.exact < 0.985 || trial.fit.error >= l.fit.error {
        return false;
    }
    *l = trial;
    true
}

/// OCR sometimes deletes a thin isolated divider and both of its spaces.
/// Restore a character only if the measured gap fits and its raster
/// independently explains the otherwise missing pixels.
fn missing_divider(src: &RgbImage, l: &mut Line) {
    if l.fit.exact >= 0.9999 || l.fit.exact < 0.8 || l.fit.uniform_replacement.is_some() {
        return;
    }
    let chars = l.text().chars().collect::<Vec<_>>();
    let f = &l.fit;
    for i in 1..chars.len() {
        if !wide(chars[i - 1]) || !wide(chars[i]) || l.icons.iter().any(|m| m.at == i) {
            continue;
        }
        let face = style(f, i - 1).0;
        let left = f.positions[i - 1] + glyph(face, chars[i - 1], 0.).advance;
        let gap = f.positions[i] - left;
        if !(0.6 * face.size..=2.2 * face.size).contains(&gap) {
            continue;
        }
        let space = glyph(face, ' ', 0.).advance;
        for divider in ['｜', '|', '│', '·', '→', '/'] {
            let step = glyph(face, divider, 0.).advance;
            if (gap - 2. * space - step).abs() > 0.7 {
                continue;
            }
            let mut trial = l.clone();
            let mut text = chars.clone();
            text.splice(i..i, [' ', divider, ' ']);
            trial.reading.text = text.into_iter().collect();
            trial.reading.centers.clear();
            trial.reading.scores.clear();
            trial.alternatives.clear();
            let x = ((left + space) * 4.).round() / 4.;
            trial.fit.positions.splice(i..i, [left, x, x + step]);
            for run in &mut trial.fit.runs {
                if run.start >= i {
                    run.start += 3
                }
                if run.end >= i {
                    run.end += 3
                }
            }
            for icon in &mut trial.icons {
                if icon.at >= i {
                    icon.at += 3
                }
            }
            score(src, &mut trial);
            if trial.fit.exact >= 0.995
                && trial.fit.exact > f.exact
                && trial.fit.error < f.error * 0.15
            {
                *l = trial;
                return;
            }
        }
    }
}

fn attach(src: &RgbImage, l: &mut Line, other: &[Rect]) {
    if !flat(l) || l.ink.h < 7 || l.fit.positions.len() < 2 {
        return;
    }
    let em = l.fit.face.size.round() as i32;
    let body_lcd = std::cell::OnceCell::new();
    let parts = components(src, l);
    for (idx, &r) in parts.iter().enumerate() {
        let edge = if r.right() <= l.ink.x {
            Some((0, l.ink.x - r.right()))
        } else if r.x >= l.ink.right() {
            Some((l.fit.positions.len(), r.x - l.ink.right()))
        } else {
            None
        };
        if edge.is_some_and(|(_, gap)| gap > em * 3 / 2 || gap < 2) {
            continue;
        }
        if edge.is_none() && l.fit.exact >= 1. {
            continue;
        }
        if !looks_like_art(src, l, r, &body_lcd)
            || other
                .iter()
                .any(|&box_| box_ != l.ink && box_.intersect(r).area() > 0)
        {
            continue;
        }
        let r = include_fringe(src, r, l.bg);
        if let Some((at, _)) = edge {
            l.icons.push(InlineIcon { at, rect: r });
            continue;
        }
        if realign_prefix(src, l, &parts, idx, r) {
            continue;
        }
        let chars: Vec<_> = l.text().chars().collect();
        let mut left = None;
        let mut right = None;
        for (i, &c) in chars.iter().enumerate() {
            if c.is_whitespace() {
                continue;
            }
            let (f, _) = style(&l.fit, i);
            let (x, phase) = phase_at(l.fit.positions[i], f.subpixel());
            let g = glyph(f, c, phase);
            let center = x + g.left + g.w() / 2;
            if center < r.x {
                left = Some(i)
            } else if center >= r.right() {
                right = Some(i);
                break;
            }
        }
        let at = left.map_or(0, |i| i + 1);
        let end = right.unwrap_or(chars.len());
        if end < at
            || end - at > 4
            || chars[at..end]
                .iter()
                .filter(|c| c.is_alphanumeric())
                .count()
                > 1
        {
            continue;
        }
        if (left.is_none() || right.is_none())
            && (at == end
                || chars[at..end].iter().any(|c| c.is_alphanumeric())
                || chars.len() - (end - at) < 2)
        {
            continue;
        }
        let before = left.map_or(r.x as f64 - 0.4 * em as f64, |i| {
            l.fit.positions[i] + glyph(style(&l.fit, i).0, chars[i], 0.).advance
        });
        let after = right.map_or(r.right() as f64 + 0.4 * em as f64, |i| l.fit.positions[i]);
        if after - before < 0.75 * l.fit.face.size
            || after - before > 4. * l.fit.face.size
            || before > r.x as f64 + 1.
            || after < r.right() as f64 - 1.
        {
            continue;
        }
        // Do not steal an ordinary word or a successfully matched symbol.
        let expected = crop(src, r);
        let old = drawn(src, l, r);
        let (exact, similarity, _, _) = pixel_scores(&old, &expected, l.bg);
        let detached_mark = (left.is_none() || right.is_none())
            && (after - before - r.w as f64) > 0.9 * l.fit.face.size
            && chars[at..end].iter().all(|c| !c.is_alphanumeric());
        if exact >= 0.98 || !detached_mark && (exact >= 0.80 || similarity > 0.975) {
            continue;
        }
        let mut candidate = l.clone();
        trim_ocr(&mut candidate, at, end);
        candidate.icons.push(InlineIcon { at, rect: r });
        if left.is_none() || right.is_none() {
            let last = candidate.fit.positions.len() - 1;
            let c = candidate.text().chars().next_back().unwrap();
            candidate.fit.x = candidate.fit.positions[0];
            candidate.fit.advance = candidate.fit.positions[last] - candidate.fit.x
                + glyph(style(&candidate.fit, last).0, c, 0.).advance;
        }
        clear_icon(&mut candidate, r);
        candidate.underlines = super::rules::intervals(src, &candidate);
        score(src, &mut candidate);
        candidate.underlines.clear();
        if candidate.fit.exact > l.fit.exact && candidate.fit.error < l.fit.error {
            *l = candidate
        }
    }
    if !l.icons.is_empty() && l.fit.exact < 0.94 && l.fit.runs.len() >= 2 {
        let area = l
            .ink
            .pad(3, 4)
            .intersect(l.zone)
            .intersect(Rect::image(src));
        let blank = RgbImage::from_pixel(area.w as u32, area.h as u32, Rgb(l.bg));
        let mut reference = blank.clone();
        for (x, y, p) in l.erase.enumerate_pixels() {
            if p[0] == 0 {
                continue;
            }
            let (x, y) = (l.ink.x + x as i32, l.ink.y + y as i32);
            if area.contains(x, y) {
                reference[((x - area.x) as u32, (y - area.y) as u32)] = src[(x as u32, y as u32)]
            }
        }
        let mut trial = l.clone();
        super::mixed::retry_han(&mut trial, area, &reference, &blank);
        if trial.fit.exact > l.fit.exact && trial.fit.error < l.fit.error {
            *l = trial
        }
    }
    if !l.icons.is_empty()
        && l.fit.exact >= 0.99
        && l.text().chars().any(|c| c.is_ascii_alphanumeric())
    {
        super::mixed::recover_spaces(l);
    }
    missing_divider(src, l);
}

fn combined_mask(left: &Line, second: &Line) -> (Rect, GrayImage) {
    let union = left.ink.union(second.ink);
    let mut erase = GrayImage::new(union.w as u32, union.h as u32);
    for l in [left, second] {
        for (x, y, m) in l.erase.enumerate_pixels() {
            if m[0] != 0 {
                erase.put_pixel(
                    (l.ink.x - union.x) as u32 + x,
                    (l.ink.y - union.y) as u32 + y,
                    *m,
                )
            }
        }
    }
    (union, erase)
}

/// A pair of narrow dots in a full-width cell may be over a whole em
/// away from the preceding comma. A small OCR box at that point can be
/// an icon or a separate field. Only join a punctuation glyph if the
/// entire combined line renders identically, including subpixel fringes.
fn attach_quote(src: &RgbImage, first: &Line, mark: &Line, grid: &GrayImage) -> Option<Line> {
    let n = first.fit.positions.len();
    let r = mark.ink;
    if n < 4
        || mark.manual
        || mark.text().chars().count() != 1
        || r.x < first.ink.right()
        || r.h < 2
        || r.w < 2
        || r.h * 2 > first.ink.h
        || r.w > first.ink.h
        || r.y < first.ink.y - 2
        || r.bottom() > first.ink.y + first.ink.h / 2 + 1
        || mark.bg != first.bg
        || first.fit.exact < 1.
        || first.fit.shaped
        || first.zone.right() != mark.zone.x
        || !first
            .text()
            .ends_with(['，', '。', '！', '？', '：', '；', '、', '…'])
        || first
            .text()
            .chars()
            .filter(|c| crate::fitting::han(*c))
            .take(3)
            .count()
            < 3
        || !first.icons.is_empty()
        || !mark.icons.is_empty()
        || !flat(first)
        || !flat(mark)
    {
        return None;
    }
    let (face, dy) = style(&first.fit, n - 1);
    let last = first.text().chars().next_back()?;
    let predicted = first.fit.positions[n - 1] + glyph(face, last, 0.).advance + first.fit.tracking;
    if (r.x as f64 - predicted).abs() > face.size + 1.
        || (first.ink.right()..r.right())
            .any(|x| (r.y..r.bottom()).any(|y| grid[(x as u32, y as u32)][0] != 0))
    {
        return None;
    }
    let baseline = first.fit.baseline + dy;
    for ch in ['“', '”', '‘', '’'] {
        for phase in [0., 0.25, 0.5, 0.75, 0.125, 0.375, 0.625, 0.875] {
            if phase != 0. && !face.subpixel() {
                continue;
            }
            let g = glyph(face, ch, phase);
            if !g.present || g.h() != r.h || g.w() != r.w || baseline + g.top != r.y {
                continue;
            }
            let x = (r.x - g.left) as f64 + phase;
            if (x - predicted).abs() > 1.5 {
                continue;
            }
            let mut joined = first.clone();
            let (union, erase) = combined_mask(first, mark);
            joined.ink = union;
            joined.erase = erase;
            joined.fill = RgbImage::from_pixel(union.w as u32, union.h as u32, Rgb(first.bg));
            joined.zone.w = mark.zone.right() - joined.zone.x;
            joined.reading.text.push(ch);
            joined.reading.centers.clear();
            joined.reading.scores.clear();
            joined.alternatives.clear();
            joined.fit.positions.push(x);
            joined.fit.advance = x + g.advance - joined.fit.x;
            if let Some(run) = joined.fit.runs.last_mut() {
                if run.end != n {
                    return None;
                }
                run.end += 1;
            }
            joined.fit.uniform_replacement = None;
            joined.fit.exact = 0.;
            score(src, &mut joined);
            if joined.fit.exact == 1. && joined.fit.error == 0. {
                return Some(joined);
            }
        }
    }
    None
}

/// The detector can end a box at a comma or quote: the ink stops well
/// before the pen does. Measure the blank from the *advance* and require
/// independent evidence that the two boxes describe a sentence.
fn continuation(
    src: &RgbImage,
    grid: &GrayImage,
    layout: &[Rect],
    left: &Line,
    right: &Line,
) -> Option<&'static str> {
    let a = &left.fit;
    let b = &right.fit;
    let last = left.text().chars().next_back()?;
    let first = right.text().chars().next()?;
    let (before, dy) = style(a, a.positions.len() - 1);
    let (after, offset) = style(b, 0);
    let em = before.size.max(after.size);
    let gap = b.x - (a.x + a.advance);
    let tolerance = (em * 0.07).clamp(0.8, 1.75);
    if !(-tolerance..=2. * em + tolerance).contains(&gap)
        || (before.size - after.size).abs() > tolerance
        || before.weight.abs_diff(after.weight) > 80
        || (a.baseline + dy - b.baseline - offset).abs() > 1
        || left.zone.right() != right.zone.x
        || left.ink.right() > right.ink.x
        || a.positions.len() + b.positions.len() < 8
        || [left, right].iter().any(|l| {
            !l.icons.is_empty()
                || !l.underlines.is_empty()
                || l.fit.uniform_replacement.is_some()
                || l.fit.similarity < 0.98
                || l.tune != Default::default()
        })
    {
        return None;
    }
    let fg = a.runs.last().map_or(a.foreground, |r| r.lut[255]);
    let next_fg = b.runs.first().map_or(b.foreground, |r| r.lut[255]);
    if (0..3).any(|i| fg[i].abs_diff(next_fg[i]) > 12)
        || left
            .text()
            .chars()
            .chain(right.text().chars())
            .filter(|&c| crate::fitting::han(c))
            .take(6)
            .count()
            < 6
    {
        return None;
    }
    let quoted = "“‘「『《".contains(first) || "”’」』》".contains(last);
    let pause = "，。、；！？…".contains(last);
    let mixed = last.is_ascii_alphabetic() != first.is_ascii_alphabetic();
    let terminal = right
        .text()
        .ends_with(['。', '！', '？', '…', '”', '’', '」', '』']);
    // A label followed by a value is not prose, even at the same size.
    let contiguous = (gap - a.tracking).abs() <= tolerance;
    if !quoted && !pause && (!last.is_alphabetic() || !contiguous && !terminal) {
        return None;
    }
    let blank = if contiguous {
        ""
    } else if gap < em * 0.7 && (gap - glyph(before, ' ', 0.).advance).abs() <= tolerance {
        " "
    } else if (gap - em).abs() <= tolerance && (pause || quoted || mixed) {
        "　"
    } else if (gap - 2. * em).abs() <= tolerance && (pause || quoted) && terminal {
        "　　"
    } else {
        return None;
    };
    // Repeated starts in a neighbouring row suggest a second column.
    // Paired dialogue marks can legitimately line up across speakers.
    if layout
        .iter()
        .copied()
        .filter(|&r| {
            r != right.ink
                && (r.x - right.ink.x).abs() <= 2
                && (r.y - right.ink.y).abs() <= (em * 4.) as i32
        })
        .nth(usize::from(quoted))
        .is_some()
    {
        return None;
    }
    let band = left.ink.union(right.ink);
    for x in left.ink.right()..right.ink.x {
        for y in band.y..band.bottom() {
            let p = (x as u32, y as u32);
            if grid[p][0] != 0 || src[p].0 != left.bg {
                return None;
            }
        }
    }
    Some(blank)
}

fn combine(
    src: &RgbImage,
    first: &Line,
    second: &Line,
    grid: &GrayImage,
    layout: &[Rect],
) -> Option<Line> {
    if first.bg != second.bg
        || first.fit.positions.len() < 2
        || second.fit.positions.len() < 2
        || (first.fit.baseline - second.fit.baseline).abs() > 1
        || first.ink.x >= second.ink.x
        || !flat(first)
        || !flat(second)
    {
        return None;
    }
    // Most same-baseline pairs are unrelated fields. Do not clone masks or
    // colour tables until a fragment really needs editing.
    let mut left = std::borrow::Cow::Borrowed(first);
    let a = first.text().chars().next_back()?;
    let b = second.text().chars().next()?;
    if first.ink.right() > second.ink.x
        && a == b
        && (first.fit.positions.last()? - second.fit.x).abs() <= 0.55 * second.fit.face.size
    {
        let left = left.to_mut();
        let n = left.fit.positions.len();
        trim_ocr(left, n - 1, n);
        let last = *left.fit.positions.last()?;
        let c = left.text().chars().next_back()?;
        left.fit.advance = last + glyph(style(&left.fit, n - 2).0, c, 0.).advance - left.fit.x;
    }
    let icon = left
        .icons
        .iter()
        .find(|i| {
            i.at == left.fit.positions.len()
                && second.icons.iter().any(|j| j.at == 0 && i.rect == j.rect)
        })
        .copied();
    let left_face = style(&left.fit, left.fit.positions.len() - 1).0;
    let right_face = style(&second.fit, 0).0;
    let next = left.fit.x + left.fit.advance;
    let gap = second.fit.x - next;
    let space_at_style_change = wide(a)
        && wide(b)
        && gap >= 5.
        && (left_face.size - right_face.size).abs() >= 2.
        && (gap - left_face.size)
            .abs()
            .min((gap - right_face.size).abs())
            <= 1.25;
    let sentence = icon.is_none() && !space_at_style_change;
    let blank = if icon.is_some() {
        ""
    } else if space_at_style_change {
        "　"
    } else {
        continuation(src, grid, layout, &left, second)?
    };
    let (union, erase) = combined_mask(&left, second);
    let mut zone = left.zone.union(second.zone).intersect(Rect::image(src));
    if sentence {
        // A caption above just one side must still limit the entire row.
        zone.y = left.zone.y.max(second.zone.y);
        zone.h = left.zone.bottom().min(second.zone.bottom()) - zone.y;
        if zone.intersect(union) != union {
            return None;
        }
    }
    let spaces = blank.chars().count();
    let attach_left = sentence || (gap - left_face.size).abs() <= (gap - right_face.size).abs();
    let mut left = left.into_owned();
    let mut spans = runs(&left.fit);
    let offset = left.fit.positions.len() + spaces;
    if spaces > 0 {
        left.reading.text.push_str(blank);
        left.fit
            .positions
            .extend((0..spaces).map(|i| next + gap * i as f64 / spaces as f64));
        if attach_left {
            spans.last_mut()?.end += spaces;
        }
    }
    for mut run in runs(&second.fit) {
        if run.start == 0 && !attach_left {
            run.start = offset - spaces
        } else {
            run.start += offset
        }
        run.end += offset;
        run.dy += second.fit.baseline - left.fit.baseline;
        spans.push(run);
    }
    for i in &second.icons {
        if !left.icons.iter().any(|r| r.rect == i.rect) {
            left.icons.push(InlineIcon {
                at: i.at + offset,
                rect: i.rect,
            });
        }
    }
    left.reading.text.push_str(second.text());
    left.reading.centers.clear();
    left.reading.scores.clear();
    left.alternatives.clear();
    left.reading.score = first.reading.score.min(second.reading.score);
    left.ink = union;
    left.zone = zone;
    left.erase = erase;
    left.fill = RgbImage::from_pixel(union.w as u32, union.h as u32, Rgb(left.bg));
    left.fit.positions.extend_from_slice(&second.fit.positions);
    left.fit.advance = second.fit.x + second.fit.advance - left.fit.x;
    left.fit.uniform_replacement = None;
    if sentence
        && first.fit.runs.is_empty()
        && second.fit.runs.is_empty()
        && first.fit.face == second.fit.face
        && first.fit.subpixel == second.fit.subpixel
        && first.fit.foreground == second.fit.foreground
        && first.fit.baseline == second.fit.baseline
    {
        // Separate samples of one font often have complementary coverage
        // levels. Prefer one palette only when every source pixel survives.
        if first.fit.lut != second.fit.lut {
            let mask = row_mask(
                union,
                &left.fit.face,
                &left.text().chars().collect::<Vec<_>>(),
                &left.fit.positions,
                left.fit.baseline,
                left.fit.subpixel,
            );
            left.fit.lut = learn_lut(&mask, &crop(src, union), left.bg, left.fit.foreground);
        }
        score(src, &mut left);
        if left.fit.exact == 1. {
            return Some(left);
        }
        left.fit.lut = first.fit.lut;
    }
    left.fit.runs = spans;
    score(src, &mut left);
    if sentence
        && (left.fit.exact < first.fit.exact.min(second.fit.exact)
            || left.fit.error > first.fit.error.max(second.fit.error))
    {
        return None;
    }
    (left.fit.exact >= 0.95 && left.fit.similarity >= 0.98).then_some(left)
}

/// A full-height stroke inside a Han cell may have been masked as a
/// table boundary. Release it only if the complete shape, including
/// the two adjacent columns, is predicted by the fitted font exactly.
fn release_strokes(src: &RgbImage, l: &mut Line, grid: &mut GrayImage) {
    if !flat(l) || l.fit.exact < 0.8 || l.fit.exact >= 1. || l.ink.h < 8 || !l.icons.is_empty() {
        return;
    }
    let b = l.ink;
    let masked = |x: i32| {
        (b.y..b.bottom())
            .filter(|&y| grid[(x as u32, y as u32)][0] > 0)
            .count()
            * 4
            >= 3 * b.h as usize
    };
    let mut x = b.x;
    let mut verified = Vec::new();
    let prediction = std::cell::OnceCell::new();
    while x < b.right() {
        if !masked(x) {
            x += 1;
            continue;
        }
        let start = x;
        while x < b.right() && masked(x) {
            x += 1
        }
        if start <= b.x || x >= b.right() {
            continue;
        }
        let in_cell = l.text().chars().enumerate().any(|(i, c)| {
            let face = style(&l.fit, i).0;
            let pen = l.fit.positions[i];
            crate::fitting::han(c)
                && start as f64 > pen + face.size * 0.1
                && (x as f64) < pen + face.size * 0.92
                && (x - start) as f64 <= face.size * 0.3
        });
        if !in_cell {
            continue;
        }
        let continues = (start..x).any(|v| {
            [b.y - 2, b.bottom() + 1].into_iter().any(|y| {
                src.get_pixel_checked(v as _, y as _)
                    .is_some_and(|p| p.0 != l.bg)
            })
        });
        if continues {
            continue;
        }
        let old = prediction.get_or_init(|| drawn(src, l, b));
        let mut amount = 0;
        let exact = (start - 1..=x).all(|u| {
            (b.y..b.bottom()).all(|v| {
                let pixel = src[(u as u32, v as u32)];
                if pixel.0 != l.bg && u >= start && u < x {
                    amount += 1
                }
                old[((u - b.x) as u32, (v - b.y) as u32)] == pixel
            })
        });
        if exact && amount >= b.h / 2 {
            verified.push(start..x)
        }
    }
    if verified.is_empty() {
        return;
    }
    let mut trial = l.clone();
    for strip in &verified {
        for x in strip.clone() {
            for y in b.y..b.bottom() {
                if src[(x as u32, y as u32)].0 != l.bg {
                    trial.erase[((x - b.x) as u32, (y - b.y) as u32)].0 = [255];
                }
            }
        }
    }
    score(src, &mut trial);
    if trial.fit.exact < 0.995 || trial.fit.exact <= l.fit.exact || trial.fit.error > l.fit.error {
        return;
    }
    *l = trial;
    for strip in verified {
        for x in strip {
            for y in b.y..b.bottom() {
                grid[(x as u32, y as u32)].0 = [0]
            }
            // A narrow negative space between two verified uprights can
            // also be classified as a rule. The detector extends a rule
            // through identical pixels up to the next stroke. Undo only
            // that contiguous, completely blank extension.
            if (b.y..b.bottom()).all(|y| src[(x as _, y as _)].0 == l.bg) {
                for (mut y, step) in [(b.y - 1, -1), (b.bottom(), 1)] {
                    while let Some(pixel) = src.get_pixel_checked(x as _, y as _) {
                        let mask = &mut grid[(x as _, y as _)][0];
                        if *mask == 0 || pixel.0 != l.bg {
                            break;
                        }
                        *mask = 0;
                        y += step;
                    }
                }
            }
        }
    }
}

pub(super) fn attach_and_join(src: &RgbImage, lines: &mut Vec<Line>, grid: &mut GrayImage) {
    let mut i = 0;
    while i + 1 < lines.len() {
        if let Some(joined) = attach_quote(src, &lines[i], &lines[i + 1], grid) {
            lines[i] = joined;
            lines.remove(i + 1);
        }
        i += 1;
    }
    let geometry: Vec<_> = lines.iter().map(|l| l.ink).collect();
    for l in lines.iter_mut() {
        attach(src, l, &geometry);
        release_strokes(src, l, grid);
        for icon in &l.icons {
            let r = icon.rect.intersect(Rect::image(src));
            // The line detector provisionally splits a blank margin down
            // its middle. Once the adjacent object is known, the remaining
            // clear space can accommodate wider words or final punctuation.
            let right = l.zone.right();
            if icon.at == l.fit.positions.len()
                && r.x > right
                && right == (l.ink.right() + r.x) / 2
                && (right..r.x).all(|x| {
                    (l.ink.y..l.ink.bottom()).all(|y| {
                        let pos = (x as u32, y as u32);
                        grid[pos][0] == 0 && src[pos].0 == l.bg
                    })
                })
            {
                l.zone.w = r.x - l.zone.x;
            }
            for y in r.y..r.bottom() {
                for x in r.x..r.right() {
                    grid.put_pixel(x as u32, y as u32, Luma([255]))
                }
            }
        }
    }
    let mut i = 0;
    while i + 1 < lines.len() {
        if let Some(joined) = combine(src, &lines[i], &lines[i + 1], grid, &geometry) {
            lines[i] = joined;
            lines.remove(i + 1);
        } else {
            i += 1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pixels::{colorize, linear_lut};

    fn fragments(spaces: usize) -> (RgbImage, GrayImage, Line, Line) {
        let (a, b) = ("雨终于停了，", "大家收好雨伞继续赶路。");
        let text = format!("{a}{}{b}", "　".repeat(spaces));
        let face = Face::new("Microsoft YaHei", 16., 400, 12);
        let bounds = Rect::new(0, 0, 360, 44);
        let positions: Vec<_> = (0..text.chars().count())
            .map(|i| 12. + 16. * i as f64)
            .collect();
        let lut = linear_lut([255; 3], [35; 3]);
        let ink = row_mask(
            bounds,
            &face,
            &text.chars().collect::<Vec<_>>(),
            &positions,
            29,
            true,
        );
        let src = colorize(&ink, &lut);
        let grid = GrayImage::new(360, 44);
        let split = a.chars().count() + spaces;
        let x = positions[split] as i32 - (spaces as i32 * 8);
        let fragment = |word: &str, start: usize, zone: Rect| {
            let mut l = crate::vision::manual_line(&src, zone, &grid).unwrap();
            l.manual = false;
            l.reading.text = word.into();
            l.reading.score = 1.;
            l.fit = Fit {
                face: face.clone(),
                x: positions[start],
                baseline: 29,
                advance: word.chars().count() as f64 * 16.,
                foreground: lut[255],
                background: lut[0],
                lut,
                subpixel: true,
                positions: positions[start..start + word.chars().count()].to_vec(),
                ..Default::default()
            };
            score(&src, &mut l);
            assert_eq!(l.fit.exact, 1.);
            l
        };
        let left = fragment(a, 0, Rect::new(0, 0, x, 44));
        let right = fragment(b, split, Rect::new(x, 0, 360 - x, 44));
        (src, grid, left, right)
    }

    #[test]
    fn split_sentence_reuses_one_face_and_keeps_the_original_pens() {
        for n in [1, 2] {
            let (src, grid, left, mut right) = fragments(n);
            // Two independent measurements can disagree at an unused level.
            right.fit.lut[2][1] = 0;
            let joined = combine(&src, &left, &right, &grid, &[]).unwrap();
            let suffix = left.fit.positions.len() + n;
            assert_eq!(
                joined.text(),
                format!("{}{}{}", left.text(), "　".repeat(n), right.text())
            );
            assert_eq!(joined.fit.positions[suffix..], right.fit.positions);
            assert!(joined.fit.runs.is_empty());
            assert_eq!(drawn(&src, &joined, Rect::image(&src)), src);
        }
    }

    #[test]
    fn same_baseline_does_not_erase_a_table_separator_or_a_manual_cut() {
        let (src, mut grid, left, mut right) = fragments(1);
        let peer = right.ink.shifted(1, 32);
        assert!(combine(&src, &left, &right, &grid, &[peer]).is_none());
        let point = (left.zone.right() as u32, right.ink.center().1 as u32);
        grid[point][0] = 255;
        assert!(combine(&src, &left, &right, &grid, &[]).is_none());
        grid[point][0] = 0;
        right.tune.separate(1, 3);
        assert!(combine(&src, &left, &right, &grid, &[]).is_none());
        right.tune.cuts.clear();
        right.fit.foreground = [0, 95, 188];
        assert!(combine(&src, &left, &right, &grid, &[]).is_none());
    }
}
