//! PostgreSQL schema compare and sync (A → B) against the `postgres` service in
//! dev/docker-compose.yml. Skipped unless DBIQUE_IT=1. Each test works in its own pair of schemas
//! `it_pg_sync_<name>_a` / `_b` of database `dbique`, dropped first and last. The script the plan
//! makes is run on B, then B must read like A and a new plan must be empty.

use dbique_lib::db::mysql::exec::Job;
use dbique_lib::db::postgres::tools::sync::apply::apply;
use dbique_lib::db::postgres::tools::sync::load::schema_model;
use dbique_lib::db::postgres::tools::sync::{SchemaModel, SyncPlan, plan, schema_ddl};
use dbique_lib::db::postgres::{self, Db};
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
        name: "it-pg".into(),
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

/// A schema (for each of A and B) with these statements, `{s}` standing for its name.
async fn run(db: &Db, sql: &str) {
    let c = db.get(Some(DATABASE)).await.unwrap();
    let ran = c.batch_execute(sql).await;
    c.release();
    ran.unwrap_or_else(|e| panic!("{sql}: {e:?}"));
}

struct Ctx {
    db: Db,
    a: String,
    b: String,
}

impl Ctx {
    async fn new(name: &str, a_sql: &str, b_sql: &str) -> Option<Self> {
        if !enabled() {
            return None;
        }
        let db = postgres::connect(&conn(), Some(PASSWORD)).await.unwrap();
        let ctx = Self {
            db,
            a: format!("it_pg_sync_{name}_a"),
            b: format!("it_pg_sync_{name}_b"),
        };
        for (schema, sql) in [(&ctx.a, a_sql), (&ctx.b, b_sql)] {
            run(
                &ctx.db,
                &format!("DROP SCHEMA IF EXISTS {schema} CASCADE; CREATE SCHEMA {schema}"),
            )
            .await;
            run(&ctx.db, &sql.replace("{s}", schema)).await;
        }
        Some(ctx)
    }

    async fn models(&self) -> (SchemaModel, SchemaModel) {
        (
            schema_model(&self.db, DATABASE, &self.a).await.unwrap(),
            schema_model(&self.db, DATABASE, &self.b).await.unwrap(),
        )
    }

    async fn done(self) {
        for schema in [&self.a, &self.b] {
            run(&self.db, &format!("DROP SCHEMA IF EXISTS {schema} CASCADE")).await;
        }
    }
}

fn ids(p: &SyncPlan) -> Vec<String> {
    p.items.iter().map(|i| i.id.clone()).collect()
}

fn labels(p: &SyncPlan) -> Vec<&str> {
    p.items.iter().map(|i| i.label.as_str()).collect()
}

/// A and B read the same but for their names and the order of the columns, which a column added
/// or made again takes the end of.
fn assert_alike(a: &SchemaModel, b: &SchemaModel) {
    assert_eq!(a.tables.len(), b.tables.len());
    // One by one, so a failure names the table.
    for (x, y) in a.tables.iter().zip(&b.tables) {
        let mut x = x.clone();
        let mut y = y.clone();
        x.columns.sort_by(|p, q| p.name.cmp(&q.name));
        y.columns.sort_by(|p, q| p.name.cmp(&q.name));
        assert_eq!(x, y);
    }
    assert_eq!(a.views, b.views);
    assert_eq!(a.sequences, b.sequences);
    assert!(plan(a, b).items.is_empty());
}

/// Every kind of object, differing in every way the sync handles.
const A: &str = r#"
CREATE SEQUENCE {s}.counter AS bigint INCREMENT BY 2 START 10;
CREATE SEQUENCE {s}.shared;
CREATE TABLE {s}.users (
    id integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    email text NOT NULL,
    name varchar(100) DEFAULT 'anon',
    age bigint,
    score numeric(10, 2),
    total integer GENERATED ALWAYS AS (age * 2) STORED,
    created timestamptz DEFAULT now(),
    CONSTRAINT users_email_key UNIQUE (email),
    CONSTRAINT users_age_check CHECK (age >= 0)
);
CREATE INDEX users_name_idx ON {s}.users (lower(name));
CREATE UNIQUE INDEX users_created_idx ON {s}.users (created) WHERE age > 18;
CREATE TABLE {s}.orders (
    id serial PRIMARY KEY,
    user_id integer NOT NULL REFERENCES {s}.users (id) ON DELETE CASCADE,
    total numeric NOT NULL DEFAULT 0,
    note text COLLATE "C"
);
CREATE INDEX orders_user_idx ON {s}.orders (user_id);
CREATE TABLE {s}.only_a (id int, label text);
CREATE TABLE {s}.parted (id int) PARTITION BY RANGE (id);
CREATE TABLE {s}.parted_1 PARTITION OF {s}.parted FOR VALUES FROM (0) TO (10);
CREATE VIEW {s}.order_totals AS
    SELECT user_id, sum(total) AS sum FROM {s}.orders GROUP BY user_id;
CREATE VIEW {s}.big_orders AS SELECT * FROM {s}.order_totals WHERE sum > 100;
CREATE VIEW {s}.ages AS SELECT age FROM {s}.users;
CREATE MATERIALIZED VIEW {s}.mv AS SELECT id FROM {s}.users;
CREATE UNIQUE INDEX mv_id ON {s}.mv (id);
"#;

const B: &str = r#"
CREATE SEQUENCE {s}.counter AS integer INCREMENT BY 1;
CREATE SEQUENCE {s}.shared;
CREATE SEQUENCE {s}.stale;
CREATE TABLE {s}.users (
    id integer PRIMARY KEY,
    email text,
    name varchar(20),
    age integer,
    score numeric(10, 2) DEFAULT 1,
    total integer,
    created timestamptz,
    extra text,
    CONSTRAINT users_age_check CHECK (age > 0)
);
CREATE INDEX users_name_idx ON {s}.users (name);
CREATE INDEX users_stale_idx ON {s}.users (email);
INSERT INTO {s}.users (id, email, name, age, total) VALUES (1, 'a@x', 'ann', 30, 7);
CREATE TABLE {s}.orders (
    id integer PRIMARY KEY DEFAULT 1,
    user_id integer NOT NULL,
    total numeric NOT NULL DEFAULT 0
);
CREATE TABLE {s}.only_b (id int);
CREATE VIEW {s}.order_totals AS
    SELECT user_id, count(*) AS sum FROM {s}.orders GROUP BY user_id;
CREATE VIEW {s}.ages AS SELECT age FROM {s}.users;
CREATE VIEW {s}.stale_view AS SELECT id FROM {s}.users;
"#;

#[tokio::test]
async fn the_plan_lists_every_kind_of_difference() {
    let Some(ctx) = Ctx::new("plan", A, B).await else {
        return;
    };
    let (a, b) = ctx.models().await;
    let p = plan(&a, &b);
    let labels = labels(&p);
    for want in [
        "CREATE TABLE \"only_a\"",
        "DROP TABLE \"only_b\"",
        "CREATE SEQUENCE \"orders_id_seq\"",
        "DROP SEQUENCE \"stale\"",
        "ALTER SEQUENCE \"counter\"",
        "ADD COLUMN \"note\" text COLLATE pg_catalog.\"C\"",
        "DROP COLUMN \"extra\"",
        "ALTER COLUMN \"age\" TYPE bigint",
        "ALTER COLUMN \"name\" TYPE character varying(100)",
        "RECREATE COLUMN \"total\"",
        "ALTER COLUMN \"email\" SET NOT NULL",
        "ALTER COLUMN \"id\" ADD GENERATED ALWAYS AS IDENTITY",
        "ALTER COLUMN \"score\" DROP DEFAULT",
        "ADD CONSTRAINT \"users_email_key\" UNIQUE (email)",
        "REPLACE CONSTRAINT \"users_age_check\" CHECK (age >= 0)",
        "CREATE INDEX \"users_created_idx\"",
        "REPLACE INDEX \"users_name_idx\"",
        "DROP INDEX \"users_stale_idx\"",
        "CREATE VIEW \"big_orders\"",
        "DROP and CREATE VIEW \"order_totals\"",
        "DROP VIEW \"stale_view\"",
        "CREATE MATERIALIZED VIEW \"mv\"",
    ] {
        assert!(
            labels.iter().any(|l| l.starts_with(want)),
            "{want} in {labels:#?}"
        );
    }
    assert!(
        labels
            .iter()
            .any(|l| l.starts_with("ADD CONSTRAINT \"orders_user_id_fkey\"")),
        "{labels:#?}"
    );
    // What deletes data or schema objects is red; the rest is not.
    let red: Vec<&str> = p
        .items
        .iter()
        .filter(|i| i.destructive)
        .map(|i| i.label.as_str())
        .collect();
    for want in [
        "DROP TABLE \"only_b\"",
        "DROP COLUMN \"extra\"",
        "DROP SEQUENCE \"stale\"",
        "DROP INDEX \"users_stale_idx\"",
        "DROP VIEW \"stale_view\"",
        "RECREATE COLUMN \"total\"",
    ] {
        assert!(red.contains(&want), "{want} in {red:#?}");
    }
    assert!(!red.iter().any(|l| l.starts_with("CREATE")), "{red:#?}");
    assert!(
        p.notes
            .iter()
            .any(|n| n.english() == "A: Partitioned table parted is left out."),
        "{:?}",
        p.notes
    );
    // `ages` reads the column that changes type, but it is the same on both sides: it is no
    // item, it goes around the type change.
    assert!(
        !labels.iter().any(|l| l.contains("\"ages\"")),
        "{labels:#?}"
    );
    let retype = p
        .items
        .iter()
        .find(|i| i.label == "ALTER COLUMN \"age\" TYPE bigint")
        .unwrap();
    assert!(
        retype.sql.contains("DROP VIEW") && retype.sql.contains("\"ages\""),
        "{}",
        retype.sql
    );
    ctx.done().await;
}

#[tokio::test]
async fn applying_the_plan_makes_b_like_a_and_a_new_plan_is_empty() {
    let Some(ctx) = Ctx::new("apply", A, B).await else {
        return;
    };
    let (a, b) = ctx.models().await;
    let p = plan(&a, &b);
    let report = apply(&ctx.db, &a, &b, &ids(&p), &Job::default())
        .await
        .unwrap();
    assert_eq!(report.error, None, "{:#?}", report.statements);
    assert_eq!(report.done, report.statements.len());
    let (a, b) = ctx.models().await;
    assert_alike(&a, &b);
    // The rows survive what could keep them.
    let c = ctx.db.get(Some(DATABASE)).await.unwrap();
    let row = c
        .query_one(&format!("SELECT name, age FROM {}.users", ctx.b), &[])
        .await
        .unwrap();
    c.release();
    assert_eq!(row.try_get::<_, String>(0).unwrap(), "ann");
    assert_eq!(row.try_get::<_, i64>(1).unwrap(), 30);
    ctx.done().await;
}

#[tokio::test]
async fn the_script_text_runs_as_it_is_in_one_batch() {
    let Some(ctx) = Ctx::new("script", A, B).await else {
        return;
    };
    let (a, b) = ctx.models().await;
    let p = plan(&a, &b);
    let script = p.script(&ids(&p));
    assert!(
        script.contains("\nBEGIN;\n") && script.ends_with("COMMIT;"),
        "{script}"
    );
    run(&ctx.db, &script).await;
    let (a, b) = ctx.models().await;
    assert_alike(&a, &b);
    ctx.done().await;
}

#[tokio::test]
async fn only_the_ticked_items_are_applied() {
    let Some(ctx) = Ctx::new("ticked", A, B).await else {
        return;
    };
    let (a, b) = ctx.models().await;
    let p = plan(&a, &b);
    let only_a = p
        .items
        .iter()
        .find(|i| i.label == "CREATE TABLE \"only_a\"")
        .unwrap();
    let report = apply(
        &ctx.db,
        &a,
        &b,
        std::slice::from_ref(&only_a.id),
        &Job::default(),
    )
    .await
    .unwrap();
    assert_eq!(report.error, None);
    assert_eq!(report.statements.len(), 1);
    let after = schema_model(&ctx.db, DATABASE, &ctx.b).await.unwrap();
    assert!(after.tables.iter().any(|t| t.name == "only_a"));
    assert!(after.tables.iter().any(|t| t.name == "only_b"));
    ctx.done().await;
}

#[tokio::test]
async fn a_failing_statement_rolls_everything_back() {
    let a_sql = r#"
        CREATE TABLE {s}.extra (id int);
        CREATE TABLE {s}.t (id int, n int, CONSTRAINT n_positive CHECK (n > 0));
    "#;
    let b_sql = r#"
        CREATE TABLE {s}.t (id int, n int);
        INSERT INTO {s}.t VALUES (1, -5);
    "#;
    let Some(ctx) = Ctx::new("rollback", a_sql, b_sql).await else {
        return;
    };
    let (a, b) = ctx.models().await;
    let p = plan(&a, &b);
    assert_eq!(p.items.len(), 2, "{:?}", labels(&p));
    let report = apply(&ctx.db, &a, &b, &ids(&p), &Job::default())
        .await
        .unwrap();
    // The new table was made, then the check found the row: nothing is kept.
    assert_eq!(report.done, 1);
    assert!(
        report
            .error
            .as_deref()
            .is_some_and(|e| e.contains("n_positive")),
        "{:?}",
        report.error
    );
    let after = schema_model(&ctx.db, DATABASE, &ctx.b).await.unwrap();
    assert_eq!(after, b);
    ctx.done().await;
}

#[tokio::test]
async fn a_plan_made_from_an_outdated_b_is_refused() {
    let Some(ctx) = Ctx::new("stale", A, B).await else {
        return;
    };
    let (a, b) = ctx.models().await;
    let p = plan(&a, &b);
    run(
        &ctx.db,
        &format!("ALTER TABLE {}.only_b ADD COLUMN sneaky int", ctx.b),
    )
    .await;
    let report = apply(&ctx.db, &a, &b, &ids(&p), &Job::default())
        .await
        .unwrap();
    assert!(report.stale && report.done == 0 && report.error.is_none());
    let after = schema_model(&ctx.db, DATABASE, &ctx.b).await.unwrap();
    assert!(after.tables.iter().any(|t| t.name == "only_b"));
    ctx.done().await;
}

#[tokio::test]
async fn the_comparison_text_names_every_object_without_its_schema() {
    let Some(ctx) = Ctx::new("ddl", A, B).await else {
        return;
    };
    let (a, _) = ctx.models().await;
    let d = schema_ddl(&a);
    assert_eq!(d.shown, d.total);
    for want in [
        "CREATE TABLE \"users\" (",
        "GENERATED ALWAYS AS IDENTITY",
        "CREATE INDEX \"orders_user_idx\" ON \"orders\" USING btree (user_id);",
        "CREATE VIEW \"order_totals\" AS",
        "CREATE MATERIALIZED VIEW \"mv\" AS",
        "CREATE SEQUENCE \"counter\" AS bigint INCREMENT BY 2",
    ] {
        assert!(d.ddl.contains(want), "{want} in {}", d.ddl);
    }
    assert!(!d.ddl.contains(&ctx.a), "{}", d.ddl);
    ctx.done().await;
}

#[tokio::test]
async fn schemas_of_the_same_structure_have_nothing_to_sync() {
    let Some(ctx) = Ctx::new("same", A, A).await else {
        return;
    };
    let (a, b) = ctx.models().await;
    assert_alike(&a, &b);
    ctx.done().await;
}

#[tokio::test]
async fn a_missing_schema_is_not_found() {
    if !enabled() {
        return;
    }
    let db = postgres::connect(&conn(), Some(PASSWORD)).await.unwrap();
    let missing = schema_model(&db, DATABASE, "it_pg_sync_does_not_exist").await;
    assert!(matches!(missing, Err(AppError::NotFound(_))), "{missing:?}");
}

/// The values of `{s}.t` column `v` as text.
async fn values(ctx: &Ctx, schema: &str) -> Vec<String> {
    let c = ctx.db.get(Some(DATABASE)).await.unwrap();
    let rows = c
        .query(&format!("SELECT v::text FROM {schema}.t ORDER BY 1"), &[])
        .await
        .unwrap();
    c.release();
    rows.iter()
        .map(|r| r.try_get::<_, String>(0).unwrap())
        .collect()
}

/// Shrinks a column of B to A's type with `data` in it: the plan marks it red, and applying it
/// anyway either fails on a value that does not fit (nothing cut, nothing kept) or, when all
/// fit, keeps every value.
async fn shrink(name: &str, a_type: &str, b_type: &str, data: &str, fits: bool) {
    let a_sql = format!("CREATE TABLE {{s}}.t (v {a_type}, keep int)");
    let b_sql = format!(
        "CREATE TABLE {{s}}.t (v {b_type}, keep int); INSERT INTO {{s}}.t VALUES ({data}, 1)"
    );
    let Some(ctx) = Ctx::new(name, &a_sql, &b_sql).await else {
        return;
    };
    let (a, b) = ctx.models().await;
    let p = plan(&a, &b);
    assert_eq!(p.items.len(), 1, "{:?}", labels(&p));
    let it = &p.items[0];
    assert!(it.destructive, "{it:?}");
    assert!(
        it.warnings
            .iter()
            .any(|w| w.english().contains("lose or round")),
        "{:?}",
        it.warnings
    );
    let before = values(&ctx, &ctx.b).await;
    // What the user does after unticking nothing: all of it, red item included.
    let report = apply(&ctx.db, &a, &b, &ids(&p), &Job::default())
        .await
        .unwrap();
    let after = values(&ctx, &ctx.b).await;
    if fits {
        assert_eq!(report.error, None, "{:#?}", report.statements);
        assert_eq!(after, before, "no value is changed");
        let (a, b) = ctx.models().await;
        assert_alike(&a, &b);
    } else {
        assert!(report.error.is_some(), "{:#?}", report.statements);
        assert_eq!(after, before, "a value was cut");
        // Rolled back: B still has the type it had.
        assert_eq!(schema_model(&ctx.db, DATABASE, &ctx.b).await.unwrap(), b);
    }
    ctx.done().await;
}

#[tokio::test]
async fn shrinking_a_varchar_below_its_data_fails_instead_of_cutting() {
    shrink(
        "shrink_len",
        "varchar(5)",
        "varchar(20)",
        "'abcdefghij'",
        false,
    )
    .await;
}

#[tokio::test]
async fn changing_text_to_a_shorter_varchar_fails_instead_of_cutting() {
    shrink("shrink_text", "varchar(5)", "text", "'abcdefghij'", false).await;
}

#[tokio::test]
async fn shrinking_a_numeric_below_its_data_fails() {
    shrink(
        "shrink_num",
        "numeric(5,2)",
        "numeric(10,2)",
        "123456.78",
        false,
    )
    .await;
}

#[tokio::test]
async fn shrinking_a_column_that_still_fits_keeps_every_value() {
    shrink("shrink_fits", "varchar(5)", "varchar(20)", "'abc'", true).await;
    shrink("shrink_fits_text", "varchar(5)", "text", "'abc'", true).await;
}

#[tokio::test]
async fn view_options_are_synced_and_a_view_replaced_in_place_keeps_its_grants() {
    let a_sql = r#"
        CREATE TABLE {s}.t (id int PRIMARY KEY);
        CREATE VIEW {s}.secure WITH (security_invoker = true) AS SELECT id FROM {s}.t;
        CREATE VIEW {s}.checked WITH (check_option = cascaded) AS SELECT id FROM {s}.t WHERE id > 0;
        CREATE VIEW {s}.plain AS SELECT id FROM {s}.t;
    "#;
    let b_sql = r#"
        CREATE TABLE {s}.t (id int PRIMARY KEY);
        CREATE VIEW {s}.secure AS SELECT id FROM {s}.t;
        CREATE VIEW {s}.checked AS SELECT id FROM {s}.t WHERE id > 0;
        CREATE VIEW {s}.plain WITH (security_barrier = true) AS SELECT id FROM {s}.t;
        DROP ROLE IF EXISTS it_pg_sync_reader;
        CREATE ROLE it_pg_sync_reader;
        GRANT SELECT ON {s}.secure TO it_pg_sync_reader;
    "#;
    let Some(ctx) = Ctx::new("viewopts", a_sql, b_sql).await else {
        return;
    };
    let (a, b) = ctx.models().await;
    let secure = a.views.iter().find(|v| v.name == "secure").unwrap();
    assert_eq!(secure.options, ["security_invoker=true"]);
    let p = plan(&a, &b);
    assert_eq!(p.items.len(), 3, "{:?}", labels(&p));
    // Options only: replaced where it stands, so B's grant on it stays.
    let it = p
        .items
        .iter()
        .find(|i| i.label == "CREATE OR REPLACE VIEW \"secure\"")
        .unwrap();
    assert!(
        it.sql.contains("WITH (security_invoker=true)"),
        "{}",
        it.sql
    );
    let report = apply(&ctx.db, &a, &b, &ids(&p), &Job::default())
        .await
        .unwrap();
    assert_eq!(report.error, None, "{:#?}", report.statements);
    let (a, b) = ctx.models().await;
    assert_alike(&a, &b);
    let c = ctx.db.get(Some(DATABASE)).await.unwrap();
    let granted = c
        .query_one(
            &format!(
                "SELECT has_table_privilege('it_pg_sync_reader', '{}.secure', 'SELECT')",
                ctx.b
            ),
            &[],
        )
        .await
        .unwrap()
        .try_get::<_, bool>(0)
        .unwrap();
    c.release();
    assert!(granted, "the grant on a view replaced in place is kept");
    run(
        &ctx.db,
        &format!(
            "REVOKE ALL ON {}.secure FROM it_pg_sync_reader; DROP ROLE it_pg_sync_reader",
            ctx.b
        ),
    )
    .await;
    ctx.done().await;
}

#[tokio::test]
async fn a_table_someone_holds_fails_the_sync_after_the_lock_timeout_and_changes_nothing() {
    let a_sql = "CREATE TABLE {s}.t (id int, extra int)";
    let b_sql = "CREATE TABLE {s}.t (id int)";
    let Some(ctx) = Ctx::new("lock", a_sql, b_sql).await else {
        return;
    };
    let (a, b) = ctx.models().await;
    let p = plan(&a, &b);
    let holder = ctx.db.get(Some(DATABASE)).await.unwrap();
    holder
        .batch_execute(&format!(
            "BEGIN; LOCK TABLE {}.t IN ACCESS EXCLUSIVE MODE",
            ctx.b
        ))
        .await
        .unwrap();
    let started = std::time::Instant::now();
    let report = apply(&ctx.db, &a, &b, &ids(&p), &Job::default())
        .await
        .unwrap();
    let waited = started.elapsed();
    holder.batch_execute("ROLLBACK").await.unwrap();
    holder.release();
    assert!(
        report
            .error
            .as_deref()
            .is_some_and(|e| e.contains("lock timeout")),
        "{:?}",
        report.error
    );
    assert!(
        waited > std::time::Duration::from_secs(9) && waited < std::time::Duration::from_secs(30),
        "{waited:?}"
    );
    assert_eq!(schema_model(&ctx.db, DATABASE, &ctx.b).await.unwrap(), b);
    ctx.done().await;
}

/// What the plan of B → A holds after the ticked items ran, with the rest left alone.
async fn apply_ticked(ctx: &Ctx, p: &SyncPlan, labels: &[&str]) {
    let (a, b) = ctx.models().await;
    let ticked: Vec<String> = p
        .items
        .iter()
        .filter(|i| labels.contains(&i.label.as_str()))
        .map(|i| i.id.clone())
        .collect();
    assert_eq!(
        ticked.len(),
        labels.len(),
        "{labels:?} in {:?}",
        self::labels(p)
    );
    let report = apply(&ctx.db, &a, &b, &ticked, &Job::default())
        .await
        .unwrap();
    assert_eq!(report.error, None, "{:#?}", report.statements);
    assert!(!report.stale);
}

#[tokio::test]
async fn views_are_no_items_when_an_unticked_change_leaves_the_table_differing() {
    // The views read `id` and `name`; B's table has one more column, `extra`.
    let views = r#"
        CREATE VIEW {s}.v_items AS SELECT id, name FROM {s}.items;
        CREATE MATERIALIZED VIEW {s}.mv_items AS SELECT id FROM {s}.items;
        CREATE VIEW {s}.v_all AS SELECT * FROM {s}.v_items;
    "#;
    let a_sql = format!("CREATE TABLE {{s}}.items (id int PRIMARY KEY, name text); {views}");
    let b_sql =
        format!("CREATE TABLE {{s}}.items (id int PRIMARY KEY, name text, extra int); {views}");
    let Some(ctx) = Ctx::new("views_idle", &a_sql, &b_sql).await else {
        return;
    };
    let (a, b) = ctx.models().await;
    let p = plan(&a, &b);
    assert_eq!(labels(&p), ["DROP COLUMN \"extra\""], "{:?}", labels(&p));
    // Dropping a column no view reads leaves the views alone.
    assert!(!p.items[0].sql.contains("VIEW"), "{}", p.items[0].sql);
    ctx.done().await;
}

#[tokio::test]
async fn views_on_a_column_that_changes_go_around_it_only_when_it_is_ticked() {
    let views = r#"
        CREATE VIEW {s}.v_items AS SELECT id, qty FROM {s}.items;
        CREATE MATERIALIZED VIEW {s}.mv_items AS SELECT qty FROM {s}.items;
        CREATE VIEW {s}.v_top AS SELECT qty FROM {s}.v_items;
    "#;
    let a_sql =
        format!("CREATE TABLE {{s}}.items (id int PRIMARY KEY, qty bigint, extra int); {views}");
    let b_sql = format!(
        "CREATE TABLE {{s}}.items (id int PRIMARY KEY, qty integer, extra int, junk int); {views}"
    );
    let Some(ctx) = Ctx::new("views_around", &a_sql, &b_sql).await else {
        return;
    };
    let (a, b) = ctx.models().await;
    let p = plan(&a, &b);
    // The views are the same on both sides: only the two changes of the table are items.
    assert_eq!(
        labels(&p),
        ["ALTER COLUMN \"qty\" TYPE bigint", "DROP COLUMN \"junk\""],
        "{:?}",
        labels(&p)
    );
    let retype = &p.items[0];
    assert_eq!(retype.warnings.len(), 2, "{:?}", retype.warnings);
    assert!(
        retype.warnings[1]
            .english()
            .ends_with("mv_items, v_items, v_top."),
        "{:?}",
        retype.warnings[1].english()
    );
    // Not ticked, the views are not touched.
    let junk = p
        .items
        .iter()
        .find(|i| i.label == "DROP COLUMN \"junk\"")
        .unwrap();
    assert!(!junk.sql.contains("VIEW"), "{}", junk.sql);
    apply_ticked(&ctx, &p, &["DROP COLUMN \"junk\""]).await;
    let after = schema_model(&ctx.db, DATABASE, &ctx.b).await.unwrap();
    assert_eq!(after.views.len(), 3);
    // Ticked, they go and come back around the type change, in dependency order.
    let (a, b) = ctx.models().await;
    let p = plan(&a, &b);
    assert_eq!(labels(&p), ["ALTER COLUMN \"qty\" TYPE bigint"]);
    let report = apply(&ctx.db, &a, &b, &ids(&p), &Job::default())
        .await
        .unwrap();
    assert_eq!(report.error, None, "{:#?}", report.statements);
    let (a, b) = ctx.models().await;
    assert_alike(&a, &b);
    ctx.done().await;
}
