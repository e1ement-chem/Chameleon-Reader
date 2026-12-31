//! Process-local font catalog. Imported files stay in Chameleon's directory.
//! A private font is never installed or registered system-wide.
use super::*;
use chameleon::font_index;

pub(super) fn supported(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| {
            ["ttf", "otf", "ttc", "otc"]
                .iter()
                .any(|e| ext.eq_ignore_ascii_case(e))
        })
}
fn copy_one(source: &Path, dir: &Path) -> Result<()> {
    ensure!(supported(source), "请选择 TTF、OTF、TTC 或 OTC 文件");
    let file = source.file_name().context("缺少字体文件名")?;
    let dest = dir.join(file);
    ensure!(!dest.try_exists()?, "已添加同名文件");
    font_index::validate_font(source).map_err(anyhow::Error::msg)?;
    std::fs::create_dir_all(dir)?;
    let mut input = std::fs::File::open(source).context("无法打开字体文件")?;
    let mut output = std::fs::File::create_new(&dest).context("无法创建字体副本")?;
    if let Err(e) = std::io::copy(&mut input, &mut output) {
        drop(output);
        let _ = std::fs::remove_file(&dest);
        return Err(e.into());
    }
    Ok(())
}
fn install(files: Vec<PathBuf>) -> (usize, Vec<String>) {
    let Some(root) = font_index::private_fonts_dir() else {
        return (0, vec!["本地字体目录不可用".into()]);
    };
    let mut errors = vec![];
    let mut installed = 0;
    for path in files {
        match copy_one(&path, &root) {
            Ok(()) => installed += 1,
            Err(e) => errors.push(format!(
                "{} · {e}",
                path.file_name().unwrap_or_default().to_string_lossy()
            )),
        }
    }
    if installed > 0 {
        font_index::fonts_changed()
    }
    (installed, errors)
}
impl Editor {
    pub fn add_fonts(&mut self, files: Vec<PathBuf>) {
        if files.is_empty() || self.adding_fonts {
            return;
        }
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        match thread::Builder::new()
            .name("chameleon-import-fonts".into())
            .spawn(move || {
                let (installed, errors) = std::panic::catch_unwind(|| install(files))
                    .unwrap_or_else(|_| (0, vec!["无法读取字体集合".into()]));
                let _ = tx.send(Event::InstalledFonts(installed, errors));
                ctx.request_repaint();
            }) {
            Ok(_) => self.adding_fonts = true,
            Err(e) => self.notify(format!("无法添加字体 · {e}"), true),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn valid_fonts_added_once_and_broken_data_rejected() {
        for f in ["sample.otf", "sample.TTC", "sample.otc", "sample.TTF"] {
            assert!(supported(Path::new(f)))
        }
        let root = std::env::temp_dir().join(format!("chameleon-font-qa-{}", std::process::id()));
        let source = font_index::bundled_fonts()
            .into_iter()
            .find(|p| p.to_string_lossy().contains("Carlito"))
            .unwrap();
        let file = source.file_name().unwrap();
        copy_one(&source, &root).unwrap();
        let stored = root.join(file);
        assert_eq!(
            std::fs::read(&source).unwrap(),
            std::fs::read(&stored).unwrap()
        );
        assert!(copy_one(&source, &root).is_err());
        let broken = root.join("bad.ttc");
        std::fs::write(&broken, b"invalid data").unwrap();
        assert!(copy_one(&broken, &root.join("another")).is_err());
        assert!(!root.join("another/bad.ttc").exists());
        for path in [broken, stored] {
            std::fs::remove_file(path).unwrap()
        }
        std::fs::remove_dir(root).unwrap();
    }
}
