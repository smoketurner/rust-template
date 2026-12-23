# Amazon Aurora DSQL constraints

Aurora DSQL speaks the PostgreSQL 16 wire protocol but is a distributed, serverless engine
with **optimistic concurrency control** and a restricted SQL surface. Schema and migrations
must be written for DSQL, not vanilla Postgres. This is the reference; `migrations.md` and
`database.md` show the code.

> Quotas and the supported-SQL list change. Last verified against the
> [Aurora DSQL release notes](https://docs.aws.amazon.com/aurora-dsql/latest/userguide/release-notes.html) on **2026-12-23**. Check the release notes for anything
> newer before relying on a specific limit or "unsupported" entry.

## What to avoid

Most of these are unsupported. Triggers and PL/pgSQL work, but this template does not use them.

| Feature | Status | What to do instead |
|---|---|---|
| Triggers (since 2026-12-17) | ✓, not used here | Keep logic in the app — see [Logic stays in the app](#logic-stays-in-the-app) |
| PL/pgSQL functions, procedures, `DO` (since 2026-11-19) | ✓, not used here | Same. `EXCEPTION` blocks and explicit cursors are rejected |
| Event triggers, `TRUNCATE` triggers | ✗ | — |
| Materialized views | ✗ | Regular views (✓, ≤ ~5,000) or app-side caching |
| Extensions (`CREATE EXTENSION`) | ✗ | No `uuid-ossp`; generate UUID v7 in app (`Uuid::now_v7()`) |
| Temporary tables | ✗ | CTEs / subqueries |
| `TRUNCATE` | ✗ | `DELETE FROM ...` |
| `money`, `enum`, range/geometric/custom types, hstore | ✗ | `numeric(19,4)`, `varchar` + inline `CHECK`, explicit columns, `jsonb` |
| Arrays as column types | ~ runtime only | Store as `jsonb`; expand with `jsonb_array_elements_text` |
| Table partitioning (`PARTITION BY`) | ✗ | Flat table — DSQL distributes via PK-ordered storage |
| Table inheritance (`INHERITS`) | ✗ | Merge inherited columns into each child table |
| Per-column `COLLATE` | ✗ | Database-wide C collation; `lower(col)` for case-insensitive |
| `UNLOGGED` tables | ✗ | All tables are durable; drop the keyword (cache in Redis/ElastiCache) |
| Storage params (`WITH (fillfactor …)`, autovacuum) | ✗ | DSQL manages storage; remove them — no `VACUUM` |

Supported and commonly used: `uuid`, `text`/`varchar`, integer/`numeric`/float types,
`boolean`, `bytea`, date/time/`timestamptz` (UTC), `json`/`jsonb` (≤ 1 MiB compressed),
`inet`/`cidr`/`macaddr` (since 2026-11-18), views, `SAVEPOINT` (since 2026-12-16),
`CREATE DOMAIN`, `GENERATED ALWAYS AS (expr) STORED` columns, partial and expression indexes,
`SELECT … FOR UPDATE` / `FOR KEY SHARE`, `CREATE STATISTICS`, and `FOREIGN KEY` constraints
(since August 2026, but not recommended here — see
[Referential integrity in code](#referential-integrity-in-code)).

Sources: [supported SQL features](https://docs.aws.amazon.com/aurora-dsql/latest/userguide/working-with-postgresql-compatibility-supported-sql-features.html),
[supported data types](https://docs.aws.amazon.com/aurora-dsql/latest/userguide/working-with-postgresql-compatibility-supported-data-types.html),
[migration guide](https://docs.aws.amazon.com/aurora-dsql/latest/userguide/working-with-postgresql-compatibility-migration-guide.html),
[PL/pgSQL](https://docs.aws.amazon.com/aurora-dsql/latest/userguide/working-with-plpgsql.html),
[triggers](https://docs.aws.amazon.com/aurora-dsql/latest/userguide/working-with-triggers.html).

### Logic stays in the app

SQLite has no PL/pgSQL, so a rule written as a DSQL trigger or procedure would need a second
version for local development and tests, and the two could drift. Write it once, in Rust. The rows a
trigger changes would also be easy to miss when chunking writes under the
[transaction limits](#transaction-limits-verify-current-values).

A project that drops SQLite can choose otherwise. AWS's `CREATE FUNCTION` page still says that only
`LANGUAGE sql` is supported; the newer PL/pgSQL page and the release notes say otherwise.

## Type and column rules

- **Declare `NUMERIC` precision and scale explicitly** (`numeric(20,10)`; up to precision
  1000). An unsized `numeric` silently becomes `numeric(18,6)` on DSQL, so values with more
  than six decimal places are rounded on write, unlike Postgres.
- **C collation, database-wide.** Per-column `COLLATE` is rejected, and `ORDER BY` on text
  sorts by raw byte value (uppercase before lowercase, non-ASCII after `z`). Use `lower(col)`
  for case-insensitive ordering and comparison.
- **No array columns.** Store collections as `jsonb` and expand with
  `jsonb_array_elements_text(col)` at query time.
- **`enum` → `varchar` + inline `CHECK`.** To change the allowed values later, add the new
  constraint with `ALTER TABLE … ADD CONSTRAINT … CHECK (…) NOT VALID`, validate existing rows
  with `ALTER TABLE ASYNC … VALIDATE CONSTRAINT` (an async job, like `CREATE INDEX ASYNC`),
  then `DROP CONSTRAINT` the old one — three migrations. `ALTER COLUMN … TYPE` is still
  unsupported.
- **Composite types** become a `jsonb` column (flexible) or separate columns (indexable).
- **At most 1,000 schemas and 1,000 tables per database** (the schema limit was 10 until
  2026-12-16).

## Primary keys: UUID v7, client-generated

Use **UUID v7** for every table id: generate it in the application with
`uuid::Uuid::now_v7()` and insert it explicitly (no server-side default). It works
identically on SQLite (`TEXT`) and DSQL (`uuid`), lets you know the id before the insert
(useful for idempotent retries), and is time-ordered so ids sort by creation.

Do **not** use `gen_random_uuid()` (that is UUID v4) or `SERIAL`/sequences.

**The cost of v7:** its keys always increase, so new rows go to one partition. AWS's guidance is
"Monotonically increasing primary keys direct all new inserts to a single partition. Aurora DSQL
handles this pattern at high write rates, but well-distributed keys still perform better overall."
A storage upgrade on 2026-11-19 raised write throughput most for such tables, and its release note
names UUIDv7. This template accepts the cost for ids that sort by creation. For a table whose insert
rate is the bottleneck, benchmark a random key (v4) and record the exception.

Source: [primary keys](https://docs.aws.amazon.com/aurora-dsql/latest/userguide/working-with-primary-keys.html).

Sequences and `GENERATED ... AS IDENTITY` exist but require an explicit cache of either `1`
or `≥ 65536` ([sequences](https://docs.aws.amazon.com/aurora-dsql/latest/userguide/sequences-identity-columns.html)).
Reach for them only when you genuinely need monotonic ids.

## DDL rules

- **One DDL statement per transaction**, and **DDL cannot be mixed with DML** in the same
  transaction. Each migration file therefore holds exactly one DDL statement (or a set of
  DML statements in one transaction), never both.
- Schema changes bump a distributed catalog version. Sessions holding a stale version get
  **`40001` / `OC001`** ("schema updated by another transaction") and must retry.
- `ALTER TABLE` supports `ADD`/`DROP`/`RENAME COLUMN`, `RENAME`, `SET SCHEMA`, `SET`/`DROP
  DEFAULT`, `DROP NOT NULL`, identity changes, `ADD … UNIQUE USING INDEX`,
  `ADD CONSTRAINT … NOT VALID` (`CHECK` or `FOREIGN KEY`;
  an added constraint must be `NOT VALID`), `ALTER TABLE ASYNC … VALIDATE CONSTRAINT`, and
  `DROP CONSTRAINT`. You **cannot change a column's type or the primary key** after creation —
  design them up front.

Source: [DDL and distributed transactions](https://docs.aws.amazon.com/aurora-dsql/latest/userguide/working-with-ddl.html).

## Indexes are asynchronous

- **Always write `CREATE [UNIQUE] INDEX ASYNC`**, even on an empty table. AWS's own pages
  disagree on the plain form: the `CREATE INDEX` reference says index creation "is always
  asynchronous, so you must specify the `ASYNC` keyword", while the troubleshooting page
  only requires `ASYNC` "to create an index on a table with existing rows". `ASYNC` is valid
  either way, so use it everywhere.
- `CREATE INDEX ASYNC` returns a `job_id` immediately and builds without locking. Wait for it
  before depending on the index: `SELECT * FROM sys.wait_for_job('<job_id>');`
- It is still a DDL statement, so it needs a migration of its own.
- A failed build leaves the index `INVALID`, and a failed unique index still rejects duplicate
  writes. Drop it and create it again.

**Limits:** at most **24 indexes per table**, **8 columns per index**, and a **1 KiB**
key-size cap. Near the limit, prefer composite and `INCLUDE` indexes over many single-column
ones.

**Converting Postgres index types.** Most rewrite mechanically (`USING gin/gist/brin/hash` →
btree, `CONCURRENTLY` → `ASYNC`; `INCLUDE`, sort order, partial `WHERE …` predicates, and
expression keys such as `lower(email)` carry over unchanged). Index expressions and partial
predicates may use only immutable functions and operators, and the planner uses a partial
index only when it can prove the query's `WHERE` implies the index predicate. SQLite supports
both forms, so the two migration sets stay aligned. The case that still needs a schema change:

- **GIN/GiST** — extract the key to a `STORED` generated column + btree, normalize arrays to a
  join table, or move full-text/fuzzy search to OpenSearch.

**Readiness:** an `ASYNC` index is unusable until it reports ready. Check with
`SELECT indexrelid::regclass, indisvalid FROM pg_index WHERE NOT indisvalid;` and don't depend
on it until `indisvalid = true`.

**Partial indexes** (`WHERE predicate`, supported since 2026-09-15) index only the rows the
predicate keeps, so they are smaller and cheaper to maintain when queries target a
well-defined subset, such as active rows rather than archived ones. The predicate may
reference any column, not only the indexed ones. A partial `UNIQUE` index enforces
uniqueness only within that subset, for example one live row per email while soft-deleted
rows keep their old value:

```sql
CREATE UNIQUE INDEX ASYNC uq_users_email_live ON users (email) WHERE deleted_at IS NULL;
```

Queries must repeat the predicate (`… WHERE deleted_at IS NULL AND email = $1`) for the
planner to pick the index; an index the planner can't prove applicable is simply skipped.

Sources: [asynchronous indexes](https://docs.aws.amazon.com/aurora-dsql/latest/userguide/working-with-create-index-async.html),
[`CREATE INDEX`](https://docs.aws.amazon.com/aurora-dsql/latest/userguide/create-index-syntax-support.html),
[partial indexes announcement](https://aws.amazon.com/about-aws/whats-new/2026/10/aurora-dsql-partial-indexes/).

## Optimistic concurrency control

DSQL takes no locks; it detects conflicts at commit and aborts the loser with **SQLSTATE
`40001`**:

- **`OC000`** — data conflict (two transactions wrote the same row).
- **`OC001`** — schema/catalog conflict (stale cached catalog). `GRANT` and `REVOKE` cause it too.

`ROLLBACK TO SAVEPOINT` does not clear a `40001`: roll back and retry the whole transaction.

Every write transaction must be **idempotent and retried** with backoff. A workable envelope:
**up to 5 attempts**, **50 ms** base delay, exponential backoff with jitter —
`delay = min(50ms · 2^attempt + rand(0, 50ms), 5s)` — retrying **only** on `40001` and
surfacing every other error immediately; the 5 s cap keeps the loop well under the 5-minute
transaction limit. The `with_dsql_retry!` macro in `sea-query.md` implements this.

`XX000` with the message "server unavailable" is also temporary, and AWS says to retry the whole
transaction. The macro does not, because a transaction that got the error "might have committed": retry it only
where running the write twice is safe.

Reduce conflicts at the source: keep transactions short, make writes idempotent
(`INSERT … ON CONFLICT (id) DO NOTHING`, or a
conditional `UPDATE … WHERE`), shard hot counters, and chunk bulk writes into **100–500 row**
batches rather than filling the 3,000-row limit.

Sources: [concurrency control](https://docs.aws.amazon.com/aurora-dsql/latest/userguide/working-with-concurrency-control.html),
[savepoints](https://docs.aws.amazon.com/aurora-dsql/latest/userguide/savepoint-syntax-support.html),
[troubleshooting](https://docs.aws.amazon.com/aurora-dsql/latest/userguide/troubleshooting.html).

## Referential integrity in code

DSQL has enforced `FOREIGN KEY` constraints since August 2026, and its migration guide recommends
them. This template recommends checking relationships in code instead, because of the reads. AWS
says: "All data manipulation language (DML) operations on referenced or referencing tables incur
extra reads to guarantee referential integrity." In code, only the writes that can break a
relationship pay for a check.

**Adding a child, or moving it to another parent:** in one transaction, read the parent with
`FOR KEY SHARE`, stop if it is gone, then write the child.

```rust
let parent = Query::select()
    .column(Notes::Id)
    .from(Notes::Table)
    .and_where(Expr::col(Notes::Id).eq(note_id))
    .lock(LockType::KeyShare)
    .to_owned();
```

**Deleting a parent:** delete its children first, in batches under the 3,000-row limit. Then, in one
transaction, delete any children that are left and the parent.

Both need these:

- **One transaction.** The `db_*!` macros in `sea-query.md` run each statement on the pool, so begin
  a transaction for the check and the write. Retry the whole of it on `40001`.
- **`FOR KEY SHARE`, not a plain `SELECT`.** A plain `SELECT` never conflicts, so a parent deleted
  before the commit would leave an orphan. With the clause, whichever transaction commits second
  fails with `40001`, and its retry sees the change. Updates to the parent's non-key columns don't
  conflict. `SqliteQueryBuilder` omits the clause, which is safe because SQLite allows one writer at
  a time.
- **An index on the child's parent column**, to find the children.

Nothing in the database catches a write that skips the check, so keep the writes to a table in its
store, and test that a child of a missing parent is refused.

**If a project does want a foreign key**, benchmark it first, as AWS advises, and declare it as a
constraint only: `NO ACTION` (the default) or `RESTRICT`. `CASCADE`, `SET NULL` and `SET DEFAULT`
change rows that no query in the code names, and AWS warns that those rows count toward the
transaction limit "and can cause unexpected failures". `cargo xtask conventions` rejects all three.

Sources: [foreign keys](https://docs.aws.amazon.com/aurora-dsql/latest/userguide/working-with-foreign-key-constraints.html),
[`CREATE TABLE`](https://docs.aws.amazon.com/aurora-dsql/latest/userguide/create-table-syntax-support.html),
[concurrency control](https://docs.aws.amazon.com/aurora-dsql/latest/userguide/working-with-concurrency-control.html).

## Transaction limits (verify current values)

A single transaction is bounded — roughly **3,000 rows modified**, **10 MiB of changes**,
and **5 minutes** — and a connection is dropped after about **60 minutes**. Bulk writes must
be chunked, and the pool's `max_lifetime` is set below the connection cap (see
`database.md`).

Source: [quotas and limits](https://docs.aws.amazon.com/aurora-dsql/latest/userguide/CHAP_quotas.html).

## Connection & auth

- PostgreSQL **16** wire protocol (18 is in preview, on ephemeral clusters only),
  port **5432**, default database **`postgres`**, **TLS
  required** (rustls + aws-lc-rs).
- No password: connect with a short-lived **IAM auth token** (default ~15-minute validity)
  generated locally via SigV4 — no network round-trip. Admin vs non-admin roles use
  different token methods.

Sources: [accessing Aurora DSQL](https://docs.aws.amazon.com/aurora-dsql/latest/userguide/accessing.html),
[authentication tokens](https://docs.aws.amazon.com/aurora-dsql/latest/userguide/SECTION_authentication-token.html).

## Upstream reference

AWS publishes a DSQL skill (the `/dsql` Claude skill, Apache-2.0) that encodes much of the
above and adds a `dsql_lint` tool for live SQL-compatibility checks; install it with
`npx skills add awslabs/mcp --skill dsql --agent claude-code`. The rules here are harvested
from it but adapted to this stack, and they diverge in two places: this template uses **UUID
v7, not `SERIAL`/`IDENTITY`**, and does **not** require a `tenant_id` column (the skill assumes
multi-tenancy). Where they differ, this doc and `code-standards.md` win.

## Design checklist

- [ ] UUID v7 primary keys, client-generated; no `gen_random_uuid()` (v4) or `SERIAL`
- [ ] Relationships checked in code: `FOR KEY SHARE` on the parent, in the child write's transaction;
      children deleted before the parent. No foreign keys by default, and never one that cascades
- [ ] No triggers or PL/pgSQL
- [ ] One DDL statement per migration file; never DDL + DML together
- [ ] Every index via `CREATE INDEX ASYNC` + `sys.wait_for_job`, even on an empty table
- [ ] ≤ 24 indexes/table, ≤ 8 columns/index, ≤ 1 KiB key; GIN/GiST indexes converted to btree
- [ ] All writes idempotent and wrapped in OCC retry
- [ ] Bulk writes chunked under the per-transaction row/byte limits
- [ ] Pool `max_lifetime` below the 60-minute connection cap; token refresh before expiry
- [ ] `numeric(p,s)`/`varchar`+`CHECK`/`jsonb` instead of `money`/`enum`/custom types; every
      `numeric` declares precision and scale
- [ ] `enum` as `varchar` + inline `CHECK`; changes go through `NOT VALID` + async
      `VALIDATE CONSTRAINT`
