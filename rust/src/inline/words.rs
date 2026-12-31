//! Expand the font search around individual words, not the majority face
//! of the row. A smaller English label can be several pixels shorter.
use super::*;

fn words(src: &Source<'_>) -> Vec<Vec<usize>> {
    let mut spans = vec![];
    let mut prev = None::<usize>;
    for &i in &src.order {
        if prev.is_none_or(|j| {
            i != j + 1
                || src.script[j] != src.script[i]
                || (src.chars[i].is_ascii_uppercase() && src.chars[j].is_ascii_lowercase())
        }) {
            spans.push(Vec::new());
        }
        spans.last_mut().unwrap().push(i);
        prev = Some(i);
    }
    spans
}

/// A continuation of a ligature has no separate ink. Matching it in
/// isolation often picks a different thin face or a false colour boundary.
pub(super) fn cluster_samples(
    src: &Source<'_>,
    faces: &[(Face, i32)],
    points: &[Sample],
) -> Option<Vec<Sample>> {
    let mut out = points.to_vec();
    let mut changed = false;
    for span in words(src) {
        if span.len() < 2 || !span.iter().all(|&i| src.chars[i].is_ascii_alphabetic()) {
            continue;
        }
        let start = points.partition_point(|p| p.idx < span[0]);
        let word = &mut out[start..start + span.len()];
        let mut votes = vec![0; faces.len()];
        for p in word.iter() {
            votes[p.face] += 1;
        }
        let primary = (0..votes.len()).max_by_key(|&k| votes[k])?;
        let (face, base) = &faces[primary];
        let ligatures = crate::raster::ligatures(face, &src.chars[span[0]..span[0] + span.len()]);
        for (p, cluster) in word.iter_mut().zip(ligatures) {
            if cluster.is_some() {
                p.face = primary;
                p.baseline = *base;
                changed = true;
            }
        }
    }
    changed.then_some(out)
}
fn anchors(src: &Source<'_>, span: &[usize]) -> Vec<usize> {
    let mut letters: Vec<_> = span
        .iter()
        .copied()
        .filter(|&i| src.chars[i].is_alphanumeric())
        .collect();
    letters.sort_by_key(|&i| {
        let c = src.chars[i];
        if "liIt1一二口".contains(c) {
            2
        } else if c.is_lowercase() {
            1
        } else {
            0
        }
    });
    let mut seen = HashSet::new();
    letters.retain(|&i| seen.insert(src.chars[i]));
    if letters.len() > 4 {
        vec![
            letters[0],
            letters[letters.len() / 3],
            letters[2 * letters.len() / 3],
            *letters.last().unwrap(),
        ]
    } else {
        letters
    }
}

fn candidates(src: &Source<'_>, base: &Face, ids: &[usize], is_han: bool) -> Vec<(Face, i32)> {
    if ids.is_empty() {
        return vec![];
    }
    let names: &[&str] = if is_han {
        &[
            &base.family,
            "Microsoft YaHei",
            "SimSun",
            "DengXian",
            "KaiTi",
            "FangSong",
            "SimHei",
            "MiSans",
        ]
    } else {
        // Several script-specific Windows fonts reuse a UI typeface's
        // Latin outlines but ship different kerning tables. The stable
        // rankings below should break exact ties in favour of common
        // Latin families, independent of the provisional whole-row fit.
        &[
            "Arial",
            "Microsoft YaHei",
            "Microsoft YaHei UI",
            "Calibri",
            "Segoe UI",
            "Consolas",
            "Times New Roman",
            "Georgia",
            "Tahoma",
            "Verdana",
            "DengXian",
            "SimSun",
            "Cambria",
            "Segoe UI Variable Text",
            &base.family,
        ]
    };
    let mut seen = HashSet::new();
    let names: Vec<_> = names
        .iter()
        .copied()
        .filter(|&n| seen.insert(n) && families().iter().any(|(f, _)| n == f))
        .filter(|&n| !is_han || has_han(&Face::new(n, src.em, 400, 12)))
        .collect();
    let modes: &[i32] = if src.lcd {
        &[12, 13, 45]
    } else {
        &[112, 113, 145, 4, 5, 37]
    };
    let rough = &ids[..2.min(ids.len())];
    let mut coarse = vec![];
    let lo = (src.em * 0.6).round().max(7.) as i32;
    let hi = (src.em * 1.48)
        .round()
        .min((src.area.h as f64 * 1.6).round()) as i32;
    let probe_modes = if src.lcd { [12, 13] } else { [112, 113] };
    for size in lo..=hi {
        for name in &names {
            for weight in [400, 700] {
                let high = rough
                    .iter()
                    .map(|&i| {
                        let mut top = 0.0_f64;
                        for mode in probe_modes {
                            let f = Face::new(*name, size as f64, weight, mode);
                            for phase in [0., 0.5] {
                                if let Some(p) =
                                    src.locate(i, &f, phase, None, src.nominal(i), src.em)
                                {
                                    top = top.max(p.quality);
                                }
                            }
                        }
                        top
                    })
                    .sum::<f64>()
                    / rough.len() as f64;
                if high > 0.5 {
                    coarse.push((high, *name, size, weight))
                }
            }
        }
    }
    coarse.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut ranks = vec![];
    for (_, name, em, w) in coarse.iter().take(24) {
        for &mode in modes {
            let val = src.rank(Face::new(*name, *em as f64, *w, mode), ids);
            if val.2 != 0 {
                ranks.push(val)
            }
        }
    }
    ranks.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut top: Vec<_> = ranks
        .iter()
        .take(3)
        .map(|(_, f, y)| (f.clone(), *y))
        .collect();
    if !src.lcd {
        top.extend(
            ranks
                .iter()
                .filter(|(_, f, _)| f.mode >= 100)
                .take(3)
                .map(|(_, f, y)| (f.clone(), *y)),
        );
    }
    top
}

pub(super) fn expand(
    src: &Source<'_>,
    base: &Face,
    initial: Vec<(Face, i32)>,
    split: usize,
) -> (Vec<(Face, i32)>, usize) {
    let mut lists = [Vec::new(), Vec::new()];
    let add = |list: &mut Vec<(Face, i32)>, item: (Face, i32)| {
        if !list.iter().any(|(face, _)| *face == item.0) {
            list.push(item)
        }
    };
    // Two isolated numbers in a sentence can carry the same evidence as a
    // contiguous number. Pool their glyph probes, not their spacing or pen
    // positions. The full row still has to win both independent RGB tests.
    let spans = words(src);
    let digits: Vec<_> = spans
        .iter()
        .filter(|span| span.len() == 1 && src.chars[span[0]].is_ascii_digit())
        .map(|span| span[0])
        .collect();
    if digits.len() >= 2 {
        let ids = anchors(src, &digits);
        for item in candidates(src, base, &ids, false) {
            add(&mut lists[1], item);
        }
    }
    for span in spans.into_iter().filter(|v| v.len() >= 2).take(10) {
        let ids = anchors(src, &span);
        let han = src.script[span[0]];
        let list = &mut lists[if han { 0 } else { 1 }];
        for item in candidates(src, base, &ids, han) {
            add(list, item);
        }
    }
    for (i, item) in initial.into_iter().enumerate() {
        let list = &mut lists[usize::from(i >= split)];
        if list.len() < 18 {
            add(list, item)
        }
    }
    let [mut chinese, latin] = lists;
    let cut = chinese.len();
    chinese.extend(latin);
    (chinese, cut)
}

/// A CJK sentence has no lexical word spaces. Estimate changes in the
/// average direction of ink from the paper and the measured full-width
/// pitch, then search the new face candidates on each side independently.
/// These are proposals only. The full row must improve after composition.
pub(super) fn variable_cjk(
    src: &Source<'_>,
    base: &Face,
    initial: Vec<(Face, i32)>,
) -> Option<Vec<(Face, i32)>> {
    let profile = |i: usize| {
        let x = src.nominal(i);
        let a = (x + src.em * 0.15).round().max(0.) as u32;
        let b = (x + src.em * 0.85).round().min(src.area.w as f64) as u32;
        let mut sums = [0f64; 3];
        let mut peak = 0.;
        for y in 0..src.reference.height() {
            for x in a..b {
                let pixel = src.reference[(x, y)];
                for c in 0..3 {
                    sums[c] += src.bg[c] as f64 - pixel[c] as f64;
                }
                let level = (0..3).map(|c| pixel[c].abs_diff(src.bg[c])).max().unwrap();
                peak = f64::max(peak, level as f64);
            }
        }
        let norm = sums.iter().map(|c| c.abs()).fold(1., f64::max);
        (sums.map(|c| c / norm), peak)
    };
    let mut groups = Vec::<Vec<usize>>::new();
    let mut previous = None::<([f64; 3], f64)>;
    for &i in &src.order {
        let (color, peak) = profile(i);
        let separate = previous.is_some_and(|(prior, density)| {
            (0..3).any(|c| (color[c] - prior[c]).abs() > 0.18) || (density - peak).abs() > 55.
        });
        let pitch = if i >= 2 && i + 2 < src.chars.len() {
            let before = src.nominal(i - 1) - src.nominal(i - 2);
            let first = src.nominal(i + 1) - src.nominal(i);
            let second = src.nominal(i + 2) - src.nominal(i + 1);
            (before - first).abs() > 2.25
                && (first - second).abs() < 0.8
                && before > src.em * 0.65
                && first > src.em * 0.65
        } else {
            false
        };
        if groups
            .last()
            .is_none_or(|p| p.last() != i.checked_sub(1).as_ref())
            || separate
            || pitch
        {
            groups.push(Vec::new());
        }
        groups.last_mut()?.push(i);
        previous = Some((color, peak));
    }
    if groups.len() < 2 || groups.len() > 12 {
        return None;
    }
    let mut faces = vec![];
    for group in groups.iter().filter(|g| g.len() >= 2) {
        let probes = anchors(src, group);
        for candidate in candidates(src, base, &probes, true) {
            if !faces
                .iter()
                .any(|entry: &(Face, i32)| entry.0 == candidate.0)
            {
                faces.push(candidate)
            }
        }
    }
    if faces.is_empty() {
        return None;
    }
    for candidate in initial {
        if !faces.iter().any(|entry| entry.0 == candidate.0) {
            faces.push(candidate)
        }
    }
    Some(faces)
}
