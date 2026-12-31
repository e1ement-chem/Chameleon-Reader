//! Native Windows font enumeration, Latin shaping and LCD coverage masks.
//! DirectWrite objects are reference-counted by the windows bindings. Private
//! GDI objects belong to a single call and are restored on every return path.
use super::Metric;
use std::{
    collections::{BTreeMap, HashMap},
    hash::{DefaultHasher, Hash, Hasher},
    mem::{self, ManuallyDrop},
    os::windows::ffi::OsStrExt,
    path::Path,
    ptr::{null, null_mut},
    slice,
    sync::{Arc, Mutex, OnceLock, RwLock},
};
use windows::{
    Win32::Graphics::DirectWrite::*,
    core::{BOOL, ComObject, Interface, OutRef, PCWSTR, Ref, Result as WinResult, implement, w},
};
use windows_sys::Win32::{
    Foundation::{RECT, SIZE},
    Graphics::Gdi::*,
};

/// One row per selectable width and slant. DirectWrite groups these into a
/// single family, so remember the actual matching parameters for each alias.
#[derive(Default)]
pub(crate) struct Catalog {
    pub names: Arc<Vec<(String, String)>>,
    pub variants: Vec<(String, i32)>,
    pub signature: u64,
    pub bundle_names: HashMap<String, String>,
    pub bundle_labels: HashMap<String, (String, bool)>,
    pub local_monospace: HashMap<String, bool>,
    selectors: HashMap<Vec<u16>, (usize, u32, i32, i32)>,
}

fn localized(names: &IDWriteLocalizedStrings, locale: PCWSTR) -> Option<String> {
    let (mut index, mut exists) = (0, BOOL(0));
    // SAFETY: a constant locale and a buffer sized for the string plus NUL.
    unsafe {
        names.FindLocaleName(locale, &mut index, &mut exists).ok()?;
        if !exists.as_bool() {
            index = 0;
        }
        let len = names.GetStringLength(index).ok()? as usize;
        let mut buf = vec![0u16; len + 1];
        names.GetString(index, &mut buf).ok()?;
        Some(String::from_utf16_lossy(&buf[..len]))
    }
}

fn variant_suffix(stretch: i32, style: i32) -> String {
    let width = match stretch {
        1 => " Ultra Condensed",
        2 => " Extra Condensed",
        3 => " Narrow",
        4 => " Semi Condensed",
        6 => " Semi Expanded",
        7 => " Expanded",
        8 => " Extra Expanded",
        9 => " Ultra Expanded",
        _ => "",
    };
    let slant = match style {
        1 => " Oblique",
        2 => " Italic",
        _ => "",
    };
    format!("{width}{slant}")
}

impl Catalog {
    fn scan(collections: &[IDWriteFontCollection], bundle: Option<usize>) -> Self {
        let mut catalog = Catalog::default();
        let mut rows = Vec::new();
        let mut monospaced = HashMap::new();
        let mut stamp = DefaultHasher::new();
        // SAFETY: DirectWrite owns all collection and font references. File
        // metadata is queried from the reference without opening an outline.
        unsafe {
            for (source, collection) in collections.iter().enumerate() {
                for i in 0..collection.GetFontFamilyCount() {
                    let Ok(family) = collection.GetFontFamily(i) else {
                        continue;
                    };
                    let Ok(names) = family.GetFamilyNames() else {
                        continue;
                    };
                    let Some(name) = localized(&names, w!("en-us")) else {
                        continue;
                    };
                    let local = localized(&names, w!("zh-cn")).unwrap_or_else(|| name.clone());
                    let mut variants = BTreeMap::new();
                    for j in 0..family.GetFontCount() {
                        let Ok(font) = family.GetFont(j) else {
                            continue;
                        };
                        if font.GetSimulations() != DWRITE_FONT_SIMULATIONS_NONE {
                            continue;
                        }
                        let pair = (font.GetStretch().0, font.GetStyle().0);
                        if Some(source) != bundle {
                            monospaced
                                .entry((source, i, pair.0, pair.1))
                                .or_insert_with(|| {
                                    font.cast::<IDWriteFont1>().map_or_else(
                                        |_| {
                                            name.contains("Mono")
                                                || matches!(
                                                    name.as_str(),
                                                    "Consolas"
                                                        | "Courier New"
                                                        | "Cascadia Code"
                                                        | "Lucida Console"
                                                )
                                        },
                                        |face| face.IsMonospacedFont().as_bool(),
                                    )
                                });
                        }
                        variants
                            .entry(pair)
                            .or_insert_with(Vec::new)
                            .push(font.GetWeight().0);
                        if let Ok(reference) = font
                            .cast::<IDWriteFont3>()
                            .and_then(|f| f.GetFontFaceReference())
                        {
                            reference.GetFontFaceIndex().hash(&mut stamp);
                            reference.GetLocalFileSize().hash(&mut stamp);
                            if let Ok(time) = reference.GetFileTime() {
                                (time.dwHighDateTime, time.dwLowDateTime).hash(&mut stamp);
                            }
                        }
                    }
                    // A family containing only nonstandard widths still has a
                    // valid DirectWrite default mapping under the plain name.
                    if variants.len() > 1 && !variants.contains_key(&(5, 0)) {
                        rows.push((
                            String::new(),
                            name.clone(),
                            local.clone(),
                            source,
                            i,
                            5,
                            0,
                            Vec::new(),
                        ));
                    }
                    if Some(source) == bundle
                        && variants.contains_key(&(3, 2))
                        && !variants.contains_key(&(5, 2))
                        && !variants.contains_key(&(5, 0))
                    {
                        // A variable family may enumerate only condensed named
                        // instances. Preserve those and expose normal CSS width
                        // for the italic companion as well as the upright.
                        rows.push((
                            variant_suffix(5, 2),
                            name.clone(),
                            local.clone(),
                            source,
                            i,
                            5,
                            2,
                            vec![],
                        ));
                    }
                    let only = variants.len() == 1;
                    for ((stretch, style), mut weights) in variants {
                        weights.sort_unstable();
                        weights.dedup();
                        let suffix = if only {
                            String::new()
                        } else {
                            variant_suffix(stretch, style)
                        };
                        rows.push((
                            suffix,
                            name.clone(),
                            local.clone(),
                            source,
                            i,
                            stretch,
                            style,
                            weights,
                        ));
                    }
                }
            }
        }
        // Native names take precedence over synthetic CSS-style labels.
        rows.sort_by_key(|row| (row.3, !row.0.is_empty()));
        let mut names = Vec::new();
        for (mut suffix, name, local, source, i, stretch, style, weights) in rows {
            let packaged = Some(source) == bundle;
            let base = suffix.is_empty();
            // Preserve the Noto Sans SC label used by saved 4.0 documents.
            if packaged && name != "Noto Sans SC" {
                suffix.push_str(" (内置)");
            } else if source > 0 {
                suffix.push_str(" (本地)");
            }
            let mut label = format!("{name}{suffix}");
            // Preserve 4.0 labels for separately imported versions whose
            // name collides with the primary CJK fallback.
            if !packaged && source > 0 && catalog.selectors.contains_key(&super::wide(&label)) {
                suffix.push_str(&format!(" ({source}.{i}.{stretch}.{style})"));
                label = format!("{name}{suffix}");
            }
            let mut n = 1;
            while catalog.selectors.contains_key(&super::wide(&label)) {
                n += 1;
                label = format!("{name}{suffix} ({n})");
            }
            if n > 1 {
                suffix.push_str(&format!(" ({n})"));
            }
            if packaged {
                catalog
                    .bundle_labels
                    .insert(label.clone(), (name.clone(), style != 0));
                if base {
                    catalog.bundle_names.insert(name.clone(), label.clone());
                }
            } else {
                let mono = monospaced
                    .get(&(source, i, stretch, style))
                    .copied()
                    .unwrap_or(false);
                catalog.local_monospace.insert(label.clone(), mono);
            }
            packaged.hash(&mut stamp);
            (source, i, stretch, style).hash(&mut stamp);
            catalog
                .selectors
                .insert(super::wide(&label), (source, i, stretch, style));
            catalog
                .variants
                .extend(weights.into_iter().map(|weight| (label.clone(), weight)));
            names.push((label, format!("{local}{suffix}")));
        }
        names.hash(&mut stamp);
        catalog.variants.hash(&mut stamp);
        catalog.signature = stamp.finish();
        catalog.names = Arc::new(names);
        catalog
    }
}

impl Catalog {
    /// Some variable fonts have independent italic files but STAT reports
    /// ital=0 in both. Recover that file without synthesizing another slant.
    fn restore_italics(
        &mut self,
        factory: &IDWriteFactory2,
        collections: &mut Vec<IDWriteFontCollection>,
    ) {
        for (family, path) in crate::font_index::separate_italics() {
            if !self.bundle_names.contains_key(family)
                || self
                    .bundle_labels
                    .values()
                    .any(|(name, slant)| name == family && *slant)
            {
                continue;
            }
            let label = format!("{family} Italic (内置)");
            let key = super::wide(&label);
            if self.selectors.contains_key(&key) {
                continue;
            }
            let Ok(private) = private_collection(factory, &path) else {
                continue;
            };
            let file = Self::scan(std::slice::from_ref(&private), Some(0));
            let Some(base) = file.bundle_names.get(family) else {
                continue;
            };
            let Some(&(_, slot, width, style)) = file.selectors.get(&super::wide(base)) else {
                continue;
            };
            let index = collections.len();
            collections.push(private);
            self.selectors.insert(key, (index, slot, width, style));
            self.bundle_labels
                .insert(label.clone(), (family.to_owned(), true));
            self.variants.extend(
                file.variants
                    .iter()
                    .filter(|(name, _)| name == base)
                    .map(|(_, weight)| (label.clone(), *weight)),
            );
            Arc::make_mut(&mut self.names).push((label.clone(), label.clone()));
            let mut stamp = DefaultHasher::new();
            (self.signature, file.signature, label).hash(&mut stamp);
            self.signature = stamp.finish();
        }
    }
}

/// Read an explicit local file without registering fonts with Windows.
fn file_set(factory: &IDWriteFactory2, path: &Path) -> Result<IDWriteFontSet, &'static str> {
    let extension = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let collection = match extension.as_str() {
        "ttf" | "otf" => false,
        "ttc" | "otc" => true,
        _ => return Err("仅支持 TTF、OTF、TTC 和 OTC 字体"),
    };
    // Reject UNC and device paths before asking the OS for metadata.
    use std::path::{Component, Prefix};
    if !path.is_absolute()
        || !matches!(path.components().next(),
        Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
    {
        return Err("请选择本机磁盘上的字体文件");
    }
    if !path.is_file() {
        return Err("找不到字体文件");
    }
    let mut units = path.as_os_str().encode_wide().collect::<Vec<_>>();
    if units.contains(&0) {
        return Err("无效的字体路径");
    }
    units.push(0);
    let modern = factory
        .cast::<IDWriteFactory3>()
        .map_err(|_| "当前 Windows 不支持独立字体集合")?;
    // SAFETY: a live, NUL-terminated file path and initialized out-parameters.
    // All COM references are owned by bindings; no GDI registration occurs.
    unsafe {
        let file = modern
            .CreateFontFileReference(PCWSTR(units.as_ptr()), None)
            .map_err(|_| "DirectWrite 无法打开字体")?;
        let (mut supported, mut kind, mut count) = (BOOL(0), DWRITE_FONT_FILE_TYPE_UNKNOWN, 0);
        file.Analyze(&mut supported, &mut kind, None, &mut count)
            .map_err(|_| "无法分析字体格式")?;
        if !supported.as_bool() || count == 0 {
            return Err("DirectWrite 不支持此字体或字体文件已损坏");
        }
        if collection {
            // Both TTC and OTC map to DWRITE_FONT_FILE_TYPE_OPENTYPE_COLLECTION.
            if kind != DWRITE_FONT_FILE_TYPE_OPENTYPE_COLLECTION {
                return Err("请选择有效的 TTC 或 OTC 字体集合");
            }
        } else if count != 1
            || !matches!(
                kind,
                DWRITE_FONT_FILE_TYPE_TRUETYPE | DWRITE_FONT_FILE_TYPE_CFF
            )
        {
            return Err("请选择有效的 TTF 或 OTF 字体");
        }
        let extended = factory
            .cast::<IDWriteFactory5>()
            .ok()
            .map(|v5| v5.CreateFontSetBuilder())
            .transpose()
            .map_err(|_| "无法创建字体集")?;
        checked_set(&modern, &file, count, extended)
    }
}

/// Validate physical faces before publishing anything. The newer builder
/// expands named instances of variable fonts. Factory3-only systems retain
/// the default instance of *each* physical face, including nonzero indices.
fn checked_set(
    factory: &IDWriteFactory3,
    file: &IDWriteFontFile,
    count: u32,
    extended: Option<IDWriteFontSetBuilder1>,
) -> Result<IDWriteFontSet, &'static str> {
    // SAFETY: count comes from Analyze on this file. The factory, file and
    // face references are held until DirectWrite has taken its own references.
    unsafe {
        let basic;
        let builder: &IDWriteFontSetBuilder = if let Some(newer) = extended.as_ref() {
            newer
        } else {
            basic = factory
                .CreateFontSetBuilder()
                .map_err(|_| "无法创建字体集")?;
            &basic
        };
        for index in 0..count {
            let reference = factory
                .CreateFontFaceReference(file, index, DWRITE_FONT_SIMULATIONS_NONE)
                .map_err(|_| "无效的字体引用")?;
            let face = reference
                .CreateFontFace()
                .map_err(|_| "无法读取字体中的字形")?;
            if face.GetIndex() != index || face.GetGlyphCount() == 0 {
                return Err("字体中有无效的字形或索引");
            }
            if face
                .GetFamilyNames()
                .map_err(|_| "无法读取字体名称")?
                .GetCount()
                == 0
            {
                return Err("字体中有缺少名称的字族");
            }
            if extended.is_none() {
                builder
                    .AddFontFaceReference2(&reference)
                    .map_err(|_| "无法添加本地字体")?;
            }
        }
        if let Some(newer) = extended.as_ref() {
            newer.AddFontFile(file).map_err(|_| "无法添加本地字体")?;
        }
        let set = builder.CreateFontSet().map_err(|_| "无法读取本地字体集")?;
        if count > 1 {
            let mut found = std::collections::HashSet::new();
            for i in 0..set.GetFontCount() {
                let reference = set
                    .GetFontFaceReference(i)
                    .map_err(|_| "无法读取集合中的字体引用")?;
                found.insert(reference.GetFontFaceIndex());
            }
            if !(0..count).all(|index| found.contains(&index)) {
                return Err("DirectWrite 未能载入集合内的全部字体");
            }
        }
        Ok(set)
    }
}

fn collection_from_set(
    factory: &IDWriteFactory2,
    set: &IDWriteFontSet,
) -> Result<IDWriteFontCollection, &'static str> {
    let modern = factory
        .cast::<IDWriteFactory3>()
        .map_err(|_| "当前 Windows 不支持独立字体集合")?;
    // SAFETY: the owned set and its factory remain live for the call.
    unsafe {
        let collection = modern
            .CreateFontCollectionFromFontSet(set)
            .map_err(|_| "无法读取字体家族")?;
        if collection.GetFontFamilyCount() == 0 {
            return Err("无法读取字体名称");
        }
        collection.cast().map_err(|_| "无法读取本地字体")
    }
}

/// Group all bundled files into one collection. This lets regular, bold and
/// italic files in a static family compete with their actual style metadata.
/// A missing or damaged optional file does not invalidate all other families.
fn bundled_collection(factory: &IDWriteFactory2) -> Option<IDWriteFontCollection> {
    // Modern Windows can consume all allow-listed files in one builder,
    // without creating and merging a separate collection for every face.
    if let Ok(v5) = factory.cast::<IDWriteFactory5>() {
        // SAFETY: every path comes from a known file in the immutable pack
        // manifest and is NUL-terminated. The builder retains each reference.
        let set = unsafe {
            let builder = v5.CreateFontSetBuilder().ok()?;
            for path in crate::font_index::bundled_fonts() {
                let units = path
                    .as_os_str()
                    .encode_wide()
                    .chain([0])
                    .collect::<Vec<_>>();
                if let Ok(file) = factory.CreateFontFileReference(PCWSTR(units.as_ptr()), None) {
                    let _ = builder.AddFontFile(&file);
                }
            }
            builder.CreateFontSet().ok()?
        };
        if let Ok(collection) = collection_from_set(factory, &set) {
            return Some(collection);
        }
    }
    let modern = factory.cast::<IDWriteFactory3>().ok()?;
    // SAFETY: the builder retains all successful set references.
    let builder = unsafe { modern.CreateFontSetBuilder() }.ok()?;
    for path in crate::font_index::bundled_fonts() {
        if let Ok(set) = file_set(factory, &path) {
            let _ = unsafe { builder.AddFontSet(&set) };
        }
    }
    let set = unsafe { builder.CreateFontSet() }.ok()?;
    collection_from_set(factory, &set).ok()
}

/// A separately imported user file can have a different version of an
/// already available family. Keep that version independently addressable.
fn private_collection(
    factory: &IDWriteFactory2,
    path: &Path,
) -> Result<IDWriteFontCollection, &'static str> {
    let set = file_set(factory, path)?;
    collection_from_set(factory, &set)
}

pub(crate) fn validate_font(path: &Path) -> Result<(), &'static str> {
    // SAFETY: the generated binding owns and drops the factory.
    let factory: IDWriteFactory2 = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }
        .map_err(|_| "DirectWrite 不可用")?;
    private_collection(&factory, path).map(drop)
}

struct Engine {
    factory: IDWriteFactory2,
    collections: Vec<IDWriteFontCollection>,
    catalog: Arc<Catalog>,
    faces: Mutex<HashMap<(Vec<u16>, i32), IDWriteFontFace>>,
}

pub(crate) fn catalog() -> Arc<Catalog> {
    Engine::get()
        .map(|engine| engine.catalog.clone())
        .unwrap_or_default()
}

/// Atomically swap the factory's collection and the face cache. Existing
/// workers keep their old COM references alive until they finish each call.
pub(crate) fn refresh_catalog(force: bool) -> Option<Arc<Catalog>> {
    let old = Engine::get();
    let new = Engine::open(true)?;
    if !force
        && let Some(old) = old
        && old.catalog.signature == new.catalog.signature
    {
        return Some(old.catalog.clone());
    }
    let catalog = new.catalog.clone();
    *Engine::slot().write().ok()? = Some(new);
    Some(catalog)
}
pub(crate) fn outline_face(name: &str) -> Option<IDWriteFontFace> {
    Engine::get()?.face(&super::wide(name), 400)
}

fn parse_gasp(table: &[u8], ppem: u16) -> Option<u16> {
    let header = table.get(..4)?;
    let version = u16::from_be_bytes([header[0], header[1]]);
    if version > 1 {
        return None;
    }
    let ranges = usize::from(u16::from_be_bytes([header[2], header[3]]));
    let mut previous = None;
    let mut selected = None;
    for bytes in table.get(4..4 + 4 * ranges)?.chunks_exact(4) {
        let end = u16::from_be_bytes([bytes[0], bytes[1]]);
        if previous.is_some_and(|last| last >= end) {
            return None;
        }
        previous = Some(end);
        if ppem <= end && selected.is_none() {
            let flags = u16::from_be_bytes([bytes[2], bytes[3]]);
            selected = Some(flags & if version == 0 { 3 } else { 15 });
        }
    }
    selected
}

/// Read only the requested size range of the resolved face. No font is
/// registered or copied, and the font table pointer never escapes this call.
pub(super) fn gasp_flags(name: &[u16], weight: i32, ppem: u16) -> Option<u16> {
    let face = Engine::get()?.face(name, weight)?;
    let (mut data, mut size, mut context, mut exists) = (null_mut(), 0, null_mut(), BOOL(0));
    // SAFETY: DirectWrite keeps the table valid until ReleaseFontTable.
    // Limit the slice to the largest supported version 0/1 table and
    // finish all checked reads before releasing its context.
    unsafe {
        face.TryGetFontTable(
            u32::from_le_bytes(*b"gasp"),
            &mut data,
            &mut size,
            &mut context,
            &mut exists,
        )
        .ok()?;
        if !exists.as_bool() {
            return None;
        }
        let result = if !data.is_null() && (4..=262144).contains(&size) {
            parse_gasp(
                slice::from_raw_parts(data.cast::<u8>(), size as usize),
                ppem,
            )
        } else {
            None
        };
        face.ReleaseFontTable(context);
        result
    }
}

#[test]
fn gasp_table_bounds_and_rendering_flags() {
    let table = [0, 1, 0, 2, 0, 18, 0, 7, 255, 255, 0, 11];
    assert_eq!(parse_gasp(&table, 18), Some(7));
    assert_eq!(parse_gasp(&table, 19), Some(11));
    for len in 0..table.len() {
        assert_eq!(parse_gasp(&table[..len], 12), None)
    }
    let mut malformed = table;
    malformed[8..10].copy_from_slice(&[0, 8]);
    assert_eq!(parse_gasp(&malformed, 7), None);
}

pub(super) fn has_strikes(name: &[u16], weight: i32) -> bool {
    let Some(face) = Engine::get().and_then(|engine| engine.face(name, weight)) else {
        return false;
    };
    let (mut data, mut size, mut context, mut exists) = (null_mut(), 0, null_mut(), BOOL(0));
    // SAFETY: DirectWrite owns the table bytes. The sole acquired reference
    // is released immediately, without dereferencing any table contents.
    unsafe {
        if face
            .TryGetFontTable(
                u32::from_le_bytes(*b"EBLC"),
                &mut data,
                &mut size,
                &mut context,
                &mut exists,
            )
            .is_ok()
            && exists.as_bool()
        {
            face.ReleaseFontTable(context);
            return size != 0;
        }
    }
    false
}

static INSTANCE: OnceLock<RwLock<Option<Arc<Engine>>>> = OnceLock::new();

/// Retain catalog metadata, but not the potentially thousands of native
/// font faces needed only while measuring a screenshot.
pub(super) fn release_search_faces() {
    if let Some(slot) = INSTANCE.get()
        && let Ok(Some(engine)) = slot.try_read().map(|s| s.clone())
        && let Ok(mut faces) = engine.faces.try_lock()
        && faces.len() > 32
    {
        *faces = HashMap::new();
    }
}

impl Engine {
    fn open(check: bool) -> Option<Arc<Self>> {
        // SAFETY: the generated bindings own both returned COM references.
        let factory: IDWriteFactory2 =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }.ok()?;
        let mut collection = None;
        unsafe { factory.GetSystemFontCollection(&mut collection, check) }.ok()?;
        let mut collections = vec![collection?];
        let bundle = bundled_collection(&factory).map(|pack| {
            collections.push(pack);
            collections.len() - 1
        });
        if let Some(dir) = crate::font_index::private_fonts_dir()
            && let Ok(entries) = std::fs::read_dir(dir)
        {
            let mut files: Vec<_> = entries
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                .map(|e| e.path())
                .collect();
            files.sort_unstable();
            for path in files {
                if let Ok(local) = private_collection(&factory, &path) {
                    collections.push(local);
                }
            }
        }
        let mut catalog = Catalog::scan(&collections, bundle);
        if bundle.is_some() {
            catalog.restore_italics(&factory, &mut collections);
        }
        let catalog = Arc::new(catalog);
        Some(Arc::new(Self {
            factory,
            collections,
            catalog,
            faces: Mutex::new(HashMap::new()),
        }))
    }
    fn slot() -> &'static RwLock<Option<Arc<Self>>> {
        INSTANCE.get_or_init(|| RwLock::new(Self::open(false)))
    }
    fn get() -> Option<Arc<Self>> {
        Self::slot().read().ok()?.clone()
    }

    fn face(&self, name: &[u16], weight: i32) -> Option<IDWriteFontFace> {
        let key = (name.to_vec(), weight);
        let mut faces = self.faces.lock().ok()?;
        if let Some(hit) = faces.get(&key) {
            return Some(hit.clone());
        }
        let mut index = 0;
        let mut exists = BOOL(0);
        // SAFETY: name comes from a NUL-terminated family name. The slice
        // includes the terminator, and all out-parameters are writable.
        if name.last() != Some(&0) {
            return None;
        }
        let variant = if name.ends_with(&[b']' as u16, 0]) {
            let label = String::from_utf16_lossy(&name[..name.len() - 1]);
            crate::font_index::optical_selection(&label)
                .map(|(base, size)| (super::wide(base), size))
        } else {
            None
        };
        let name = variant.as_ref().map_or(name, |(base, _)| base.as_slice());
        let face = unsafe {
            let (source, width, style) =
                if let Some(&(source, slot, width, style)) = self.catalog.selectors.get(name) {
                    index = slot;
                    (source, DWRITE_FONT_STRETCH(width), DWRITE_FONT_STYLE(style))
                } else {
                    self.collections[0]
                        .FindFamilyName(PCWSTR(name.as_ptr()), &mut index, &mut exists)
                        .ok()?;
                    if !exists.as_bool() {
                        return None;
                    }
                    (0, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL)
                };
            let font = self.collections[source]
                .GetFontFamily(index)
                .ok()?
                .GetFirstMatchingFont(DWRITE_FONT_WEIGHT(weight), width, style)
                .ok()?;
            let face = font.CreateFontFace().ok()?;
            let normal = width == DWRITE_FONT_STRETCH_NORMAL && font.GetStretch() != width;
            if source != 0 && (normal || font.GetWeight().0 != weight) {
                css_instance(&face, weight, normal).unwrap_or(face)
            } else {
                face
            }
        };
        let face = if let Some((_, size)) = variant {
            optical_instance(&face, size)?
        } else {
            face
        };
        faces.insert(key, face.clone());
        Some(face)
    }
}

/// Read the actual variable-font axis bounds. Older DirectWrite interfaces
/// and faces without an optical axis simply use their ordinary outlines.
pub(crate) fn optical_range(name: &str, weight: i32) -> Option<(f64, f64)> {
    let face = Engine::get()?.face(&super::wide(name), weight)?;
    let variable: IDWriteFontFace5 = face.cast().ok()?;
    // SAFETY: the vectors have one writable slot for each axis in the resource.
    unsafe {
        if !variable.HasVariations().as_bool() {
            return None;
        }
        let resource = variable.GetFontResource().ok()?;
        let mut axes =
            vec![DWRITE_FONT_AXIS_RANGE::default(); resource.GetFontAxisCount() as usize];
        resource.GetFontAxisRanges(&mut axes).ok()?;
        let axis = axes
            .iter()
            .find(|a| a.axisTag == DWRITE_FONT_AXIS_TAG_OPTICAL_SIZE)?;
        (axis.minValue >= 0. && axis.maxValue.is_finite() && axis.minValue < axis.maxValue)
            .then_some((axis.minValue as f64, axis.maxValue as f64))
    }
}

/// DirectWrite picks the nearest *named* instance. A variable webfont
/// may name its bold style 706, for example, while CSS requests exactly
/// 700. Apply only coordinates actually supported by the font resource.
fn css_instance(face: &IDWriteFontFace, weight: i32, normal: bool) -> Option<IDWriteFontFace> {
    let variable: IDWriteFontFace5 = face.cast().ok()?;
    // SAFETY: each buffer is sized by its respective COM interface.
    unsafe {
        if !variable.HasVariations().as_bool() {
            return None;
        }
        let resource = variable.GetFontResource().ok()?;
        let mut limits =
            vec![DWRITE_FONT_AXIS_RANGE::default(); resource.GetFontAxisCount() as usize];
        resource.GetFontAxisRanges(&mut limits).ok()?;
        let mut axes =
            vec![DWRITE_FONT_AXIS_VALUE::default(); variable.GetFontAxisValueCount() as usize];
        variable.GetFontAxisValues(&mut axes).ok()?;
        let mut changed = false;
        for axis in &mut axes {
            let target = match axis.axisTag {
                DWRITE_FONT_AXIS_TAG_WIDTH if normal => 100.,
                DWRITE_FONT_AXIS_TAG_WEIGHT => weight as f32,
                _ => continue,
            };
            if axis.value != target
                && limits.iter().any(|bound| {
                    bound.axisTag == axis.axisTag
                        && bound.minValue <= target
                        && bound.maxValue >= target
                })
            {
                axis.value = target;
                changed = true;
            }
        }
        if !changed {
            return None;
        }
        resource
            .CreateFontFace(variable.GetSimulations(), &axes)
            .ok()?
            .cast()
            .ok()
    }
}

fn optical_instance(face: &IDWriteFontFace, size: f32) -> Option<IDWriteFontFace> {
    let variable: IDWriteFontFace5 = face.cast().ok()?;
    // SAFETY: the complete axis vector is owned for both DirectWrite calls.
    // Preserve the chosen weight, width and slant when changing opsz.
    unsafe {
        let mut axes =
            vec![DWRITE_FONT_AXIS_VALUE::default(); variable.GetFontAxisValueCount() as usize];
        variable.GetFontAxisValues(&mut axes).ok()?;
        axes.iter_mut()
            .find(|a| a.axisTag == DWRITE_FONT_AXIS_TAG_OPTICAL_SIZE)?
            .value = size;
        variable
            .GetFontResource()
            .ok()?
            .CreateFontFace(variable.GetSimulations(), &axes)
            .ok()?
            .cast()
            .ok()
    }
}

pub(super) fn variations(name: &str, weight: i32) -> Option<Vec<([u8; 4], f32)>> {
    let variable: IDWriteFontFace5 = Engine::get()?
        .face(&super::wide(name), weight)?
        .cast()
        .ok()?;
    // SAFETY: each axis is represented by one writable element.
    unsafe {
        let mut axes =
            vec![DWRITE_FONT_AXIS_VALUE::default(); variable.GetFontAxisValueCount() as usize];
        variable.GetFontAxisValues(&mut axes).ok()?;
        Some(
            axes.into_iter()
                .map(|a| (a.axisTag.0.to_le_bytes(), a.value))
                .collect(),
        )
    }
}

pub(super) fn needs_directwrite(family: &str) -> bool {
    if crate::font_index::optical_selection(family).is_some() {
        return true;
    }
    catalog()
        .selectors
        .get(&super::wide(family))
        .is_some_and(|&(source, _, _, style)| source != 0 || style != 0)
}

/// The optional TrueType kern table is separate from OpenType GPOS. Use it
/// only as a candidate when the regular shaping pass did not apply kerning.
pub(super) fn glyph_adjustments(
    name: &[u16],
    weight: i32,
    em: f64,
    ids: &[u16],
) -> Option<Vec<f64>> {
    if !(2..=4096).contains(&ids.len()) || ids.contains(&0) {
        return None;
    }
    let face = Engine::get()?.face(name, weight)?;
    let extra: IDWriteFontFace1 = face.cast().ok()?;
    let mut metrics = DWRITE_FONT_METRICS::default();
    let mut adjustments = vec![0i32; ids.len()];
    // SAFETY: one entry per input glyph, font metrics is an initialized out slot.
    unsafe {
        if !extra.HasKerningPairs().as_bool() {
            return None;
        }
        face.GetMetrics(&mut metrics);
        extra
            .GetKerningPairAdjustments(ids.len() as u32, ids.as_ptr(), adjustments.as_mut_ptr())
            .ok()?;
    }
    if metrics.designUnitsPerEm == 0 || adjustments.iter().all(|&v| v == 0) {
        return None;
    }
    Some(
        adjustments
            .into_iter()
            .map(|v| v as f64 * em / f64::from(metrics.designUnitsPerEm))
            .collect(),
    )
}

/// Index the real Unicode ranges for coarse rejection. Unsupported APIs
/// leave the face fully eligible for ordinary native glyph checks.
pub(crate) fn supported_pages(name: &str, weight: i32) -> Option<u64> {
    let face: IDWriteFontFace1 = Engine::get()?
        .face(&super::wide(name), weight)?
        .cast()
        .ok()?;
    let mut n = 0;
    // SAFETY: the initial size query supplies no buffer. The second query
    // receives an owned array with one writable slot per advertised range.
    unsafe {
        let _ = face.GetUnicodeRanges(None, &mut n);
    }
    if !(1..=65536).contains(&n) {
        return None;
    }
    let mut ranges = vec![DWRITE_UNICODE_RANGE::default(); n as usize];
    unsafe {
        face.GetUnicodeRanges(Some(&mut ranges), &mut n).ok()?;
    }
    let mut mask = 0;
    for r in ranges.iter().take(n as usize) {
        if r.first <= 0xffff {
            for page in r.first >> 10..=r.last.min(0xffff) >> 10 {
                mask |= 1u64 << page;
            }
        }
    }
    Some(mask)
}

pub(super) fn nominal_ids(name: &[u16], weight: i32, chars: &[char]) -> Option<Vec<u16>> {
    let face = Engine::get()?.face(name, weight)?;
    let codes = chars.iter().map(|&ch| ch as u32).collect::<Vec<_>>();
    let mut ids = vec![0u16; chars.len()];
    // SAFETY: one writable id and one UTF-32 input per character.
    unsafe {
        face.GetGlyphIndices(codes.as_ptr(), codes.len() as u32, ids.as_mut_ptr())
            .ok()?;
    }
    Some(ids)
}

// Text analysis runs synchronously, but COM may clone the source/sink interface.
// Own the text for exactly as long as the DirectWrite callback object lives.
#[implement(IDWriteTextAnalysisSource, IDWriteTextAnalysisSink)]
struct LatinText {
    units: Vec<u16>,
    script: Mutex<DWRITE_SCRIPT_ANALYSIS>,
}

impl IDWriteTextAnalysisSource_Impl for LatinText_Impl {
    fn GetTextAtPosition(&self, pos: u32, s: *mut *mut u16, n: *mut u32) -> WinResult<()> {
        let start = (pos as usize).min(self.units.len());
        let remaining = &self.units[start..];
        // SAFETY: DirectWrite supplies writable out-pointers. The returned
        // slice is read-only under its COM contract despite its mutable ABI.
        unsafe {
            *s = if remaining.is_empty() {
                null_mut()
            } else {
                remaining.as_ptr().cast_mut()
            };
            *n = remaining.len() as u32;
        }
        Ok(())
    }
    fn GetTextBeforePosition(&self, pos: u32, s: *mut *mut u16, n: *mut u32) -> WinResult<()> {
        // SAFETY: same output pointer and ownership contract as GetTextAtPosition.
        unsafe {
            *s = if pos == 0 {
                null_mut()
            } else {
                self.units.as_ptr().cast_mut()
            };
            *n = pos.min(self.units.len() as u32);
        }
        Ok(())
    }
    fn GetParagraphReadingDirection(&self) -> DWRITE_READING_DIRECTION {
        DWRITE_READING_DIRECTION_LEFT_TO_RIGHT
    }
    fn GetLocaleName(&self, pos: u32, n: *mut u32, locale: *mut *mut u16) -> WinResult<()> {
        // SAFETY: the locale is static. DirectWrite does not modify this string.
        unsafe {
            *n = (self.units.len() as u32).saturating_sub(pos);
            *locale = w!("en-us").as_ptr().cast_mut();
        }
        Ok(())
    }
    fn GetNumberSubstitution(
        &self,
        pos: u32,
        n: *mut u32,
        sub: OutRef<'_, IDWriteNumberSubstitution>,
    ) -> WinResult<()> {
        // SAFETY: writable count provided by the caller in DirectWrite.
        unsafe {
            *n = (self.units.len() as u32).saturating_sub(pos);
        }
        sub.write(None)
    }
}

impl IDWriteTextAnalysisSink_Impl for LatinText_Impl {
    fn SetScriptAnalysis(
        &self,
        _pos: u32,
        _length: u32,
        analysis: *const DWRITE_SCRIPT_ANALYSIS,
    ) -> WinResult<()> {
        // SAFETY: DirectWrite owns the input and guarantees validity for this call.
        if let Ok(mut script) = self.script.lock() {
            *script = unsafe { *analysis };
        }
        Ok(())
    }
    fn SetLineBreakpoints(
        &self,
        _pos: u32,
        _length: u32,
        _breaks: *const DWRITE_LINE_BREAKPOINT,
    ) -> WinResult<()> {
        Ok(())
    }
    fn SetBidiLevel(&self, _pos: u32, _length: u32, _explicit: u8, _resolved: u8) -> WinResult<()> {
        Ok(())
    }
    fn SetNumberSubstitution(
        &self,
        _pos: u32,
        _length: u32,
        _sub: Ref<'_, IDWriteNumberSubstitution>,
    ) -> WinResult<()> {
        Ok(())
    }
}

pub(super) fn shape_latin(
    name: &[u16],
    weight: i32,
    em: f32,
    text: &[u16],
    ids: &mut [u16],
    widths: &mut [f32],
    ligatures: bool,
) -> Option<(i32, Option<Vec<f64>>)> {
    let engine = Engine::get()?;
    let face = engine.face(name, weight)?;
    let input = ComObject::new(LatinText {
        units: text.to_vec(),
        script: Mutex::default(),
    });
    let source = input.to_interface::<IDWriteTextAnalysisSource>();
    let sink = input.to_interface::<IDWriteTextAnalysisSink>();
    let len = text.len() as u32;
    // SAFETY: analysis reads exactly the text held by the source object.
    let analyzer = unsafe { engine.factory.CreateTextAnalyzer() }.ok()?;
    unsafe { analyzer.AnalyzeScript(&source, 0, len, &sink) }.ok()?;
    let script = *input.get().script.lock().ok()?;
    // Several coding fonts express operators as contextual substitutions
    // that preserve one advance per cell, not as ordinary Latin ligatures.
    let code = text.windows(2).any(|pair| {
        pair.iter()
            .all(|&unit| unit < 128 && super::operator_byte(unit as u8))
    });
    let mut features = [
        DWRITE_FONT_FEATURE {
            nameTag: DWRITE_FONT_FEATURE_TAG_STANDARD_LIGATURES,
            parameter: u32::from(ligatures),
        },
        DWRITE_FONT_FEATURE {
            nameTag: DWRITE_FONT_FEATURE_TAG_KERNING,
            parameter: 1,
        },
        DWRITE_FONT_FEATURE {
            nameTag: DWRITE_FONT_FEATURE_TAG_CONTEXTUAL_ALTERNATES,
            parameter: u32::from(ligatures),
        },
        DWRITE_FONT_FEATURE {
            nameTag: DWRITE_FONT_FEATURE_TAG_CONTEXTUAL_LIGATURES,
            parameter: u32::from(ligatures),
        },
    ];
    let group = DWRITE_TYPOGRAPHIC_FEATURES {
        features: features.as_mut_ptr(),
        featureCount: if code { 4 } else { 2 },
    };
    let sets = [&group as *const DWRITE_TYPOGRAPHIC_FEATURES];
    let capacity = 2 * text.len() + 16;
    let mut map = vec![0u16; text.len()];
    let mut props = vec![DWRITE_SHAPING_TEXT_PROPERTIES::default(); text.len()];
    let mut glyphs = vec![0u16; capacity];
    let mut glyph_props = vec![DWRITE_SHAPING_GLYPH_PROPERTIES::default(); capacity];
    let mut advances = vec![0f32; capacity];
    let mut offsets = vec![DWRITE_GLYPH_OFFSET::default(); capacity];
    let mut count = 0u32;
    // SAFETY: text and character-property arrays have len entries, all glyph
    // arrays have capacity entries. One feature set spans the entire run.
    unsafe {
        analyzer
            .GetGlyphs(
                PCWSTR(text.as_ptr()),
                len,
                &face,
                false,
                false,
                &script,
                w!("en-us"),
                None,
                Some(sets.as_ptr()),
                Some(&len),
                1,
                capacity as u32,
                map.as_mut_ptr(),
                props.as_mut_ptr(),
                glyphs.as_mut_ptr(),
                glyph_props.as_mut_ptr(),
                &mut count,
            )
            .ok()?;
        if count == 0 || count > len {
            return None;
        }
        analyzer
            .GetGlyphPlacements(
                PCWSTR(text.as_ptr()),
                map.as_ptr(),
                props.as_mut_ptr(),
                len,
                glyphs.as_ptr(),
                glyph_props.as_ptr(),
                count,
                &face,
                em,
                false,
                false,
                &script,
                w!("en-us"),
                Some(sets.as_ptr()),
                Some(&len),
                1,
                advances.as_mut_ptr(),
                offsets.as_mut_ptr(),
            )
            .ok()?;
    }
    for (i, &cluster) in map.iter().enumerate() {
        let j = cluster as usize;
        if j >= count as usize || glyphs[j] == 0 || (i > 0 && cluster > map[i - 1] + 1) {
            return None;
        }
        let first = i == 0 || cluster != map[i - 1];
        ids[i] = if first { glyphs[j] } else { 0 };
        widths[i] = if first { advances[j] } else { 0. };
    }
    // A fixed-width run can retain uniform advances while positioning ink
    // away from the pen. Keep offsets only for a direct one-to-one map.
    let offsets = &offsets[..count as usize];
    let shifts = (count == len
        && offsets.iter().any(|p| p.advanceOffset != 0.)
        && advances[..count as usize].iter().all(|&a| a == advances[0])
        && map.iter().enumerate().all(|(i, &slot)| i == slot as usize))
    .then(|| offsets.iter().map(|p| f64::from(p.advanceOffset)).collect());
    Some((count as i32, shifts))
}

/// # Safety
/// The family name must be NUL-terminated, and `text`, `ids` and `widths`
/// must reference non-overlapping arrays of at least `n` items.
pub(crate) unsafe fn at_shape_latin(
    family: *const u16,
    weight: i32,
    em: f32,
    text: *const u16,
    n: u32,
    ids: *mut u16,
    widths: *mut f32,
) -> i32 {
    if family.is_null()
        || text.is_null()
        || ids.is_null()
        || widths.is_null()
        || !(1..=4096).contains(&n)
    {
        return 0;
    }
    // SAFETY: the caller guarantees the documented input and output sizes.
    unsafe {
        let name = slice::from_raw_parts(family, PCWSTR(family).as_wide().len() + 1);
        let t = slice::from_raw_parts(text, n as usize);
        let glyphs = slice::from_raw_parts_mut(ids, n as usize);
        let advances = slice::from_raw_parts_mut(widths, n as usize);
        shape_latin(name, weight, em, t, glyphs, advances, true).map_or(0, |run| run.0)
    }
}

/// Output tiles are square and top-down. Their common pen position leaves
/// room for negative bearings, allowing overhangs to be handled by composition.
struct Tiles<'a> {
    name: &'a [u16],
    weight: i32,
    em: f32,
    mode: i32,
    phase: f32,
    stretch: f32,
    chars: &'a [u32],
    side: i32,
    pad: i32,
    baseline: i32,
    pixels: &'a mut [u8],
    metrics: &'a mut [Metric],
}

struct OwnedRun(DWRITE_GLYPH_RUN);
impl Drop for OwnedRun {
    fn drop(&mut self) {
        // SAFETY: exactly one face reference was assigned at run creation and
        // never moved or manually released elsewhere.
        unsafe {
            ManuallyDrop::drop(&mut self.0.fontFace);
        }
    }
}

fn directwrite(tiles: Tiles<'_>) -> Result<(), i32> {
    let engine = Engine::get().ok_or(-1)?;
    let face = engine.face(tiles.name, tiles.weight).ok_or(-1)?;
    let count = tiles.chars.len();
    let mut ids = vec![0u16; count];
    let mut metrics = vec![DWRITE_GLYPH_METRICS::default(); count];
    let mut font = DWRITE_FONT_METRICS::default();
    let render = DWRITE_RENDERING_MODE(tiles.mode & 7);
    let use_gdi = matches!(tiles.mode & 7, 2 | 3);
    let natural = tiles.mode & 7 == 3;
    let measure = if !use_gdi {
        DWRITE_MEASURING_MODE_NATURAL
    } else if natural {
        DWRITE_MEASURING_MODE_GDI_NATURAL
    } else {
        DWRITE_MEASURING_MODE_GDI_CLASSIC
    };
    // SAFETY: ids and metrics each contain one slot per code point. For a
    // shaped ligature the caller supplies a glyph index beyond the Unicode range.
    unsafe {
        if count == 1 && tiles.chars[0] >= 0x110000 {
            ids[0] = (tiles.chars[0] - 0x110000) as u16;
        } else {
            face.GetGlyphIndices(tiles.chars.as_ptr(), count as u32, ids.as_mut_ptr())
                .map_err(|_| -4)?;
        }
        face.GetMetrics(&mut font);
        if use_gdi {
            face.GetGdiCompatibleGlyphMetrics(
                tiles.em,
                1.,
                None,
                natural,
                ids.as_ptr(),
                count as u32,
                metrics.as_mut_ptr(),
                false,
            )
            .map_err(|_| -4)?;
        } else {
            face.GetDesignGlyphMetrics(ids.as_ptr(), count as u32, metrics.as_mut_ptr(), false)
                .map_err(|_| -4)?;
        }
    }
    if font.designUnitsPerEm == 0 {
        return Err(-4);
    }
    let rgb = tiles.mode & 8 != 0;
    let tex = if rgb {
        DWRITE_TEXTURE_CLEARTYPE_3x1
    } else {
        DWRITE_TEXTURE_ALIASED_1x1
    };
    let aa = if rgb {
        DWRITE_TEXT_ANTIALIAS_MODE_CLEARTYPE
    } else {
        DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE
    };
    let grid = if tiles.mode & 32 != 0 {
        DWRITE_GRID_FIT_MODE_DISABLED
    } else {
        DWRITE_GRID_FIT_MODE_ENABLED
    };
    let side = tiles.side as usize;
    let mut texture = vec![0u8; side * side * 3];
    let mut run = OwnedRun(DWRITE_GLYPH_RUN {
        fontFace: ManuallyDrop::new(Some(face)),
        fontEmSize: tiles.em,
        glyphCount: 1,
        ..DWRITE_GLYPH_RUN::default()
    });
    // The transform also applies to the baseline origin. Keep the pen
    // fixed, including the fractional phase, while scaling the outline.
    // A null transform preserves the native unmodified code path.
    let origin = tiles.pad as f32 + tiles.phase;
    let transform = DWRITE_MATRIX {
        m11: tiles.stretch,
        m12: 0.,
        m21: 0.,
        m22: 1.,
        dx: (1. - tiles.stretch) * origin,
        dy: 0.,
    };
    for (i, tile) in tiles.pixels.chunks_exact_mut(side * side * 3).enumerate() {
        let advance = metrics[i].advanceWidth as f32 * tiles.em / font.designUnitsPerEm as f32;
        tiles.metrics[i] = Metric {
            advance,
            present: i32::from(ids[i] != 0),
        };
        if ids[i] == 0 {
            continue;
        }
        run.0.glyphIndices = &ids[i];
        run.0.glyphAdvances = &advance;
        // SAFETY: the face, glyph index and advance remain live through the
        // synchronous analysis and texture readback in this loop iteration.
        let analysis = unsafe {
            engine.factory.CreateGlyphRunAnalysis(
                &run.0,
                (tiles.stretch != 1.).then_some(&transform),
                render,
                measure,
                grid,
                aa,
                origin,
                tiles.baseline as f32,
            )
        }
        .map_err(|_| -5)?;
        let mut r = unsafe { analysis.GetAlphaTextureBounds(tex) }.map_err(|_| -6)?;
        r.left = r.left.max(0);
        r.top = r.top.max(0);
        r.right = r.right.min(tiles.side);
        r.bottom = r.bottom.min(tiles.side);
        if r.left >= r.right || r.top >= r.bottom {
            continue;
        }
        let (width, height) = ((r.right - r.left) as usize, (r.bottom - r.top) as usize);
        let bytes = width * height * if rgb { 3 } else { 1 };
        // SAFETY: the destination is sized for exactly the requested subrectangle.
        unsafe { analysis.CreateAlphaTexture(tex, &r, &mut texture[..bytes]) }.map_err(|_| -7)?;
        for y in 0..height {
            let at = ((y + r.top as usize) * side + r.left as usize) * 3;
            let row = &mut tile[at..at + width * 3];
            if rgb {
                row.copy_from_slice(&texture[y * width * 3..(y + 1) * width * 3]);
            } else {
                for (dest, &alpha) in row
                    .chunks_exact_mut(3)
                    .zip(&texture[y * width..(y + 1) * width])
                {
                    dest.fill(alpha);
                }
            }
        }
    }
    Ok(())
}

/// Each DC owns exactly one DIB and one font. Release in reverse selection
/// order, including early exits after partially successful allocation.
#[derive(Default)]
struct GdiObjects {
    dc: HDC,
    bmp: HBITMAP,
    font: HFONT,
    old_bitmap: HGDIOBJ,
    old_font: HGDIOBJ,
}
impl Drop for GdiObjects {
    fn drop(&mut self) {
        // SAFETY: these are the handles created or saved by gdi() in this thread.
        unsafe {
            if !self.old_font.is_null() {
                SelectObject(self.dc, self.old_font);
            }
            if !self.old_bitmap.is_null() {
                SelectObject(self.dc, self.old_bitmap);
            }
            if !self.font.is_null() {
                DeleteObject(self.font);
            }
            if !self.bmp.is_null() {
                DeleteObject(self.bmp);
            }
            if !self.dc.is_null() {
                DeleteDC(self.dc);
            }
        }
    }
}

fn gdi(tiles: Tiles<'_>) -> Result<(), i32> {
    // Private files and generated italic labels are not GDI family names.
    // Sending them to CreateFontW would silently select an unrelated font.
    if tiles.name.ends_with(&[b']' as u16, 0]) {
        return Err(-1);
    }
    if let Some(engine) = Engine::get()
        && let Some(&(collection, _, _, style)) = engine.catalog.selectors.get(tiles.name)
        && (collection != 0 || style != 0)
    {
        return Err(-1);
    }
    let desc = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: tiles.side,
            biHeight: -tiles.side,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    };
    let quality = match tiles.mode {
        21 => ANTIALIASED_QUALITY,
        22 => NONANTIALIASED_QUALITY,
        _ => CLEARTYPE_QUALITY,
    };
    let reverse = tiles.mode == 23;
    let invert = if reverse { 0 } else { 255 };
    let mut bits = null_mut();
    // SAFETY: a private memory DC has no cross-thread selection or lifetime
    // concerns. The top-down 32-bit bitmap has exactly side*side*4 bytes.
    let dc = unsafe { CreateCompatibleDC(null_mut()) };
    if dc.is_null() {
        return Err(-2);
    }
    let mut objects = GdiObjects {
        dc,
        ..Default::default()
    };
    unsafe {
        objects.bmp = CreateDIBSection(dc, &desc, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if objects.bmp.is_null() || bits.is_null() {
            return Err(-2);
        }
        objects.font = CreateFontW(
            -(tiles.em.round() as i32),
            0,
            0,
            0,
            tiles.weight,
            0,
            0,
            0,
            DEFAULT_CHARSET.into(),
            OUT_DEFAULT_PRECIS.into(),
            CLIP_DEFAULT_PRECIS.into(),
            quality.into(),
            DEFAULT_PITCH.into(),
            tiles.name.as_ptr(),
        );
        if objects.font.is_null() {
            return Err(-2);
        }
        objects.old_bitmap = SelectObject(dc, objects.bmp);
        objects.old_font = SelectObject(dc, objects.font);
        if objects.old_bitmap.is_null() || objects.old_font.is_null() {
            return Err(-2);
        }
        SetTextAlign(dc, TA_BASELINE | TA_LEFT);
        SetTextColor(dc, if reverse { 0xffffff } else { 0 });
        SetBkColor(dc, if reverse { 0 } else { 0xffffff });
    }
    let rect = RECT {
        left: 0,
        top: 0,
        right: tiles.side,
        bottom: tiles.side,
    };
    let area = (tiles.side * tiles.side) as usize;
    for (i, tile) in tiles.pixels.chunks_exact_mut(area * 3).enumerate() {
        let mut storage = [0u16; 2];
        let text = char::from_u32(tiles.chars[i])
            .unwrap_or(char::REPLACEMENT_CHARACTER)
            .encode_utf16(&mut storage);
        let mut size = SIZE::default();
        // SAFETY: both calls receive the actual UTF-16 length. GdiFlush
        // completes writing the DIB before we borrow its pixel bytes.
        let pixels = unsafe {
            GetTextExtentPoint32W(dc, text.as_ptr(), text.len() as i32, &mut size);
            tiles.metrics[i] = Metric {
                advance: size.cx as f32,
                present: 1,
            };
            if ExtTextOutW(
                dc,
                tiles.pad,
                tiles.baseline,
                ETO_OPAQUE,
                &rect,
                text.as_ptr(),
                text.len() as u32,
                null(),
            ) == 0
            {
                continue;
            }
            GdiFlush();
            slice::from_raw_parts(bits.cast::<u8>(), area * 4)
        };
        for (dest, src) in tile.chunks_exact_mut(3).zip(pixels.chunks_exact(4)) {
            dest.copy_from_slice(&[src[2] ^ invert, src[1] ^ invert, src[0] ^ invert]);
        }
    }
    Ok(())
}

/// # Safety
/// The family name is NUL-terminated, chars and info have count elements and
/// buffer has count * side * side * 3 writable bytes, initially cleared. The
/// inputs and outputs do not overlap.
#[allow(clippy::too_many_arguments)]
pub(crate) unsafe fn at_glyphs(
    name: *const u16,
    weight: i32,
    em: f32,
    mode: i32,
    phase: f32,
    stretch: f32,
    chars: *const u32,
    count: i32,
    side: i32,
    pad: i32,
    baseline: i32,
    buffer: *mut u8,
    info: *mut Metric,
) -> i32 {
    if name.is_null()
        || chars.is_null()
        || info.is_null()
        || buffer.is_null()
        || !(1..=65536).contains(&count)
        || !(1..=3072).contains(&side)
        || !(0.25..=3.).contains(&stretch)
        || !(em > 0. && em <= 1024.)
    {
        return -3;
    }
    let bytes = count as usize * side as usize * side as usize * 3;
    // SAFETY: the public raster adapter owns the corresponding allocations.
    let tiles = unsafe {
        Tiles {
            name: slice::from_raw_parts(name, PCWSTR(name).as_wide().len() + 1),
            weight,
            em,
            mode,
            phase,
            stretch,
            side,
            pad,
            baseline,
            chars: slice::from_raw_parts(chars, count as usize),
            pixels: slice::from_raw_parts_mut(buffer, bytes),
            metrics: slice::from_raw_parts_mut(info, count as usize),
        }
    };
    let result = if (20..=23).contains(&mode) {
        gdi(tiles)
    } else {
        directwrite(tiles)
    };
    result.map_or_else(|code| code, |_| count)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Read only the native collection files in the Windows fonts directory.
    /// Nothing is copied to the application's private catalog or registered.
    #[test]
    fn local_collections_validate_and_load_nonzero_face_indices() {
        use std::io::Read;
        let Some(windows) = std::env::var_os("WINDIR") else {
            return;
        };
        let fonts = std::path::PathBuf::from(windows).join("Fonts");
        // SAFETY: the isolated factory and all derived references are owned
        // by this test and released without touching the system collection.
        let factory: IDWriteFactory2 =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_ISOLATED) }.unwrap();
        let Ok(modern) = factory.cast::<IDWriteFactory3>() else {
            return;
        };
        for name in [
            "cambria.ttc",
            "msyh.ttc",
            "simsun.ttc",
            "msjh.ttc",
            "meiryo.ttc",
            "msgothic.ttc",
        ] {
            let path = fonts.join(name);
            if !path.is_file() {
                continue;
            }
            let mut header = [0u8; 12];
            std::fs::File::open(&path)
                .unwrap()
                .read_exact(&mut header)
                .unwrap();
            assert_eq!(&header[..4], b"ttcf");
            let count = u32::from_be_bytes(header[8..].try_into().unwrap());
            assert!(count > 0);
            let units = path
                .as_os_str()
                .encode_wide()
                .chain([0])
                .collect::<Vec<_>>();
            // SAFETY: units is the absolute path plus a terminal NUL. File
            // references and collections live for each full enumeration.
            unsafe {
                let file = modern
                    .CreateFontFileReference(PCWSTR(units.as_ptr()), None)
                    .unwrap();
                let modern_set = file_set(&factory, &path).unwrap();
                let base_set = checked_set(&modern, &file, count, None).unwrap();
                for set in [&modern_set, &base_set] {
                    let mut seen = std::collections::BTreeSet::new();
                    for index in 0..set.GetFontCount() {
                        let face = set
                            .GetFontFaceReference(index)
                            .unwrap()
                            .CreateFontFace()
                            .unwrap();
                        assert!(face.GetGlyphCount() > 0);
                        seen.insert(face.GetIndex());
                    }
                    assert!(seen.into_iter().eq(0..count));
                }
                // This disallows an apparently valid first face masking a
                // subsequent missing member, including on the older API.
                assert!(checked_set(&modern, &file, count + 1, None).is_err());
                let collection = private_collection(&factory, &path).unwrap();
                let mut visible = std::collections::BTreeSet::new();
                for i in 0..collection.GetFontFamilyCount() {
                    let family = collection.GetFontFamily(i).unwrap();
                    for j in 0..family.GetFontCount() {
                        let font = family.GetFont(j).unwrap();
                        let face = font.CreateFontFace().unwrap();
                        visible.insert(face.GetIndex());
                    }
                }
                assert!(visible.into_iter().eq(0..count), "{name}");
            }
        }
    }

    #[test]
    fn enumerated_variants_resolve_to_real_faces() {
        let engine = Engine::get().unwrap();
        let catalog = &engine.catalog;
        assert!(!catalog.variants.is_empty());
        assert_eq!(catalog.names.len(), catalog.selectors.len());
        for (name, weight) in &catalog.variants {
            assert!(catalog.selectors.contains_key(&super::super::wide(name)));
            assert!((1..=999).contains(weight));
        }
    }

    fn sample(mode: i32, phase: f32) -> (Vec<u8>, [Metric; 2]) {
        let codes = ['A' as u32, ' ' as u32];
        let mut pixels = vec![0; 48 * 48 * 3 * 2];
        let mut metrics = [Metric::default(); 2];
        // SAFETY: two 48x48 tiles, two code points and two output metrics.
        let status = unsafe {
            at_glyphs(
                w!("Arial").as_ptr(),
                400,
                17.,
                mode,
                phase,
                1.,
                codes.as_ptr(),
                2,
                48,
                8,
                28,
                pixels.as_mut_ptr(),
                metrics.as_mut_ptr(),
            )
        };
        assert_eq!(status, 2);
        assert!(metrics.iter().all(|m| m.advance > 0. && m.present == 1));
        assert!(pixels[..48 * 48 * 3].iter().any(|v| *v > 0));
        assert!(pixels[48 * 48 * 3..].iter().all(|v| *v == 0));
        (pixels, metrics)
    }

    #[test]
    fn directwrite_preserves_horizontal_phases_and_gray_coverage() {
        let (gray, _) = sample(5, 0.);
        assert!(gray.chunks_exact(3).all(|p| p[0] == p[1] && p[1] == p[2]));
        let (first, m) = sample(12, 0.);
        let (shifted, n) = sample(12, 0.5);
        assert_eq!(m[0].advance, n[0].advance);
        assert!(first != shifted);
        assert!(first.chunks_exact(3).any(|p| p[0] != p[2]));
    }

    #[test]
    fn gdi_modes_paint_both_dark_and_light_ink() {
        for mode in 20..=23 {
            let _ = sample(mode, 0.);
        }
    }

    #[test]
    fn latin_clusters_include_continuations_and_advances() {
        let name = "Calibri".encode_utf16().chain([0]).collect::<Vec<_>>();
        if Engine::get().unwrap().face(&name, 400).is_none() {
            return;
        }
        let text = "office".encode_utf16().collect::<Vec<_>>();
        let mut ids = [0u16; 6];
        let mut widths = [0.; 6];
        // SAFETY: all three buffers contain six elements, the font name is NUL-terminated.
        let count = unsafe {
            at_shape_latin(
                name.as_ptr(),
                400,
                16.,
                text.as_ptr(),
                6,
                ids.as_mut_ptr(),
                widths.as_mut_ptr(),
            )
        };
        assert!((1..6).contains(&count));
        assert_eq!(ids.iter().filter(|&&id| id > 0).count(), count as usize);
        for (&id, &advance) in ids.iter().zip(&widths) {
            assert_eq!(id == 0, advance == 0.);
        }
    }
}
