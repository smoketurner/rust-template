# Code Standards — review gates

Non-negotiable invariants for this stack that the compiler does **not** catch. Read this
before implementing or reviewing a change. Each item links to the doc with the full rationale
and code — this file is the gate, the doc is the detail.

> The `rust-agents` plugin does **not** auto-load this file. Its agents read
> `commits-and-issues.md`, `branching.md`, and `continuous-improvement.md` — each of which
> points here — and the main session reaches it through `CLAUDE.md`. Keep those pointers
> intact so the gates below reach plugin-spawned agents doing data-layer, crypto, or
> dependency work.

## Crypto & TLS → [docs/crypto.md](../../docs/crypto.md)

- [ ] **aws-lc-rs is the only crypto provider.** No `openssl`, `openssl-sys`, `native-tls`,
      or `ring` features on any dependency (`deny.toml` bans them).
- [ ] TLS crates use their rustls **+ aws-lc-rs** features (`rustls` → `aws_lc_rs`,
      `sqlx` → `tls-rustls-aws-lc-rs`, etc.).
- [ ] Binaries install the default provider **once** at the top of `main`
      (`aws_lc_rs::default_provider().install_default()`), before any TLS use.
- [ ] After touching TLS deps: `make crypto-gates` (also run in CI) and `cargo deny check`
      pass.

## Data layer & DSQL → [docs/dsql.md](../../docs/dsql.md), [docs/migrations.md](../../docs/migrations.md)

- [ ] **Relationships are checked in code**, not with foreign keys (a template choice: DSQL's
      constraints add reads to every write on both tables). `SELECT … FOR KEY SHARE` the parent in
      the child write's transaction — a plain `SELECT` doesn't conflict under DSQL's OCC.
- [ ] Children are deleted in code, before the parent. A foreign key, where a project does want
      one, never has `CASCADE`, `SET NULL` or `SET DEFAULT`.
- [ ] Every `numeric` column declares precision and scale (unsized becomes `numeric(18,6)`).
- [ ] **UUID v7 primary keys**, client-generated via `uuid::Uuid::now_v7()` — not v4
      (`gen_random_uuid()`), not `SERIAL`/sequential PKs.
- [ ] **One DDL statement per migration file**; never mix DDL and DML in one transaction.
- [ ] **A shipped migration is never edited.** Schema changes add a new numbered file. On
      SQLite, sqlx refuses a database whose recorded checksum no longer matches; the DSQL
      runner records only versions, so an edit there is silently skipped and schemas drift.
- [ ] Migration SQL is **literal**, never generated from the sea-query `Iden` enums — those
      track the current schema, not its history.
- [ ] Every index uses **`CREATE [UNIQUE] INDEX ASYNC`**, even on an empty table (DSQL's
      `CREATE INDEX` reference requires the `ASYNC` keyword).
- [ ] Every write is **idempotent and wrapped in OCC retry** (`with_dsql_retry!`, SQLSTATE
      `40001`).
- [ ] Bulk writes chunked under the per-transaction row/byte limits; pool `max_lifetime` is
      **below the ~60-min** connection cap.
- [ ] No unsupported features: materialized views, extensions, temp tables, `TRUNCATE`,
      `money`/`enum`/custom types.
- [ ] No triggers or PL/pgSQL (a template choice: DSQL supports them, SQLite has no PL/pgSQL).
- [ ] Queries built with sea-query through the `db_*!` dispatch macros — **no raw SQL in
      handlers**, and both backends covered.

## Type design → [docs/type-design.md](../../docs/type-design.md)

`cargo clippy` and `cargo xtask conventions` check most of these rules. They cannot see the
following, so review for them:

- [ ] No `bool` struct fields that together encode one state; use an enum.
- [ ] No raw ID under a name the check does not match (`owner: Uuid`), or as a `String`.
- [ ] No one-line helper with one caller, unless its name adds meaning.
- [ ] No duplicated code that differs only in a type; use a generic or a trait.
- [ ] A new constant is named for its meaning, not its value, and is not defined twice.
- [ ] A new line in `conventions-exceptions.tsv` has a reason that holds. It is not there to
      get a check to pass.

## API design → [docs/api-design.md](../../docs/api-design.md)

For what a library crate exports. Lints and `cargo xtask conventions` check the rest.

- [ ] A public type has the common traits that make sense for it (`Clone`, `Eq`, `Hash`,
      `Display`, `Default`), and a data structure has Serde's.
- [ ] A type that holds a secret has a hand-written `Debug` that leaves it out.
- [ ] Names keep one word order in the crate (`ParseIdError`, not also `IdParseError`), and `as_`,
      `to_` and `into_` match what the conversion costs.
- [ ] No out-parameters; return a tuple or a struct. A buffer that the caller reuses is allowed.
- [ ] A struct with an invariant has private fields. A trait that others must not implement is
      sealed.
- [ ] A value with many or optional settings has a builder.
- [ ] `Drop` neither fails nor blocks; a `close` method that returns `Result` does that work.
- [ ] A function takes ownership only of what it keeps or uses up, and does not borrow an argument to
      clone it.
- [ ] A function returns what it worked out on the way if the caller would compute it again.
- [ ] A trait meant for `dyn` works as one: a generic method has `where Self: Sized`.
- [ ] An `Option` parameter says what `None` means; otherwise it is an enum.
- [ ] An exported macro reads like the Rust it produces, takes attributes and visibility for its
      items, accepts any type for `$t:ty`, and works inside a function as well as in a module.
- [ ] A documentation example shows why to use the item, not only how to call it.

## Command lines → [docs/cli.md](../../docs/cli.md)

- [ ] `main` is thin, and a binary's `lib.rs` exports only its hidden parser type.
- [ ] Colored output has a global `--color` (`always`, `auto`, `never`), and a pipe gets no color.
- [ ] An environment variable has the application's prefix (shared names such as `DATABASE_URL`,
      `BIND_ADDR`, `AWS_*` and `RUST_LOG` excepted) and a flag, and the flag wins.
- [ ] Output for programs is on stdout without color, and its format only gains keys.
- [ ] A renamed command or argument keeps its old name as an `alias`.

## Workspace hygiene → [docs/architecture.md](../../docs/architecture.md)

- [ ] Every member crate declares `[lints] workspace = true` — no crate escapes the baseline.
      No member adds its own `[lints.clippy]` table: Cargo **replaces** rather than merges
      lint tables, so one local override silently drops every workspace lint. Relax a lint
      with `#[expect(..., reason = "...")]` at the crate root or item instead.
- [ ] Own-crate items are imported with `use`, never spelled as `crate::a::b::Item` inline
      (`clippy::absolute_paths` is denied; external crates are exempted in `.clippy.toml`).
- [ ] Dependencies are pinned `=x.y.z` with `default-features = false` in
      `[workspace.dependencies]`; members opt in with `{ workspace = true, features = [...] }`.
      New deps are added to the workspace menu (current version looked up), never inline,
      and to `absolute-paths-allowed-crates` in `.clippy.toml`.
- [ ] Panics opt out narrowly in tests only: `#[expect(clippy::unwrap_used, reason = "...")]`.
- [ ] `thiserror` for library crates, `anyhow` for binaries; `tracing` for logging, never
      `println!`/`eprintln!`.
- [ ] Date/time uses `jiff`, not `chrono` or `time`, for direct handling.

## Before opening a PR

```bash
cargo xtask ci     # fmt, conventions, crypto-gates, deny, clippy, doc, test and doc-test; --skip <step> leaves one out
```

See
[branching.md](branching.md) for the full pre-PR gate and
[commits-and-issues.md](commits-and-issues.md) for commit format.
