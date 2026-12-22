//! PostgreSQL result tools against the `postgres` service in dev/docker-compose.yml: where result
//! columns come from, the keys the grid menu follows, the SQL it copies and opens, and applying
//! the edits of a grid. Skipped unless DBIQUE_IT=1.
//!
//! Each test works in database `dbique`, in its own schema `it_pg_edit_<name>`, dropped first
//! and last.

use dbique_lib::db::Session;
use dbique_lib::db::mysql::ColumnKind;
use dbique_lib::db::mysql::tools::edit::{Change, KeyValue, NewCell, RowEdit};
use dbique_lib::db::mysql::tools::sql::{Condition, RowColumn, Statement};
use dbique_lib::db::postgres::Db;
use dbique_lib::db::postgres::tools::edit::{
    Origin, ReadOnly, apply, edit_info, preview_sql, row_sql, select_where,
};
use dbique_lib::db::postgres::tools::sources::{column_sources, table_keys};
use dbique_lib::store::{Connection, Kind};
use serde_json::{Value, json};
use tokio_postgres::SimpleQueryMessage;

const PASSWORD: &str = "dbique";
const DATABASE: &str = "dbique";

fn enabled() -> bool {
    std::env::var("DBIQUE_IT").is_ok_and(|v| v == "1")
}

fn conn() -> Connection {
    Connection {
        attached: Vec::new(),
        id: String::new(),
        name: "it-pg-edit".into(),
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

/// A session on database `dbique` with a schema of its own, made by `setup`; `{s}` stands for
/// the schema's name in every statement.
struct Ctx {
    session: Session,
    schema: String,
}

impl Ctx {
    async fn new(name: &str, setup: &[&str]) -> Option<Self> {
        if !enabled() {
            return None;
        }
        let session = Session::connect(&conn(), Some(PASSWORD)).await.unwrap();
        let ctx = Self {
            session,
            schema: format!("it_pg_edit_{name}"),
        };
        ctx.run("DROP SCHEMA IF EXISTS {s} CASCADE; CREATE SCHEMA {s}")
            .await;
        for sql in setup {
            ctx.run(sql).await;
        }
        Some(ctx)
    }

    fn db(&self) -> &Db {
        self.session.postgres().unwrap()
    }

    fn sql(&self, sql: &str) -> String {
        sql.replace("{s}", &self.schema)
    }

    /// Runs statements (any number) on a connection of the pool.
    async fn run(&self, sql: &str) {
        let c = self.db().get(Some(DATABASE)).await.unwrap();
        let out = c.batch_execute(&self.sql(sql)).await;
        c.release();
        out.unwrap_or_else(|e| panic!("{sql}: {e}"));
    }

    /// The rows of a query as the server writes them.
    async fn rows(&self, sql: &str) -> Vec<Vec<Option<String>>> {
        let c = self.db().get(Some(DATABASE)).await.unwrap();
        let out = c.simple_query(&self.sql(sql)).await;
        c.release();
        out.unwrap_or_else(|e| panic!("{sql}: {e}"))
            .into_iter()
            .filter_map(|m| match m {
                SimpleQueryMessage::Row(row) => Some(
                    (0..row.len())
                        .map(|i| row.try_get(i).unwrap().map(str::to_owned))
                        .collect(),
                ),
                _ => None,
            })
            .collect()
    }

    /// One cell, as text.
    async fn one(&self, sql: &str) -> String {
        self.rows(sql).await[0][0].clone().unwrap_or("NULL".into())
    }

    async fn done(self) {
        self.run("DROP SCHEMA IF EXISTS {s} CASCADE").await;
        self.session.close().await;
    }
}

/// Where each column of `sql`'s result comes from: schema, table, column and kind (the database
/// is always `dbique` when there is a table).
async fn sources(
    ctx: &Ctx,
    sql: &str,
) -> Vec<(Option<String>, Option<String>, Option<String>, ColumnKind)> {
    let c = ctx.db().get(Some(DATABASE)).await.unwrap();
    let statement = c.prepare(&ctx.sql(sql)).await.unwrap();
    let found = column_sources(&c, DATABASE, statement.columns()).await;
    c.release();
    found
        .unwrap()
        .into_iter()
        .map(|s| {
            assert_eq!(s.db.is_some(), s.table.is_some(), "{sql}");
            assert!(s.db.as_deref().is_none_or(|d| d == DATABASE));
            assert_eq!(
                s.alias, None,
                "PostgreSQL does not say which use of a table"
            );
            (s.schema, s.table, s.column, s.kind)
        })
        .collect()
}

fn from(ctx: &Ctx, table: &str, column: &str, kind: ColumnKind) -> Source {
    (
        Some(ctx.schema.clone()),
        Some(table.into()),
        Some(column.into()),
        kind,
    )
}

type Source = (Option<String>, Option<String>, Option<String>, ColumnKind);

fn computed(kind: ColumnKind) -> Source {
    (None, None, None, kind)
}

const ITEMS: &str = "CREATE DOMAIN {s}.pos AS int CHECK (VALUE > 0); \
     CREATE TABLE {s}.items (id int PRIMARY KEY, junk int, name text NOT NULL, note text, \
       qty int, price numeric(10,2), pic bytea, tags text[], meta jsonb, ok boolean, \
       at timestamptz, dom {s}.pos); \
     ALTER TABLE {s}.items DROP COLUMN junk";

#[tokio::test]
async fn sources_name_the_base_column_of_each_result_column() {
    use ColumnKind::{Binary, Number, Text};
    let setup = [
        ITEMS,
        "CREATE TABLE {s}.parent (id int PRIMARY KEY, label text)",
        "CREATE TABLE {s}.child (id int PRIMARY KEY, parent_id int REFERENCES {s}.parent(id), note text)",
        "CREATE VIEW {s}.v_items AS SELECT id, name FROM {s}.items",
    ];
    let Some(ctx) = Ctx::new("sources", &setup).await else {
        return;
    };

    // Aliases and expressions: the alias is the label, the base column is the source.
    assert_eq!(
        sources(
            &ctx,
            "SELECT id, name AS title, qty + 1 AS next, 1 AS one, count(*) OVER () AS n \
             FROM {s}.items"
        )
        .await,
        [
            from(&ctx, "items", "id", Number),
            from(&ctx, "items", "name", Text),
            computed(Number),
            computed(Number),
            computed(Number),
        ]
    );
    // Types decide the kind: bytea binary, numbers (and a domain over one) number, the rest text.
    assert_eq!(
        sources(
            &ctx,
            "SELECT pic, price, tags, meta, ok, at, dom, note FROM {s}.items"
        )
        .await
        .into_iter()
        .map(|s| s.3)
        .collect::<Vec<_>>(),
        [Binary, Number, Text, Text, Text, Text, Number, Text]
    );
    // A table alias, a join, a subquery and a CTE all lead back to the table's columns.
    assert_eq!(
        sources(&ctx, "SELECT x.id FROM {s}.items AS x").await,
        [from(&ctx, "items", "id", Number)]
    );
    assert_eq!(
        sources(
            &ctx,
            "SELECT i.id AS item, c.note, p.label FROM {s}.items i \
             JOIN {s}.child c ON c.id = i.id JOIN {s}.parent p ON p.id = c.parent_id"
        )
        .await,
        [
            from(&ctx, "items", "id", Number),
            from(&ctx, "child", "note", Text),
            from(&ctx, "parent", "label", Text),
        ]
    );
    let inner = [
        from(&ctx, "items", "id", Number),
        from(&ctx, "items", "name", Text),
    ];
    assert_eq!(
        sources(&ctx, "SELECT * FROM (SELECT id, name FROM {s}.items) s").await,
        inner
    );
    assert_eq!(
        sources(
            &ctx,
            "WITH s AS (SELECT id, name FROM {s}.items) SELECT * FROM s"
        )
        .await,
        inner
    );
    // A view names itself.
    assert_eq!(
        sources(&ctx, "SELECT * FROM {s}.v_items").await,
        [
            from(&ctx, "v_items", "id", Number),
            from(&ctx, "v_items", "name", Text),
        ]
    );
    assert_eq!(
        sources(&ctx, "SELECT 1 AS a, 'x'::text AS b").await,
        [computed(Number), computed(Text)]
    );
    // A set operation and an aggregate have no single base column.
    assert_eq!(
        sources(
            &ctx,
            "SELECT id FROM {s}.items UNION ALL SELECT id FROM {s}.parent"
        )
        .await[0]
            .1,
        None
    );
    assert_eq!(
        sources(&ctx, "SELECT max(id) FROM {s}.items").await,
        [computed(Number)]
    );
    ctx.done().await;
}

#[tokio::test]
async fn table_keys_are_the_row_key_and_foreign_keys_in_both_directions() {
    let setup = [
        "CREATE TABLE {s}.parent (id int PRIMARY KEY, label text)",
        "CREATE TABLE {s}.child (id int PRIMARY KEY, parent_id int, kind text, \
           CONSTRAINT child_parent_fk FOREIGN KEY (parent_id) REFERENCES {s}.parent(id) \
           ON DELETE CASCADE ON UPDATE SET NULL)",
        // Composite key, column order of the key, not the table.
        "CREATE TABLE {s}.pair (b int, a int, PRIMARY KEY (a, b))",
        "CREATE TABLE {s}.leg (id int PRIMARY KEY, a int, b int, \
           CONSTRAINT leg_pair_fk FOREIGN KEY (a, b) REFERENCES {s}.pair(a, b))",
        // No primary key: the smallest unique key whose columns are all NOT NULL.
        "CREATE TABLE {s}.uniq (nullable_u text UNIQUE, wide_a int NOT NULL, wide_b int NOT NULL, \
           code text NOT NULL, v int, UNIQUE (wide_a, wide_b), UNIQUE (code))",
        "CREATE TABLE {s}.partial (code text NOT NULL, v int)",
        "CREATE UNIQUE INDEX ON {s}.partial (code) WHERE v > 0",
        "CREATE UNIQUE INDEX ON {s}.partial (lower(code))",
        "CREATE TABLE {s}.nokey (a int, b text)",
        "CREATE VIEW {s}.v AS SELECT id FROM {s}.parent",
        "CREATE TABLE {s}.\"Mixed Case\" (\"ID\" int PRIMARY KEY, \"Ref\" int REFERENCES {s}.parent(id))",
    ];
    let Some(ctx) = Ctx::new("keys", &setup).await else {
        return;
    };
    let keys = async |table: &str| {
        let c = ctx.db().get(Some(DATABASE)).await.unwrap();
        let out = table_keys(&c, &ctx.schema, table).await;
        c.release();
        out.unwrap()
    };
    let schema = ctx.schema.as_str();

    let child = keys("child").await;
    assert_eq!(child.primary_key, ["id"]);
    assert!(child.referenced_by.is_empty());
    let [fk] = child.foreign_keys.as_slice() else {
        panic!("{:?}", child.foreign_keys);
    };
    assert_eq!(
        (
            fk.name.as_str(),
            fk.columns.as_slice(),
            fk.ref_schema.as_str(),
            fk.ref_table.as_str(),
            fk.ref_columns.as_slice(),
            fk.on_update.as_str(),
            fk.on_delete.as_str(),
        ),
        (
            "child_parent_fk",
            ["parent_id".to_string()].as_slice(),
            schema,
            "parent",
            ["id".to_string()].as_slice(),
            "SET NULL",
            "CASCADE",
        )
    );

    // Seen from the referenced table: the referencing table's columns, then the ones they point at.
    let parent = keys("parent").await;
    let mut referrers: Vec<_> = parent
        .referenced_by
        .iter()
        .map(|r| (r.table.as_str(), r.columns.clone(), r.ref_columns.clone()))
        .collect();
    referrers.sort();
    assert_eq!(
        referrers,
        [
            (
                "Mixed Case",
                vec!["Ref".to_string()],
                vec!["id".to_string()]
            ),
            (
                "child",
                vec!["parent_id".to_string()],
                vec!["id".to_string()]
            ),
        ]
    );
    assert!(parent.referenced_by.iter().all(|r| r.schema == schema));

    // A composite key lists its columns in key order, on both sides.
    assert_eq!(keys("pair").await.primary_key, ["a", "b"]);
    let leg = keys("leg").await;
    assert_eq!(leg.foreign_keys[0].columns, ["a", "b"]);
    assert_eq!(leg.foreign_keys[0].ref_columns, ["a", "b"]);
    let pair = keys("pair").await;
    assert_eq!(pair.referenced_by[0].columns, ["a", "b"]);

    assert_eq!(keys("uniq").await.primary_key, ["code"]);
    assert!(
        keys("partial").await.primary_key.is_empty(),
        "partial and expression indexes"
    );
    assert!(keys("nokey").await.primary_key.is_empty());
    assert!(keys("v").await.primary_key.is_empty());
    assert!(keys("missing").await.primary_key.is_empty());
    assert_eq!(keys("Mixed Case").await.primary_key, ["ID"]);
    ctx.done().await;
}

const EDITABLE: &str = "CREATE TABLE {s}.t (id int PRIMARY KEY, name text NOT NULL, note text)";

async fn info(
    ctx: &Ctx,
    table: &str,
    query: &str,
) -> dbique_lib::db::postgres::tools::edit::EditInfo {
    edit_info(
        ctx.db(),
        Some(DATABASE),
        &ctx.schema,
        table,
        &ctx.sql(query),
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn edit_info_tells_what_a_result_may_do() {
    let setup = [
        EDITABLE,
        "CREATE TABLE {s}.gen (id int GENERATED ALWAYS AS IDENTITY PRIMARY KEY, \
           by_default int GENERATED BY DEFAULT AS IDENTITY, x int, \
           doubled int GENERATED ALWAYS AS (x * 2) STORED)",
        "CREATE VIEW {s}.v AS SELECT id, name FROM {s}.t",
        "CREATE MATERIALIZED VIEW {s}.m AS SELECT id FROM {s}.t",
        "CREATE TABLE {s}.nokey (a int)",
    ];
    let Some(ctx) = Ctx::new("info", &setup).await else {
        return;
    };
    let plain = info(&ctx, "t", "SELECT * FROM {s}.t WHERE id > 0 ORDER BY id").await;
    assert_eq!(plain.read_only, None);
    assert_eq!(plain.key, ["id"]);
    assert_eq!(plain.nullable, ["note"]);
    assert!(plain.locked.is_empty());

    let gen_ = info(&ctx, "gen", "SELECT * FROM {s}.gen").await;
    assert_eq!(gen_.key, ["id"]);
    assert_eq!(
        gen_.locked,
        ["id", "doubled"],
        "BY DEFAULT identity can be written"
    );

    assert_eq!(
        info(&ctx, "nokey", "SELECT * FROM {s}.nokey")
            .await
            .key
            .len(),
        0
    );
    for (table, expected) in [
        ("v", ReadOnly::View),
        ("m", ReadOnly::Matview),
        ("gone", ReadOnly::Missing),
    ] {
        let q = format!("SELECT * FROM {{s}}.{table}");
        assert_eq!(
            info(&ctx, table, &q).await.read_only,
            Some(expected),
            "{table}"
        );
    }
    // The statement's shape: no join, even a self join, comma list, subquery source or CTE.
    for query in [
        "SELECT a.id, b.name FROM {s}.t a JOIN {s}.t b ON a.id = b.id",
        "SELECT a.id, b.name FROM {s}.t a, {s}.t b",
        "SELECT * FROM (SELECT * FROM {s}.t) s",
        "WITH s AS (SELECT * FROM {s}.t) SELECT * FROM s",
        "SELECT * FROM {s}.t UNION ALL SELECT * FROM {s}.t",
        "DELETE FROM {s}.t RETURNING *",
    ] {
        assert_eq!(
            info(&ctx, "t", query).await.read_only,
            Some(ReadOnly::Query),
            "{query}"
        );
    }
    ctx.done().await;
}

fn key(column: &str, kind: ColumnKind, value: Value) -> KeyValue {
    KeyValue {
        column: column.into(),
        kind,
        value,
    }
}

fn set(column: &str, kind: ColumnKind, value: Option<&str>) -> Change {
    Change {
        column: column.into(),
        kind,
        value: value.map(Into::into),
    }
}

fn update(key: Vec<KeyValue>, set: Vec<Change>) -> RowEdit {
    RowEdit {
        key,
        set,
        ..RowEdit::default()
    }
}

fn delete(key: Vec<KeyValue>) -> RowEdit {
    RowEdit {
        key,
        delete: true,
        ..RowEdit::default()
    }
}

fn insert(set: Vec<Change>) -> RowEdit {
    RowEdit {
        insert: true,
        set,
        ..RowEdit::default()
    }
}

async fn apply_edits(
    ctx: &Ctx,
    table: &str,
    edits: &[RowEdit],
) -> dbique_lib::error::Result<(u64, u64)> {
    apply(ctx.db(), Some(DATABASE), &ctx.schema, table, edits)
        .await
        .map(|r| (r.updated, r.deleted))
}

#[tokio::test]
async fn applying_edits_writes_every_type_and_finds_rows_by_their_original_key() {
    use ColumnKind::{Binary, Number, Text};
    let setup = [
        ITEMS,
        "INSERT INTO {s}.items (id, name) VALUES (1, 'a'), (2, 'b'), (3, 'c')",
        "CREATE TABLE {s}.big (id bigint PRIMARY KEY, v text)",
        "INSERT INTO {s}.big VALUES (9007199254740993, 'x'), (9007199254740992, 'y')",
        "CREATE TABLE {s}.blobs (k bytea PRIMARY KEY, v text)",
        "INSERT INTO {s}.blobs VALUES ('\\x00ff', 'x'), ('\\xff00', 'y')",
        "CREATE TABLE {s}.\"Mixed Case\" (\"ID\" text, \"Na\"\"me\" text, PRIMARY KEY (\"ID\"))",
        "INSERT INTO {s}.\"Mixed Case\" VALUES ('it''s', 'old')",
        "CREATE TABLE {s}.pair (a int, b text, v text, PRIMARY KEY (a, b))",
        "INSERT INTO {s}.pair VALUES (1, 'x', 'one'), (1, 'y', 'two')",
    ];
    let Some(ctx) = Ctx::new("apply", &setup).await else {
        return;
    };

    // One update through every type's text form; the key matches the original value.
    let row = update(
        vec![key("id", Number, json!(1))],
        vec![
            set("name", Text, Some("O'Brien \\ \n \"q\"")),
            set("note", Text, None),
            set("qty", Number, Some("12")),
            set("price", Number, Some("9.50")),
            set("pic", Binary, Some("0xdeadBEEF")),
            set("tags", Text, Some("{a,\"b c\",NULL}")),
            set("meta", Text, Some("{\"a\": [1, 2], \"s\": \"it's\"}")),
            set("ok", Text, Some("true")),
            set("at", Text, Some("2020-01-02 03:04:05+00")),
            set("dom", Number, Some("7")),
        ],
    );
    assert_eq!(
        apply_edits(
            &ctx,
            "items",
            &[row, delete(vec![key("id", Number, json!(3))])]
        )
        .await
        .unwrap(),
        (1, 1)
    );
    let got = ctx
        .rows(
            "SELECT name, note IS NULL, qty, price, encode(pic, 'hex'), tags::text, \
             meta::text, ok, at AT TIME ZONE 'UTC', dom FROM {s}.items WHERE id = 1",
        )
        .await;
    let got: Vec<&str> = got[0].iter().map(|c| c.as_deref().unwrap()).collect();
    assert_eq!(
        got,
        [
            "O'Brien \\ \n \"q\"",
            "t",
            "12",
            "9.50",
            "deadbeef",
            "{a,\"b c\",NULL}",
            "{\"a\": [1, 2], \"s\": \"it's\"}",
            "t",
            "2020-01-02 03:04:05",
            "7",
        ]
    );
    assert_eq!(
        ctx.one("SELECT string_agg(id::text, ',' ORDER BY id) FROM {s}.items")
            .await,
        "1,2"
    );

    // Keys: a bigint past 2^53 arrives as a string, a bytea as 0x…, quotes in names and values.
    assert_eq!(
        apply_edits(
            &ctx,
            "big",
            &[update(
                vec![key("id", Number, json!("9007199254740993"))],
                vec![set("v", Text, Some("changed"))],
            )]
        )
        .await
        .unwrap(),
        (1, 0)
    );
    assert_eq!(
        ctx.one("SELECT string_agg(v, ',' ORDER BY id) FROM {s}.big")
            .await,
        "y,changed"
    );
    assert_eq!(
        apply_edits(
            &ctx,
            "blobs",
            &[delete(vec![key("k", Binary, json!("0x00ff"))])]
        )
        .await
        .unwrap(),
        (0, 1)
    );
    assert_eq!(
        ctx.one("SELECT encode(k, 'hex') FROM {s}.blobs").await,
        "ff00"
    );
    assert_eq!(
        apply_edits(
            &ctx,
            "Mixed Case",
            &[update(
                vec![key("ID", Text, json!("it's"))],
                vec![set("Na\"me", Text, Some("new"))],
            )]
        )
        .await
        .unwrap(),
        (1, 0)
    );
    assert_eq!(
        ctx.one("SELECT \"Na\"\"me\" FROM {s}.\"Mixed Case\"").await,
        "new"
    );
    // A composite key needs every column.
    assert_eq!(
        apply_edits(
            &ctx,
            "pair",
            &[update(
                vec![key("a", Number, json!(1)), key("b", Text, json!("y"))],
                vec![set("v", Text, Some("TWO"))],
            )]
        )
        .await
        .unwrap(),
        (1, 0)
    );
    assert_eq!(
        ctx.one("SELECT string_agg(v, ',' ORDER BY b) FROM {s}.pair")
            .await,
        "one,TWO"
    );
    ctx.done().await;
}

/// (name, automatic, default, takes NULL) of a table's columns.
fn cells(columns: &[NewCell]) -> Vec<(&str, bool, Option<&str>, bool)> {
    columns
        .iter()
        .map(|c| (c.name.as_str(), c.auto, c.default.as_deref(), c.nullable))
        .collect()
}

#[tokio::test]
async fn new_rows_know_what_each_column_left_out_gets() {
    let setup = [
        "CREATE DOMAIN {s}.filled AS text DEFAULT 'dom' NOT NULL",
        "CREATE DOMAIN {s}.strict AS int NOT NULL",
        // Inherits the NOT NULL without saying so itself.
        "CREATE DOMAIN {s}.stricter AS {s}.strict CHECK (VALUE > 0)",
        "CREATE TABLE {s}.f (id int GENERATED ALWAYS AS IDENTITY PRIMARY KEY, \
           by_default int GENERATED BY DEFAULT AS IDENTITY, ser serial, req text NOT NULL, \
           note text, n int NOT NULL DEFAULT 5, at timestamptz DEFAULT now(), nul int DEFAULT NULL, \
           dbl int GENERATED ALWAYS AS (n * 2) STORED, dom {s}.filled, own {s}.filled DEFAULT 'own', \
           hid {s}.filled DEFAULT NULL, deep {s}.stricter)",
    ];
    let Some(ctx) = Ctx::new("facts", &setup).await else {
        return;
    };
    let f = info(&ctx, "f", "SELECT * FROM {s}.f").await;
    let found = cells(&f.columns);
    let sequence = found[2].2.unwrap();
    assert!(sequence.starts_with("nextval('"), "{sequence}");
    assert_eq!(
        found,
        [
            ("id", true, None, false),
            ("by_default", true, None, false),
            ("ser", true, Some(sequence), false),
            ("req", false, None, false),
            ("note", false, None, true),
            ("n", false, Some("5"), false),
            ("at", false, Some("now()"), true),
            ("nul", false, None, true),
            ("dbl", false, None, true),
            ("dom", false, Some("'dom'::text"), false),
            ("own", false, Some("'own'::text"), false),
            ("hid", false, None, false),
            ("deep", false, None, false),
        ]
    );
    assert_eq!(f.locked, ["id", "dbl"]);
    ctx.done().await;
}

#[tokio::test]
async fn new_rows_go_in_after_deletes_and_updates_and_the_preview_adds_the_same() {
    use ColumnKind::{Binary, Number, Text};
    let columns = "(id int GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, code varchar(5) NOT NULL UNIQUE, \
        name text DEFAULT 'none', pic bytea, n int NOT NULL DEFAULT 2, tags text[], \
        always int GENERATED ALWAYS AS IDENTITY, twice int GENERATED ALWAYS AS (n * 2) STORED)";
    let setup = [
        &format!("CREATE TABLE {{s}}.t {columns}"),
        &format!("CREATE TABLE {{s}}.twin {columns}"),
        "INSERT INTO {s}.t (code, name) VALUES ('a', 'one'), ('b', 'two')",
        "INSERT INTO {s}.twin (code, name) VALUES ('a', 'one'), ('b', 'two')",
        "CREATE TABLE {s}.free (id serial PRIMARY KEY, note text)",
        "CREATE TABLE {s}.skips (id int PRIMARY KEY)",
        "CREATE FUNCTION {s}.skip() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN NULL; END'",
        "CREATE TRIGGER skip BEFORE INSERT ON {s}.skips FOR EACH ROW EXECUTE FUNCTION {s}.skip()",
    ];
    let Some(ctx) = Ctx::new("insert", &setup).await else {
        return;
    };
    // Sent first, inserted last: 'a' and 'b' are free by then.
    let edits = [
        insert(vec![
            set("code", Text, Some("a")),
            set("name", Text, None),
            set("pic", Binary, Some("0x00FF")),
            set("tags", Text, Some("{x,\"y z\"}")),
        ]),
        insert(vec![
            set("code", Text, Some("b")),
            set("name", Text, Some("")),
            set("n", Number, Some("7")),
        ]),
        // BY DEFAULT identity: automatic, but it takes a value.
        insert(vec![
            set("id", Number, Some("50")),
            set("code", Text, Some("it's")),
        ]),
        update(
            vec![key("id", Number, json!(2))],
            vec![set("code", Text, Some("z"))],
        ),
        delete(vec![key("id", Number, json!(1))]),
    ];
    let report = apply(ctx.db(), Some(DATABASE), &ctx.schema, "t", &edits)
        .await
        .unwrap();
    assert_eq!((report.updated, report.deleted, report.inserted), (1, 1, 3));
    ctx.run(&preview_sql(&ctx.schema, "twin", &edits)).await;
    let dump = async |table: &str| {
        ctx.rows(&format!("SELECT * FROM {{s}}.{table} ORDER BY id"))
            .await
            .into_iter()
            .map(|row| {
                row.iter()
                    .map(|c| c.as_deref().unwrap_or("NULL"))
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect::<Vec<_>>()
    };
    let applied = dump("t").await;
    assert_eq!(
        applied,
        [
            "2|z|two|NULL|2|NULL|2|4",
            "3|a|NULL|\\x00ff|2|{x,\"y z\"}|3|4",
            "4|b||NULL|7|NULL|4|14",
            // Left out: neither NULL nor '', the default.
            "50|it's|none|NULL|2|NULL|5|4",
        ]
    );
    assert_eq!(dump("twin").await, applied);

    // The second new row fails: the delete and the first one are undone.
    for (bad, reason) in [
        (vec![set("code", Text, Some("z"))], "23505"),
        (vec![], "23502"),
        (vec![set("code", Text, Some("too long"))], "22001"),
        (
            vec![
                set("code", Text, Some("y")),
                set("always", Number, Some("1")),
            ],
            "428C9",
        ),
        (vec![set("gone", Text, Some("y"))], "no column gone"),
    ] {
        let batch = [
            delete(vec![key("id", Number, json!(3))]),
            insert(vec![set("code", Text, Some("new"))]),
            insert(bad),
        ];
        let message = apply_edits(&ctx, "t", &batch)
            .await
            .unwrap_err()
            .to_string();
        assert!(
            message.contains("New row 2: ") && message.contains(reason),
            "{message}"
        );
        assert_eq!(dump("t").await, applied);
    }
    let skipped = [insert(vec![set("id", Number, Some("1"))])];
    let message = apply_edits(&ctx, "skips", &skipped)
        .await
        .unwrap_err()
        .to_string();
    assert!(message.contains("New row 1: a trigger"), "{message}");

    // Nothing filled in is a row where nothing is required.
    apply_edits(&ctx, "free", &[insert(vec![])]).await.unwrap();
    ctx.run(&preview_sql(&ctx.schema, "free", &[insert(vec![])]))
        .await;
    assert_eq!(dump("free").await, ["1|NULL", "2|NULL"]);
    ctx.done().await;
}

#[tokio::test]
async fn a_failed_edit_changes_nothing_and_names_its_row() {
    use ColumnKind::{Number, Text};
    let setup = [
        EDITABLE,
        "INSERT INTO {s}.t VALUES (1, 'a', 'n1'), (2, 'b', 'n2'), (3, 'c', 'n3')",
        "CREATE TABLE {s}.gen (id int PRIMARY KEY, x int, doubled int GENERATED ALWAYS AS (x * 2) STORED)",
        "INSERT INTO {s}.gen (id, x) VALUES (1, 1)",
        "CREATE TABLE {s}.dup (a int, b int)",
        "INSERT INTO {s}.dup VALUES (1, 1), (1, 2)",
        "CREATE TABLE {s}.short (id int PRIMARY KEY, code varchar(3), n numeric(4,1))",
        "INSERT INTO {s}.short VALUES (1, 'abc', 1.5)",
    ];
    let Some(ctx) = Ctx::new("rollback", &setup).await else {
        return;
    };
    let snapshot = || {
        ctx.one("SELECT string_agg(id || ':' || name || ':' || coalesce(note, '-'), ',' ORDER BY id) FROM {s}.t")
    };
    let before = snapshot().await;
    let ok = update(
        vec![key("id", Number, json!(1))],
        vec![set("name", Text, Some("changed"))],
    );

    // Row 3 breaks NOT NULL: the earlier updates and the delete are undone.
    let err = apply_edits(
        &ctx,
        "t",
        &[
            ok,
            delete(vec![key("id", Number, json!(2))]),
            update(
                vec![key("id", Number, json!(3))],
                vec![set("name", Text, None)],
            ),
        ],
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(err.contains("Row 3") && err.contains("23502"), "{err}");
    assert_eq!(snapshot().await, before);

    // A row that is gone, or edited meanwhile by key: the whole batch stops at it.
    let err = apply_edits(
        &ctx,
        "t",
        &[
            update(
                vec![key("id", Number, json!(1))],
                vec![set("name", Text, Some("again"))],
            ),
            update(
                vec![key("id", Number, json!(99))],
                vec![set("name", Text, Some("x"))],
            ),
        ],
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(
        err.contains("Row 2") && err.contains("no row matches"),
        "{err}"
    );
    assert_eq!(snapshot().await, before);

    // A column the server will not write, a column that is gone, a type the text does not fit.
    for (table, edit, expected) in [
        (
            "gen",
            update(
                vec![key("id", Number, json!(1))],
                vec![set("doubled", Number, Some("5"))],
            ),
            "428C9",
        ),
        (
            "t",
            update(
                vec![key("id", Number, json!(1))],
                vec![set("gone", Text, Some("x"))],
            ),
            "no column gone",
        ),
        (
            "t",
            update(
                vec![key("id", Number, json!(1))],
                vec![set("id", Number, Some("not a number"))],
            ),
            "22P02",
        ),
    ] {
        let err = apply_edits(&ctx, table, &[edit])
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains(expected), "{err}");
    }
    assert_eq!(snapshot().await, before);
    assert_eq!(ctx.one("SELECT doubled FROM {s}.gen").await, "2");
    assert_eq!(
        ctx.one("SELECT code || ':' || n FROM {s}.short").await,
        "abc:1.5"
    );
    let fits = update(
        vec![key("id", Number, json!(1))],
        vec![
            set("code", Text, Some("ab")),
            set("n", Number, Some("2.25")),
        ],
    );
    assert_eq!(apply_edits(&ctx, "short", &[fits]).await.unwrap(), (1, 0));
    assert_eq!(
        ctx.one("SELECT code || ':' || n FROM {s}.short").await,
        "ab:2.3"
    );

    // A key that matches several rows is refused, not guessed at.
    let err = apply_edits(&ctx, "dup", &[delete(vec![key("a", Number, json!(1))])])
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("several rows"), "{err}");
    assert_eq!(ctx.one("SELECT count(*) FROM {s}.dup").await, "2");

    // Validation comes first, with no connection work.
    assert!(apply_edits(&ctx, "t", &[]).await.is_err());
    assert!(
        apply_edits(&ctx, "nope", &[delete(vec![key("id", Number, json!(1))])])
            .await
            .is_err()
    );
    ctx.done().await;
}

#[tokio::test]
async fn the_previewed_statements_run_and_do_what_apply_does() {
    use ColumnKind::{Binary, Number, Text};
    let setup = [
        ITEMS,
        "CREATE TABLE {s}.twin (LIKE {s}.items INCLUDING ALL)",
        "INSERT INTO {s}.items (id, name, pic, tags) VALUES (1, 'a', '\\x00ff', '{x,y}'), (2, 'b', NULL, NULL)",
        "INSERT INTO {s}.twin SELECT * FROM {s}.items",
    ];
    let Some(ctx) = Ctx::new("preview", &setup).await else {
        return;
    };
    let edits = vec![
        update(
            vec![key("id", Number, json!(1))],
            vec![
                set("name", Text, Some("O'Brien \\ \n")),
                set("note", Text, None),
                set("price", Number, Some("9.50")),
                set("pic", Binary, Some("0xdeadBEEF")),
                set("tags", Text, Some("{\"b c\"}")),
                set("meta", Text, Some("{\"k\": \"it's\"}")),
                set("ok", Text, Some("false")),
            ],
        ),
        delete(vec![key("id", Number, json!(2))]),
    ];
    // Apply to one table, run the preview on its twin: the same rows come out.
    apply_edits(&ctx, "items", &edits).await.unwrap();
    let preview = preview_sql(&ctx.schema, "twin", &edits);
    assert!(
        preview.contains("\"pic\" = '\\xdeadBEEF'::bytea"),
        "{preview}"
    );
    ctx.run(&preview).await;
    assert_eq!(
        ctx.one(
            "SELECT count(*) FROM ((SELECT * FROM {s}.items EXCEPT SELECT * FROM {s}.twin) \
             UNION ALL (SELECT * FROM {s}.twin EXCEPT SELECT * FROM {s}.items)) d"
        )
        .await,
        "0"
    );
    assert_eq!(ctx.one("SELECT count(*) FROM {s}.twin").await, "1");
    ctx.done().await;
}

fn origin(ctx: &Ctx, table: &str) -> Origin {
    Origin {
        database: DATABASE.into(),
        schema: ctx.schema.clone(),
        table: table.into(),
    }
}

fn columns(items: &[(&str, ColumnKind)]) -> Vec<RowColumn> {
    items
        .iter()
        .map(|(name, kind)| RowColumn {
            name: (*name).into(),
            kind: *kind,
        })
        .collect()
}

#[tokio::test]
async fn copied_row_statements_and_lookups_run() {
    use ColumnKind::{Binary, Number, Text};
    let setup = [
        ITEMS,
        "CREATE TABLE {s}.copy (LIKE {s}.items INCLUDING ALL)",
        "CREATE TABLE {s}.nokey (a int, b text)",
        "INSERT INTO {s}.nokey VALUES (1, 'x'), (1, 'x'), (2, NULL)",
        "INSERT INTO {s}.items (id, name, note, qty, price, pic, tags, meta, ok, at, dom) VALUES \
           (1, 'O''Brien \\ x', NULL, 5, 1.50, '\\xdead', '{a,\"b c\"}', '{\"k\": \"v\"}', true, '2020-01-02 03:04:05+00', 3), \
           (2, 'line' || chr(10) || 'two', '', -1, 0, '\\x', '{}', '[]', false, NULL, NULL)",
    ];
    let Some(ctx) = Ctx::new("sqltext", &setup).await else {
        return;
    };
    let cols = columns(&[
        ("id", Number),
        ("name", Text),
        ("note", Text),
        ("qty", Number),
        ("price", Number),
        ("pic", Binary),
        ("tags", Text),
        ("meta", Text),
        ("ok", Text),
        ("at", Text),
        ("dom", Number),
    ]);
    // The rows as the grid shows them: numbers, text, 0x… bytea, NULL, booleans.
    let rows: Vec<Vec<Value>> = vec![
        vec![
            json!(1),
            json!("O'Brien \\ x"),
            Value::Null,
            json!(5),
            json!("1.50"),
            json!("0xdead"),
            json!("{a,\"b c\"}"),
            json!("{\"k\": \"v\"}"),
            json!(true),
            json!("2020-01-02 03:04:05+00"),
            json!(3),
        ],
        vec![
            json!(2),
            json!("line\ntwo"),
            json!(""),
            json!(-1),
            json!("0.00"),
            json!("0x"),
            json!("{}"),
            json!("[]"),
            json!(false),
            Value::Null,
            Value::Null,
        ],
    ];
    let sql = async |statement, rows: &[Vec<Value>]| {
        row_sql(
            ctx.db(),
            statement,
            Some(&origin(&ctx, "items")),
            &cols,
            rows,
        )
        .await
        .unwrap()
    };

    // INSERT into a copy: the same rows back.
    let insert = sql(Statement::Insert, &rows).await.replace(
        &format!("\"{}\".\"items\"", ctx.schema),
        &format!("\"{}\".\"copy\"", ctx.schema),
    );
    ctx.run(&insert).await;
    assert_eq!(
        ctx.one(
            "SELECT count(*) FROM ((SELECT * FROM {s}.items EXCEPT SELECT * FROM {s}.copy) \
             UNION ALL (SELECT * FROM {s}.copy EXCEPT SELECT * FROM {s}.items)) d"
        )
        .await,
        "0"
    );
    // UPDATE writes the same values back: it matches by the primary key and changes no data.
    let update = sql(Statement::Update, &rows).await;
    assert!(
        update.contains("WHERE \"id\" = 1;") && !update.contains("ctid"),
        "{update}"
    );
    ctx.run(&update).await;
    // DELETE removes exactly those rows.
    ctx.run(&sql(Statement::Delete, &rows[..1]).await).await;
    assert_eq!(
        ctx.one("SELECT string_agg(id::text, ',') FROM {s}.items")
            .await,
        "2"
    );

    // Without a key, one of two identical rows goes.
    let rows = vec![vec![json!(1), json!("x")]];
    let cols = columns(&[("a", Number), ("b", Text)]);
    let nokey = origin(&ctx, "nokey");
    let delete = row_sql(ctx.db(), Statement::Delete, Some(&nokey), &cols, &rows)
        .await
        .unwrap();
    assert!(
        delete.starts_with("-- nokey has no primary or unique key"),
        "{delete}"
    );
    ctx.run(&delete).await;
    assert_eq!(ctx.one("SELECT count(*) FROM {s}.nokey").await, "2");
    let nulls = vec![vec![json!(2), Value::Null]];
    let delete = row_sql(ctx.db(), Statement::Delete, Some(&nokey), &cols, &nulls)
        .await
        .unwrap();
    ctx.run(&delete).await;
    assert_eq!(
        ctx.one("SELECT count(*) FROM {s}.nokey WHERE a = 1").await,
        "1"
    );
    assert_eq!(ctx.one("SELECT count(*) FROM {s}.nokey").await, "1");

    // INSERT needs no table; UPDATE and DELETE do.
    let loose = row_sql(ctx.db(), Statement::Insert, None, &cols, &rows)
        .await
        .unwrap();
    assert!(
        loose.starts_with("INSERT INTO \"table\" (\"a\", \"b\")"),
        "{loose}"
    );
    assert!(
        row_sql(ctx.db(), Statement::Delete, None, &cols, &rows)
            .await
            .is_err()
    );

    // Filters and key lookups: the SELECT runs and finds the row.
    let conditions = vec![
        Condition {
            column: "name".into(),
            kind: Text,
            value: json!("line\ntwo"),
            negate: false,
        },
        Condition {
            column: "note".into(),
            kind: Text,
            value: json!(null),
            negate: true,
        },
        Condition {
            column: "pic".into(),
            kind: Binary,
            value: json!("0x"),
            negate: false,
        },
        Condition {
            column: "qty".into(),
            kind: Number,
            value: json!(-1),
            negate: false,
        },
        Condition {
            column: "dom".into(),
            kind: Number,
            value: json!(null),
            negate: false,
        },
    ];
    let lookup = select_where(Some(ctx.schema.as_str()), "items", &conditions, 100).unwrap();
    assert_eq!(ctx.one(&lookup.replace("SELECT *", "SELECT id")).await, "2");
    let not = [Condition {
        column: "name".into(),
        kind: Text,
        value: json!("line\ntwo"),
        negate: true,
    }];
    assert_eq!(
        ctx.rows(&select_where(Some(ctx.schema.as_str()), "items", &not, 100).unwrap())
            .await
            .len(),
        0
    );
    ctx.done().await;
}

#[tokio::test]
async fn copied_statements_skip_what_the_server_will_not_write() {
    use ColumnKind::{Number, Text};
    let setup = [
        "CREATE TABLE {s}.qa_items (id int GENERATED ALWAYS AS IDENTITY PRIMARY KEY, \
           n int GENERATED BY DEFAULT AS IDENTITY, name text, qty int, \
           total int GENERATED ALWAYS AS (qty * 2) STORED)",
        "CREATE TABLE {s}.qa_copy (LIKE {s}.qa_items INCLUDING ALL)",
        "INSERT INTO {s}.qa_items (name, qty) VALUES ('a', 1), ('b', 2)",
    ];
    let Some(ctx) = Ctx::new("generated", &setup).await else {
        return;
    };
    // `select * from qa_items`, as the grid shows it.
    let cols = columns(&[
        ("id", Number),
        ("n", Number),
        ("name", Text),
        ("qty", Number),
        ("total", Number),
    ]);
    let rows = vec![
        vec![json!(1), json!(1), json!("a"), json!(1), json!(2)],
        vec![json!(2), json!(2), json!("b"), json!(2), json!(4)],
    ];
    let items = origin(&ctx, "qa_items");
    let sql = async |statement, origin: &Origin| {
        row_sql(ctx.db(), statement, Some(origin), &cols, &rows)
            .await
            .unwrap()
    };

    // INSERT: no generated column, the always-identity value kept, and it runs on a copy.
    let insert = sql(Statement::Insert, &items).await;
    assert!(
        insert.contains("(\"id\", \"n\", \"name\", \"qty\") OVERRIDING SYSTEM VALUE")
            && !insert.contains("total"),
        "{insert}"
    );
    ctx.run(&insert.replace("\"qa_items\"", "\"qa_copy\""))
        .await;
    assert_eq!(
        ctx.one(
            "SELECT count(*) FROM ((SELECT * FROM {s}.qa_items EXCEPT SELECT * FROM {s}.qa_copy) \
             UNION ALL (SELECT * FROM {s}.qa_copy EXCEPT SELECT * FROM {s}.qa_items)) d"
        )
        .await,
        "0"
    );
    // A selection without the always-identity column needs no override.
    let no_id = row_sql(
        ctx.db(),
        Statement::Insert,
        Some(&items),
        &cols[2..],
        &[vec![json!("c"), json!(3), json!(6)]],
    )
    .await
    .unwrap();
    assert!(!no_id.contains("OVERRIDING"), "{no_id}");
    ctx.run(&no_id).await;
    assert_eq!(
        ctx.one("SELECT name || ':' || total FROM {s}.qa_items WHERE name = 'c'")
            .await,
        "c:6"
    );

    // UPDATE: sets `n` (writable), `name` and `qty`; `id` is the key and `total` is not set.
    let update = sql(Statement::Update, &items).await;
    assert!(
        update.contains("SET \"n\" = 1,\n    \"name\" = 'a',\n    \"qty\" = 1\nWHERE \"id\" = 1;")
            && !update.contains("\"total\" ="),
        "{update}"
    );
    ctx.run(&update).await;
    ctx.run(&sql(Statement::Delete, &items).await).await;
    assert_eq!(ctx.one("SELECT count(*) FROM {s}.qa_items").await, "1");

    // Nothing writable selected: refused with a reason, not run as broken SQL.
    let generated_only = vec![vec![json!(1), json!(2)]];
    for statement in [Statement::Insert, Statement::Update] {
        let only = [
            columns(&[("id", Number), ("total", Number)]),
            columns(&[("total", Number)]),
        ];
        let err = row_sql(ctx.db(), statement, Some(&items), &only[0], &generated_only).await;
        if statement == Statement::Update {
            assert!(err.unwrap_err().to_string().contains("nothing to update"));
        } else {
            // `id` is writable with OVERRIDING, so INSERT stays valid with just it.
            err.unwrap();
            assert!(
                row_sql(
                    ctx.db(),
                    statement,
                    Some(&items),
                    &only[1],
                    &[vec![json!(2)]]
                )
                .await
                .unwrap_err()
                .to_string()
                .contains("nothing to insert")
            );
        }
    }
    ctx.done().await;
}
