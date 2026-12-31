//! Run the actual detector and both decoders in isolation, with deterministic
//! local fixtures only. tools/ocr_memory.py samples this process on Windows.
use anyhow::{Context, Result, ensure};
use chameleon::{ocr::Ocr, pixels, vision};
use image::RgbImage;
use serde_json::json;
use std::{path::Path, time::Instant};

fn main() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let models = std::env::args_os()
        .nth(1)
        .context("expected a model directory")?;
    let image = image::load_from_memory(include_bytes!("../assets/example.png"))?.to_rgb8();
    let (w, h) = image.dimensions();
    let sheet = RgbImage::from_fn(w * 3, h * 5, |x, y| image[(x % w, y % h)]);
    let mark = |name: &str, started: Instant| {
        println!(
            "{}",
            json!({"stage":name,"ms":started.elapsed().as_secs_f64()*1000.})
        );
        // Give the parent a chance to take its process snapshot before
        // continuing. Exclude this pause from every timed stage.
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    let started = Instant::now();
    let mut ocr = Ocr::new(Path::new(&models), &root.join("runtime/onnxruntime.dll"))?;
    mark("open", started);
    let mut reference = None;
    for (tag, src) in [("small", &image), ("large", &sheet), ("repeat", &image)] {
        let started = Instant::now();
        let (lines, _, _) = vision::locate(src, &mut ocr)?;
        mark(&format!("{tag}.locate"), started);
        let started = Instant::now();
        ensure!(lines.len() >= 5);
        let mut text = Vec::new();
        for line in lines.iter().take(5) {
            let mut raw = pixels::crop(src, line.ink);
            for (p, m) in raw.pixels_mut().zip(line.erase.pixels()) {
                if m[0] == 0 {
                    p.0 = line.bg
                }
            }
            let (r, _) = ocr.read_line(&raw)?;
            text.push(json!({"text":r.text,"scores":r.scores,"centers":r.centers}));
        }
        mark(&format!("{tag}.read"), started);
        if tag == "small" {
            reference = Some(text.clone())
        }
        if tag == "repeat" {
            ensure!(Some(&text) == reference.as_ref());
        }
        println!("{}", json!({"case":tag,"rows":lines.len(),"sample":text}));
    }
    let started = Instant::now();
    drop(ocr);
    mark("released", started);
    Ok(())
}
