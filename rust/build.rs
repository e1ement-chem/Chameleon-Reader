use std::{env, fs, path::PathBuf};

fn vocabulary() {
    // A short front-coded block per 16 sorted words. The binary embeds
    // immutable bytes and offsets, so lookup needs no process-wide hash set.
    const GROUP: usize = 16;
    let mut words = Vec::new();
    for file in [
        "assets/words-zh.txt",
        "assets/words-en.txt",
        "assets/words-ui.txt",
    ] {
        println!("cargo:rerun-if-changed={file}");
        words.extend(fs::read_to_string(file).unwrap().lines().map(str::to_owned));
    }
    words.sort_unstable();
    words.dedup();
    let mut offsets = Vec::new();
    let mut data = Vec::new();
    for group in words.chunks(GROUP) {
        offsets.extend_from_slice(&u32::try_from(data.len()).unwrap().to_le_bytes());
        let mut prev: &[u8] = &[];
        for word in group {
            let bytes = word.as_bytes();
            assert!(!bytes.is_empty() && bytes.len() <= 24);
            let n = prev.iter().zip(bytes).take_while(|(a, b)| a == b).count();
            data.extend([n as u8, (bytes.len() - n) as u8]);
            data.extend_from_slice(&bytes[n..]);
            prev = bytes;
        }
    }
    offsets.extend_from_slice(&u32::try_from(data.len()).unwrap().to_le_bytes());
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(out.join("vocabulary.idx"), offsets).unwrap();
    fs::write(out.join("vocabulary.bin"), data).unwrap();
}
fn main() {
    vocabulary();
    println!("cargo:rerun-if-changed=chameleon.ico");
    println!("cargo:rerun-if-changed=chameleon.manifest");
    let mut res = winresource::WindowsResource::new();
    res.set("FileDescription", "变色龙 · 屏幕阅读器")
        .set("OriginalFilename", "变色龙.exe")
        .set("ProductName", "变色龙")
        .set("InternalName", "Chameleon");
    res.set_icon("chameleon.ico")
        .set_manifest_file("chameleon.manifest");
    res.compile().expect("Windows resources");
}
