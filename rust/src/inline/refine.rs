//! Resolve ambiguous style boundaries using pixel evidence from the full line.
use super::*;

fn same(a: &StyleRun, b: &StyleRun) -> bool {
    a.face == b.face && a.dy == b.dy && a.lut[255] == b.lut[255] && a.subpixel == b.subpixel
}

/// A small glyph can fit multiple weights exactly. Prefer one continuous
/// style over a one-letter island only when the re-render is at least as good.
fn smooth(src: &RgbImage, l: &mut Line) {
    let mut i = 0;
    while i + 2 < l.fit.runs.len() {
        let (a, b, c) = (&l.fit.runs[i], &l.fit.runs[i + 1], &l.fit.runs[i + 2]);
        if !same(a, c)
            || b.start + 1 != b.end
            || a.lut[255] != b.lut[255]
            || a.face.family != b.face.family
            || a.face.size != b.face.size
            || a.face.weight == b.face.weight
        {
            i += 1;
            continue;
        }
        let mut trial = l.clone();
        let first = &mut trial.fit.runs[i];
        first.end = b.end;
        trial.fit.runs.remove(i + 1);
        objects::score(src, &mut trial);
        if trial.fit.exact >= l.fit.exact && trial.fit.error <= l.fit.error {
            *l = trial
        } else {
            i += 1
        }
    }
}

/// Correct an OCR punctuation guess only if a complete blank advance is
/// visible between two full-width characters whose sizes differ.
fn spacing(src: &RgbImage, line: &mut Line, mut chars: Vec<char>) {
    let f = &line.fit;
    if f.runs
        .iter()
        .all(|r| (r.face.size - f.face.size).abs() < 1.)
    {
        return;
    }
    let mut trial = line.clone();
    for i in 1..chars.len() - 1 {
        if !"，。、：；,.".contains(chars[i])
            || !chars[i - 1].is_alphanumeric()
            || !chars[i + 1].is_alphanumeric()
        {
            continue;
        }
        let (a, b) = (objects::style(f, i - 1).0, objects::style(f, i + 1).0);
        if (a.size - b.size).abs() < 1. {
            continue;
        }
        let end = f.positions[i - 1] + glyph(a, chars[i - 1], 0.).advance;
        let gap = f.positions[i + 1] - end;
        if (gap - a.size).abs().min((gap - b.size).abs()) > 1. {
            continue;
        }
        let area = Rect::new(
            end.ceil() as i32 + 1,
            line.ink.y,
            gap.floor() as i32 - 3,
            line.ink.h,
        )
        .intersect(line.ink);
        if area.w > 1
            && (area.x..area.right())
                .all(|x| (area.y..area.bottom()).all(|y| src[(x as u32, y as u32)].0 == line.bg))
        {
            chars[i] = '\u{3000}';
            trial.fit.positions[i] = end;
        }
    }
    trial.reading.text = chars.into_iter().collect();
    mixed::recover_spaces(&mut trial);
    if trial.text() == line.text() {
        return;
    }
    // Whitespace has no optical anchor. When only one of the adjacent
    // fonts explains its measured width, use that style for replacement.
    let chars = trial.text().chars().collect::<Vec<_>>();
    let f = &mut trial.fit;
    for i in 1..chars.len() - 1 {
        if !chars[i].is_whitespace() || chars[i - 1].is_whitespace() || chars[i + 1].is_whitespace()
        {
            continue;
        }
        let (a, b) = (objects::style(f, i - 1).0, objects::style(f, i + 1).0);
        let pen = f.positions[i - 1] + glyph(a, chars[i - 1], 0.).advance;
        let gap = f.positions[i + 1] - pen;
        let error = |face: &Face| {
            (gap - if chars[i] == '\u{3000}' {
                face.size
            } else {
                glyph(face, ' ', 0.).advance
            })
            .abs()
        };
        if error(a).min(error(b)) > 1. {
            continue;
        }
        let right = error(b) < error(a);
        f.positions[i] = pen;
        if right {
            for r in &mut f.runs {
                if r.end == i + 1 {
                    r.end = i
                }
                if r.start == i + 1 {
                    r.start = i
                }
            }
        }
    }
    f.runs.retain(|r| r.start < r.end);
    trial.reading.centers.clear();
    trial.reading.scores.clear();
    trial.alternatives.clear();
    objects::score(src, &mut trial);
    if trial.fit.exact >= line.fit.exact && trial.fit.error <= line.fit.error {
        *line = trial
    }
}

pub(super) fn finish(src: &RgbImage, line: &mut Line) {
    if line.fit.exact < 0.96
        || line.fit.uniform_replacement.is_some()
        || !(2..=48).contains(&line.fit.runs.len())
        || line.fit.positions.len() < 3
        || !objects::flat(line)
    {
        return;
    }
    let chars = line.text().chars().collect::<Vec<_>>();
    if !chars.iter().all(|&c| wide(c) || c.is_whitespace()) {
        return;
    }
    spacing(src, line, chars);
    smooth(src, line);
}
