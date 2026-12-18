//! PostgreSQL dump and restore against the `postgres` service in dev/docker-compose.yml: a
//! schema with every kind of object is dumped, restored into fresh databases and compared; the
//! restore's scan, skipping, error handling and cancelling. Skipped unless DBIQUE_IT=1.
//!
//! Writing tests work in database `dbique`, each in its own schema `it_pg_dump_<name>`, dropped
//! first and last. The round trip also creates (and drops) databases `it_pg_dump_*`.

use std::path::PathBuf;

use dbique_lib::db::Session;
use dbique_lib::db::mysql::exec::{Job, Runs};
use dbique_lib::db::postgres::Db;
use dbique_lib::db::postgres::tools::dump::restore::{self, RestoreOptions};
use dbique_lib::db::postgres::tools::dump::{self, DumpContent, DumpOptions};
use dbique_lib::error::AppError;
use dbique_lib::store::{Connection, Kind};

const PASSWORD: &str = "dbique";
const DATABASE: &str = "dbique";

fn enabled() -> bool {
    std::env::var("DBIQUE_IT").is_ok_and(|v| v == "1")
}

fn conn() -> Connection {
    Connection {
        attached: Vec::new(),
        id: String::new(),
        name: "it-pg-dump".into(),
        folder_id: None,
        kind: Kind::Postgres,
        host: "127.0.0.1".into(),
        port: 35432,
        username: Some("postgres".into()),
        database: Some(DATABASE.into()),
        tls: false,
        tls_ca_file: None,
        tls_skip_verify: false,
        srv: false,
        production: false,
        read_only: false,
        auth_database: None,
        file: None,
        ssh: None,
    }
}

struct Ctx {
    session: Session,
    dir: PathBuf,
}

impl Ctx {
    /// Tests run side by side, so each has a directory of its own, named by `name`.
    async fn new(name: &str) -> Option<Self> {
        if !enabled() {
            return None;
        }
        let dir =
            std::env::temp_dir().join(format!("dbique-it-pgdump-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Some(Self {
            session: Session::connect(&conn(), Some(PASSWORD)).await.unwrap(),
            dir,
        })
    }

    fn db(&self) -> &Db {
        self.session.postgres().unwrap()
    }

    fn file(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    /// Runs `sql` (any number of statements) in `database`.
    async fn batch(&self, database: &str, sql: &str) {
        let c = self.db().get(Some(database)).await.unwrap();
        let ran = c.batch_execute(sql).await;
        c.release();
        ran.unwrap_or_else(|e| panic!("{sql}: {e:?}"));
    }

    /// The first column of every row `sql` returns in `database`, as text; `$1` is `arg`.
    async fn column(&self, database: &str, sql: &str, arg: Option<&str>) -> Vec<String> {
        let c = self.db().get(Some(database)).await.unwrap();
        let rows = match arg {
            Some(arg) => c.query(sql, &[&arg]).await,
            None => c.query(sql, &[]).await,
        };
        c.release();
        rows.unwrap_or_else(|e| panic!("{sql}: {e:?}"))
            .iter()
            .map(|row| row.try_get::<_, String>(0).unwrap())
            .collect()
    }

    async fn drop_database(&self, name: &str) {
        self.batch(
            DATABASE,
            &format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"),
        )
        .await;
    }

    async fn done(self, schemas: &[&str], databases: &[&str]) {
        for schema in schemas {
            self.batch(DATABASE, &format!("DROP SCHEMA IF EXISTS {schema} CASCADE"))
                .await;
        }
        for database in databases {
            self.drop_database(database).await;
        }
        let _ = std::fs::remove_dir_all(&self.dir);
        self.session.close().await;
    }
}

fn options(schema: &str) -> DumpOptions {
    DumpOptions {
        schemas: Some(vec![schema.into()]),
        ..DumpOptions::default()
    }
}

/// Every definition of a schema as text, one line each, to compare two databases.
const FINGERPRINT: &str = "
SELECT x FROM (
  SELECT 'col ' || table_name || '.' || column_name || ' ' || data_type || ' '
         || coalesce(udt_schema || '.' || udt_name, '') || ' ' || is_nullable || ' '
         || coalesce(column_default, '') || ' ' || coalesce(identity_generation, '') || ' '
         || is_generated || ' ' || coalesce(generation_expression, '') AS x
    FROM information_schema.columns WHERE table_schema = $1
  UNION ALL SELECT 'con ' || conrelid::regclass::text || ' ' || conname || ' '
         || pg_get_constraintdef(oid)
    FROM pg_constraint WHERE connamespace = $1::text::regnamespace AND conrelid <> 0
  UNION ALL SELECT 'domcon ' || t.typname || ' ' || c.conname || ' ' || pg_get_constraintdef(c.oid)
    FROM pg_constraint c JOIN pg_type t ON t.oid = c.contypid
    WHERE t.typnamespace = $1::text::regnamespace AND c.contype = 'c'
  UNION ALL SELECT 'idx ' || indexdef FROM pg_indexes WHERE schemaname = $1
  UNION ALL SELECT 'view ' || viewname || ' ' || definition FROM pg_views WHERE schemaname = $1
  UNION ALL SELECT 'matview ' || matviewname || ' ' || definition
    FROM pg_matviews WHERE schemaname = $1
  UNION ALL SELECT 'fn ' || pg_get_functiondef(oid) FROM pg_proc
    WHERE pronamespace = $1::text::regnamespace
  UNION ALL SELECT 'trg ' || pg_get_triggerdef(t.oid) FROM pg_trigger t
    JOIN pg_class c ON c.oid = t.tgrelid
    WHERE c.relnamespace = $1::text::regnamespace AND NOT t.tgisinternal
  UNION ALL SELECT 'enum ' || t.typname || ' ' || string_agg(e.enumlabel, ',' ORDER BY e.enumsortorder)
    FROM pg_type t JOIN pg_enum e ON e.enumtypid = t.oid
    WHERE t.typnamespace = $1::text::regnamespace GROUP BY t.typname
  UNION ALL SELECT 'domain ' || t.typname || ' ' || format_type(t.typbasetype, t.typtypmod) || ' '
         || t.typnotnull || ' ' || coalesce(pg_get_expr(t.typdefaultbin, 0), '')
    FROM pg_type t WHERE t.typnamespace = $1::text::regnamespace AND t.typtype = 'd'
  UNION ALL SELECT 'attr ' || t.typname || ' ' || a.attname || ' '
         || format_type(a.atttypid, a.atttypmod)
    FROM pg_type t JOIN pg_class r ON r.oid = t.typrelid AND r.relkind = 'c'
    JOIN pg_attribute a ON a.attrelid = r.oid AND a.attnum > 0
    WHERE t.typnamespace = $1::text::regnamespace
  UNION ALL SELECT 'seq ' || c.relname || ' ' || format_type(s.seqtypid, NULL) || ' ' || s.seqstart
         || ' ' || s.seqincrement || ' ' || s.seqmax || ' ' || s.seqmin || ' ' || s.seqcache
         || ' ' || s.seqcycle
    FROM pg_class c JOIN pg_sequence s ON s.seqrelid = c.oid
    WHERE c.relnamespace = $1::text::regnamespace
  UNION ALL SELECT 'owned ' || c.relname || ' ' || coalesce(pg_get_serial_sequence(
           quote_ident($1) || '.' || quote_ident(c.relname), a.attname), '')
    FROM pg_class c JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped
    WHERE c.relnamespace = $1::text::regnamespace AND c.relkind IN ('r', 'p')
  UNION ALL SELECT 'comment ' || c.relname || ' ' || obj_description(c.oid, 'pg_class')
    FROM pg_class c WHERE c.relnamespace = $1::text::regnamespace
      AND obj_description(c.oid, 'pg_class') IS NOT NULL
) f ORDER BY x";

const SETUP: &str = r#"
SET search_path = SCHEMA;
CREATE TYPE mood AS ENUM ('sad', 'ok', 'happy');
CREATE TYPE pair AS (a integer, b text);
CREATE DOMAIN posint AS integer CHECK (VALUE > 0);
CREATE DOMAIN shortname AS text DEFAULT 'anon' NOT NULL CONSTRAINT short CHECK (length(VALUE) < 40);
CREATE SEQUENCE ticket_seq START WITH 100 INCREMENT BY 5;
CREATE FUNCTION double_it(n integer) RETURNS integer LANGUAGE sql IMMUTABLE AS 'select n * 2';
-- A domain CHECK that calls a function: the function has to exist first.
CREATE FUNCTION is_even(n integer) RETURNS boolean LANGUAGE sql IMMUTABLE AS 'select n % 2 = 0';
CREATE DOMAIN evenint AS integer CONSTRAINT even CHECK (is_even(VALUE)) CHECK (VALUE < 100);
CREATE TABLE customers (
  id integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  name shortname,
  mood mood,
  score posint DEFAULT double_it(2),
  pairing pair,
  CONSTRAINT score_cap CHECK (score < 1000)
);
COMMENT ON TABLE customers IS 'Who buys';
CREATE TABLE orders (
  id serial PRIMARY KEY,
  customer_id integer NOT NULL REFERENCES customers (id),
  total numeric(10, 2),
  gross numeric GENERATED ALWAYS AS (total * 1.1) STORED,
  note text,
  payload jsonb,
  blob bytea,
  at timestamptz,
  tags text[],
  ratio double precision,
  ticket bigint DEFAULT nextval('ticket_seq')
);
CREATE INDEX orders_customer ON orders (customer_id, at DESC);
CREATE UNIQUE INDEX orders_note_lower ON orders (lower(note)) WHERE note IS NOT NULL;
CREATE TABLE audit (id serial PRIMARY KEY, order_id integer);
CREATE FUNCTION customer_name(c customers) RETURNS text LANGUAGE sql AS 'select c.name';
CREATE VIEW z_base AS SELECT o.id, o.total, o.note FROM orders o WHERE o.total > 10;
CREATE VIEW a_top AS SELECT id, note FROM z_base WHERE note IS NOT NULL;
CREATE VIEW names AS SELECT customer_name(c) AS who FROM customers c;
CREATE FUNCTION names_write() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  INSERT INTO SCHEMA.customers (name) VALUES (NEW.who);
  RETURN NEW;
END;
$$;
CREATE TRIGGER names_instead INSTEAD OF INSERT ON names FOR EACH ROW EXECUTE FUNCTION names_write();
-- The identity sequence keeps the name it had before the table was renamed.
CREATE TABLE old_name (id integer GENERATED BY DEFAULT AS IDENTITY, label text);
ALTER TABLE old_name RENAME TO renamed;
INSERT INTO renamed (label) VALUES ('a'), ('b');
CREATE MATERIALIZED VIEW totals AS
  SELECT customer_id, sum(total) AS spent FROM orders GROUP BY customer_id;
CREATE INDEX totals_customer ON totals (customer_id);
-- Never filled in the source, so never filled by a restore.
CREATE MATERIALIZED VIEW unfilled AS SELECT id FROM customers WITH NO DATA;
CREATE FUNCTION log_order() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  -- a semicolon; and 'quotes' in a body
  INSERT INTO SCHEMA.audit (order_id) VALUES (NEW.id);
  RETURN NEW;
END;
$$;
CREATE PROCEDURE bump(n integer) LANGUAGE plpgsql AS $$ BEGIN PERFORM n; END; $$;
CREATE TRIGGER orders_log AFTER INSERT ON orders FOR EACH ROW EXECUTE FUNCTION log_order();

INSERT INTO customers (name, mood, score, pairing) VALUES
  ('Ann', 'happy', 5, ROW(1, 'x')),
  ('O''Brien; "Q"', 'sad', DEFAULT, NULL),
  ('한글 😀 \ back\slash', NULL, 7, ROW(NULL, 'line1
line2'));
INSERT INTO orders (customer_id, total, note, payload, blob, at, tags, ratio) VALUES
  (1, 12.50, 'first', '{"a": [1, 2, {"b": null}], "s": "q''uote"}', '\x00ff10',
   '2024-02-29 12:34:56.789+09', ARRAY['a', 'b,c', 'd"e'], 0.1),
  (1, 5, NULL, NULL, '', NULL, '{}', 'NaN'),
  (2, 99.99, E'tab\there\nnewline \\ backslash', '[]', '\xdeadbeef', '1999-12-31 23:59:59+00', NULL, -1e300),
  (3, 0.01, 'ünï', 'null', NULL, 'infinity', ARRAY[NULL, 'x'], 'Infinity');
SELECT setval('ticket_seq', 150);
REFRESH MATERIALIZED VIEW totals;
"#;

/// Rows of the three tables as JSON text, in key order, so two databases can be compared:
/// customers, orders, audit.
async fn rows(ctx: &Ctx, database: &str, schema: &str) -> Vec<String> {
    let mut all = Vec::new();
    for table in ["customers", "orders", "audit", "renamed"] {
        let sql = format!(
            "SELECT to_jsonb(t)::text FROM {schema}.{table} t ORDER BY (to_jsonb(t) -> 'id')::int"
        );
        all.extend(ctx.column(database, &sql, None).await);
    }
    all
}

/// The materialized view's contents.
async fn totals(ctx: &Ctx, database: &str, schema: &str) -> Vec<String> {
    let sql = format!("SELECT to_jsonb(t)::text FROM {schema}.totals t ORDER BY 1");
    ctx.column(database, &sql, None).await
}

async fn fingerprint(ctx: &Ctx, database: &str, schema: &str) -> Vec<String> {
    ctx.column(database, FINGERPRINT, Some(schema)).await
}

/// What the next row of each sequence would be, written as `INSERT … RETURNING`.
async fn next_values(ctx: &Ctx, database: &str, schema: &str) -> Vec<String> {
    let mut out = Vec::new();
    for sql in [
        format!("INSERT INTO {schema}.customers (name) VALUES ('Zed') RETURNING id::text"),
        format!("INSERT INTO {schema}.renamed (label) VALUES ('z') RETURNING id::text"),
        format!(
            "INSERT INTO {schema}.orders (customer_id, total) VALUES (1, 1) \
             RETURNING id::text || ' ' || ticket::text"
        ),
    ] {
        out.extend(ctx.column(database, &sql, None).await);
    }
    out
}

fn dump_options(content: DumpContent, schema: &str) -> DumpOptions {
    DumpOptions {
        content,
        ..options(schema)
    }
}

#[tokio::test]
async fn a_dump_restores_into_a_fresh_database_with_the_same_definitions_and_rows() {
    let Some(ctx) = Ctx::new("round").await else {
        return;
    };
    let schema = "it_pg_dump_round";
    let (full, structure) = ("it_pg_dump_full", "it_pg_dump_struct");
    for database in [full, structure] {
        ctx.drop_database(database).await;
    }
    ctx.batch(
        DATABASE,
        &format!("DROP SCHEMA IF EXISTS {schema} CASCADE; CREATE SCHEMA {schema}"),
    )
    .await;
    ctx.batch(DATABASE, &SETUP.replace("SCHEMA", schema)).await;
    let source = fingerprint(&ctx, DATABASE, schema).await;
    let source_rows = rows(&ctx, DATABASE, schema).await;
    let source_totals = totals(&ctx, DATABASE, schema).await;
    assert_eq!((source_rows.len(), source_totals.len()), (3 + 4 + 4 + 2, 3));

    // Full dump.
    let path = ctx.file("full.sql");
    let report = dump::dump_with(ctx.db(), DATABASE, &path, &options(schema), &Job::default())
        .await
        .unwrap();
    assert_eq!(
        (
            report.schemas,
            report.tables,
            report.views,
            report.triggers,
            report.routines,
            report.rows
        ),
        (1, 4, 5, 2, 6, 13)
    );
    assert!(report.bytes > 0 && !path.with_extension("sql.dbique-part").exists());
    let text = std::fs::read_to_string(&path).unwrap();
    // Where a statement starts, whether or not the names in it are quoted.
    let plain = text.replace('"', "");
    let at = |needle: &str| {
        plain
            .find(needle)
            .unwrap_or_else(|| panic!("{needle} is not in the dump:\n{text}"))
    };
    assert!(!text.contains("COPY "), "rows are INSERTs");
    assert!(
        text.contains("OVERRIDING SYSTEM VALUE"),
        "the identity column's values"
    );
    let insert = text
        .lines()
        .find(|l| l.starts_with("INSERT INTO \"it_pg_dump_round\".\"orders\""))
        .unwrap();
    assert!(
        !insert.contains("gross"),
        "a generated column is not written as a value"
    );
    // Only the materialized view that holds rows is refreshed.
    assert!(
        at("REFRESH MATERIALIZED VIEW it_pg_dump_round.totals")
            > at("CREATE VIEW it_pg_dump_round.a_top")
    );
    assert!(!plain.contains("REFRESH MATERIALIZED VIEW it_pg_dump_round.unfilled"));
    // Views after the view they select from, and after the function they call; a table after
    // the function its default calls.
    assert!(at("CREATE VIEW it_pg_dump_round.z_base") < at("CREATE VIEW it_pg_dump_round.a_top"));
    assert!(
        at("FUNCTION it_pg_dump_round.customer_name") < at("CREATE VIEW it_pg_dump_round.names")
    );
    assert!(
        at("FUNCTION it_pg_dump_round.double_it") < at("CREATE TABLE it_pg_dump_round.customers")
    );
    // A domain CHECK that calls a function is added after it; one that does not stays inline.
    assert!(
        at("CREATE DOMAIN it_pg_dump_round.evenint AS integer CONSTRAINT evenint_check CHECK")
            < at("FUNCTION it_pg_dump_round.is_even")
    );
    assert!(
        at("FUNCTION it_pg_dump_round.is_even")
            < at("ALTER DOMAIN it_pg_dump_round.evenint ADD CONSTRAINT even CHECK")
    );
    // Rows before the foreign keys and the trigger, which would fire on them.
    assert!(at("INSERT INTO it_pg_dump_round.orders") < at("FOREIGN KEY"));
    assert!(at("INSERT INTO it_pg_dump_round.orders") < at("CREATE TRIGGER"));

    // Into a new database: the same definitions, rows and sequence positions.
    let report = restore::restore_with(
        ctx.db(),
        DATABASE,
        &path,
        &RestoreOptions {
            new_database: Some(full.into()),
            continue_on_errors: false,
        },
        &Job::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        (report.failed, report.skipped, report.database.as_str()),
        (0, 0, full)
    );
    assert_eq!(fingerprint(&ctx, full, schema).await, source);
    assert_eq!(rows(&ctx, full, schema).await, source_rows);
    assert_eq!(totals(&ctx, full, schema).await, source_totals);
    // The materialized view that held no rows in the source holds none now either.
    for (view, filled) in [("totals", "true"), ("unfilled", "false")] {
        let populated = ctx
            .column(
                full,
                &format!("SELECT relispopulated::text FROM pg_class WHERE oid = '{schema}.{view}'::regclass"),
                None,
            )
            .await;
        assert_eq!(populated, [filled], "{view}");
    }

    // Restoring it again over itself (the DROPs) leaves the same.
    let again = restore::restore_with(
        ctx.db(),
        full,
        &path,
        &RestoreOptions::default(),
        &Job::default(),
    )
    .await
    .unwrap();
    assert_eq!(again.failed, 0);
    assert_eq!(fingerprint(&ctx, full, schema).await, source);
    assert_eq!(rows(&ctx, full, schema).await, source_rows);
    assert_eq!(totals(&ctx, full, schema).await, source_totals);

    // The sequences go on where the source's did.
    assert_eq!(
        next_values(&ctx, full, schema).await,
        next_values(&ctx, DATABASE, schema).await
    );

    // Structure alone, then the rows alone into it.
    let structure_file = ctx.file("structure.sql");
    dump::dump_with(
        ctx.db(),
        DATABASE,
        &structure_file,
        // No trigger, which the rows loaded later would fire.
        &DumpOptions {
            triggers: false,
            ..dump_options(DumpContent::Structure, schema)
        },
        &Job::default(),
    )
    .await
    .unwrap();
    let text = std::fs::read_to_string(&structure_file).unwrap();
    assert!(
        !text
            .lines()
            .any(|l| l.starts_with("INSERT INTO") || l.contains("pg_catalog.setval")),
        "no rows and no sequence values"
    );
    restore::restore_with(
        ctx.db(),
        DATABASE,
        &structure_file,
        &RestoreOptions {
            new_database: Some(structure.into()),
            continue_on_errors: false,
        },
        &Job::default(),
    )
    .await
    .unwrap();
    let rows_in_structure = ctx
        .column(
            structure,
            &format!("SELECT count(*)::text FROM {schema}.orders"),
            None,
        )
        .await;
    assert_eq!(rows_in_structure, ["0"]);

    let data_file = ctx.file("data.sql");
    dump::dump_with(
        ctx.db(),
        DATABASE,
        &data_file,
        &dump_options(DumpContent::Data, schema),
        &Job::default(),
    )
    .await
    .unwrap();
    let text = std::fs::read_to_string(&data_file).unwrap();
    assert!(!text.contains("CREATE TABLE") && !text.contains("DROP "));
    restore::restore_with(
        ctx.db(),
        structure,
        &data_file,
        &RestoreOptions::default(),
        &Job::default(),
    )
    .await
    .unwrap();
    // The source has grown by the rows `next_values` inserted since the first dump.
    let current = rows(&ctx, DATABASE, schema).await;
    assert!(current.len() > source_rows.len());
    assert_eq!(rows(&ctx, structure, schema).await, current);

    ctx.done(&[schema], &[full, structure]).await;
}

#[tokio::test]
async fn only_the_chosen_schemas_are_dumped_and_a_missing_one_is_refused() {
    let Some(ctx) = Ctx::new("chosen").await else {
        return;
    };
    let (kept, left) = ("it_pg_dump_kept", "it_pg_dump_left");
    ctx.batch(
        DATABASE,
        &format!(
            "DROP SCHEMA IF EXISTS {kept} CASCADE; DROP SCHEMA IF EXISTS {left} CASCADE; \
             CREATE SCHEMA {kept}; CREATE SCHEMA {left}; \
             CREATE TABLE {kept}.a (id int PRIMARY KEY); CREATE TABLE {left}.b (id int); \
             INSERT INTO {kept}.a VALUES (1); INSERT INTO {left}.b VALUES (2)"
        ),
    )
    .await;
    let plan = dump::dump_plan(ctx.db(), DATABASE).await.unwrap();
    let schema = |name: &str| plan.schemas.iter().find(|s| s.name == name).unwrap();
    assert_eq!((schema(kept).tables, schema(kept).views), (1, 0));
    assert!(
        plan.schemas
            .iter()
            .all(|s| !s.name.starts_with("pg_") && s.name != "information_schema")
    );

    let path = ctx.file("kept.sql");
    dump::dump_with(ctx.db(), DATABASE, &path, &options(kept), &Job::default())
        .await
        .unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains(kept) && !text.contains(left));

    let missing = dump::dump_with(
        ctx.db(),
        DATABASE,
        &ctx.file("missing.sql"),
        &options("it_pg_dump_nowhere"),
        &Job::default(),
    )
    .await
    .unwrap_err();
    assert!(matches!(missing, AppError::NotFound(_)), "{missing}");
    // The frontend shows these in the user's language by their wording.
    assert_eq!(
        missing.to_string(),
        "Schema it_pg_dump_nowhere does not exist; choose the schemas again"
    );
    assert!(
        !ctx.file("missing.sql").exists(),
        "no file for a refused dump"
    );
    let none = DumpOptions {
        schemas: Some(Vec::new()),
        ..DumpOptions::default()
    };
    assert!(matches!(none.validate(), Err(AppError::Invalid(_))));

    ctx.done(&[kept, left], &[]).await;
}

#[tokio::test]
async fn a_cancelled_dump_keeps_the_file_that_was_there() {
    let Some(ctx) = Ctx::new("stop").await else {
        return;
    };
    let schema = "it_pg_dump_stop";
    ctx.batch(
        DATABASE,
        &format!(
            "DROP SCHEMA IF EXISTS {schema} CASCADE; CREATE SCHEMA {schema}; \
             CREATE TABLE {schema}.t AS SELECT g FROM generate_series(1, 1000) g"
        ),
    )
    .await;
    let path = ctx.file("stop.sql");
    std::fs::write(&path, "earlier backup").unwrap();
    let runs = Runs::default();
    let job = runs.start("dump");
    runs.job("dump").unwrap().stop();
    let error = dump::dump_with(ctx.db(), DATABASE, &path, &options(schema), &job)
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "Cancelled. The file was not written.");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "earlier backup");
    assert!(!ctx.file("stop.sql.dbique-part").exists());
    drop(job);
    ctx.done(&[schema], &[]).await;
}

const FILE: &str = r#"-- a hand-written file
\connect nowhere
CREATE DATABASE it_pg_dump_nope;
CREATE SCHEMA IF NOT EXISTS it_pg_dump_misc;
CREATE TABLE it_pg_dump_misc.t (a int, b text);
INSERT INTO it_pg_dump_misc.t VALUES (1, 'a;b'), (2, $$c'd;$$);
CREATE FUNCTION it_pg_dump_misc.f() RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT 1; SELECT 2; END;
COPY it_pg_dump_misc.t (a, b) FROM stdin;
3	copied; 'rows
\.
SELECT nonexistent_column FROM it_pg_dump_misc.t;
INSERT INTO it_pg_dump_misc.t VALUES (3, 'after the error');
"#;

#[tokio::test]
async fn a_file_is_scanned_then_run_skipping_what_reaches_beyond_the_database() {
    let Some(ctx) = Ctx::new("file").await else {
        return;
    };
    ctx.drop_database("it_pg_dump_nope").await;
    ctx.batch(DATABASE, "DROP SCHEMA IF EXISTS it_pg_dump_misc CASCADE")
        .await;
    let path = ctx.file("misc.sql");
    std::fs::write(&path, FILE).unwrap();

    let scan = restore::scan(&path).await.unwrap();
    assert_eq!(scan.statements, 9);
    assert_eq!(
        scan.created.names,
        [
            "SCHEMA it_pg_dump_misc",
            "TABLE it_pg_dump_misc.t",
            "FUNCTION it_pg_dump_misc.f"
        ]
    );
    assert_eq!(
        (scan.loaded.total, scan.loaded.names.len()),
        (1, 1),
        "two INSERTs and a COPY into one table list it once"
    );
    assert_eq!(
        scan.outside.names,
        ["\\connect nowhere", "CREATE DATABASE it_pg_dump_nope"]
    );
    assert_eq!(scan.dropped.total, 0);

    // Stops at the first failure; what ran before it stays.
    let stopped = restore::restore_with(
        ctx.db(),
        DATABASE,
        &path,
        &RestoreOptions::default(),
        &Job::default(),
    )
    .await
    .unwrap_err();
    assert!(
        stopped.to_string().starts_with("Statement 8 failed"),
        "{stopped}"
    );
    assert!(
        stopped.to_string().contains("nonexistent_column"),
        "{stopped}"
    );
    let counted = ctx
        .column(
            DATABASE,
            "SELECT count(*)::text FROM it_pg_dump_misc.t",
            None,
        )
        .await;
    assert_eq!(
        counted,
        ["3"],
        "the COPY ran before the statement that failed"
    );

    // Carries on when asked, and says what failed.
    ctx.batch(DATABASE, "DROP SCHEMA it_pg_dump_misc CASCADE")
        .await;
    let report = restore::restore_with(
        ctx.db(),
        DATABASE,
        &path,
        &RestoreOptions {
            new_database: None,
            continue_on_errors: true,
        },
        &Job::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        (report.statements, report.skipped, report.failed),
        (9, 2, 1),
        "the COPY and its rows are one statement"
    );
    assert_eq!(report.failures[0].number, 8);
    let rows = ctx
        .column(
            DATABASE,
            "SELECT a || ':' || b FROM it_pg_dump_misc.t ORDER BY a, b",
            None,
        )
        .await;
    assert_eq!(
        rows,
        ["1:a;b", "2:c'd;", "3:after the error", "3:copied; 'rows"]
    );
    let databases = ctx
        .column(
            DATABASE,
            "SELECT datname::text FROM pg_database WHERE datname = $1",
            Some("it_pg_dump_nope"),
        )
        .await;
    assert!(
        databases.is_empty(),
        "CREATE DATABASE in the file is not run"
    );
    let function = ctx
        .column(DATABASE, "SELECT it_pg_dump_misc.f()::text", None)
        .await;
    assert_eq!(function, ["2"], "a BEGIN ATOMIC body is one statement");

    // A file that is no longer picked says so in words the frontend knows.
    let gone = restore::run(
        ctx.db(),
        DATABASE,
        "no-such-token",
        &RestoreOptions::default(),
        &Job::default(),
    )
    .await
    .unwrap_err();
    assert_eq!(
        gone.to_string(),
        "The file is no longer selected; pick it again"
    );

    // A cancelled restore says where it stopped and runs nothing from there on.
    ctx.batch(DATABASE, "DROP SCHEMA it_pg_dump_misc CASCADE")
        .await;
    let runs = Runs::default();
    let job = runs.start("restore");
    runs.job("restore").unwrap().stop();
    let cancelled =
        restore::restore_with(ctx.db(), DATABASE, &path, &RestoreOptions::default(), &job)
            .await
            .unwrap_err();
    assert!(
        cancelled
            .to_string()
            .starts_with("Cancelled at statement 1"),
        "{cancelled}"
    );
    drop(job);

    ctx.done(&["it_pg_dump_misc"], &[]).await;
}

#[tokio::test]
async fn a_table_without_columns_and_an_empty_table_dump_and_restore() {
    let Some(ctx) = Ctx::new("edge").await else {
        return;
    };
    let schema = "it_pg_dump_edge";
    let database = "it_pg_dump_edge";
    ctx.drop_database(database).await;
    ctx.batch(
        DATABASE,
        &format!(
            "DROP SCHEMA IF EXISTS {schema} CASCADE; CREATE SCHEMA {schema}; \
             CREATE TABLE {schema}.bare (); INSERT INTO {schema}.bare DEFAULT VALUES; \
             INSERT INTO {schema}.bare DEFAULT VALUES; \
             CREATE TABLE {schema}.empty (id int); \
             CREATE TABLE \"{schema}\".\"We\"\"ird na;me\" (\"a b\" text); \
             INSERT INTO {schema}.\"We\"\"ird na;me\" VALUES ('-- not a comment; /* nor this')"
        ),
    )
    .await;
    let path = ctx.file("edge.sql");
    dump::dump_with(ctx.db(), DATABASE, &path, &options(schema), &Job::default())
        .await
        .unwrap();
    restore::restore_with(
        ctx.db(),
        DATABASE,
        &path,
        &RestoreOptions {
            new_database: Some(database.into()),
            continue_on_errors: false,
        },
        &Job::default(),
    )
    .await
    .unwrap();
    let counts = ctx
        .column(
            database,
            &format!(
                "SELECT (SELECT count(*) FROM {schema}.bare)::text \
                 || (SELECT count(*) FROM {schema}.empty)::text \
                 || (SELECT \"a b\" FROM {schema}.\"We\"\"ird na;me\")"
            ),
            None,
        )
        .await;
    assert_eq!(counts, ["20-- not a comment; /* nor this"]);
    ctx.done(&[schema], &[database]).await;
}

/// Every row of `tables` as JSON text, in a fixed order, to compare two databases.
async fn table_rows(ctx: &Ctx, database: &str, schema: &str, tables: &[&str]) -> Vec<String> {
    let mut all = Vec::new();
    for table in tables {
        let sql = format!("SELECT to_jsonb(t)::text FROM {schema}.{table} t ORDER BY 1");
        all.extend(ctx.column(database, &sql, None).await);
    }
    all
}

#[tokio::test]
async fn rows_alone_load_into_tables_with_key_cycles_and_triggers() {
    let Some(ctx) = Ctx::new("cycle").await else {
        return;
    };
    let (schema, database) = ("it_pg_dump_cycle", "it_pg_dump_cyc");
    let tables = ["a", "b", "tree", "logged", "log"];
    ctx.drop_database(database).await;
    // One batch, so one transaction: the deferred keys of a and b are checked at its end.
    ctx.batch(
        DATABASE,
        &format!(
            "DROP SCHEMA IF EXISTS {schema} CASCADE; CREATE SCHEMA {schema}; \
             CREATE TABLE {schema}.a (id int PRIMARY KEY, b_id int); \
             CREATE TABLE {schema}.b (id int PRIMARY KEY, a_id int); \
             ALTER TABLE {schema}.a ADD FOREIGN KEY (b_id) REFERENCES {schema}.b (id) \
               DEFERRABLE INITIALLY DEFERRED; \
             ALTER TABLE {schema}.b ADD FOREIGN KEY (a_id) REFERENCES {schema}.a (id) \
               DEFERRABLE INITIALLY DEFERRED; \
             CREATE TABLE {schema}.tree (id int PRIMARY KEY, up int REFERENCES {schema}.tree (id)); \
             CREATE TABLE {schema}.logged (id int); CREATE TABLE {schema}.log (what text); \
             INSERT INTO {schema}.a VALUES (1, 1); INSERT INTO {schema}.b VALUES (1, 1); \
             INSERT INTO {schema}.tree VALUES (4, 3), (3, 2), (2, 1), (1, NULL); \
             INSERT INTO {schema}.logged VALUES (1), (2); INSERT INTO {schema}.log VALUES ('seed'); \
             CREATE FUNCTION {schema}.note() RETURNS trigger LANGUAGE plpgsql AS $$ \
               BEGIN INSERT INTO {schema}.log VALUES ('fired ' || NEW.id); RETURN NEW; END $$; \
             CREATE TRIGGER logged_note AFTER INSERT ON {schema}.logged \
               FOR EACH ROW EXECUTE FUNCTION {schema}.note()"
        ),
    )
    .await;
    let source = table_rows(&ctx, DATABASE, schema, &tables).await;

    // The structure, with its keys and trigger, into a new database.
    let structure = ctx.file("cycle-structure.sql");
    dump::dump_with(
        ctx.db(),
        DATABASE,
        &structure,
        &dump_options(DumpContent::Structure, schema),
        &Job::default(),
    )
    .await
    .unwrap();
    restore::restore_with(
        ctx.db(),
        DATABASE,
        &structure,
        &RestoreOptions {
            new_database: Some(database.into()),
            continue_on_errors: false,
        },
        &Job::default(),
    )
    .await
    .unwrap();

    // Rows alone, as the dialog starts: the file turns the keys and the trigger off, and a
    // self-referencing table's rows come parent first.
    let data = ctx.file("cycle-data.sql");
    dump::dump_with(
        ctx.db(),
        DATABASE,
        &data,
        &dump_options(DumpContent::Data, schema),
        &Job::default(),
    )
    .await
    .unwrap();
    let text = std::fs::read_to_string(&data).unwrap();
    assert!(text.contains("SET session_replication_role = replica;\n"));
    assert!(text.contains("SET statement_timeout = 0;\n"));
    assert!(
        text.contains("(1, NULL),\n(2, 1),\n(3, 2),\n(4, 3);\n"),
        "{text}"
    );
    restore::restore_with(
        ctx.db(),
        database,
        &data,
        &RestoreOptions::default(),
        &Job::default(),
    )
    .await
    .unwrap();
    assert_eq!(table_rows(&ctx, database, schema, &tables).await, source);

    // Without it the cycle cannot be loaded in any order, and the file says nothing about roles.
    let plain = ctx.file("cycle-plain.sql");
    dump::dump_with(
        ctx.db(),
        DATABASE,
        &plain,
        &DumpOptions {
            replica: false,
            ..dump_options(DumpContent::Data, schema)
        },
        &Job::default(),
    )
    .await
    .unwrap();
    assert!(
        !std::fs::read_to_string(&plain)
            .unwrap()
            .contains("session_replication_role")
    );
    ctx.batch(
        database,
        &format!("TRUNCATE {schema}.a, {schema}.b, {schema}.tree, {schema}.logged, {schema}.log"),
    )
    .await;
    let refused = restore::restore_with(
        ctx.db(),
        database,
        &plain,
        &RestoreOptions::default(),
        &Job::default(),
    )
    .await
    .unwrap_err();
    assert!(
        refused.to_string().contains("foreign key constraint"),
        "{refused}"
    );

    ctx.done(&[schema], &[database]).await;
}

/// A pg_dump-style file: `COPY … FROM stdin` blocks (one big enough to go in several messages),
/// a block the server refuses, and a block for a table that is not there.
fn copy_file(rows: usize) -> String {
    let mut file = String::from(
        "-- PostgreSQL database dump\n\
         SET statement_timeout = 0;\n\
         SET client_encoding = 'UTF8';\n\
         CREATE SCHEMA it_pg_dump_copy;\n\
         CREATE TABLE it_pg_dump_copy.t (id integer NOT NULL, note text, blob bytea, n integer);\n\n\
         COPY it_pg_dump_copy.t (id, note, blob, n) FROM stdin;\n\
         1\tplain\t\\\\x00ff\t10\n\
         2\ttab\\there\\nnewline\t\\\\xde\t\\N\n\
         3\t한글 😀; 'quoted' \"x\"\t\\\\x\t30\n",
    );
    for i in 4..4 + rows {
        file.push_str(&format!("{i}\tbulk {i}\t\\\\x{:02x}\t{i}\n", i % 256));
    }
    file.push_str(
        "\\.\n\n\
         CREATE TABLE it_pg_dump_copy.bad (id integer);\n\
         COPY it_pg_dump_copy.bad (id) FROM stdin;\n1\noops\n3\n\\.\n\
         COPY it_pg_dump_copy.missing (id) FROM stdin;\n1\n\\.\n\
         INSERT INTO it_pg_dump_copy.t VALUES (99999, 'after', NULL, NULL);\n",
    );
    file
}

#[tokio::test]
async fn copy_from_stdin_blocks_are_streamed_to_the_server() {
    let Some(ctx) = Ctx::new("copy").await else {
        return;
    };
    let rows = 8000;
    let path = ctx.file("copy.sql");
    let text = copy_file(rows);
    assert!(text.len() > 2 * (64 << 10), "several messages' worth");
    std::fs::write(&path, &text).unwrap();
    ctx.batch(DATABASE, "DROP SCHEMA IF EXISTS it_pg_dump_copy CASCADE")
        .await;

    // The scan counts a COPY block as one statement that loads its table.
    let scan = restore::scan(&path).await.unwrap();
    assert_eq!(scan.statements, 9);
    assert_eq!(
        (scan.loaded.total, scan.outside.total),
        (3, 0),
        "t twice, bad and missing once"
    );
    assert_eq!(
        scan.loaded.names[..3],
        [
            "it_pg_dump_copy.t",
            "it_pg_dump_copy.bad",
            "it_pg_dump_copy.missing"
        ]
    );

    // A block the server refuses stops the restore, and says why.
    let stopped = restore::restore_with(
        ctx.db(),
        DATABASE,
        &path,
        &RestoreOptions::default(),
        &Job::default(),
    )
    .await
    .unwrap_err();
    assert!(
        stopped.to_string().starts_with("Statement 7 failed"),
        "{stopped}"
    );
    assert!(
        stopped
            .to_string()
            .contains("invalid input syntax for type integer"),
        "{stopped}"
    );

    // Carrying on: the refused block adds nothing, the missing table is a failure of its own,
    // and the statement after the blocks still runs.
    ctx.batch(DATABASE, "DROP SCHEMA it_pg_dump_copy CASCADE")
        .await;
    let report = restore::restore_with(
        ctx.db(),
        DATABASE,
        &path,
        &RestoreOptions {
            new_database: None,
            continue_on_errors: true,
        },
        &Job::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        (report.statements, report.skipped, report.failed),
        (9, 0, 2)
    );
    assert_eq!(
        report.failures.iter().map(|f| f.number).collect::<Vec<_>>(),
        [7, 8]
    );
    assert!(
        report.failures[1].message.contains("missing"),
        "{}",
        report.failures[1].message
    );
    assert_eq!(
        one(
            &ctx,
            "SELECT count(*)::text || ' ' || sum(n)::text FROM it_pg_dump_copy.t"
        )
        .await,
        [format!(
            "{} {}",
            3 + rows + 1,
            10 + 30 + (4..4 + rows).sum::<usize>()
        )]
    );
    assert_eq!(
        one(&ctx, "SELECT note FROM it_pg_dump_copy.t WHERE id = 2").await,
        ["tab\there\nnewline"]
    );
    assert_eq!(
        one(&ctx, "SELECT note FROM it_pg_dump_copy.t WHERE id = 3").await,
        ["한글 😀; 'quoted' \"x\""]
    );
    assert_eq!(
        one(
            &ctx,
            "SELECT (n IS NULL)::text FROM it_pg_dump_copy.t WHERE id = 2"
        )
        .await,
        ["true"]
    );
    assert_eq!(
        one(
            &ctx,
            "SELECT encode(blob, 'hex') FROM it_pg_dump_copy.t WHERE id IN (1, 3) ORDER BY id"
        )
        .await,
        ["00ff", ""]
    );
    assert_eq!(
        one(&ctx, "SELECT note FROM it_pg_dump_copy.t WHERE id = 99999").await,
        ["after"]
    );
    assert_eq!(
        one(&ctx, "SELECT count(*)::text FROM it_pg_dump_copy.bad").await,
        ["0"]
    );

    // A COPY the server refuses to start only after the probe (a view) ends the restore, even
    // with Continue on errors: the connection cannot go on.
    let view = ctx.file("copy-view.sql");
    std::fs::write(
        &view,
        "CREATE VIEW it_pg_dump_copy.v AS SELECT id FROM it_pg_dump_copy.t;\n\
         COPY it_pg_dump_copy.v (id) FROM stdin;\n1\n\\.\n\
         SELECT 1;\n",
    )
    .unwrap();
    let ended = restore::restore_with(
        ctx.db(),
        DATABASE,
        &view,
        &RestoreOptions {
            new_database: None,
            continue_on_errors: true,
        },
        &Job::default(),
    )
    .await
    .unwrap_err();
    assert!(
        ended.to_string().starts_with("Statement 2 failed"),
        "{ended}"
    );
    assert!(ended.to_string().contains("cannot copy to view"), "{ended}");
    assert!(ended.to_string().contains("stops here"), "{ended}");
    // The pool still serves new connections.
    assert_eq!(one(&ctx, "SELECT 1::text").await, ["1"]);

    ctx.done(&["it_pg_dump_copy"], &[]).await;
}

#[tokio::test]
async fn restore_is_not_cut_short_by_the_servers_timeouts() {
    let Some(ctx) = Ctx::new("timeout").await else {
        return;
    };
    let database = "it_pg_dump_slow";
    ctx.drop_database(database).await;
    ctx.batch(DATABASE, &format!("CREATE DATABASE {database}"))
        .await;
    ctx.batch(
        DATABASE,
        &format!("ALTER DATABASE {database} SET statement_timeout = '100ms'"),
    )
    .await;
    // The setting is there for an ordinary connection.
    let c = ctx.db().get(Some(database)).await.unwrap();
    let cut = c.batch_execute("SELECT pg_sleep(0.5)").await;
    c.release();
    assert!(cut.is_err(), "the database's own timeout applies");

    let path = ctx.file("slow.sql");
    std::fs::write(
        &path,
        "SELECT pg_sleep(0.5);\nCREATE TABLE slow_ok (a int);\n",
    )
    .unwrap();
    let report = restore::restore_with(
        ctx.db(),
        database,
        &path,
        &RestoreOptions::default(),
        &Job::default(),
    )
    .await
    .unwrap();
    assert_eq!((report.statements, report.failed), (2, 0));

    // And a dump file says so for psql and for a restore of its own.
    let dump_path = ctx.file("slow-dump.sql");
    dump::dump_with(
        ctx.db(),
        database,
        &dump_path,
        &DumpOptions::default(),
        &Job::default(),
    )
    .await
    .unwrap();
    let text = std::fs::read_to_string(&dump_path).unwrap();
    assert!(text.contains(
        "SET statement_timeout = 0;\nSET lock_timeout = 0;\n\
         SET idle_in_transaction_session_timeout = 0;\n"
    ));

    ctx.done(&[], &[database]).await;
}

/// The first column of every row `sql` returns in `dbique`.
async fn one(ctx: &Ctx, sql: &str) -> Vec<String> {
    ctx.column(DATABASE, sql, None).await
}
