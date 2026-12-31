//! Standalone DirectWrite coverage chart, built by calibrate.py.
use chameleon::{
    model::{Face, Rect},
    pixels::row_mask,
};
fn main() {
    let text: Vec<_> = ('a'..='z').chain('A'..='Z').chain('0'..='9').collect();
    let text = text.repeat(4);
    let pos: Vec<_> = (0..text.len())
        .map(|i| i as f64 * 50. + (i / 62) as f64 * 0.25)
        .collect();
    for n in [30, 31, 32, 33] {
        let mode = 113;
        let f = Face::new("Arial", n as f64, 400, mode);
        let im = row_mask(
            Rect::new(0, 0, text.len() as i32 * 50, 56),
            &f,
            &text,
            &pos,
            38,
            true,
        );
        im.save(format!("mask{n}.png")).unwrap();
    }
}
