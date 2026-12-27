# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

It also drives the `rust-agents` Claude Code plugin (conventions live in `.claude/rules/`).

## What this is

An opinionated **template repository** for Rust services. It ships configuration, lints,
CI, supply-chain policy, and documented patterns, plus two tooling crates:
`crates/deps-lock`, a code-free anchor that puts the `[workspace.dependencies]` menu into
`Cargo.lock` so Dependabot and `cargo update` can keep the pins current before you add real
crates, and `crates/xtask`, the automation behind `cargo xtask`.
The chosen stack:

- **Workspace** of crates under `crates/` (edition 2024, resolver 3, MSRV 1.100.1)
- **SQLite** for local dev and in-memory tests; **Amazon Aurora DSQL** (Postgres-compatible)
  in production
- **sea-query** as the query-building translation layer between the two backends, over **sqlx**
- **aws-lc-rs** as the single crypto/TLS provider (never OpenSSL or `ring`)
- **axum** + **rust-embed** + **fluent** (via `i18n-embed`) + **Tailwind CSS** for the
  embedded server UI

## Repository layout

```
Cargo.toml            # virtual workspace: deps menu + strict lints + profiles
.clippy.toml          # clippy tuning (levels live in Cargo.toml)
.rustfmt.toml         # stable-only formatting
deny.toml             # advisories, license allow-list, OpenSSL/ring bans
rust-toolchain.toml   # pinned 1.100.1 + rustfmt + clippy
Makefile              # build / fmt / lint / conventions / test / deny / ci / css / run
crates/               # deps-lock + xtask tooling crates + YOUR crates — see crates/README.md
docs/                 # the stack patterns, with code
.claude/rules/        # branching, commits, continuous-improvement conventions
```

## Conventions

- **Lints are strict and inherited.** Every crate uses `[lints] workspace = true`. The
  baseline denies panics (`unwrap`/`expect`/`panic`/`todo`), panic-prone indexing/slicing,
  lossy casts, and `arithmetic_side_effects`, and warns on all of clippy `pedantic`. In
  tests, opt out narrowly: `#[expect(clippy::unwrap_used, reason = "...")]`; `#[allow]` is
  denied, so every opt-out is an `#[expect]` with a reason.
- **Import, don't spell paths.** `clippy::absolute_paths` denies any `crate::` or own-crate
  path longer than two segments outside a `use`: import the type, or import a function's
  parent module and call `module::function`. External crates are exempt through
  `absolute-paths-allowed-crates` in `.clippy.toml`; a new workspace dependency goes on
  that list.
- **Dependencies are pinned** to exact versions in `[workspace.dependencies]` with
  `default-features = false`. Crates opt into features explicitly. When adding a dependency,
  look up the current version and add it there, not in the member crate (and mirror it
  into `crates/deps-lock` and `.clippy.toml`'s `absolute-paths-allowed-crates`).
  `cargo xtask conventions` checks all of this.
- **Errors:** `thiserror` for library crates, `anyhow` for binaries.
- **Logging:** `tracing` (`error!`/`warn!`/`info!`/`debug!`), never `println!`.
- **Date/time:** `jiff`, not `chrono` or `time`.
- **Database IDs:** UUID v7, client-generated (`uuid::Uuid::now_v7()`) — never v4.
- **Types:** newtypes over primitives, enums over `bool` parameters and for state machines,
  methods over free functions, named constants over magic numbers, `let...else` for early
  returns. The rules are in `docs/type-design.md`; Clippy and `cargo xtask conventions`
  check them. Fix a finding in the change that introduces it.
- **APIs and command lines:** the Rust API Guidelines and Rain's CLI recommendations, as
  `docs/api-design.md` and `docs/cli.md` apply them. Exported items are documented and have
  `Debug`.
- **Commits:** Conventional Commits (`.claude/rules/commits-and-issues.md`). No AI/co-author
  trailers. Never push to `main` — branch and PR.

## Project rules

Enforceable invariants the compiler can't catch — read before implementing or reviewing a
data-layer, crypto, or dependency change:

- **`.claude/rules/code-standards.md`** — crypto (aws-lc-rs only), DSQL/data-layer schema
  rules, and workspace hygiene, as review-gate checklists linking to `docs/`.
- **`.claude/rules/specs-are-source-of-truth.md`** — claims about what an RFC, protocol,
  or AWS service (DSQL limits, concurrency) requires are quoted from a document fetched this
  session, never stated from memory.
- **`.claude/rules/development-discipline.md`** — how agents carry out design,
  implementation, diagnostics, and agent-team hand-offs (the *how*, complementing
  `code-standards.md`'s *what*).
- `.claude/rules/branching.md`, `.claude/rules/commits-and-issues.md`,
  `.claude/rules/continuous-improvement.md` — branch/commit/CI conventions for the
  `rust-agents` flow.

## Common commands

```bash
make build        # cargo build --release
make fmt          # cargo fmt --all
make lint         # cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
make doc          # cargo doc, which checks documentation links
make conventions  # cargo xtask conventions (type, API and CLI rules, workspace configuration)
make test         # cargo nextest run --locked --workspace --all-features
make doc-test     # doc tests, which nextest does not run
make ci           # cargo xtask ci: every check before a PR, as CI runs them
make deny         # cargo deny check
make crypto-gates # fail if ring or openssl-sys is in the dependency tree
make css-build    # build + minify Tailwind for the server crate
make help         # list targets
```

Run a specific test (once at least one crate exists):

```bash
cargo nextest run -p <crate> <test_name>    # one test (name filter) in one crate
cargo nextest run -p <crate>                # all tests in one crate
cargo nextest run --workspace <test_name>   # name filter across the workspace
```

> `crates/deps-lock` is a code-free anchor (see `crates/deps-lock/src/lib.rs`) and `xtask` has
> few dependencies, so most cargo commands stay quick until you add real crates.
> Coverage and mutation testing are local-only: `make test-coverage`, `make test-mutants`.

## Where to read more

The data-layer, DSQL, migration, query, UI, and crypto patterns each have a doc under
`docs/` (see the table in `README.md`). Read the relevant one before implementing that layer
— the DSQL constraints in particular (`docs/dsql.md`) change how schema and migrations must
be written versus vanilla Postgres.
