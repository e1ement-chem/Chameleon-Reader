//! Cached, font-only DirectWrite reference glyphs. The disk cache never
//! includes a screenshot, recognized text, user-adjusted face or search.
use crate::{model::Face, raster};

use std::{
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

const HEADER: &[u8; 8] = b"CHMFNT02";
const PROBES: &str = "字中文永田我的是了在这个为上人大小目行数字体高国東京日月あア한글가ÅéäΩЯяبدअก";
// Include each ASCII slot directly for constant-time advance lookup.
pub(crate) const EM: f64 = 24.;
const ASCII: usize = 95;
const CACHE_NAME: &str = "font-index-v2.bin";
pub(crate) const N: usize = 6;

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub(crate) struct Template {
    pub advance: u16,
    pub left: i16,
    pub top: i16,
    pub width: u16,
    pub height: u16,
    pub shape: [[u8; N]; N],
}

impl Template {
    pub fn new(g: &raster::Glyph) -> Self {
        if !g.present {
            return Self::default();
        }
        let mut sample = Self {
            advance: (g.advance * 64.).round() as u16,
            left: g.left as i16,
            top: g.top as i16,
            width: g.w() as u16,
            height: g.h() as u16,
            ..Self::default()
        };
        if g.w() == 0 || g.h() == 0 {
            return sample;
        }
        // Equal-area resampling, independent of size, color and origin.
        let mut sums = [[0u32; N]; N];
        let (w, h) = (g.w() as usize, g.h() as usize);
        for (x, y, pix) in g.mask.enumerate_pixels() {
            let (x, y) = (x as usize * N, y as usize * N);
            let z = u32::from(pix[1]);
            for (j, row) in sums
                .iter_mut()
                .enumerate()
                .take((y + N).div_ceil(h))
                .skip(y / h)
            {
                let dy = (y + N).min((j + 1) * h) - y.max(j * h);
                for (i, cell) in row
                    .iter_mut()
                    .enumerate()
                    .take((x + N).div_ceil(w))
                    .skip(x / w)
                {
                    let dx = (x + N).min((i + 1) * w) - x.max(i * w);
                    *cell += z * (dx * dy) as u32;
                }
            }
        }
        sample.shape = sums.map(|row| row.map(|sum| (sum / (w * h) as u32) as u8));
        sample
    }
}

pub(crate) struct Variant {
    pub family: String,
    pub weight: i32,
    glyphs: Vec<Template>,
    // A clear bit rules out all 1,024 code points in that BMP page.
    pages: u64,
}

impl Variant {
    pub fn cold(family: &str, weight: i32) -> Self {
        Self {
            family: family.to_owned(),
            weight,
            glyphs: Vec::new(),
            pages: u64::MAX,
        }
    }
    pub fn get(&self, c: char) -> Option<&Template> {
        let n = if (' '..='~').contains(&c) {
            c as usize - 32
        } else {
            ASCII + PROBES.chars().position(|probe| probe == c)?
        };
        self.glyphs.get(n).filter(|g| g.advance > 0 || g.width > 0)
    }
    pub fn supports(&self, probes: &[char]) -> bool {
        if probes.iter().all(|&c| self.get(c).is_some()) {
            return true;
        }
        if !self.glyphs.is_empty()
            && probes
                .iter()
                .any(|&c| ((' '..='~').contains(&c) || PROBES.contains(c)) && self.get(c).is_none())
        {
            return false;
        }
        // A positive bit is only a hint. Keep the native cmap lookup for
        // actual coverage, including all supplementary-plane characters.
        if probes
            .iter()
            .any(|&c| c as u32 <= 0xffff && self.pages & (1u64 << (c as u32 >> 10)) == 0)
        {
            return false;
        }
        raster::nominal_ids(&self.family, self.weight, probes).is_some_and(|ids| !ids.contains(&0))
    }
}

pub(crate) struct Index {
    signature: u64,
    pub variants: Vec<Variant>,
}

#[derive(serde::Deserialize)]
struct Pack {
    families: Vec<PackedFamily>,
}
#[derive(serde::Deserialize)]
struct PackedFamily {
    family: String,
    kind: String,
    metric_reference: Option<String>,
    // DirectWrite may expose an optical instance as the family name.
    typographic_family: Option<String>,
    files: Vec<PackedFile>,
}
#[derive(serde::Deserialize)]
struct PackedFile {
    path: String,
    bytes: u64,
    italic: bool,
    weights: Vec<i32>,
    #[serde(skip)]
    mapped: Mutex<ShapingData>,
}

#[derive(Default)]
struct ShapingData {
    generation: u64,
    bytes: Option<Arc<[u8]>>,
}

// Compile in the reviewed file list. Never scan the working directory or
// accept arbitrary paths from a manifest placed beside an executable.
static PACK: LazyLock<Pack> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../assets/fonts/manifest.json"))
        .expect("invalid bundled font manifest")
});

impl PackedFile {
    fn path(&self) -> Option<PathBuf> {
        static DIR: LazyLock<Option<PathBuf>> = LazyLock::new(|| {
            std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(Path::to_owned))
        });
        let dir = DIR.as_ref()?;
        let project = Path::new(env!("CARGO_MANIFEST_DIR"));
        let path = if dir.starts_with(project.join("target")) {
            let relative = if self.path == "fonts/NotoSansSC.ttf" {
                "NotoSansSC.ttf"
            } else {
                &self.path
            };
            project.join("assets").join(relative)
        } else {
            dir.join(&self.path)
        };
        fs::metadata(&path)
            .is_ok_and(|m| m.is_file() && m.len() == self.bytes)
            .then_some(path)
    }
}

/// Legacy primary CJK fallback, also used by the editor UI.
pub fn bundled_path() -> Option<PathBuf> {
    PACK.families
        .iter()
        .find(|g| g.family == "Noto Sans SC")?
        .files
        .first()?
        .path()
}

/// Files in the release allow-list that are present on this machine.
pub fn bundled_fonts() -> Vec<PathBuf> {
    PACK.families
        .iter()
        .flat_map(|g| &g.files)
        .filter_map(PackedFile::path)
        .collect()
}

/// An isolated file can disambiguate a real italic mislabelled as
/// upright by DirectWrite. Never infer an italic for a slanted-only face.
pub(crate) fn separate_italics() -> impl Iterator<Item = (&'static str, PathBuf)> {
    PACK.families.iter().filter_map(|family| {
        let mut italic = family.files.iter().filter(|f| f.italic);
        let file = italic.next()?;
        if italic.next().is_some() || !family.files.iter().any(|f| !f.italic) {
            return None;
        }
        Some((family.family.as_str(), file.path()?))
    })
}

/// Number of bundled families that DirectWrite actually loaded. A bold or
/// italic face belongs to its original family, not to another file count.
pub fn bundled_count() -> usize {
    raster::catalog().bundle_names.len()
}

/// True for bundled catalog labels, independent of their translated suffix.
pub fn is_bundled(family: &str) -> bool {
    raster::catalog()
        .bundle_labels
        .contains_key(base_family(family))
}

/// Code-oriented catalog labels. Bundled CJK mono faces intentionally
/// support a two-cell Han advance alongside fixed one-cell Latin glyphs.
pub fn is_mono(family: &str) -> bool {
    let catalog = raster::catalog();
    let label = base_family(family);
    if let Some(&mono) = catalog.local_monospace.get(label) {
        return mono;
    }
    let name = catalog
        .bundle_labels
        .get(label)
        .map_or(label, |(family, _)| family);
    PACK.families
        .iter()
        .any(|group| group.family.eq_ignore_ascii_case(name) && group.kind.ends_with("mono"))
}

/// Prepared font tables can be reopened on demand. In-flight readers own
/// their Arc independently, so dropping the cache does not interrupt them.
pub fn release_idle_buffers() {
    if let Some(pack) = LazyLock::get(&PACK) {
        for f in pack.families.iter().flat_map(|g| &g.files) {
            if let Ok(mut cached) = f.mapped.try_lock() {
                cached.bytes = None;
            }
        }
    }
}

/// Pair-positioning data is only needed for packaged variable Latin files.
/// Keep the much larger CJK outlines in DirectWrite's own memory mapping.
pub(crate) fn variable_data(label: &str) -> Option<Arc<[u8]>> {
    let catalog = raster::catalog();
    let (name, italic) = catalog.bundle_labels.get(base_family(label))?;
    let family = PACK
        .families
        .iter()
        .find(|g| g.family == *name && !g.kind.starts_with("CJK"))?;
    let file = family
        .files
        .iter()
        .find(|f| f.italic == *italic && f.weights.len() > 1)?;
    let revision = generation();
    let mut cached = file.mapped.lock().ok()?;
    if cached.generation != revision || cached.bytes.is_none() {
        let bytes = fs::read(file.path()?).ok()?;
        if bytes.len() as u64 != file.bytes {
            return None;
        }
        cached.bytes = Some(bytes.into());
        cached.generation = revision;
    }
    cached.bytes.clone()
}

/// Keep the selected optical-size axis with the fit so preview, replacement
/// and saved styles use exactly the same variation as recognition.
pub(crate) fn optical_selection(name: &str) -> Option<(&str, f32)> {
    let (family, suffix) = name.strip_suffix(']')?.rsplit_once(" [opsz=")?;
    let value = suffix.parse::<f32>().ok()?;
    (value.is_finite() && value > 0.).then_some((family, value))
}
pub fn base_family(name: &str) -> &str {
    optical_selection(name).map_or(name, |(base, _)| base)
}

pub fn supports_han_sample(name: &str) -> bool {
    // Use native ids rather than the glyph cache which can substitute
    // fallback families. The UI promises coverage of these probes only.
    raster::nominal_ids(name, 400, &['中', '文', '字']).is_some_and(|v| !v.contains(&0))
}

/// Search hints only. Do not alias private brand typefaces to packaged
/// fonts, or give a search term any weight in automatic visual matching.
/// The caller normalizes case and separators once per query.
pub fn matches_context(family: &str, query: &str) -> bool {
    let candidates: &[&str] = match query {
        "github" | "githubnext" => &["Mona Sans", "Hubot Sans", "Monaspace"],
        "stackoverflow" | "stackexchange" => &["Stack Sans"],
        "论坛" | "技术论坛" => &["Stack Sans", "Reddit Sans", "Reddit Mono"],
        "抖音" | "抖音美好体" | "字节跳动" | "bytedance" => &["DouyinSans"],
        "华为" | "鸿蒙" | "鸿蒙字体" | "huawei" | "harmonyos" => &["HarmonyOS Sans"],
        "小米" | "澎湃" | "澎湃os" | "xiaomi" | "miui" | "hyperos" => &["MiSans"],
        "阿里" | "阿里巴巴" | "普惠体" | "淘宝" | "天猫" | "支付宝" => {
            &["Alibaba PuHuiTi", "Alibaba Sans"]
        }
        "钉钉" | "dingtalk" => &["DingTalk"],
        "oppo" | "一加" | "coloros" => &["OPPOSans", "OPPO Sans"],
        "微信" | "wechat" | "腾讯" | "qq" => &["WeChat Sans", "TencentSans"],
        "未来荧黑" | "萤黑" => &["Glow Sans SC"],
        "975" | "975黑体" => &["LXGW 975 Hei SC"],
        "站酷" | "zcool" => &["ZCOOL", "站酷小薇体"],
        "谷歌" | "gemini" => &["Google Sans", "Roboto"],
        "firefox" | "火狐" => &["Fira", "Mozilla"],
        "vercel" | "nextjs" | "next.js" => &["Geist"],
        "vscode" | "visualstudiocode" => &["Consolas", "Cascadia", "Fira Code"],
        "apple" | "苹果" | "苹方" | "苹方简" | "pingfang" | "pingfangsc" => {
            &["PingFang", "SF Pro", "SF Mono", "SF Compact"]
        }
        "gpt" | "chatgpt" => &["OpenAI Sans", "Söhne"],
        _ => return false,
    };
    candidates.iter().any(|name| {
        family
            .strip_prefix(name)
            .is_some_and(|tail| tail.is_empty() || tail.starts_with(' '))
    })
}

/// Manual alternatives for web content. These are never substituted in the
/// index or used as evidence for a visual match.
pub fn web_alternative(family: &str, query: &str) -> bool {
    match query {
        "b站"
        | "bilibili"
        | "哔哩哔哩"
        | "百度贴吧"
        | "贴吧"
        | "tieba"
        | "腾讯"
        | "微信"
        | "wechat"
        | "qq"
        | "企业微信"
        | "腾讯文档"
        | "百度"
        | "百度网盘"
        | "知乎"
        | "豆瓣"
        | "微博"
        | "小红书"
        | "快手"
        | "网易"
        | "网易云"
        | "网易云音乐"
        | "抖音"
        | "字节跳动"
        | "飞书"
        | "feishu"
        | "今日头条"
        | "头条"
        | "豆包"
        | "剪映"
        | "金山"
        | "wps"
        | "京东"
        | "美团"
        | "拼多多"
        | "淘宝"
        | "天猫"
        | "阿里"
        | "阿里巴巴"
        | "支付宝"
        | "钉钉"
        | "dingtalk"
        | "普惠体"
        | "阿里巴巴普惠体"
        | "alibabapuhuiti"
        | "csdn"
        | "掘金"
        | "稀土掘金"
        | "技术论坛"
        | "v2ex"
        | "gitee"
        | "简书"
        | "博客园"
        | "deepseek"
        | "kimi"
        | "元宝"
        | "通义"
        | "千问"
        | "文心一言" => matches!(
            family,
            "Microsoft YaHei"
                | "Microsoft YaHei UI"
                | "PingFang SC"
                | "HarmonyOS Sans SC"
                | "Noto Sans SC"
                | "MiSans VF"
                | "LXGW 975 Hei SC"
                | "Glow Sans SC Normal"
        ),
        "gpt" | "chatgpt" | "openai" => {
            matches!(family, "Inter" | "Open Sans" | "Segoe UI" | "Noto Sans SC")
        }
        "apple" | "苹果" | "苹方" | "苹方简" | "pingfang" | "pingfangsc" | "sfpro" | "oppo"
        | "一加" | "coloros" | "vivo" | "originos" | "魅族" | "荣耀" => {
            matches!(
                family,
                "Inter"
                    | "Noto Sans SC"
                    | "HarmonyOS Sans SC"
                    | "MiSans VF"
                    | "LXGW 975 Hei SC"
                    | "Glow Sans SC Normal"
            )
        }
        "ibmplexsanssc" | "plex" => family == "IBM Plex Sans SC",
        "lxgw975heisc" | "霞鹜975黑体" => family == "LXGW 975 Hei SC",
        _ => false,
    }
}

/// Prefer a local installed family by name. Keep the actual packaged family
/// visible when falling back, so the saved style is never a fabricated alias.
pub fn available_family(name: &str) -> Option<String> {
    let catalog = raster::catalog();
    catalog
        .names
        .iter()
        .find(|(label, local)| label.eq_ignore_ascii_case(name) || local.eq_ignore_ascii_case(name))
        .map(|(label, _)| label.clone())
        .or_else(|| {
            catalog
                .bundle_names
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.clone())
        })
        .or_else(|| {
            let family = PACK.families.iter().find(|g| {
                g.typographic_family
                    .as_deref()
                    .is_some_and(|n| n.eq_ignore_ascii_case(name))
            })?;
            catalog.bundle_names.get(&family.family).cloned()
        })
}

/// Return the distinct, named metric alternative, if any. Similar advances
/// alone do not guarantee identical contours, hinting, or rasterization.
pub fn metric_alternative(name: &str) -> Option<String> {
    let family = PACK.families.iter().find(|g| {
        g.metric_reference
            .as_deref()
            .is_some_and(|original| original.eq_ignore_ascii_case(name))
    })?;
    available_family(&family.family)
}
fn cache_file() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    dir.is_absolute()
        .then(|| dir.join("Chameleon").join(CACHE_NAME))
}

/// Optional local fonts. The application creates this directory only after
/// the user chooses to import a file. No font is installed system-wide.
pub fn private_fonts_dir() -> Option<PathBuf> {
    Some(cache_file()?.parent()?.join("fonts"))
}

pub fn validate_font(path: &Path) -> Result<(), String> {
    raster::validate_font(path).map_err(str::to_string)
}

impl Index {
    // Fixed-width little-endian records avoid serializing font or file
    // names. The catalog determines both record order and exact file size.
    const RECORD_SIZE: usize = 10 + N * N;
    fn checksum(payload: &[u8]) -> u64 {
        let mut hash = DefaultHasher::new();
        (PROBES, EM.to_bits(), N, ASCII, payload).hash(&mut hash);
        hash.finish()
    }
    fn load(path: &Path, catalog: &raster::Catalog) -> Option<Self> {
        let slots = ASCII + PROBES.chars().count();
        let len = 24 + (8 + Self::RECORD_SIZE * slots) * catalog.variants.len();
        if fs::metadata(path).ok()?.len() != len as u64 {
            return None;
        }
        let bytes = fs::read(path).ok()?;
        if bytes.len() != len
            || &bytes[..8] != HEADER
            || bytes[8..16] != catalog.signature.to_le_bytes()
            || bytes[16..24] != Self::checksum(&bytes[24..]).to_le_bytes()
        {
            return None;
        }
        let (pages, body) = bytes[24..].split_at(catalog.variants.len() * 8);
        let mut records = body.chunks_exact(Self::RECORD_SIZE);
        let mut variants = Vec::with_capacity(catalog.variants.len());
        for ((family, weight), mask) in catalog.variants.iter().zip(pages.chunks_exact(8)) {
            let mut glyphs = Vec::with_capacity(slots);
            for raw in records.by_ref().take(slots) {
                let field = |i: usize| u16::from_le_bytes([raw[i], raw[i + 1]]);
                let shape =
                    std::array::from_fn(|row| std::array::from_fn(|col| raw[10 + row * N + col]));
                glyphs.push(Template {
                    advance: field(0),
                    left: field(2) as i16,
                    top: field(4) as i16,
                    width: field(6),
                    height: field(8),
                    shape,
                });
            }
            variants.push(Variant {
                family: family.clone(),
                weight: *weight,
                pages: u64::from_le_bytes(mask.try_into().ok()?),
                glyphs,
            });
        }
        Some(Self {
            signature: catalog.signature,
            variants,
        })
    }

    fn save(&self, path: &Path) -> std::io::Result<()> {
        let slots = ASCII + PROBES.chars().count();
        let mut bytes =
            Vec::with_capacity(24 + (8 + Self::RECORD_SIZE * slots) * self.variants.len());
        bytes.extend_from_slice(HEADER);
        bytes.extend_from_slice(&self.signature.to_le_bytes());
        bytes.extend_from_slice(&[0u8; 8]);
        for variant in &self.variants {
            bytes.extend_from_slice(&variant.pages.to_le_bytes());
        }
        for item in self.variants.iter().flat_map(|v| &v.glyphs) {
            for field in [
                item.advance,
                item.left as u16,
                item.top as u16,
                item.width,
                item.height,
            ] {
                bytes.extend_from_slice(&field.to_le_bytes());
            }
            for row in &item.shape {
                bytes.extend_from_slice(row);
            }
        }
        let checksum = Self::checksum(&bytes[24..]);
        bytes[16..24].copy_from_slice(&checksum.to_le_bytes());
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        fs::create_dir_all(path.parent().unwrap())?;
        let write = || {
            fs::write(&tmp, &bytes)?;
            fs::rename(&tmp, path)
        };
        let result = write();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result
    }

    fn build(catalog: &raster::Catalog) -> Self {
        let probes: Vec<_> = (' '..='~').chain(PROBES.chars()).collect();
        let mut variants = Vec::with_capacity(catalog.variants.len());
        for (i, (name, weight)) in catalog.variants.iter().enumerate() {
            let weight = *weight;
            let mut glyphs = vec![Template::default(); probes.len()];
            if let Some(ids) = raster::nominal_ids(name, weight, &probes) {
                let supported: Vec<_> = probes
                    .iter()
                    .zip(&ids)
                    .filter_map(|(&c, &id)| (id != 0).then_some(c))
                    .collect();
                let face = Face::new(name, EM, weight, 5);
                let rendered = raster::glyphs(&face, &supported, 0.);
                for (slot, sample) in glyphs
                    .iter_mut()
                    .zip(&ids)
                    .filter_map(|(g, &id)| (id != 0).then_some(g))
                    .zip(&rendered)
                {
                    *slot = Template::new(sample);
                }
            }
            // Keep an entry even for symbol/script fonts outside the fixed
            // bank. A request for such characters probes the actual cmap.
            variants.push(Variant {
                family: name.clone(),
                weight,
                pages: raster::supported_pages(name, weight).unwrap_or(u64::MAX),
                glyphs,
            });
            if i % 4 == 0 {
                state().status.done = i + 1;
            }
        }
        Self {
            signature: catalog.signature,
            variants,
        }
    }
}
#[derive(Clone, Debug, Default)]
pub struct Status {
    pub ready: bool,
    pub busy: bool,
    pub done: usize,
    pub total: usize,
    pub indexed: usize,
    pub faces: usize,
    pub from_cache: bool,
    pub elapsed_ms: u64,
    pub message: String,
}

#[derive(Clone, Copy, Ord, PartialOrd, Eq, PartialEq)]
enum Request {
    Start,
    Poll,
    Changed,
    Force,
}
#[derive(Default)]
struct State {
    index: Option<Arc<Index>>,
    status: Status,
    checked: Option<Instant>,
    pending: Option<Request>,
}
static STATE: LazyLock<Mutex<State>> = LazyLock::new(Mutex::default);
static GENERATION: AtomicU64 = AtomicU64::new(0);
fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|guard| guard.into_inner())
}
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}
pub fn status() -> Status {
    state().status.clone()
}
pub(crate) fn snapshot() -> Option<Arc<Index>> {
    state().index.clone()
}

/// Queue initial loading at most once. No font I/O runs on the UI thread.
pub fn prewarm() {
    queue(Request::Start)
}
/// Poll DirectWrite at most every 30 seconds as a fallback for missed notices.
pub fn check_for_updates() {
    queue(Request::Poll)
}
/// Called by the WM_FONTCHANGE handler, bypassing the polling interval.
pub fn fonts_changed() {
    queue(Request::Changed)
}
/// Discard the old rasterizer and disk entries even for an identical catalog.
pub fn rebuild() {
    queue(Request::Force)
}

fn queue(request: Request) {
    let mut s = state();
    // Opening the shelf or leaving the home window in the tray should not
    // populate a process-wide cache of every installed typeface.
    if matches!(request, Request::Poll | Request::Changed) && s.checked.is_none() {
        return;
    }
    if s.status.busy {
        if request >= Request::Changed {
            s.pending = s.pending.max(Some(request));
        }
        return;
    }
    if (request == Request::Start && s.index.is_some())
        || (request <= Request::Poll
            && s.checked
                .is_some_and(|t| t.elapsed() < Duration::from_secs(30)))
    {
        return;
    }
    s.status.busy = true;
    s.checked = Some(Instant::now());
    s.status.message = "正在检查系统字体".into();
    drop(s);
    if let Err(e) = std::thread::Builder::new()
        .name("font-index".into())
        .spawn(move || {
            let mut next = request;
            loop {
                let result = std::panic::catch_unwind(|| update(next));
                let mut s = state();
                if let Err(message) = result.unwrap_or(Err("字体索引线程异常")) {
                    s.status.message = message.to_owned();
                }
                if let Some(pending) = s.pending.take() {
                    next = pending;
                    s.checked = Some(Instant::now());
                } else {
                    s.status.busy = false;
                    drop(s);
                    raster::release_search_buffers();
                    break;
                }
            }
        })
    {
        let mut s = state();
        s.status.busy = false;
        s.status.message = format!("无法启动字体索引线程：{e}");
    }
}

fn update(request: Request) -> Result<(), &'static str> {
    let start = Instant::now();
    let catalog = if request == Request::Start {
        raster::catalog()
    } else {
        raster::refresh_catalog(request == Request::Force).ok_or("无法更新系统字体集合")?
    };
    if catalog.variants.is_empty() {
        return Err("未找到可识别的本地字体");
    }
    crate::analysis::style_memory::refresh();
    let mut s = state();
    if request != Request::Force
        && s.index
            .as_ref()
            .is_some_and(|index| index.signature == catalog.signature)
    {
        s.status.message = "系统字体未变化".into();
        return Ok(());
    }
    if s.index.take().is_some() {
        GENERATION.fetch_add(1, Ordering::Release);
    }
    let total = catalog.variants.len();
    s.status = Status {
        busy: true,
        total,
        message: "正在建立字形索引".into(),
        ..Status::default()
    };
    drop(s);
    let path = cache_file();
    let loaded = path
        .as_ref()
        .filter(|_| request != Request::Force)
        .and_then(|p| Index::load(p, &catalog));
    let from_cache = loaded.is_some();
    let index = loaded.unwrap_or_else(|| Index::build(&catalog));
    let message = if from_cache {
        "已载入字形索引"
    } else if path.is_some_and(|p| index.save(&p).is_ok()) {
        "字形索引已更新"
    } else {
        "字形索引已就绪，无法写入本地缓存"
    };
    let mut s = state();
    s.index = Some(Arc::new(index));
    s.status = Status {
        ready: true,
        busy: true,
        done: total,
        total,
        indexed: catalog.names.len(),
        faces: total,
        from_cache,
        elapsed_ms: start.elapsed().as_millis() as u64,
        message: message.to_owned(),
    };
    GENERATION.fetch_add(1, Ordering::Release);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptor_preserves_coverage_for_tiny_and_large_glyphs() {
        for (width, height) in [(1, 1), (2, 15), (13, 17), (22, 29)] {
            let sample = Template::new(&raster::Glyph {
                mask: image::RgbImage::from_pixel(width, height, image::Rgb([149; 3])),
                present: true,
                ..Default::default()
            });
            assert_eq!(sample.shape, [[149; N]; N]);
        }
    }

    #[test]
    fn disk_index_validates_font_inventory_and_payload() {
        let mut catalog = raster::Catalog::default();
        catalog.signature = 123;
        catalog.variants.push(("local".to_owned(), 400));
        let glyph = Template {
            left: -2,
            top: -15,
            advance: 913,
            width: 15,
            height: 16,
            shape: [[129; N]; N],
        };
        let variant = Variant {
            family: "local".to_owned(),
            weight: 400,
            pages: 0x0102_0304_0506_0708,
            glyphs: vec![glyph; ASCII + PROBES.chars().count()],
        };
        let index = Index {
            signature: catalog.signature,
            variants: vec![variant],
        };
        let file =
            std::env::temp_dir().join(format!("chameleon-index-test-{}.bin", std::process::id()));
        index.save(&file).unwrap();
        let valid = Index::load(&file, &catalog).unwrap();
        assert_eq!(valid.variants[0].pages, 0x0102_0304_0506_0708);
        assert_eq!(valid.variants[0].get('字'), Some(&glyph));
        catalog.signature += 1;
        assert!(Index::load(&file, &catalog).is_none());
        catalog.signature -= 1;
        let mut bytes = fs::read(&file).unwrap();
        bytes[30] ^= 1;
        fs::write(&file, &bytes).unwrap();
        assert!(Index::load(&file, &catalog).is_none());
        fs::write(&file, &bytes[..24]).unwrap();
        assert!(Index::load(&file, &catalog).is_none());
        fs::remove_file(&file).unwrap();
    }
}
