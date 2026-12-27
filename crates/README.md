# crates/

Your workspace members live here. The template ships two tooling crates:

- **`xtask`** — workspace automation, run as `cargo xtask <command>`. `cargo xtask ci` runs
  every check a change must pass. `cargo xtask conventions` checks the rules Clippy cannot
  ([`docs/type-design.md`](../docs/type-design.md), [`docs/api-design.md`](../docs/api-design.md),
  [`docs/cli.md`](../docs/cli.md)) and the workspace configuration.
  Keep it; it checks every crate you add.
- **`deps-lock`** — a code-free anchor crate that pins every `[workspace.dependencies]` entry
  into `Cargo.lock` so Dependabot and `cargo update` keep the menu current before real crates exist (see
  [`deps-lock/src/lib.rs`](deps-lock/src/lib.rs)). It compiles nothing.

Add your own crates alongside them.

The root `Cargo.toml` picks up every crate via `members = ["crates/*"]`.

## Recommended decomposition

This is guidance, not a requirement — split as the project needs:

| Crate | Responsibility | Key deps (from the workspace menu) |
|---|---|---|
| `<name>-common` | Shared domain types, error type (`thiserror`), config | `serde`, `thiserror`, `uuid`, `jiff` |
| `<name>-server` | axum server, embedded UI (rust-embed + fluent + Tailwind), and persistence: pool + backend selection, sea-query store, migrations, DSQL auth | `axum`, `rust-embed`, `askama`, `i18n-embed`, `tokio`, `anyhow`, `tracing`, `sqlx`, `sea-query`, `sea-query-sqlx`, `aws-sdk-dsql`, `aws-lc-rs` |
| `<name>-cli` | optional clap binary; shares `-common` | `clap`, `anyhow`, `rustls`, `aws-lc-rs` |

See `docs/architecture.md` for how the layers fit together, and the other `docs/` files for
each layer's patterns. Keep the data layer in a `db` module inside `-server` so the
SQLite-vs-DSQL split stays out of request handlers.

## Adding a crate

```bash
cargo new --lib crates/<name>-common    # or --bin for a binary
```

Then make it inherit the workspace baseline. A minimal member `Cargo.toml`:

```toml
[package]
name         = "<name>-common"
version.workspace      = true
edition.workspace      = true
rust-version.workspace = true
license.workspace      = true
repository.workspace   = true
publish.workspace      = true

[lints]
workspace = true

[dependencies]
serde     = { workspace = true, features = ["derive"] }
thiserror = { workspace = true }
```

Notes:

- Always include `[lints] workspace = true` so the strict lint baseline applies.
- Pull dependencies from the workspace menu with `{ workspace = true, features = [...] }`.
  If a crate you need isn't in `[workspace.dependencies]` yet, add it there (pinned, current
  version) rather than inline in the member, and add its crate name to
  `absolute-paths-allowed-crates` in `.clippy.toml` so `clippy::absolute_paths` only reports
  paths into your own crates.
- Don't add a `[lints.clippy]` table to a member: Cargo replaces the inherited workspace
  table rather than merging it, so the crate loses every baseline lint. Relax a lint with
  `#[expect(clippy::..., reason = "...")]` instead.
- Run tests with [cargo-nextest](https://nexte.st/) (`make test`). It runs every test in its own
  process, in parallel across test binaries. It does not run doc tests; `make doc-test` does.
- `cargo xtask conventions` checks the notes above. A dependency on a sibling crate may be a
  plain `{ path = "../<name>-common" }`.
- `xtask` builds PostgreSQL's parser from C (`pg_query`), so the first `cargo xtask` takes about half
  a minute longer. No other crate depends on it.
- For binaries that open TLS connections, install the aws-lc-rs provider once at startup —
  see `docs/crypto.md`.
