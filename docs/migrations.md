# Migrations

Two backends, two migration directories, two runners. SQLite uses sqlx's standard
transactional migrator; DSQL needs a custom runner because it rejects DDL inside multi-
statement transactions and builds indexes asynchronously (see `dsql.md`).

> The DSQL rules here were last verified against the
> [Aurora DSQL release notes](https://docs.aws.amazon.com/aurora-dsql/latest/userguide/release-notes.html) on **2026-12-23**. Check the release notes for anything
> newer before relying on them.

```
crates/<name>-server/
  migrations/
    sqlite/
      0001_create_notes.sql
    postgres/        # Aurora DSQL-compatible
      0001_create_notes.sql
      0002_idx_notes_created_at.sql
```

## Authoring rules (postgres/ dir)

`cargo xtask conventions` checks every `crates/*/migrations/postgres/*.sql` for what DSQL does not
have or does differently, and prints the AWS page behind each failure. `dsql.md` lists the
[rules](dsql.md#what-the-check-rejects). In `migrations/sqlite/` it checks only that no foreign key
cascades. A shipped migration is never edited, so an old one that breaks a rule gets a line in
`conventions-exceptions.tsv` (`type-design.md`, Exceptions).

- **One DDL statement per file.** Never mix DDL and DML in one file. Several DML statements may share
  one.
- **`ALTER TABLE` is limited.** A column is added with only a name and a type, and its type cannot
  change later. `dsql.md` lists what to do instead.
- **Never edit a shipped migration.** Change the schema by adding a new numbered file in
  both directories. On SQLite, sqlx's migrator checksums each applied file and refuses a
  database whose recorded checksum no longer matches. The DSQL runner below records only
  the version, so an edited file is silently skipped on every database that already ran it
  and those schemas drift from new ones.
- **Write migration SQL literally.** Don't generate it from the sea-query `Iden` enums
  (`sea-query.md`): they describe the schema as it is now, so a generated migration would
  change meaning as the schema evolves.
- **UUID v7 primary keys** (client-supplied, `uuid::Uuid::now_v7()`), no `SERIAL`.
- **No foreign keys by default.** Check relationships in code (see `dsql.md`), and index the child's
  parent column. A project that does want one never uses `CASCADE`, `SET NULL` or `SET DEFAULT`, and
  declares it in both directories.
- **No triggers or PL/pgSQL.** DSQL has them since late 2026, but SQLite has no PL/pgSQL (see
  `dsql.md`).
- **Indexes in their own file**, always `CREATE [UNIQUE] INDEX ASYNC`, even on an empty
  table (see `dsql.md`). Limits: ≤ 24 indexes/table, ≤ 8 columns/index, ≤ 1 KiB key. Convert
  Postgres index types — `CONCURRENTLY` → `ASYNC`, `USING gin/gist/brin` → btree. Partial
  (`WHERE …`) and expression (`lower(email)`) indexes carry over as written; the SQLite copy
  drops `ASYNC` and keeps the same predicate.
- **Changing a `CHECK` takes three migrations:** `ADD CONSTRAINT … NOT VALID`, then
  `ALTER TABLE ASYNC … VALIDATE CONSTRAINT` (an async job), then `DROP CONSTRAINT` on the old
  one. A column's type can't be changed (see `dsql.md`).
- Keep the SQLite copy semantically equivalent; differences (e.g. `TEXT` vs `uuid`) are fine
  as long as the columns line up.

```sql
-- postgres/0001_create_notes.sql  (one DDL statement, client-supplied UUID v7 PK)
CREATE TABLE notes (
    id         UUID PRIMARY KEY,
    title      VARCHAR(200) NOT NULL,
    body       TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
```

```sql
-- postgres/0002_idx_notes_created_at.sql  (async; not wrapped in a transaction)
CREATE INDEX ASYNC idx_notes_created_at ON notes (created_at);
```

```sql
-- sqlite/0001_create_notes.sql
CREATE TABLE notes (
    id         TEXT PRIMARY KEY,
    title      TEXT NOT NULL,
    body       TEXT NOT NULL,
    created_at TEXT NOT NULL
);
```

## Running them

```rust
// In the `impl Pool` of `database.md`: one `impl` per type in a module (`type-design.md`).
impl Pool {
    pub async fn migrate(&self) -> anyhow::Result<()> {
        match self {
            Self::Sqlite(p) => {
                sqlx::migrate!("./migrations/sqlite").run(p).await?;
            }
            Self::Postgres(p) => run_dsql_migrations(p).await?,
        }
        Ok(())
    }
}
```

SQLite gets the built-in transactional migrator for free.

## DSQL runner

The custom runner applies each pending migration **outside a transaction**, then records it
in `_sqlx_migrations`. Because a retry can re-run a DDL that already partially applied, it
tolerates "already exists" errors and moves on.

```rust
use sqlx::{migrate::Migrator, PgPool, Row};

static MIGRATOR: Migrator = sqlx::migrate!("./migrations/postgres");

async fn run_dsql_migrations(pool: &PgPool) -> anyhow::Result<()> {
    ensure_migrations_table(pool).await?;
    let applied = applied_versions(pool).await?;

    for migration in MIGRATOR.iter() {
        if migration.migration_type.is_down_migration() || applied.contains(&migration.version) {
            continue;
        }

        // One statement per file => safe to send as a single DDL outside a transaction.
        match sqlx::raw_sql(&migration.sql).execute(pool).await {
            Ok(_) => {}
            Err(e) if is_already_exists(&e) => {
                tracing::warn!(version = migration.version, "object already exists — recording as applied");
            }
            Err(e) => return Err(e.into()),
        }

        record_applied(pool, migration.version, &migration.description).await?;
        tracing::info!(version = migration.version, "applied migration");
    }
    Ok(())
}

async fn ensure_migrations_table(pool: &PgPool) -> anyhow::Result<()> {
    sqlx::raw_sql(
        "CREATE TABLE IF NOT EXISTS _sqlx_migrations (
             version BIGINT PRIMARY KEY,
             description TEXT NOT NULL,
             applied_at TIMESTAMPTZ NOT NULL DEFAULT now()
         )",
    )
    .execute(pool)
    .await?;
    Ok(())
}

async fn applied_versions(pool: &PgPool) -> anyhow::Result<Vec<i64>> {
    let rows = sqlx::query("SELECT version FROM _sqlx_migrations").fetch_all(pool).await?;
    Ok(rows.iter().map(|r| r.get::<i64, _>("version")).collect())
}

async fn record_applied(pool: &PgPool, version: i64, description: &str) -> anyhow::Result<()> {
    sqlx::query("INSERT INTO _sqlx_migrations (version, description) VALUES ($1, $2)")
        .bind(version)
        .bind(description)
        .execute(pool)
        .await?;
    Ok(())
}

fn is_already_exists(e: &sqlx::Error) -> bool {
    // Postgres SQLSTATE 42P07 (duplicate_table) / 42710 (duplicate_object).
    matches!(
        e.as_database_error().and_then(|d| d.code()),
        Some(code) if code == "42P07" || code == "42710"
    )
}
```

## Async indexes

`CREATE INDEX ASYNC` returns a `job_id` and builds in the background. If a later migration or
query depends on the index, wait for it:

```sql
SELECT * FROM sys.wait_for_job('<job_id>');
```

For a template-scale schema, creating the index in its own migration and letting it finish
asynchronously is usually enough; add the `wait_for_job` step only when a subsequent step
truly needs the index present.

`ALTER TABLE ASYNC … VALIDATE CONSTRAINT` is also an async job and returns a `job_id`. Wait
for it before the migration that drops the constraint it replaces; if validation finds
violating rows, the job fails and the constraint stays `NOT VALID`.

## Verifying both backends

Run the SQLite migrations in every test via the in-memory pool (`database.md`). Run the
Postgres migrations against a real DSQL cluster (or vanilla Postgres for a wire-compatible
smoke test) in a pre-release check — the two migrators behave differently and only live
runs catch DSQL DDL rejections.
