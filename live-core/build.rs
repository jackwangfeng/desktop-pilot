// Bundle only the Flutter release output. No filesystem access on HTTP requests.
use flate2::{Compression, write::GzEncoder};
use std::{env, fs, io::Write, path::Path};

fn collect(root: &Path, path: &Path, out: &Path, code: &mut String) {
    for entry in fs::read_dir(path).unwrap() {
        let entry = entry.unwrap();
        let file = entry.path();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            collect(root, &file, out, code);
            continue;
        }
        if !kind.is_file() {
            continue;
        }
        let name = file
            .strip_prefix(root)
            .unwrap()
            .to_str()
            .unwrap()
            .replace('\\', "/");
        if name.starts_with("canvaskit/skwasm")
            || name.ends_with(".symbols")
            || name.ends_with(".map")
        {
            continue;
        }
        let mime = match file.extension().and_then(|v| v.to_str()).unwrap_or("") {
            "html" => "text/html; charset=utf-8",
            "js" => "text/javascript",
            "wasm" => "application/wasm",
            "json" => "application/json",
            "png" => "image/png",
            "otf" => "font/otf",
            "ttf" => "font/ttf",
            _ => "application/octet-stream",
        };
        let dest = out.join(format!("web-{}.gz", code.len()));
        let mut encoder = GzEncoder::new(fs::File::create(&dest).unwrap(), Compression::fast());
        encoder.write_all(&fs::read(file).unwrap()).unwrap();
        encoder.finish().unwrap();
        code.push_str(&format!(
            "{:?} => Some(({mime:?}, include_bytes!({dest:?}))),\n",
            format!("/{name}")
        ));
    }
}
fn main() {
    println!("cargo:rerun-if-env-changed=PILOT_WEB_DIR");
    println!("cargo:rerun-if-changed=build.rs");
    let out = std::path::PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mut code = String::from("match path {\n");
    if let Some(web) = env::var_os("PILOT_WEB_DIR") {
        let root = fs::canonicalize(web).expect("build the Flutter Web viewer first");
        for asset in [
            "index.html",
            "decoder.js",
            "pilot_web.wasm",
            "main.dart.js",
            "flutter_bootstrap.js",
            "canvaskit/canvaskit.wasm",
        ] {
            assert!(root.join(asset).is_file(), "missing viewer asset {asset}");
        }
        println!("cargo:rerun-if-changed={}", root.display());
        collect(&root, &root, &out, &mut code);
        code.push_str("_=>None }");
    } else {
        code = "{ let _ = path; None }".into();
    }
    fs::write(out.join("assets.rs"), code).unwrap();
}
