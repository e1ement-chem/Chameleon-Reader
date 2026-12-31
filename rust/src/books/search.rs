//! A resumable substring search over the reader's own Unicode scalar offsets.
//! The UI passes a bounded slice each frame. No second copy of the novel or
//! persistent index is needed, even for a very frequent one-character query.
use std::time::{Duration, Instant};

const WORDS: usize = 16;
const STRIDE: usize = 64 * WORDS;
struct Block {
    base: usize,
    rank: usize,
    bits: [u64; WORDS],
}

#[derive(Default)]
struct Positions {
    blocks: Vec<Block>,
    total: usize,
}

impl Positions {
    fn append(&mut self, at: usize) {
        let base = at / STRIDE * STRIDE;
        if self.blocks.last().is_none_or(|b| b.base != base) {
            self.blocks.push(Block {
                base,
                rank: self.total,
                bits: [0; WORDS],
            });
        }
        self.blocks.last_mut().unwrap().bits[(at - base) / 64] |= 1u64 << (at % 64);
        self.total += 1;
    }
    fn before(&self, at: usize) -> usize {
        let n = self.blocks.partition_point(|b| b.base < at);
        if n == 0 {
            return 0;
        }
        let block = &self.blocks[n - 1];
        let offset = (at - block.base).min(STRIDE);
        let complete = block.bits[..offset / 64]
            .iter()
            .map(|v| v.count_ones() as usize)
            .sum::<usize>();
        let rest = if offset.is_multiple_of(64) {
            0
        } else {
            (block.bits[offset / 64] & ((1u64 << (offset % 64)) - 1)).count_ones() as usize
        };
        block.rank + complete + rest
    }
    fn get(&self, index: usize) -> Option<usize> {
        if index >= self.total {
            return None;
        }
        let n = self.blocks.partition_point(|b| b.rank <= index);
        let block = &self.blocks[n - 1];
        let mut rank = index - block.rank;
        for (i, &word) in block.bits.iter().enumerate() {
            let count = word.count_ones() as usize;
            if count <= rank {
                rank -= count;
                continue;
            }
            let mut bits = word;
            for _ in 0..rank {
                bits &= bits - 1
            }
            return Some(block.base + 64 * i + bits.trailing_zeros() as usize);
        }
        None
    }
}

#[derive(Default)]
pub(crate) struct ShelfPreview {
    pub contents: bool,
    pub selected: Option<usize>,
    pub match_chars: usize,
    pub picked: Option<[f32; 2]>,
    pub top: Option<usize>,
    pub inset: f32,
    pub origin: usize,
}

#[derive(Default)]
pub(crate) struct Lookup {
    pub preview: ShelfPreview,
    pub active: bool,
    pub focus: bool,
    pub scroll: bool,
    pub shelf: String,
    pub query: String,
    pub selected: Option<usize>,
    pub last_jump: Option<usize>,
    entered: String,
    needle: Vec<char>,
    failure: Vec<usize>,
    cursor: usize,
    partial: usize,
    finished: bool,
    hits: Positions,
}

impl Lookup {
    pub fn recenter(&mut self) {
        self.selected = None;
        self.scroll = true;
    }
    fn reset(&mut self) {
        self.entered.clone_from(&self.query);
        self.needle = self
            .entered
            .trim()
            .chars()
            .map(|c| c.to_ascii_lowercase())
            .collect();
        self.failure = vec![0; self.needle.len()];
        for i in 1..self.needle.len() {
            let mut k = self.failure[i - 1];
            while k > 0 && self.needle[i] != self.needle[k] {
                k = self.failure[k - 1]
            }
            self.failure[i] = k + usize::from(self.needle[i] == self.needle[k])
        }
        self.hits = Positions::default();
        self.cursor = 0;
        self.partial = 0;
        self.finished = self.needle.is_empty();
        self.last_jump = None;
        self.recenter();
    }
    fn scan(&mut self, text: &[char], limit: usize) {
        let stop = (self.cursor + limit).min(text.len());
        for (i, ch) in text.iter().enumerate().take(stop).skip(self.cursor) {
            let c = ch.to_ascii_lowercase();
            while self.partial > 0 && c != self.needle[self.partial] {
                self.partial = self.failure[self.partial - 1]
            }
            if c == self.needle[self.partial] {
                self.partial += 1
            }
            if self.partial == self.needle.len() {
                self.hits.append(i + 1 - self.partial);
                self.partial = self.failure[self.partial - 1];
            }
        }
        self.cursor = stop;
        self.finished = self.cursor == text.len();
    }
    pub fn update(&mut self, text: &[char], at: usize) {
        if self.query != self.entered || self.cursor > text.len() {
            self.reset()
        }
        if self.needle.is_empty() {
            return;
        }
        let now = Instant::now();
        while !self.finished {
            self.scan(text, 65_536);
            if now.elapsed() >= Duration::from_millis(3) {
                break;
            }
        }
        if self.selected.is_none() && self.len() != 0 {
            let closest = self.hits.before(at);
            if closest < self.len() || self.finished {
                self.select(closest % self.len());
            }
        }
    }
    pub fn select(&mut self, index: usize) {
        if index < self.len() {
            self.selected = Some(index);
            self.scroll = true;
        }
    }
    pub fn neighbour(&self, at: usize, forward: bool) -> usize {
        if self.len() == 0 {
            return 0;
        }
        if forward {
            self.hits.before(at.saturating_add(1)) % self.len()
        } else {
            (self.hits.before(at) + self.len() - 1) % self.len()
        }
    }
    pub fn step(&mut self, forward: bool) {
        let count = self.len();
        if count == 0 {
            return;
        }
        let next = match (self.selected, forward) {
            (Some(i), true) => (i + 1) % count,
            (Some(i), false) => (i + count - 1) % count,
            (None, true) => 0,
            (None, false) => count - 1,
        };
        self.select(next)
    }
    pub fn position(&self, index: usize) -> Option<usize> {
        self.hits.get(index)
    }
    pub fn len(&self) -> usize {
        self.hits.total
    }
    pub fn complete(&self) -> bool {
        self.finished && self.entered == self.query
    }
    pub fn progress(&self, total: usize) -> usize {
        100 * self.cursor / total.max(1)
    }
    pub fn width(&self) -> usize {
        self.needle.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn match_across_chunks_with_overlapping_unicode_results() {
        let body = "🌲风风风\nAbCabc中国".chars().collect::<Vec<_>>();
        let mut q = Lookup {
            query: " 风风 ".into(),
            ..Default::default()
        };
        q.reset();
        for _ in 0..body.len() {
            q.scan(&body, 1)
        }
        assert_eq!(
            (q.len(), q.position(0), q.position(1)),
            (2, Some(1), Some(2))
        );
        q.query = "ABC".into();
        q.update(&body, 7);
        assert_eq!(q.selected, Some(1));
        assert_eq!(q.position(0), Some(5));
        assert_eq!(q.neighbour(8, true), 0);
        assert_eq!(q.neighbour(5, false), 1);
        q.step(true);
        assert_eq!(q.selected, Some(0));
        q.query.clear();
        q.update(&body, 0);
        assert_eq!(q.len(), 0);
    }
    #[test]
    fn positions_are_sparse_in_empty_ranges_and_dense_for_frequent_words() {
        let mut positions = Positions::default();
        let known = (0..4096)
            .filter(|i| *i < 1024 || *i > 3084 && i % 7 == 0)
            .collect::<Vec<_>>();
        for &p in &known {
            positions.append(p)
        }
        assert_eq!(positions.blocks.len(), 2);
        for (i, &p) in known.iter().enumerate() {
            assert_eq!(positions.get(i), Some(p))
        }
        for i in 0..5000 {
            assert_eq!(positions.before(i), known.partition_point(|&p| p < i))
        }
        assert_eq!(positions.get(known.len()), None);
    }
    #[test]
    fn dense_book_does_not_allocate_one_integer_per_hit() {
        let body = vec!['月'; 10 * 1024 * 1024];
        let mut q = Lookup {
            query: "月".into(),
            ..Default::default()
        };
        while !q.complete() {
            q.update(&body, body.len() / 2)
        }
        assert_eq!(q.len(), body.len());
        assert_eq!(q.position(body.len() - 1), Some(body.len() - 1));
        assert!(q.hits.blocks.len() * std::mem::size_of::<Block>() < 2 * 1024 * 1024);
    }
}
