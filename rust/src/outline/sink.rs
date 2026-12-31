//! Get DirectWrite's outline at the physical em to retain its native rounding.
use super::{Api, Object};
use std::sync::Mutex;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::DirectWrite::IDWriteFontFace;
use windows::core::{ComObject, implement};
use windows_numerics::Vector2;

enum Segment {
    Start(Vector2),
    Line(Vector2),
    Curve(D2D1_BEZIER_SEGMENT),
    Close,
}

#[implement(ID2D1SimplifiedGeometrySink)]
struct PathSink {
    path: Mutex<Vec<Segment>>,
}
impl ID2D1SimplifiedGeometrySink_Impl for PathSink_Impl {
    fn SetFillMode(&self, _: D2D1_FILL_MODE) {}
    fn SetSegmentFlags(&self, _: D2D1_PATH_SEGMENT) {}
    fn BeginFigure(&self, point: &Vector2, _: D2D1_FIGURE_BEGIN) {
        if let Ok(mut p) = self.path.lock() {
            p.push(Segment::Start(*point));
        }
    }
    fn AddLines(&self, points: *const Vector2, n: u32) {
        if points.is_null() {
            return;
        }
        // SAFETY: DirectWrite supplies n points for the duration of this call.
        let pts = unsafe { std::slice::from_raw_parts(points, n as usize) };
        if let Ok(mut p) = self.path.lock() {
            p.extend(pts.iter().copied().map(Segment::Line))
        }
    }
    fn AddBeziers(&self, points: *const D2D1_BEZIER_SEGMENT, n: u32) {
        if points.is_null() {
            return;
        }
        // SAFETY: DirectWrite supplies n curves for the duration of this call.
        let pts = unsafe { std::slice::from_raw_parts(points, n as usize) };
        if let Ok(mut p) = self.path.lock() {
            p.extend(pts.iter().copied().map(Segment::Curve))
        }
    }
    fn EndFigure(&self, _: D2D1_FIGURE_END) {
        if let Ok(mut p) = self.path.lock() {
            p.push(Segment::Close);
        }
    }
    fn Close(&self) -> windows::core::Result<()> {
        Ok(())
    }
}

pub(super) fn path(
    api: &Api,
    face: &IDWriteFontFace,
    code: u32,
    em: f32,
    phase: f32,
    scale: f32,
) -> Option<Object> {
    let mut id = 0;
    let sink = ComObject::new(PathSink {
        path: Mutex::new(vec![]),
    });
    // SAFETY: one Unicode scalar and one index. The sink owns all received
    // geometry, the path builder copies point data, and detach transfers ownership.
    unsafe {
        face.GetGlyphIndices(&code, 1, &mut id).ok()?;
        if id == 0 {
            return None;
        }
        face.GetGlyphRunOutline(
            em,
            &id,
            None,
            None,
            1,
            false,
            false,
            sink.as_interface::<ID2D1SimplifiedGeometrySink>(),
        )
        .ok()?;
        let builder = Object::wrap((api.pathbuilder_new)(), api.pathbuilder_delete)?;
        let inv = 1. / scale;
        let xy = |v: &Vector2| ((v.X + phase) * inv, v.Y * inv);
        let mut prev = Vector2::default();
        for seg in sink.path.lock().ok()?.iter() {
            match seg {
                Segment::Start(point) => {
                    let (x, y) = xy(point);
                    prev = *point;
                    (api.pathbuilder_move_to)(builder.0, x, y)
                }
                Segment::Line(point) => {
                    let (x, y) = xy(point);
                    if prev != *point {
                        (api.pathbuilder_line_to)(builder.0, x, y)
                    }
                    prev = *point;
                }
                Segment::Curve(curve) => {
                    let (x1, y1) = xy(&curve.point1);
                    let (x2, y2) = xy(&curve.point2);
                    let (x3, y3) = xy(&curve.point3);
                    // TrueType quadratic outlines arrive as elevated cubic Béziers.
                    // Reconstruct the original control point before stroking to
                    // avoid a different approximation of the stroke boundary.
                    let control = |a: Vector2, b: Vector2| Vector2 {
                        X: a.X + 1.5 * (b.X - a.X),
                        Y: a.Y + 1.5 * (b.Y - a.Y),
                    };
                    let p = control(prev, curve.point1);
                    let other = control(curve.point3, curve.point2);
                    if p.X.to_bits().abs_diff(other.X.to_bits()) <= 10
                        && p.Y.to_bits().abs_diff(other.Y.to_bits()) <= 10
                    {
                        let (qx, qy) = xy(&p);
                        (api.pathbuilder_quad_to)(builder.0, qx, qy, x3, y3);
                    } else {
                        (api.pathbuilder_cubic_to)(builder.0, x1, y1, x2, y2, x3, y3);
                    }
                    prev = curve.point3;
                }
                Segment::Close => (api.pathbuilder_close)(builder.0),
            }
        }
        Object::wrap((api.pathbuilder_detach_path)(builder.0), api.path_delete)
    }
}
