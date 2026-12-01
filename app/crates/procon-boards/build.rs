//! Embeds every `boards/<id>/board.toml` and `*.csv` next to it, so the app carries the registry
//! (`Registry::embedded`). `boards/_template` is not embedded: it is not a board.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::{env, fs};

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let boards = manifest_dir.join("../../../boards");
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR")).join("embedded.rs");

    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={}", boards.display());

    let mut code = String::from("pub(crate) static EMBEDDED: &[EmbeddedBoard] = &[\n");
    match fs::read_dir(&boards) {
        Ok(entries) => {
            let mut dirs: Vec<PathBuf> = entries
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            dirs.sort();
            for dir in dirs {
                let folder = dir.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if folder.starts_with('_') || !dir.join("board.toml").is_file() {
                    continue;
                }
                emit_board(&mut code, folder, &dir);
            }
        }
        Err(e) => println!(
            "cargo:warning=boards folder {} not readable ({e}): the embedded registry is empty",
            boards.display()
        ),
    }
    code.push_str("];\n");
    fs::write(&out, code).expect("write embedded.rs");
}

fn emit_board(code: &mut String, folder: &str, dir: &Path) {
    let mut csvs: Vec<PathBuf> = fs::read_dir(dir)
        .expect("read board folder")
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "csv"))
        .collect();
    csvs.sort();
    let path_literal = |p: &Path| format!("{:?}", p.to_string_lossy());
    let _ = writeln!(code, "    EmbeddedBoard {{");
    let _ = writeln!(code, "        folder: {folder:?},");
    let _ = writeln!(
        code,
        "        toml: include_str!({}),",
        path_literal(&dir.join("board.toml"))
    );
    let _ = writeln!(code, "        files: &[");
    for csv in csvs {
        let name = csv.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let _ = writeln!(
            code,
            "            ({name:?}, include_str!({})),",
            path_literal(&csv)
        );
    }
    let _ = writeln!(code, "        ],\n    }},");
}
