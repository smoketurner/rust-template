# Contributing

## Development setup

Prerequisites:

- **Rust** — pinned in `rust-toolchain.toml`; install via [rustup](https://rustup.rs/)
- **cmake** + **clang** — build dependencies of `aws-lc-rs`; `xtask` needs clang for
  `pg_query`, PostgreSQL's parser
- **cargo-nextest** — `cargo install --locked cargo-nextest`, for `make test` and `make ci`
- **cargo-deny** — `cargo install --locked cargo-deny`, for `make deny` and `make ci`
- **Tailwind CSS CLI** — v4.3.5 standalone CLI, for UI work (`make css-build`)

Common commands (`make help` lists all):

```bash
make build   # cargo build --release
make fmt     # cargo fmt --all
make lint    # clippy with -D warnings
make doc     # API docs, which checks their links
make conventions  # type, API and CLI rules (docs/type-design.md, api-design.md, cli.md)
make test    # cargo nextest run --workspace --all-features
make doc-test  # doc tests, which nextest does not run
make deny    # cargo deny check
make ci      # every check above, as CI runs them
```

## Before opening a PR

Run the gate:

```bash
cargo xtask ci     # fmt, conventions, crypto-gates, deny, clippy, doc, test and doc-test; --skip <step> leaves one out
```

Then check your change against the review gates in
[`.claude/rules/code-standards.md`](.claude/rules/code-standards.md) — crypto (aws-lc-rs
only), the DSQL/data-layer rules, type design, API and command-line design, and
workspace hygiene.

## Commit messages

[Conventional Commits 1.0.0](https://www.conventionalcommits.org/en/v1.0.0/). See
[`.claude/rules/commits-and-issues.md`](.claude/rules/commits-and-issues.md) for the allowed
types and issue protocol.

## Branching

See [`.claude/rules/branching.md`](.claude/rules/branching.md). Never push to `main` — open a
PR from a feature branch.

## License

By contributing, you agree your contributions are dual-licensed under
[Apache-2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT).
