//! Build script that copies `../tools/duckdb/duckdb.dll` into both `target/<profile>/`
//! and `target/<profile>/deps/` so `cargo test`, `cargo run`, and `dahow-dioxus.exe`
//! automatically locate DuckDB 2.0.1 without requiring PATH modifications.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=../tools/duckdb/duckdb.dll");

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let dll_src = manifest_dir
        .join("..")
        .join("tools")
        .join("duckdb")
        .join("duckdb.dll");

    if !dll_src.is_file() {
        println!(
            "cargo:warning=duckdb.dll not found at {} (expected for Windows DuckDB 2.0.1 runtime)",
            dll_src.display()
        );
        return;
    }

    let out_dir = match env::var("OUT_DIR") {
        Ok(dir) => PathBuf::from(dir),
        Err(_) => return,
    };

    // Locate `target/<profile>/` across both Cargo layouts:
    // - legacy: `target/<profile>/build/<pkg>-<hash>/out`
    // - modern: `target/<profile>/build/<pkg>/<hash>/out`
    let Some(profile_dir) = resolve_profile_dir(&out_dir) else {
        return;
    };

    copy_if_changed(&dll_src, &profile_dir.join("duckdb.dll"));
    let deps_dir = profile_dir.join("deps");
    let _ = fs::create_dir_all(&deps_dir);
    copy_if_changed(&dll_src, &deps_dir.join("duckdb.dll"));
}

fn resolve_profile_dir(out_dir: &Path) -> Option<PathBuf> {
    for ancestor in out_dir.ancestors() {
        if ancestor.file_name().and_then(|s| s.to_str()) == Some("build") {
            return ancestor.parent().map(Path::to_path_buf);
        }
    }
    out_dir.ancestors().nth(3).map(Path::to_path_buf)
}

fn copy_if_changed(src: &Path, dst: &Path) {
    let needs_copy = match (fs::metadata(src), fs::metadata(dst)) {
        (Ok(s), Ok(d)) => {
            s.len() != d.len()
                || s.modified()
                    .ok()
                    .zip(d.modified().ok())
                    .is_some_and(|(sm, dm)| sm > dm)
        }
        (Ok(_), Err(_)) => true,
        _ => false,
    };

    if needs_copy {
        if let Err(err) = fs::copy(src, dst) {
            println!(
                "cargo:warning=failed to copy {} to {}: {}",
                src.display(),
                dst.display(),
                err
            );
        }
    }
}
