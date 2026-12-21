use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn main() {
    tauri_build::build();
    stage_duckdb_dll();
}

fn stage_duckdb_dll() {
    let Ok(manifest_dir) = env::var("CARGO_MANIFEST_DIR") else {
        return;
    };
    let manifest_path = PathBuf::from(manifest_dir);
    let dll_src = manifest_path
        .join("..")
        .join("..")
        .join("tools")
        .join("duckdb")
        .join("duckdb.dll");

    println!("cargo:rerun-if-changed={}", dll_src.display());

    if !dll_src.is_file() {
        println!(
            "cargo:warning=duckdb.dll not found at {}",
            dll_src.display()
        );
        return;
    }

    let Ok(out_dir) = env::var("OUT_DIR") else {
        return;
    };
    let out_path = PathBuf::from(out_dir);

    // Locate `target/<profile>` robustly across Cargo versions:
    // - older Cargo: `target/<profile>/build/<pkg>-<hash>/out`
    // - newer Cargo: `target/<profile>/build/<pkg>/<hash>/out`
    let Some(profile_dir) = out_path
        .ancestors()
        .find(|p| p.file_name().is_some_and(|n| n == "build"))
        .and_then(Path::parent)
    else {
        return;
    };

    let targets = [
        profile_dir.join("duckdb.dll"),
        profile_dir.join("deps").join("duckdb.dll"),
    ];

    for dst in targets {
        if let Some(parent) = dst.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if needs_copy(&dll_src, &dst) {
            if let Err(err) = fs::copy(&dll_src, &dst) {
                println!(
                    "cargo:warning=failed to copy duckdb.dll to {}: {err}",
                    dst.display()
                );
            }
        }
    }
}

fn needs_copy(src: &Path, dst: &Path) -> bool {
    let Ok(src_meta) = fs::metadata(src) else {
        return true;
    };
    let Ok(dst_meta) = fs::metadata(dst) else {
        return true;
    };
    src_meta.len() != dst_meta.len()
}
