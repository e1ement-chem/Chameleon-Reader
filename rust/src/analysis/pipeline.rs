//! The recognition network decodes rows on its own thread. Long rows can
//! start fitting against the latest accepted faces without blocking the
//! decoder. Only publish in reading order, with the same prior information
//! as a serial run. Work on a private line copy until this is verified.
use super::*;
use crate::ocr::Lattice;
use std::{sync::mpsc::Sender, thread::ScopedJoinHandle};

pub(super) struct Worker<'a> {
    // Independent wide lines cannot alter the context of a narrow label.
    // Let it proceed immediately even if a previous fit is still in flight.
    pub(super) independent: bool,
    pub(super) handle: ScopedJoinHandle<'a, Job<'a>>,
}

pub(super) struct Job<'a> {
    index: usize,
    target: &'a mut Line,
    hypotheses: Lattice,
    guessed: Vec<Face>,
    fitted: Line,
}

impl<'a> Job<'a> {
    pub(super) fn new(
        index: usize,
        target: &'a mut Line,
        hypotheses: Lattice,
        c: &Context,
    ) -> Self {
        Self {
            index,
            fitted: target.clone(),
            target,
            hypotheses,
            guessed: c.prior.clone(),
        }
    }
    pub(super) fn fit(mut self, source: &RgbImage, deep: bool, cancel: &AtomicBool) -> Self {
        if !cancel.load(Ordering::Relaxed) {
            fit_recognized(
                &mut self.fitted,
                source,
                &self.hypotheses,
                &self.guessed,
                deep,
                false,
            );
        }
        self
    }
}
#[derive(Default)]
pub(super) struct Context {
    pub(super) prior: Vec<Face>,
    pub(super) difficult: bool,
    misses: usize,
}
impl Context {
    pub(super) fn can_predict(&self) -> bool {
        !self.prior.is_empty() && self.misses < 2
    }
    pub(super) fn observe(&mut self, l: &Line) {
        if l.fit.similarity > 0.95 {
            self.prior.retain(|f| f != &l.fit.face);
            self.prior.insert(0, l.fit.face.clone());
            self.prior.truncate(8);
        }
    }
    pub(super) fn commit(
        &mut self,
        work: Worker<'_>,
        source: &RgbImage,
        deep: bool,
        cancel: &AtomicBool,
        choices: &mut [Vec<char>],
        sink: Option<&Sender<(usize, Line)>>,
    ) -> Result<()> {
        let Job {
            index,
            target,
            hypotheses,
            guessed,
            fitted,
        } = work
            .handle
            .join()
            .map_err(|_| anyhow::anyhow!("字形匹配工作线程退出"))?;
        ensure!(!cancel.load(Ordering::Acquire), "已取消识别");
        // Hard rows followed the independent search path already in the
        // previous engine. Do not propagate an unverified fallback face.
        let independent = self.difficult;
        if independent && target.text().chars().count() == 1 {
            choices[index] = crate::ocr::choices(&hypotheses, 0, 1);
        }
        if work.independent || guessed == self.prior {
            *target = fitted;
        } else {
            self.misses += 1;
            fit_recognized(target, source, &hypotheses, &self.prior, deep, false);
        }
        if !independent {
            if target.text().chars().count() == 1 && target.reading.score > 0. {
                choices[index] = crate::ocr::choices(&hypotheses, 0, 1);
            }
            self.difficult = target.fit.exact < 0.94;
            self.observe(target);
        }
        if let Some(tx) = sink {
            let _ = tx.send((index, target.clone()));
        }
        Ok(())
    }
}
