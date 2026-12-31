//! Forward only a contiguous, fully fitted prefix. Work on a copy for icon
//! recovery and ink validation. The complete fit is independent of all
//! preview decisions, even when parallel glyph searches finish out of order.
use super::*;
use std::{
    sync::mpsc::{self, Receiver, Sender},
    time::{Duration, Instant},
};

pub(super) struct Opening<'a> {
    callback: &'a mut dyn FnMut(Document),
    ready: Receiver<(usize, Line)>,
    pending: Vec<Option<Line>>,
    boundaries: Vec<bool>,
    contiguous: usize,
    shown: usize,
    count: u8,
    since: Instant,
}
impl<'a> Opening<'a> {
    pub(super) fn new(
        callback: &'a mut dyn FnMut(Document),
        lines: &[Line],
    ) -> (Self, Sender<(usize, Line)>) {
        let (tx, rx) = mpsc::channel();
        let boundaries = lines
            .windows(2)
            .map(|p| {
                let a = p[0].ink;
                let b = p[1].ink;
                // Never cut a row between its text, icon and trailing label.
                b.y >= a.bottom()
            })
            .collect();
        (
            Self {
                callback,
                ready: rx,
                pending: vec![None; lines.len()],
                boundaries,
                contiguous: 0,
                shown: 0,
                count: 0,
                since: Instant::now(),
            },
            tx,
        )
    }

    pub(super) fn poll(
        &mut self,
        source: &RgbImage,
        frames: &[Rect],
        grid: &GrayImage,
        cancel: &AtomicBool,
    ) {
        for (i, l) in self.ready.try_iter() {
            self.pending[i] = Some(l)
        }
        if self.count >= 5 || cancel.load(Ordering::Acquire) {
            return;
        }
        while self.contiguous < self.pending.len() && self.pending[self.contiguous].is_some() {
            self.contiguous += 1;
        }
        let limit = self.pending.len().saturating_sub(2).min(self.contiguous);
        let Some(n) = ((self.shown + 1)..=limit)
            .rev()
            .find(|i| self.boundaries[i - 1])
        else {
            return;
        };
        let elapsed = self.since.elapsed();
        if self.count == 0 {
            if elapsed < Duration::from_millis(430)
                || n == 1 && elapsed < Duration::from_millis(900)
            {
                return;
            }
        } else if elapsed < Duration::from_millis(1350) || n < self.shown + 3 {
            return;
        }
        let mut rows = self.pending[..n]
            .iter()
            .flatten()
            .cloned()
            .collect::<Vec<_>>();
        if !rows[self.shown..].iter().any(|l| {
            l.text().chars().filter(|c| c.is_alphanumeric()).count() >= 6 && l.reading.score >= 0.85
        }) {
            return;
        }
        let mut g = grid.clone();
        finalize(source, &mut rows, &mut g);
        let mut opening = Document {
            source: source.clone(),
            lines: rows,
            frames: frames.to_owned(),
            grid: g,
            ..Default::default()
        };
        crate::review::inspect(&mut opening);
        let visible = opening
            .lines
            .iter()
            .filter(|l| l.tune.enabled && l.reading.score >= 0.85)
            .map(|l| l.text().chars().count())
            .sum::<usize>();
        if visible < 14 || cancel.load(Ordering::Acquire) {
            return;
        }
        self.shown = n;
        self.count += 1;
        self.since = Instant::now();
        (self.callback)(opening);
    }
}
