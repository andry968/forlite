//! Sematkan hasil build SPA (`web/dist`) ke dalam binary server supaya
//! `forlite-server` bisa dijalankan dari direktori mana pun tanpa aset terpisah.
//!
//! Kalau `web/dist` belum ada (mis. build Rust sebelum `npm run build`),
//! dipakai halaman placeholder yang menjelaskan cara build frontend.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn mime_for(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn walk(dir: &Path, base: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, base, out);
        } else if p.is_file() {
            out.push(p);
        }
    }
}

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let dist = manifest.join("../../web/dist");
    // Rerun kalau isi dist berubah. (Direktori belum ada -> rerun-if-changed
    // tetap memicu build ulang setelah `npm run build`.)
    println!("cargo:rerun-if-changed={}", dist.display());
    println!("cargo:rerun-if-changed={}", manifest.join("build.rs").display());

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();

    if dist.join("index.html").is_file() {
        let mut paths = Vec::new();
        walk(&dist, &dist, &mut paths);
        paths.sort();
        for p in paths {
            let rel = p
                .strip_prefix(&dist)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let Ok(bytes) = fs::read(&p) else { continue };
            files.push((rel, bytes));
        }
    } else {
        eprintln!(
            "cargo:warning=web/dist belum ada; server memakai halaman placeholder. Jalankan `npm run build` di web/."
        );
        files.push((
            "index.html".into(),
            b"<!doctype html><html><body style=\"font-family:system-ui;background:#0d1117;color:#dbe4f0;padding:40px\"><h2>forlite</h2><p>Frontend belum di-build. Jalankan <code>npm install &amp;&amp; npm run build</code> di direktori <code>web/</code>, lalu build ulang server.</p></body></html>".to_vec(),
        ));
    }

    let mut code = String::from("pub static ASSETS: &[(&str, &[u8], &str)] = &[\n");
    for (i, (name, bytes)) in files.iter().enumerate() {
        let asset_path = out_dir.join(format!("asset_{i}"));
        fs::write(&asset_path, bytes).unwrap();
        let lit = format!("{:?}", asset_path.to_string_lossy());
        code.push_str(&format!(
            "    ({:?}, include_bytes!({}), {:?}),\n",
            name,
            lit,
            mime_for(name)
        ));
    }
    code.push_str("];\n");
    fs::write(out_dir.join("assets.rs"), code).unwrap();
}
