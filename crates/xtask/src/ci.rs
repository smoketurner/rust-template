//! `cargo xtask ci`: the checks a change must pass before it merges, run in one command.
//!
//! Every step runs even after one fails, so one run reports every failure. The jobs of
//! `.github/workflows/ci.yml` run the same commands in parallel; a test holds the two together.

use std::env;
use std::ffi::OsString;
use std::fmt;
use std::io::{self, Write};
use std::path::Path;
use std::process::Command;

use clap::builder::PossibleValuesParser;

/// One command of the run, from the workspace root.
#[derive(Debug, PartialEq, Eq)]
struct Step {
    /// The name `--skip` takes.
    name: &'static str,
    program: &'static str,
    args: &'static [&'static str],
}

/// The steps, cheapest first.
const STEPS: [Step; 8] = [
    Step {
        name: "fmt",
        program: "cargo",
        args: &["fmt", "--all", "--check"],
    },
    Step {
        name: "conventions",
        program: "cargo",
        args: &["xtask", "conventions"],
    },
    Step {
        name: "crypto-gates",
        program: "make",
        args: &["crypto-gates"],
    },
    Step {
        name: "deny",
        program: "cargo",
        args: &["deny", "check"],
    },
    Step {
        name: "clippy",
        program: "cargo",
        args: &[
            "clippy",
            "--locked",
            "--workspace",
            "--all-targets",
            "--all-features",
            "--",
            "-D",
            "warnings",
        ],
    },
    Step {
        name: "doc",
        program: "cargo",
        args: &[
            "doc",
            "--locked",
            "--workspace",
            "--all-features",
            "--no-deps",
        ],
    },
    Step {
        name: "test",
        program: "cargo",
        args: &[
            "nextest",
            "run",
            "--locked",
            "--workspace",
            "--all-features",
        ],
    },
    // cargo-nextest does not run doc tests.
    Step {
        name: "doc-test",
        program: "cargo",
        args: &["test", "--doc", "--locked", "--workspace", "--all-features"],
    },
];

/// What became of a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Passed,
    Failed,
    Skipped,
}

impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Passed => "ok  ",
            Self::Failed => "FAIL",
            Self::Skipped => "skip",
        })
    }
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.program)?;
        for arg in self.args {
            write!(f, " {arg}")?;
        }
        Ok(())
    }
}

impl Step {
    /// Runs the command. One that cannot start, because its program is not installed, fails.
    fn run(&self, root: &Path, out: &mut impl Write) -> io::Result<Outcome> {
        // Cargo names itself in `CARGO`, so a step uses the toolchain that is running this.
        let program = match self.program {
            "cargo" => env::var_os("CARGO").unwrap_or_else(|| "cargo".into()),
            program => OsString::from(program),
        };
        match Command::new(program)
            .args(self.args)
            .current_dir(root)
            .status()
        {
            Ok(status) if status.success() => Ok(Outcome::Passed),
            Ok(_) => Ok(Outcome::Failed),
            Err(error) => {
                writeln!(out, "cannot run {self}: {error}")?;
                Ok(Outcome::Failed)
            }
        }
    }
}

/// The options of `cargo xtask ci`.
#[derive(Debug, clap::Args)]
pub(crate) struct Args {
    /// Steps to leave out, separated by commas
    #[arg(
        long,
        value_name = "STEP",
        value_delimiter = ',',
        value_parser = PossibleValuesParser::new(STEPS.map(|step| step.name))
    )]
    skip: Vec<String>,
}

impl Args {
    /// Runs every step not skipped, then prints a summary. Fails if any step failed.
    pub(crate) fn run(&self, root: &Path) -> io::Result<Outcome> {
        self.run_steps(root, &STEPS, &mut io::stdout())
    }

    fn run_steps(&self, root: &Path, steps: &[Step], out: &mut impl Write) -> io::Result<Outcome> {
        let mut results = Vec::new();
        for step in steps {
            let outcome = if self.skip.iter().any(|name| name == step.name) {
                Outcome::Skipped
            } else {
                writeln!(out, "\n==> {}: {step}", step.name)?;
                step.run(root, out)?
            };
            results.push((step, outcome));
        }
        writeln!(out, "\n==> summary")?;
        for (step, outcome) in &results {
            writeln!(out, "{outcome}  {}: {step}", step.name)?;
        }
        Ok(
            if results
                .iter()
                .any(|(_, outcome)| *outcome == Outcome::Failed)
            {
                Outcome::Failed
            } else {
                Outcome::Passed
            },
        )
    }
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::unwrap_used,
        reason = "test code: a failed unwrap is a failed test"
    )]

    use std::path::Path;

    use super::{Args, Outcome, STEPS, Step};

    const fn step(name: &'static str, program: &'static str) -> Step {
        Step {
            name,
            program,
            args: &[],
        }
    }

    const PASSES: Step = step("passes", "true");
    const FAILS: Step = step("fails", "false");
    const MISSING: Step = step("missing", "no-such-program");

    /// The run's outcome, and its summary with one line for each step.
    fn run(steps: &[Step], skip: &[&str]) -> (Outcome, Vec<String>) {
        let skip = skip.iter().map(ToString::to_string).collect();
        let mut out = Vec::new();
        let outcome = Args { skip }
            .run_steps(Path::new("."), steps, &mut out)
            .unwrap();
        let out = String::from_utf8(out).unwrap();
        let (_, summary) = out.split_once("==> summary\n").unwrap();
        (outcome, summary.lines().map(str::to_owned).collect())
    }

    #[test]
    fn every_step_runs_and_one_failure_fails_the_run() {
        let (outcome, summary) = run(&[FAILS, MISSING, PASSES], &[]);
        assert_eq!(outcome, Outcome::Failed);
        assert_eq!(
            summary,
            [
                "FAIL  fails: false",
                "FAIL  missing: no-such-program",
                "ok    passes: true"
            ]
        );
    }

    #[test]
    fn a_skipped_step_does_not_run() {
        let (outcome, summary) = run(&[FAILS, PASSES], &["fails"]);
        assert_eq!(outcome, Outcome::Passed);
        assert_eq!(summary, ["skip  fails: false", "ok    passes: true"]);
    }

    /// The workflow runs each step's command as written, so passing here means passing there.
    #[test]
    fn the_workflow_runs_every_step() {
        let workflow = include_str!("../../../.github/workflows/ci.yml");
        let runs: Vec<&str> = workflow
            .lines()
            .filter_map(|line| line.trim().trim_start_matches("- ").strip_prefix("run: "))
            .collect();
        for step in &STEPS {
            if step.name == "deny" {
                // CI runs the same command through cargo-deny's own action.
                assert!(workflow.contains("uses: EmbarkStudios/cargo-deny-action@"));
                assert!(workflow.contains("command: check\n"));
            } else {
                assert!(
                    runs.contains(&step.to_string().as_str()),
                    "ci.yml does not run `{step}`"
                );
            }
        }
    }
}
