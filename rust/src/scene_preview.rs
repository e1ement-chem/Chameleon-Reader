//! An explicitly saved visual reference, kept out of the reusable template.
//! The two halves are the same region before and after replacement.
use super::*;
use image::imageops;
use std::{
    fs,
    io::{Cursor, Write},
    ptr::{null, null_mut},
    time::{SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
};

const WIDTH: u32 = 560;
const HEIGHT: u32 = 280;

pub(crate) struct Preview {
    pub title: String,
    pub pair: RgbImage,
}

fn folder() -> PathBuf {
    config_path().with_file_name("scene-previews")
}

fn path(dir: &Path, id: u64) -> PathBuf {
    dir.join(format!("{id:016x}.dat"))
}

fn account_data(input: &[u8], protect: bool) -> Result<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: input.len().try_into()?,
        pbData: input.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // DPAPI's default scope is the current Windows user. Never request a
    // machine-wide key, allow a prompt or fall back to unprotected storage.
    unsafe {
        let ok = if protect {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let bytes = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_owned();
        LocalFree(output.pbData.cast());
        Ok(bytes)
    }
}

impl Preview {
    pub(super) fn capture(
        doc: &Document,
        page: &Page,
        quality: reader::Quality,
        owner: Option<Anchor>,
    ) -> Self {
        let title = owner.map(|a| a.scene_title()).unwrap_or_default();
        let replacement = reader::render_with_quality(doc, page, Mode::Replace, quality);
        Self::new(title, &doc.source, &replacement)
    }

    fn new(title: String, before: &RgbImage, after: &RgbImage) -> Self {
        let (w, h) = before.dimensions();
        let scale = (WIDTH as f64 / w as f64)
            .min(HEIGHT as f64 / h as f64)
            .min(1.);
        let width = (w as f64 * scale).round().max(1.) as u32;
        let height = (h as f64 * scale).round().max(1.) as u32;
        let mut pair = RgbImage::new(width, height * 2);
        for (i, pixels) in [before, after].into_iter().enumerate() {
            let y = i as i64 * height as i64;
            if (width, height) == pixels.dimensions() {
                imageops::replace(&mut pair, pixels, 0, y);
            } else {
                imageops::replace(&mut pair, &imageops::thumbnail(pixels, width, height), 0, y);
            }
        }
        Self { title, pair }
    }

    fn write(&self, dir: &Path) -> Result<u64> {
        // One bounded, encrypted record per scene: one line of title and one PNG.
        let mut bytes = self.title.as_bytes().to_owned();
        bytes.push(b'\n');
        use image::ImageEncoder;
        image::codecs::png::PngEncoder::new(&mut bytes).write_image(
            self.pair.as_raw(),
            self.pair.width(),
            self.pair.height(),
            image::ExtendedColorType::Rgb8,
        )?;
        let encrypted = account_data(&bytes, true)?;
        fs::create_dir_all(dir)?;
        let id = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos() as u64;
        let file = path(dir, id);
        let mut out = fs::File::create_new(&file)?;
        if let Err(e) = out.write_all(&encrypted) {
            drop(out);
            let _ = fs::remove_file(file);
            return Err(e.into());
        }
        Ok(id)
    }

    fn read(dir: &Path, id: u64) -> Result<Self> {
        let file = path(dir, id);
        ensure!(fs::metadata(&file)?.len() <= 1_200_000);
        let bytes = account_data(&fs::read(file)?, false)?;
        let offset = bytes
            .iter()
            .position(|&b| b == b'\n')
            .context("无窗口标题")?;
        let title = std::str::from_utf8(&bytes[..offset])?.to_owned();
        let mut reader = image::ImageReader::with_format(
            Cursor::new(&bytes[offset + 1..]),
            image::ImageFormat::Png,
        );
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(WIDTH);
        limits.max_image_height = Some(2 * HEIGHT);
        reader.limits(limits);
        let pair = reader.decode()?.into_rgb8();
        ensure!(pair.height() % 2 == 0 && pair.height() > 0);
        Ok(Self { title, pair })
    }

    pub(crate) fn save(&self) -> Option<u64> {
        (!cfg!(test)).then(|| self.write(&folder()).ok()).flatten()
    }

    pub(crate) fn load(id: u64) -> Option<Self> {
        Self::read(&folder(), id).ok()
    }

    pub(crate) fn forget(id: u64) -> Result<()> {
        if !cfg!(test) {
            match fs::remove_file(path(&folder(), id)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_protected_pair_survives_reopen_and_rejects_damage() {
        let dir = std::env::temp_dir().join(format!(
            "chameleon-scene-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let a = RgbImage::from_pixel(1230, 430, image::Rgb([43, 78, 115]));
        let b = RgbImage::from_pixel(1230, 430, image::Rgb([240, 209, 101]));
        let title = "B站 · 示例标题".to_string();
        let preview = Preview::new(title.clone(), &a, &b);
        let id = preview.write(&dir).unwrap();
        let saved = Preview::read(&dir, id).unwrap();
        assert_eq!(saved.title, title);
        assert_eq!(saved.pair.width(), WIDTH);
        assert_eq!(saved.pair.height(), 392);
        assert_eq!(saved.pair.get_pixel(1, 1), a.get_pixel(1, 1));
        assert_eq!(saved.pair.get_pixel(1, 197), b.get_pixel(1, 1));
        assert_eq!(saved.pair, preview.pair);
        let file = path(&dir, id);
        let bytes = fs::read(&file).unwrap();
        assert!(!bytes.windows(title.len()).any(|s| s == title.as_bytes()));
        assert!(!bytes.windows(8).any(|s| s == b"\x89PNG\r\n\x1a\n"));
        fs::write(&file, &bytes[..bytes.len() / 2]).unwrap();
        assert!(Preview::read(&dir, id).is_err());
        fs::remove_file(&file).unwrap();
        assert!(Preview::read(&dir, id).is_err());
        fs::remove_dir(dir).unwrap();
    }
}
