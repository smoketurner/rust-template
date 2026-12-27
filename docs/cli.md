# Command lines

Rules for a binary with a command line, from
[Rain's Rust CLI recommendations](https://rust-cli-recommendations.sunshowers.io/index.html). Its
"must" and "should" are the author's: "must" means that an application that does otherwise "is
incorrect and has a bug", and "should" that "there are valid reasons not to". Its examples use
clap 3; those here use clap 4, the version in the workspace menu.

## Rules `cargo xtask conventions` checks

Last checked against these pages on **2026-12-26**.

| Rule | Rejects | Page | What the page says |
|---|---|---|---|
| `cli-enum` | `#[derive(Parser)]` on an enum | [arguments](https://rust-cli-recommendations.sunshowers.io/handling-arguments.html) | "`App` is a struct, one level above the command enum." An enum has no place for global options |
| `cli-case` | A command's `name`, an argument's `long` or a `rename_all` that is not kebab case. An `alias` is allowed, so that a renamed argument keeps its old name | [parser](https://rust-cli-recommendations.sunshowers.io/cli-parser.html#command-and-argument-case) | "all commands and arguments, except for short arguments, must be in kebab case" |

clap's derive makes names kebab case by default, so most code sets none.

## Layout

A struct at the top, the commands in an enum below it, and shared options in structs that are
flattened in:

```rust
use clap::{ArgAction, Args, Parser, Subcommand, ValueEnum};

/// Manages notes.
#[derive(Debug, Parser)]
#[command(version)]
struct Cli {
    #[command(flatten)]
    global: GlobalArgs,

    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Args)]
struct GlobalArgs {
    /// When to color the output
    #[arg(long, value_enum, global = true, default_value_t = Color::Auto)]
    color: Color,

    /// Say more; repeat for more still
    #[arg(short, long, global = true, action = ArgAction::Count)]
    verbose: u8,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum Color {
    Always,
    Auto,
    Never,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Show one note
    Show(ShowArgs),
}

#[derive(Debug, Args)]
struct ShowArgs {
    /// The note's title
    title: String,
}
```

- Use clap with its derive macros. Do not write a parser by hand.
- `global = true` lets an option come before or after the command.
- Test the definition with `Cli::command().debug_assert()`, as `crates/xtask/src/main.rs` does.
- For more than a small tool, keep `main` thin, as the
  [guide's layout](https://rust-cli-recommendations.sunshowers.io/organizing-binary.html) does:
  `src/command.rs` has the parser and an `exec` method, `src/lib.rs` exports only that type, and
  `src/bin/<name>.rs` calls it. The `lib.rs` is there for rustdoc and for privacy; it is not a
  public API, so the export is hidden:

  ```rust
  // src/lib.rs
  //! What the application does, its options and its configuration.

  mod command;

  #[doc(hidden)]
  pub use command::Cli;

  // src/bin/my-app.rs
  //! The `my-app` binary.

  use clap::Parser as _;
  use my_app::Cli;

  fn main() -> anyhow::Result<()> {
      Cli::parse().exec()
  }
  ```

  In this layout `Cli` is `pub`. The guide says that `src/main.rs` "works just as well".
- Keep logic that others need in a library crate of its own (`<name>-common`), not in a `lib.rs` of
  the binary's package. Then its users do not build clap.

## Rules for review

No tool checks these.

**Configuration**

- Settings apply in this order, highest first: arguments, environment, the repository's file, the
  user's file, the system's file, defaults.
- An environment variable has a flag too, and the flag wins. clap's `env` attribute does both; it
  needs clap's `env` feature.
- An environment variable's name starts with the application's: `MYAPP_LIMIT`. The guide says
  "must". This template departs from it for names that other tools share and that operators expect
  to set once: `DATABASE_URL`, `BIND_ADDR`, `AWS_*` and `RUST_LOG`.
- Configuration files are TOML. A repository's is `.config/<name>.toml`, and
  `.config/<name>.local.toml` overrides it. A user's follows the XDG specification on Linux.
- Start with clap alone, for flags and the environment. For one file, add `toml` and `serde`, which
  are in the workspace menu. Add the [`config`](https://docs.rs/config) crate only to merge several
  layers of files, with `default-features = false` and its `toml` feature. Then a layered setting is
  an `Option` in clap with no `default_value`, which would override the files; the default goes in
  `config`. Names without the application's prefix, such as `DATABASE_URL`, stay in clap.

**Color**

- An application that colors its output has a global `--color` with `always`, `auto` and `never`,
  and `auto` is the default.
- With `auto`, a stream that is a pipe gets no color. Check stdout and stderr separately.
- The default colors are the 12 that a terminal's theme sets: red, green, yellow, blue, magenta,
  cyan and their bright versions. Nothing blinks.
- A library returns a value that implements `Display`; it does not print.

**Output for programs**

- Structured output is behind a flag, such as `--output-format json`, goes to stdout and has no
  color. Messages for people go to stderr.
- A list of file names has a `-0` flag that separates them with NUL.
- The format is stable: new keys may be added, and any other change is behind a flag.

**Versioning**

- The command line is the binary's public API. A change that breaks a caller's script is a major
  version.
- A renamed command or argument keeps its old name as an `alias`.
- A file format that the application writes has a version, and an older build that reads a newer
  one fails with an error that says so.
