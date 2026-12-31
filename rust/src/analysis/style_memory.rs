//! Cross-session hints for *which face to try*. Entries cannot reproduce a
//! line. In particular, neither screen data nor text (or hashes of either)
//! are cache keys. The caller remeasures the entire line on every attempt.
use crate::{
    fitting::{han, wide},
    font_index,
    model::{Face, Line},
    raster::{self, Catalog},
};
use std::{
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        LazyLock, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

const CAPACITY: usize = 64;
const MAGIC: &[u8; 8] = b"CHMSTL01";
const HEADER: usize = 24;
const RECORD: usize = 15;
const MAX_BYTES: usize = HEADER + CAPACITY * RECORD;
const RETENTION_DAYS: u32 = 30;
const MAX_TRIALS: usize = 4;

#[derive(Debug, Clone)]
pub struct Stats {
    pub enabled: bool,
    pub entries: usize,
    pub capacity: usize,
    pub bytes: u64,
    /// Line fits with at least one plausible hint since process start or clear.
    pub attempts: u64,
    /// Successful full-line verifications in the same period.
    pub hits: u64,
    pub last_error: Option<String>,
}

static ENABLED: AtomicBool = AtomicBool::new(false);
static MEMORY: LazyLock<Mutex<Memory>> = LazyLock::new(Mutex::default);

#[derive(Default)]
struct Memory {
    epoch: u64,
    signature: Option<u64>,
    day: u32,
    entries: Vec<Entry>,
    bytes: u64,
    attempts: u64,
    hits: u64,
    last_error: Option<String>,
}

fn memory() -> MutexGuard<'static, Memory> {
    MEMORY.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Acquire)
}

/// Opt-in for library callers. Disabling immediately drops in-memory styles
/// and cancels outstanding commits. Only clear() deletes the existing file.
pub fn set_enabled(value: bool) {
    let mut m = memory();
    if ENABLED.swap(value, Ordering::AcqRel) == value {
        return;
    }
    m.invalidate();
    drop(m);
    // Profiles can remember styles without loading all system and bundled
    // fonts just to show the home screen. The first scan prepares the index.
    if value && font_index::status().ready {
        refresh();
    }
}

pub fn stats() -> Stats {
    let m = memory();
    Stats {
        enabled: enabled(),
        entries: m.entries.len(),
        capacity: CAPACITY,
        bytes: m.bytes,
        attempts: m.attempts,
        hits: m.hits,
        last_error: m.last_error.clone(),
    }
}

/// Clear the hints only, including while disabled. Does not touch the font
/// index, installed fonts, application preferences or any other cache.
pub fn clear() -> io::Result<()> {
    let mut m = memory();
    m.invalidate();
    m.attempts = 0;
    m.hits = 0;
    let result = path().and_then(|p| remove(&p));
    m.record(&result);
    if result.is_ok() {
        m.bytes = 0;
    }
    result
}

fn day() -> u32 {
    (SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        / 86400) as u32
}

fn path() -> io::Result<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .map(|p| p.join("Chameleon").join("font-memory-v1.bin"))
        .ok_or_else(|| io::Error::other("本地应用目录不可用"))
}

fn remove(file: &Path) -> io::Result<()> {
    match fs::remove_file(file) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// Preserve just numeric font selection parameters. The name index only
/// has meaning in the specific ordered DirectWrite catalog in the header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Style {
    family: u16,
    size: u16, // 1/64 px
    weight: u16,
    mode: u8,
    script: u8,
    optical: u16, // 1/64 pt on the optional opsz axis
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Entry {
    style: Style,
    height: u8,
    verified: u32, // UTC day only
}

fn script(chars: &[char]) -> Option<u8> {
    if chars.len() >= 6
        && chars.iter().copied().all(wide)
        && chars.iter().filter(|c| han(**c)).take(4).count() == 4
    {
        Some(1)
    } else if chars.len() >= 8
        && chars.iter().all(char::is_ascii)
        && chars
            .iter()
            .filter(|c| c.is_ascii_alphabetic())
            .take(6)
            .count()
            == 6
    {
        Some(2)
    } else {
        None
    }
}

impl Entry {
    fn learned(line: &Line, catalog: &Catalog, today: u32) -> Option<Self> {
        let fit = &line.fit;
        if !line.tune.enabled
            || line.reading.score < 0.90
            || fit.exact != 1.
            || fit.error != 0.
            || fit.blend.is_some()
            || !fit.runs.is_empty()
            || !line.icons.is_empty()
            || !line.underlines.is_empty()
        {
            return None;
        }
        let chars = line.text().chars().collect::<Vec<_>>();
        let script = script(&chars)?;
        let face = &fit.face;
        let (base, axis) =
            font_index::optical_selection(&face.family).unwrap_or((&face.family, 0.));
        let index = catalog.names.iter().position(|(name, _)| name == base)?;
        let entry = Self {
            style: Style {
                family: index.try_into().ok()?,
                size: (face.size * 64.).round() as u16,
                weight: face.weight.try_into().ok()?,
                mode: face.mode.try_into().ok()?,
                script,
                optical: (axis * 64.).round() as u16,
            },
            height: line.ink.h.try_into().ok()?,
            verified: today,
        };
        entry.valid(catalog).then_some(entry)
    }

    fn valid(&self, catalog: &Catalog) -> bool {
        let s = self.style;
        usize::from(s.family) < catalog.names.len()
            && (5 * 64..=180 * 64).contains(&s.size)
            && (1..=999).contains(&s.weight)
            && raster::MODES.iter().any(|(n, _)| *n == i32::from(s.mode))
            && matches!(s.script, 1 | 2)
            && self.height >= 5
            && self.verified > 0
    }

    fn fresh(&self, today: u32) -> bool {
        self.verified <= today && today - self.verified < RETENTION_DAYS
    }

    fn face(&self, catalog: &Catalog) -> Face {
        let s = self.style;
        let mut family = catalog.names[s.family as usize].0.clone();
        if s.optical > 0 {
            family.push_str(&format!(" [opsz={}]", f32::from(s.optical) / 64.));
        }
        Face::new(
            family,
            f64::from(s.size) / 64.,
            s.weight.into(),
            s.mode.into(),
        )
    }

    fn encode(&self, bytes: &mut Vec<u8>) {
        let s = self.style;
        bytes.extend(s.family.to_le_bytes());
        bytes.extend(s.size.to_le_bytes());
        bytes.extend(s.weight.to_le_bytes());
        bytes.extend([s.mode, s.script, self.height]);
        bytes.extend(s.optical.to_le_bytes());
        bytes.extend(self.verified.to_le_bytes());
    }

    fn decode(buf: &[u8]) -> Self {
        Self {
            style: Style {
                family: u16::from_le_bytes([buf[0], buf[1]]),
                size: u16::from_le_bytes([buf[2], buf[3]]),
                weight: u16::from_le_bytes([buf[4], buf[5]]),
                mode: buf[6],
                script: buf[7],
                optical: u16::from_le_bytes([buf[9], buf[10]]),
            },
            height: buf[8],
            verified: u32::from_le_bytes([buf[11], buf[12], buf[13], buf[14]]),
        }
    }
}

fn checksum(payload: &[u8]) -> [u8; 8] {
    let mut h = DefaultHasher::new();
    payload.hash(&mut h);
    h.finish().to_le_bytes()
}

fn encode(entries: &[Entry], signature: u64) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(HEADER + entries.len() * RECORD);
    bytes.extend(MAGIC);
    bytes.extend(signature.to_le_bytes());
    bytes.extend([0; 8]);
    for e in entries {
        e.encode(&mut bytes);
    }
    let digest = checksum(&bytes[HEADER..]);
    bytes[16..HEADER].copy_from_slice(&digest);
    bytes
}

fn decode(buf: &[u8], catalog: &Catalog) -> Option<Vec<Entry>> {
    if !(HEADER + RECORD..=MAX_BYTES).contains(&buf.len())
        || !(buf.len() - HEADER).is_multiple_of(RECORD)
        || &buf[..8] != MAGIC
        || buf[8..16] != catalog.signature.to_le_bytes()
        || buf[16..HEADER] != checksum(&buf[HEADER..])
    {
        return None;
    }
    let entries: Vec<_> = buf[HEADER..]
        .chunks_exact(RECORD)
        .map(Entry::decode)
        .collect();
    entries.iter().all(|e| e.valid(catalog)).then_some(entries)
}

impl Memory {
    fn invalidate(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.signature = None;
        self.entries = Vec::new();
    }

    fn record<T>(&mut self, result: &io::Result<T>) {
        self.last_error = result
            .as_ref()
            .err()
            .map(|e| format!("字体记忆读写失败（{}）", e.kind()));
    }

    fn load(&mut self, file: &Path, catalog: &Catalog, today: u32) -> io::Result<()> {
        let mut buf = Vec::new();
        let f = match fs::File::open(file) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        f.take(MAX_BYTES as u64 + 1).read_to_end(&mut buf)?;
        self.bytes = buf.len() as u64;
        self.entries = decode(&buf, catalog).unwrap_or_default();
        self.entries.retain(|e| e.fresh(today));
        if self.entries.is_empty() || self.entries.len() * RECORD + HEADER != buf.len() {
            self.save(file, catalog.signature)?;
        }
        Ok(())
    }

    fn save(&mut self, file: &Path, signature: u64) -> io::Result<()> {
        if self.entries.is_empty() {
            remove(file)?;
            self.bytes = 0;
            return Ok(());
        }
        let bytes = encode(&self.entries, signature);
        fs::create_dir_all(file.parent().unwrap())?;
        let tmp = file.with_extension(format!("{}.tmp", std::process::id()));
        let mut f = fs::File::create_new(&tmp)?;
        let written = f.write_all(&bytes);
        drop(f);
        if let Err(err) = written.and_then(|_| fs::rename(&tmp, file)) {
            let _ = remove(&tmp);
            return Err(err);
        }
        self.bytes = bytes.len() as u64;
        Ok(())
    }

    fn prepare(&mut self, catalog: &Catalog) -> Option<Ticket> {
        if !enabled()
            || catalog.names.is_empty()
            || catalog.signature != raster::catalog().signature
        {
            return None;
        }
        let today = day();
        if self.signature != Some(catalog.signature) {
            self.invalidate();
            self.signature = Some(catalog.signature);
            self.bytes = 0;
            let result = path().and_then(|p| self.load(&p, catalog, today));
            self.record(&result);
        } else if today != self.day {
            let n = self.entries.len();
            self.entries.retain(|e| e.fresh(today));
            if self.entries.len() != n {
                let result = path().and_then(|p| self.save(&p, catalog.signature));
                self.record(&result);
            }
        }
        self.day = today;
        Some(Ticket(self.epoch))
    }

    /// Keep fine recency in RAM. Repeated fits of the same style on one
    /// day should not cause another write just because the order changed.
    fn insert(&mut self, entry: Entry) -> bool {
        let old = self
            .entries
            .iter()
            .position(|e| e.style == entry.style)
            .map(|i| self.entries.remove(i));
        self.entries.truncate(CAPACITY - 1);
        self.entries.insert(0, entry);
        old.is_none_or(|e| e.verified != entry.verified)
    }
}

/// A document started before clear, disable, or catalog replacement must not
/// repopulate the file on completion.
#[derive(Clone, Copy)]
pub(super) struct Ticket(u64);

pub(super) fn begin() -> Option<Ticket> {
    if !enabled() {
        return None;
    }
    let catalog = raster::catalog();
    memory().prepare(&catalog)
}

pub(crate) fn refresh() {
    let _ = begin();
}

pub(super) fn remember(ticket: Option<Ticket>, lines: &[Line]) {
    let Some(ticket) = ticket.filter(|_| enabled()) else {
        return;
    };
    let catalog = raster::catalog();
    let mut m = memory();
    if m.prepare(&catalog).is_none_or(|t| t.0 != ticket.0) {
        return;
    }
    let mut changed = false;
    for line in lines {
        if let Some(entry) = Entry::learned(line, &catalog, m.day) {
            changed |= m.insert(entry);
        }
    }
    if changed {
        let result = path().and_then(|p| m.save(&p, catalog.signature));
        m.record(&result);
    }
}

/// Only pass candidate faces to the ordinary, stateless proof renderer.
/// Never hold a lock during rasterization or make misses affect later search.
pub(crate) fn try_faces<T>(
    chars: &[char],
    height: i32,
    estimate: f64,
    rank: impl Fn(&Face) -> f64,
    verify: impl Fn(&Face) -> Option<T>,
) -> Option<T> {
    if !enabled() {
        return None;
    }
    let script = script(chars)?;
    let catalog = raster::catalog();
    let mut m = memory();
    let ticket = m.prepare(&catalog)?;
    let candidates: Vec<_> = m
        .entries
        .iter()
        .filter_map(|e| {
            if e.style.script != script {
                return None;
            }
            let dh = (height - i32::from(e.height)).abs();
            let ds = (estimate - f64::from(e.style.size) / 64.).abs();
            if dh > (height / 5).max(3) || ds > estimate * 0.35 {
                return None;
            }
            Some((f64::from(dh) + ds, *e))
        })
        .collect();
    if candidates.is_empty() {
        return None;
    }
    m.attempts += 1;
    drop(m);
    let mut shortlist: Vec<_> = candidates
        .into_iter()
        .filter_map(|(delta, e)| {
            let face = e.face(&catalog);
            let score = rank(&face);
            (score >= 0.85).then_some((score, delta, face))
        })
        .collect();
    shortlist.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.total_cmp(&b.1)));
    for (_, _, face) in shortlist.into_iter().take(MAX_TRIALS) {
        if let Some(result) = verify(&face) {
            let mut m = memory();
            if !enabled() || m.epoch != ticket.0 || catalog.signature != raster::catalog().signature
            {
                return None;
            }
            m.hits += 1;
            return Some(result);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Fit, Reading, Rect};

    fn catalog() -> Catalog {
        let mut catalog = Catalog::default();
        std::sync::Arc::make_mut(&mut catalog.names)
            .push(("Private typeface".into(), "测试字体".into()));
        catalog.signature = 1234;
        catalog
    }

    fn line(text: &str) -> Line {
        Line {
            reading: Reading {
                text: text.into(),
                score: 1.,
                ..Default::default()
            },
            fit: Fit {
                face: Face::new("Private typeface [opsz=14.5]", 17.0625, 400, 113),
                exact: 1.,
                error: 0.,
                ..Default::default()
            },
            ink: Rect::new(50, 100, 240, 16),
            ..Default::default()
        }
    }

    #[test]
    fn serializes_only_style_with_no_identifiers_or_content() {
        let catalog = catalog();
        let a = line("确认项目当前状态");
        let mut b = line("图书馆今天提前开放");
        b.ink.x = 300;
        b.ink.y = 260;
        b.ink.w = 260;
        b.fit.foreground = [54, 36, 96];
        b.fit.positions = vec![123.5, 140.5];
        let first = Entry::learned(&a, &catalog, 300).unwrap();
        assert_eq!(first, Entry::learned(&b, &catalog, 300).unwrap());
        assert_eq!(first.face(&catalog), a.fit.face);
        let data = encode(&[first], catalog.signature);
        assert_eq!(data.len(), HEADER + RECORD);
        assert_eq!(decode(&data, &catalog).unwrap(), [first]);
        for s in ["Private typeface", "测试字体", a.text(), b.text()] {
            assert!(!data.windows(s.len()).any(|t| t == s.as_bytes()));
        }
    }

    #[test]
    fn incompatible_changed_and_corrupted_files_never_supply_a_face() {
        let mut catalog = catalog();
        let mut entry = Entry::learned(&line("Current status"), &catalog, 300).unwrap();
        let data = encode(&[entry], catalog.signature);
        for n in 0..data.len() {
            assert!(decode(&data[..n], &catalog).is_none());
            let mut bad = data.clone();
            bad[n] ^= 1;
            assert!(decode(&bad, &catalog).is_none());
        }
        assert!(decode(&encode(&[entry; CAPACITY + 1], catalog.signature), &catalog).is_none());
        catalog.signature += 1;
        assert!(decode(&data, &catalog).is_none());
        entry.style.family = 1;
        assert!(decode(&encode(&[entry], catalog.signature), &catalog).is_none());
        entry.style.family = 0;
        entry.style.mode = 255;
        assert!(decode(&encode(&[entry], catalog.signature), &catalog).is_none());
    }

    #[test]
    fn skip_untrusted_short_or_decorated_lines() {
        let catalog = catalog();
        for text in ["125683725", "限定", "OK", "……", "A 10"] {
            assert!(Entry::learned(&line(text), &catalog, 300).is_none());
        }
        let mut a = line("确认项目当前状态");
        a.reading.score = 0.8;
        assert!(Entry::learned(&a, &catalog, 300).is_none());
        a.reading.score = 1.;
        a.fit.exact = 0.9999;
        assert!(Entry::learned(&a, &catalog, 300).is_none());
        a.fit.exact = 1.;
        a.icons.push(Default::default());
        assert!(Entry::learned(&a, &catalog, 300).is_none());
    }

    #[test]
    fn bounded_recency_expiry_and_generation() {
        let mut memory = Memory::default();
        let catalog = catalog();
        let mut e = Entry::learned(&line("确认项目当前状态"), &catalog, 300).unwrap();
        assert!(!e.fresh(299));
        assert!(e.fresh(329));
        assert!(!e.fresh(330));
        for weight in 300..=300 + CAPACITY as u16 {
            e.style.weight = weight;
            assert!(memory.insert(e));
        }
        assert_eq!(memory.entries.len(), CAPACITY);
        assert_eq!(encode(&memory.entries, catalog.signature).len(), 984);
        assert_eq!(memory.entries.last().unwrap().style.weight, 301);
        e.style.weight = 310;
        e.height = 15;
        assert!(!memory.insert(e)); // reorder in RAM only
        assert_eq!(memory.entries[0], e);
        e.verified += 1;
        assert!(memory.insert(e));
        let ticket = Ticket(memory.epoch);
        memory.invalidate();
        assert!(memory.entries.is_empty());
        assert_ne!(ticket.0, memory.epoch);
    }
}
