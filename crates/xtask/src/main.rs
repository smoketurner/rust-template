//! Workspace automation, run as `cargo xtask <command>`.

mod conventions;

use std::io::{self, Write as _};
use std::path::Path;
use std::process::ExitCode;

use anyhow::Context as _;
use clap::{Parser, Subcommand};

/// Workspace automation for this repository.
#[derive(Debug, Parser)]
#[command(name = "cargo xtask", bin_name = "cargo xtask")]
struct Cli {
    #[command(subcommand)]
    task: Task,
}

#[derive(Debug, Subcommand)]
enum Task {
    /// Check the type-design rules Clippy cannot (docs/type-design.md)
    Conventions,
}

fn main() -> anyhow::Result<ExitCode> {
    let Cli { task } = Cli::parse();
    // This crate is `<root>/crates/xtask`.
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .context("the xtask crate is not at <root>/crates/xtask")?;
    match task {
        Task::Conventions => {
            let report = conventions::check(root)?;
            writeln!(io::stdout().lock(), "{report}")?;
            Ok(if report.problems.is_empty() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory as _;

    use super::Cli;

    #[test]
    fn the_command_line_is_well_formed() {
        Cli::command().debug_assert();
    }
}
