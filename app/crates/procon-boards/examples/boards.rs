//! The board checker CI runs.
//!
//! ```text
//! cargo run --locked -p procon-boards --example boards -- check  ../boards
//! cargo run --locked -p procon-boards --example boards -- matrix ../boards
//! ```
//!
//! `check` validates every `boards/<id>/` and `boards/_template` (all ten rules of
//! `docs/V2-DESIGN.md` 5.3), prints `ok: ...` and exits 0, or prints one line per problem to
//! stderr and exits 1. `matrix` prints the GitHub Actions build matrix of the boards CI builds.

use std::path::Path;
use std::process::ExitCode;

use procon_boards::Registry;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [command, root] = args.as_slice() else {
        eprintln!("usage: boards <check|matrix> <boards-dir>");
        return ExitCode::from(2);
    };
    let registry = match Registry::load(Path::new(root)) {
        Ok(r) => r,
        Err(errors) => {
            for e in &errors.0 {
                eprintln!("error: {e}");
            }
            eprintln!(
                "{} problem(s) in {root}: fix them, see docs/BOARDS.md",
                errors.0.len()
            );
            return ExitCode::FAILURE;
        }
    };
    match command.as_str() {
        "check" => {
            let ids: Vec<&str> = registry.boards().iter().map(|b| b.id.as_str()).collect();
            if ids.is_empty() {
                eprintln!("error: no board found in {root}");
                return ExitCode::FAILURE;
            }
            let templates = usize::from(registry.template().is_some());
            println!(
                "ok: {} board{} ({}), {} template{}",
                ids.len(),
                if ids.len() == 1 { "" } else { "s" },
                ids.join(", "),
                templates,
                if templates == 1 { "" } else { "s" }
            );
            ExitCode::SUCCESS
        }
        "matrix" => {
            let matrix = registry.matrix();
            if matrix.include.is_empty() {
                eprintln!(
                    "error: no board is built by CI (firmware.build = true, status not planned)"
                );
                return ExitCode::FAILURE;
            }
            println!("{}", matrix.to_json());
            ExitCode::SUCCESS
        }
        other => {
            eprintln!("unknown command {other:?}: use check or matrix");
            ExitCode::from(2)
        }
    }
}
