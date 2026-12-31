//! Fractional variable-font kerning for browser text. DirectWrite's glyph
//! placement rounds GPOS variation adjustments to integral design units.
//! At fractional zoom this can move the next stem to another pixel phase.
use super::{Face, glyph, native};
use ttf_parser::{
    GlyphId, Tag,
    gpos::{Device, PairAdjustment, PositioningSubtable, ValueRecord},
};

fn records(
    pair: PairAdjustment<'_>,
    left: GlyphId,
    right: GlyphId,
) -> Option<(ValueRecord<'_>, ValueRecord<'_>)> {
    match pair {
        PairAdjustment::Format1 { coverage, sets } => sets.get(coverage.get(left)?)?.get(right),
        PairAdjustment::Format2 {
            coverage,
            classes,
            matrix,
        } => {
            coverage.get(left)?;
            matrix.get((classes.0.get(left), classes.1.get(right)))
        }
    }
}

pub(super) fn advances(
    face: &Face,
    chars: &[char],
    ids: &[u16],
    shaped: &[f64],
) -> Option<Vec<f64>> {
    if ids.len() < 2 || !face.subpixel() {
        return None;
    }
    let data = crate::font_index::variable_data(&face.family)?;
    let mut font = ttf_parser::Face::parse(&data, 0).ok()?;
    for (tag, value) in native::variations(&face.family, face.weight)? {
        font.set_variation(Tag::from_bytes(&tag), value)?;
    }
    let gpos = font.tables().gpos?;
    let gdef = font.tables().gdef?;
    let language = gpos
        .scripts
        .find(Tag::from_bytes(b"latn"))
        .or_else(|| gpos.scripts.find(Tag::from_bytes(b"DFLT")))?
        .default_language?;
    let feature = language
        .feature_indices
        .into_iter()
        .filter_map(|i| gpos.features.get(i))
        .find(|f| f.tag == Tag::from_bytes(b"kern"))?;
    let mut delta = vec![0f64; ids.len()];
    for index in feature.lookup_indices {
        let lookup = gpos.lookups.get(index)?;
        for (i, pair) in ids.windows(2).enumerate() {
            for subtable in lookup.subtables.into_iter::<PositioningSubtable>() {
                let PositioningSubtable::Pair(positions) = subtable else {
                    if subtable.coverage().contains(GlyphId(pair[0])) {
                        return None;
                    }
                    continue;
                };
                let Some((a, b)) = records(positions, GlyphId(pair[0]), GlyphId(pair[1])) else {
                    continue;
                };
                for (v, slot) in [(a, i), (b, i + 1)] {
                    if v.x_placement != 0 || v.x_placement_device.is_some() {
                        return None;
                    }
                    let adjustment = match v.x_advance_device {
                        Some(Device::Variation(var)) => gdef.glyph_variation_delta(
                            var.outer_index,
                            var.inner_index,
                            font.variation_coordinates(),
                        )?,
                        Some(Device::Hinting(_)) => return None,
                        None => 0.,
                    };
                    delta[slot] += f64::from(v.x_advance) + f64::from(adjustment);
                }
                break;
            }
        }
    }
    let unit = face.size / f64::from(font.units_per_em());
    let mut result = Vec::with_capacity(ids.len());
    for (i, &c) in chars.iter().enumerate() {
        // Keep the platform shaper for substitutions and contextual runs.
        if font.glyph_index(c)?.0 != ids[i] {
            return None;
        }
        let width = glyph(face, c, 0.).advance;
        let pair = delta[i] * unit;
        if (width + pair - shaped[i]).abs() > unit * 1.05 {
            return None;
        }
        // The browser shaper uses 16.16 fixed-point coordinates before
        // accumulating advances and snapping absolute origins to quarters.
        result.push(((width * 65536.).trunc() + (pair * 65536.).round()) / 65536.);
    }
    Some(result)
}
