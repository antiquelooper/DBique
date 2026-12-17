//! PostgreSQL table tools against the `postgres` service in dev/docker-compose.yml: Table info
//! (columns, indexes, constraints, triggers, partitions, referencing keys, DDL), the DDL's round
//! trip, SQL generation, count, truncate, rename, drop, refresh of materialized views and
//! read-only connections. Skipped unless DBIQUE_IT=1. Writes only to database `dbique`, in the
//! schemas `it_pg_table_<name>`, dropped first and last.

use std::time::{Duration, Instant};

use dbique_lib::db::Session;
use dbique_lib::db::mysql::exec::Runs;
use dbique_lib::db::postgres::Db;
use dbique_lib::db::postgres::exec::cancel;
use dbique_lib::db::postgres::tools::table::{
    Generate, count_rows, drop_table, generate, refresh_matview, rename_table, table_details,
    truncate_table,
};
use dbique_lib::error::AppError;
use dbique_lib::store::{Connection, Kind};
use serde_json::Value;

const PASSWORD: &str = "dbique";
const DATABASE: &str = "dbique";

fn enabled() -> bool {
    std::env::var("DBIQUE_IT").is_ok_and(|v| v == "1")
}

fn conn(read_only: bool) -> Connection {
    Connection {
        attached: Vec::new(),
        id: String::new(),
        name: "it-pg-table".into(),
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
        read_only,
        auth_database: None,
        file: None,
        ssh: None,
    }
}

/// Runs `sql` (any number of statements) on a connection of `db`.
async fn batch(db: &Db, sql: &str) {
    let c = db.get(Some(DATABASE)).await.unwrap();
    let ran = c.batch_execute(sql).await;
    c.release();
    ran.unwrap_or_else(|e| panic!("{sql}: {e}"));
}

/// A session on `dbique` with the empty schema `it_pg_table_<name>`.
struct Ctx {
    session: Session,
    schema: String,
}

impl Ctx {
    async fn new(name: &str) -> Option<Self> {
        if !enabled() {
            return None;
        }
        let session = Session::connect(&conn(false), Some(PASSWORD))
            .await
            .unwrap();
        let schema = format!("it_pg_table_{name}");
        let ctx = Self { session, schema };
        batch(
            ctx.db(),
            &format!(
                "DROP SCHEMA IF EXISTS {s} CASCADE; CREATE SCHEMA {s}",
                s = ctx.schema
            ),
        )
        .await;
        Some(ctx)
    }

    fn db(&self) -> &Db {
        self.session.postgres().unwrap()
    }

    /// `sql` with `{s}` standing for the schema.
    async fn sql(&self, sql: &str) {
        batch(self.db(), &sql.replace("{s}", &self.schema)).await;
    }

    async fn details(&self, name: &str) -> dbique_lib::db::postgres::tools::table::TableDetails {
        table_details(self.db(), DATABASE, &self.schema, name)
            .await
            .unwrap_or_else(|e| panic!("{name}: {e}"))
    }

    async fn generate(&self, what: Generate, name: &str) -> String {
        generate(self.db(), DATABASE, &self.schema, name, what)
            .await
            .unwrap_or_else(|e| panic!("{name}: {e}"))
    }

    /// The first column of the only row of `sql` (`{s}` is the schema).
    async fn scalar(&self, sql: &str) -> i64 {
        let c = self.db().get(Some(DATABASE)).await.unwrap();
        let row = c.query_one(&sql.replace("{s}", &self.schema), &[]).await;
        c.release();
        row.unwrap().try_get::<_, i64>(0).unwrap()
    }

    /// The first column of the only row of `sql` as text (`{s}` is the schema).
    async fn string(&self, sql: &str) -> String {
        let c = self.db().get(Some(DATABASE)).await.unwrap();
        let row = c.query_one(&sql.replace("{s}", &self.schema), &[]).await;
        c.release();
        row.unwrap().try_get::<_, String>(0).unwrap()
    }

    async fn count(&self, name: &str) -> u64 {
        count_rows(self.db(), DATABASE, &self.schema, name)
            .await
            .unwrap()
    }

    async fn done(self) {
        batch(
            self.db(),
            &format!("DROP SCHEMA IF EXISTS {} CASCADE", self.schema),
        )
        .await;
        self.session.close().await;
    }
}

/// Identity, serial, foreign key, check, partial, covering and expression indexes, triggers (one
/// off), a partitioned table with partitions, views and an unlogged table: what the DDL and the
/// panel have to get right.
const SHOP: &str = r#"
CREATE TYPE {s}.mood AS ENUM ('sad', 'ok', 'happy');
CREATE FUNCTION {s}.touch() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END $$;
CREATE TABLE {s}.users (
  id integer GENERATED ALWAYS AS IDENTITY (START WITH 100 INCREMENT BY 5) PRIMARY KEY,
  email text NOT NULL UNIQUE,
  name varchar(40) COLLATE "C",
  mood {s}.mood NOT NULL DEFAULT 'ok',
  age int CONSTRAINT age_positive CHECK (age > 0),
  created timestamptz NOT NULL DEFAULT now(),
  score numeric(10,2),
  twice int GENERATED ALWAYS AS (age * 2) STORED
);
COMMENT ON TABLE {s}.users IS 'Registered ''users''';
COMMENT ON COLUMN {s}.users.email IS 'back\slash';
CREATE TABLE {s}.orders (
  id serial PRIMARY KEY,
  user_id integer NOT NULL REFERENCES {s}.users (id) ON DELETE CASCADE,
  total numeric NOT NULL DEFAULT 0,
  note text,
  seq bigint GENERATED BY DEFAULT AS IDENTITY,
  CONSTRAINT total_nonneg CHECK (total >= 0)
);
CREATE INDEX orders_user_idx ON {s}.orders (user_id) WHERE total > 0;
CREATE INDEX orders_note_idx ON {s}.orders (lower(note)) INCLUDE (total);
COMMENT ON INDEX {s}.orders_note_idx IS 'search';
CREATE TRIGGER orders_touch BEFORE INSERT OR UPDATE ON {s}.orders
  FOR EACH ROW EXECUTE FUNCTION {s}.touch();
CREATE TRIGGER orders_off AFTER DELETE ON {s}.orders
  FOR EACH ROW EXECUTE FUNCTION {s}.touch();
ALTER TABLE {s}.orders DISABLE TRIGGER orders_off;
CREATE TABLE {s}.events (
  id int, at date NOT NULL, kind text, PRIMARY KEY (id, at)
) PARTITION BY RANGE (at);
CREATE INDEX events_kind_idx ON {s}.events (kind);
CREATE TABLE {s}.events_2024 PARTITION OF {s}.events
  FOR VALUES FROM ('2024-01-01') TO ('2025-01-01');
CREATE TABLE {s}.events_rest PARTITION OF {s}.events DEFAULT;
CREATE UNLOGGED TABLE {s}.scratch (a int) WITH (fillfactor = 70);
CREATE VIEW {s}.big_orders WITH (security_barrier = true) AS
  SELECT id, total FROM {s}.orders WHERE total > 100;
COMMENT ON VIEW {s}.big_orders IS 'Orders over 100';
CREATE MATERIALIZED VIEW {s}.order_totals AS
  SELECT user_id, sum(total) AS total FROM {s}.orders GROUP BY user_id;
CREATE UNIQUE INDEX order_totals_user ON {s}.order_totals (user_id);
INSERT INTO {s}.users (email, age) VALUES ('a@x', 30), ('b@x', 40);
INSERT INTO {s}.orders (user_id, total) VALUES (100, 150), (100, 5), (105, 20);
INSERT INTO {s}.events (id, at, kind) VALUES (1, '2024-05-01', 'a'), (2, '2030-01-01', 'b');
REFRESH MATERIALIZED VIEW {s}.order_totals;
"#;

const RELATIONS: [&str; 7] = [
    "users",
    "orders",
    "events",
    "events_2024",
    "events_rest",
    "scratch",
    "big_orders",
];

fn text(v: &Value, key: &str) -> String {
    v[key]
        .as_str()
        .unwrap_or_else(|| panic!("{key}: {v}"))
        .into()
}

fn names(list: &Value, key: &str) -> Vec<String> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|item| text(item, key))
        .collect()
}

/// The details as JSON without what changes by itself (estimates and sizes).
fn stable(mut v: Value) -> Value {
    match &mut v {
        Value::Object(map) => {
            for key in ["rowsEstimate", "tableBytes", "indexBytes"] {
                map.remove(key);
            }
            map.values_mut().for_each(|x| *x = stable(x.take()));
        }
        Value::Array(items) => items.iter_mut().for_each(|x| *x = stable(x.take())),
        _ => {}
    }
    v
}

async fn json(ctx: &Ctx, name: &str) -> Value {
    stable(serde_json::to_value(ctx.details(name).await).unwrap())
}

#[tokio::test]
async fn table_info_lists_columns_keys_triggers_partitions_and_referrers() {
    let Some(ctx) = Ctx::new("info").await else {
        return;
    };
    ctx.sql(SHOP).await;
    let s = ctx.schema.clone();

    let users = json(&ctx, "users").await;
    assert_eq!(text(&users, "kind"), "table");
    assert_eq!(users["comment"], "Registered 'users'");
    let columns = &users["columns"];
    assert_eq!(
        names(columns, "name"),
        [
            "id", "email", "name", "mood", "age", "created", "score", "twice"
        ]
    );
    let by = |name: &str| {
        columns
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == name)
            .unwrap()
    };
    assert_eq!(by("id")["identity"], "always");
    assert_eq!(by("id")["primaryKey"], true);
    assert_eq!(by("email")["notNull"], true);
    assert_eq!(by("email")["comment"], "back\\slash");
    assert_eq!(by("name")["dataType"], "character varying(40)");
    assert_eq!(by("score")["dataType"], "numeric(10,2)");
    assert!(text(by("mood"), "default").starts_with("'ok'::"));
    assert_eq!(by("created")["default"], "now()");
    assert_eq!(by("twice")["generated"], "(age * 2)");
    assert_eq!(by("twice")["default"], Value::Null);
    let constraints = &users["constraints"];
    assert_eq!(
        names(constraints, "name"),
        ["users_pkey", "users_email_key", "age_positive"]
    );
    assert_eq!(
        names(constraints, "kind"),
        ["primary key", "unique", "check"]
    );
    assert_eq!(
        names(&users["indexes"], "name"),
        ["users_pkey", "users_email_key"]
    );
    assert_eq!(users["indexes"][0]["primary"], true);
    // The foreign key of `orders` points at this table.
    let referenced = &users["referencedBy"];
    assert_eq!(names(referenced, "name"), ["orders_user_id_fkey"]);
    assert_eq!(referenced[0]["table"], "orders");
    assert!(text(&referenced[0], "definition").contains("ON DELETE CASCADE"));
    let sized = ctx.details("users").await;
    assert!(
        sized.table_bytes.is_some_and(|n| n > 0),
        "{:?}",
        sized.table_bytes
    );
    assert!(sized.index_bytes.is_some_and(|n| n > 0));

    let orders = json(&ctx, "orders").await;
    assert_eq!(
        names(&orders["constraints"], "kind"),
        ["primary key", "foreign key", "check"]
    );
    let indexes = orders["indexes"].as_array().unwrap();
    let partial = indexes
        .iter()
        .find(|i| i["name"] == "orders_user_idx")
        .unwrap();
    assert_eq!(partial["predicate"], "(total > (0)::numeric)");
    let covering = indexes
        .iter()
        .find(|i| i["name"] == "orders_note_idx")
        .unwrap();
    assert_eq!(covering["columns"][0], "lower(note)");
    assert_eq!(covering["include"][0], "total");
    assert_eq!(covering["comment"], "search");
    let triggers = &orders["triggers"];
    assert_eq!(names(triggers, "name"), ["orders_off", "orders_touch"]);
    assert_eq!(names(triggers, "enabled"), ["disabled", "enabled"]);
    assert!(
        text(&triggers[1], "definition")
            .starts_with("CREATE TRIGGER orders_touch BEFORE INSERT OR UPDATE")
    );
    let seq = orders["columns"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "seq")
        .unwrap();
    assert_eq!(seq["identity"], "by default");

    let events = json(&ctx, "events").await;
    assert_eq!(text(&events, "kind"), "partitioned");
    assert_eq!(events["partitionKey"], "RANGE (at)");
    assert_eq!(
        names(&events["partitions"], "name"),
        ["events_2024", "events_rest"]
    );
    assert_eq!(
        names(&events["partitions"], "bound"),
        [
            "FOR VALUES FROM ('2024-01-01') TO ('2025-01-01')",
            "DEFAULT"
        ]
    );
    assert!(names(&events["indexes"], "name").contains(&"events_kind_idx".to_string()));
    let part = json(&ctx, "events_2024").await;
    assert_eq!(part["partitionOf"]["table"], "events");
    assert_eq!(
        part["partitionOf"]["bound"],
        "FOR VALUES FROM ('2024-01-01') TO ('2025-01-01')"
    );
    assert!(part["partitions"].as_array().unwrap().is_empty());

    let scratch = json(&ctx, "scratch").await;
    assert_eq!(scratch["unlogged"], true);

    let view = ctx.details("big_orders").await;
    assert_eq!(view.kind, "view");
    assert!(view.rows_estimate.is_none() && view.table_bytes.is_none());
    assert_eq!(
        view.columns
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        ["id", "total"]
    );
    assert_eq!(view.comment.as_deref(), Some("Orders over 100"));
    let matview = ctx.details("order_totals").await;
    assert_eq!(matview.kind, "matview");
    assert_eq!(matview.indexes.len(), 1);
    assert!(matview.indexes[0].unique);
    assert!(matview.table_bytes.is_some());

    assert!(matches!(
        table_details(ctx.db(), DATABASE, &s, "nope").await,
        Err(AppError::NotFound(_))
    ));
    ctx.done().await;
}

#[tokio::test]
async fn the_ddl_replays_into_equal_definitions() {
    let Some(ctx) = Ctx::new("ddl").await else {
        return;
    };
    ctx.sql(SHOP).await;
    let s = ctx.schema.clone();

    let mut before = Vec::new();
    for name in RELATIONS.iter().chain(&["order_totals"]) {
        before.push((*name, json(&ctx, name).await));
    }
    let users = text(&before[0].1, "ddl");
    for expected in [
        format!("CREATE TABLE \"{s}\".\"users\" ("),
        format!(
            "\"id\" integer NOT NULL GENERATED ALWAYS AS IDENTITY (SEQUENCE NAME \"{s}\".\"users_id_seq\" INCREMENT BY 5 START WITH 100)"
        ),
        "\"name\" character varying(40) COLLATE pg_catalog.\"C\"".into(),
        "GENERATED ALWAYS AS ((age * 2)) STORED".into(),
        "CONSTRAINT \"users_pkey\" PRIMARY KEY (id)".into(),
        "CONSTRAINT \"age_positive\" CHECK (age > 0)".into(),
        "COMMENT ON COLUMN".into(),
        "E'back\\\\slash'".into(),
    ] {
        assert!(users.contains(&expected), "{expected}\n{users}");
    }
    let orders = text(&before[1].1, "ddl");
    // The serial's sequence is created before the table and owned by its column.
    assert!(
        orders.starts_with(&format!(
            "CREATE SEQUENCE \"{s}\".\"orders_id_seq\" AS integer;"
        )),
        "{orders}"
    );
    assert!(orders.contains("OWNED BY"), "{orders}");
    assert!(
        orders.contains("ALTER TABLE") && orders.contains("FOREIGN KEY (user_id)"),
        "{orders}"
    );
    assert!(
        orders.contains("ALTER TABLE") && orders.contains("DISABLE TRIGGER \"orders_off\""),
        "{orders}"
    );
    let events = text(&before[2].1, "ddl");
    assert!(events.contains("PARTITION BY RANGE (at)"), "{events}");
    // A partitioned index is created for the partitions, not `ON ONLY`.
    assert!(!events.contains("ON ONLY"), "{events}");
    let partition = text(&before[3].1, "ddl");
    assert!(
        partition.contains("PARTITION OF") && partition.contains("FOR VALUES FROM"),
        "{partition}"
    );
    let scratch = text(&before[5].1, "ddl");
    assert!(
        scratch.contains("CREATE UNLOGGED TABLE") && scratch.contains("WITH (fillfactor=70)"),
        "{scratch}"
    );
    let view = text(&before[6].1, "ddl");
    assert!(view.contains("WITH (security_barrier=true) AS"), "{view}");
    let matview = text(&before[7].1, "ddl");
    assert!(
        matview.contains("CREATE MATERIALIZED VIEW") && matview.contains("WITH NO DATA;"),
        "{matview}"
    );
    assert!(
        matview.contains("CREATE UNIQUE INDEX order_totals_user"),
        "{matview}"
    );

    // Replay what the panel shows into an empty schema's worth of objects (the type and the
    // function are not tables, so they stay).
    ctx.sql("DROP MATERIALIZED VIEW {s}.order_totals; DROP VIEW {s}.big_orders; DROP TABLE {s}.users, {s}.orders, {s}.events, {s}.scratch CASCADE").await;
    for name in [
        "users",
        "orders",
        "events",
        "events_2024",
        "events_rest",
        "scratch",
        "big_orders",
        "order_totals",
    ] {
        let ddl = text(&before.iter().find(|(n, _)| *n == name).unwrap().1, "ddl");
        batch(ctx.db(), &ddl).await;
    }
    for (name, was) in &before {
        let now = json(&ctx, name).await;
        assert_eq!(&now, was, "{name} differs after replaying its DDL");
    }
    // The sequences work: identity keeps its start and step, serial counts from 1.
    ctx.sql("INSERT INTO {s}.users (email) VALUES ('c@x'), ('d@x'); INSERT INTO {s}.orders (user_id) VALUES (100)").await;
    assert_eq!(ctx.scalar("SELECT min(id)::int8 FROM {s}.users").await, 100);
    assert_eq!(ctx.scalar("SELECT max(id)::int8 FROM {s}.users").await, 105);
    assert_eq!(ctx.scalar("SELECT id::int8 FROM {s}.orders").await, 1);
    ctx.done().await;
}

/// A renamed table or column keeps the name its sequence got when it was made. The DDL names the
/// sequence, so the replayed table has the same one (the dump sets its value by that name).
#[tokio::test]
async fn identity_and_serial_sequences_keep_their_old_names_through_the_ddl() {
    let Some(ctx) = Ctx::new("renamed").await else {
        return;
    };
    ctx.sql(
        "CREATE TABLE {s}.old_t (old_id int GENERATED ALWAYS AS IDENTITY (START WITH 7), \
         old_serial serial, big bigint GENERATED BY DEFAULT AS IDENTITY);
         ALTER TABLE {s}.old_t RENAME TO new_t;
         ALTER TABLE {s}.new_t RENAME COLUMN old_id TO new_id;
         ALTER TABLE {s}.new_t RENAME COLUMN old_serial TO new_serial;
         ALTER SEQUENCE {s}.old_t_old_serial_seq RENAME TO moved_serial_seq;
         ALTER SEQUENCE {s}.old_t_big_seq RENAME TO moved_big_seq",
    )
    .await;
    let sequence_of = |column: &'static str| {
        format!("SELECT pg_get_serial_sequence('\"{{s}}\".\"new_t\"', '{column}')")
    };
    let names = async |ctx: &Ctx| {
        [
            ctx.string(&sequence_of("new_id")).await,
            ctx.string(&sequence_of("new_serial")).await,
            ctx.string(&sequence_of("big")).await,
        ]
    };
    let before = names(&ctx).await;
    let s = ctx.schema.clone();
    assert_eq!(
        before,
        [
            format!("{s}.old_t_old_id_seq"),
            format!("{s}.moved_serial_seq"),
            format!("{s}.moved_big_seq"),
        ]
    );
    let details = json(&ctx, "new_t").await;
    let ddl = text(&details, "ddl");
    assert!(
        ddl.contains(&format!(
            "IDENTITY (SEQUENCE NAME \"{s}\".\"old_t_old_id_seq\" START WITH 7)"
        )),
        "{ddl}"
    );

    ctx.sql("DROP TABLE {s}.new_t").await;
    batch(ctx.db(), &ddl).await;
    assert_eq!(names(&ctx).await, before);
    assert_eq!(json(&ctx, "new_t").await, details);
    // The start survived with the name: the first row gets 7.
    ctx.sql("INSERT INTO {s}.new_t DEFAULT VALUES").await;
    assert_eq!(ctx.scalar("SELECT new_id::int8 FROM {s}.new_t").await, 7);
    ctx.done().await;
}

#[tokio::test]
async fn generate_builds_templates_and_creates() {
    let Some(ctx) = Ctx::new("generate").await else {
        return;
    };
    ctx.sql(SHOP).await;
    let s = &ctx.schema;

    let select = ctx.generate(Generate::Select, "orders").await;
    assert!(
        select.starts_with("SELECT\n  \"id\",\n  \"user_id\""),
        "{select}"
    );
    assert!(
        select.ends_with(&format!("FROM \"{s}\".\"orders\"\nLIMIT 100;\n")),
        "{select}"
    );
    // The identity ALWAYS and generated columns take no value; the key is matched, not set.
    let insert = ctx.generate(Generate::Insert, "users").await;
    assert_eq!(
        insert,
        format!(
            "INSERT INTO \"{s}\".\"users\" (\"email\", \"name\", \"mood\", \"age\", \"created\", \"score\")\nVALUES (?, ?, ?, ?, ?, ?);\n"
        )
    );
    let update = ctx.generate(Generate::Update, "orders").await;
    assert!(
        update.contains("SET \"user_id\" = ?,\n    \"total\" = ?"),
        "{update}"
    );
    assert!(update.ends_with("WHERE \"id\" = ?;\n"), "{update}");
    let delete = ctx.generate(Generate::Delete, "events").await;
    assert!(
        delete.ends_with("WHERE \"id\" = ?\n  AND \"at\" = ?;\n"),
        "{delete}"
    );
    // No primary key: every column.
    let keyless = ctx.generate(Generate::Delete, "scratch").await;
    assert!(
        keyless.starts_with("-- No primary key") && keyless.ends_with("WHERE \"a\" = ?;\n"),
        "{keyless}"
    );
    // A view has no key but selects.
    assert!(
        ctx.generate(Generate::Select, "big_orders")
            .await
            .contains("FROM")
    );
    // CREATE is what Table info shows.
    for name in ["users", "big_orders", "order_totals"] {
        assert_eq!(
            ctx.generate(Generate::Create, name).await,
            ctx.details(name).await.ddl,
            "{name}"
        );
    }
    ctx.done().await;
}

#[tokio::test]
async fn count_truncate_rename_drop_and_refresh_work() {
    let Some(ctx) = Ctx::new("ops").await else {
        return;
    };
    ctx.sql(SHOP).await;
    let (db, s) = (ctx.db().clone(), ctx.schema.clone());

    assert_eq!(ctx.count("users").await, 2);
    assert_eq!(
        ctx.count("events").await,
        2,
        "a partitioned table counts its partitions"
    );
    assert_eq!(ctx.count("big_orders").await, 1);
    assert_eq!(ctx.count("order_totals").await, 2);

    // Refresh: the view is stale until it runs.
    ctx.sql("INSERT INTO {s}.orders (user_id, total) VALUES (105, 500)")
        .await;
    assert_eq!(ctx.count("order_totals").await, 2);
    let runs = Runs::default();
    refresh_matview(&db, &runs, "refresh", DATABASE, &s, "order_totals")
        .await
        .unwrap();
    assert_eq!(
        ctx.scalar("SELECT sum(total)::int8 FROM {s}.order_totals")
            .await,
        675
    );
    // Only a materialized view can be refreshed.
    let err = refresh_matview(&db, &runs, "r2", DATABASE, &s, "orders")
        .await
        .unwrap_err();
    assert!(err.to_string().contains("not a materialized view"), "{err}");

    // Cancel stops a slow refresh, which leaves the old rows.
    ctx.sql("CREATE FUNCTION {s}.nap() RETURNS int LANGUAGE sql AS $$ SELECT 1 FROM pg_sleep(10) $$; CREATE MATERIALIZED VIEW {s}.slow AS SELECT {s}.nap() AS a WITH NO DATA").await;
    let started = Instant::now();
    let (refreshed, stopped) = tokio::join!(
        refresh_matview(&db, &runs, "slow", DATABASE, &s, "slow"),
        async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            cancel(&db, &runs, "slow").await.unwrap()
        }
    );
    assert!(stopped);
    assert!(
        matches!(&refreshed, Err(AppError::Query(m)) if m == "Cancelled"),
        "{refreshed:?}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );

    // Truncate: a table a foreign key points at is refused with the server's reason.
    let err = truncate_table(&db, DATABASE, &s, "users")
        .await
        .unwrap_err();
    assert!(err.to_string().contains("foreign key"), "{err}");
    truncate_table(&db, DATABASE, &s, "orders").await.unwrap();
    assert_eq!(ctx.count("orders").await, 0);
    truncate_table(&db, DATABASE, &s, "events").await.unwrap();
    assert_eq!(ctx.count("events").await, 0);
    assert!(
        truncate_table(&db, DATABASE, &s, "big_orders")
            .await
            .is_err()
    );

    // Rename keeps the data, and the other objects follow it.
    rename_table(&db, DATABASE, &s, "users", "people")
        .await
        .unwrap();
    assert_eq!(ctx.count("people").await, 2);
    assert!(matches!(
        table_details(&db, DATABASE, &s, "users").await,
        Err(AppError::NotFound(_))
    ));
    assert_eq!(
        ctx.details("orders").await.constraints[1].definition,
        format!("FOREIGN KEY (user_id) REFERENCES {s}.people(id) ON DELETE CASCADE")
    );
    rename_table(&db, DATABASE, &s, "big_orders", "large")
        .await
        .unwrap();
    rename_table(&db, DATABASE, &s, "order_totals", "totals")
        .await
        .unwrap();
    assert_eq!(ctx.details("large").await.kind, "view");
    assert_eq!(ctx.details("totals").await.kind, "matview");
    for (from, to) in [
        ("people", "people"),
        ("people", "  "),
        ("people", &"x".repeat(64)[..]),
    ] {
        let err = rename_table(&db, DATABASE, &s, from, to).await.unwrap_err();
        assert!(matches!(err, AppError::Invalid(_)), "{to:?}: {err}");
    }
    let err = rename_table(&db, DATABASE, &s, "people", "orders")
        .await
        .unwrap_err();
    assert!(err.to_string().contains("already exists"), "{err}");

    // Drop picks the statement by what the object is; dependents stop it.
    let err = drop_table(&db, DATABASE, &s, "people").await.unwrap_err();
    assert!(err.to_string().contains("depend"), "{err}");
    drop_table(&db, DATABASE, &s, "large").await.unwrap();
    drop_table(&db, DATABASE, &s, "totals").await.unwrap();
    drop_table(&db, DATABASE, &s, "orders").await.unwrap();
    drop_table(&db, DATABASE, &s, "people").await.unwrap();
    drop_table(&db, DATABASE, &s, "events").await.unwrap();
    assert!(
        matches!(
            table_details(&db, DATABASE, &s, "events_2024").await,
            Err(AppError::NotFound(_))
        ),
        "the partitions went with it"
    );
    assert!(matches!(
        drop_table(&db, DATABASE, &s, "people").await,
        Err(AppError::NotFound(_))
    ));

    // The server's own schemas keep their tables.
    for schema in ["pg_catalog", "information_schema"] {
        for result in [
            truncate_table(&db, DATABASE, schema, "tables").await,
            drop_table(&db, DATABASE, schema, "tables").await,
            rename_table(&db, DATABASE, schema, "tables", "t").await,
        ] {
            assert!(
                matches!(&result, Err(AppError::Invalid(m)) if m.contains("system schema")),
                "{schema}: {result:?}"
            );
        }
    }
    ctx.done().await;
}

#[tokio::test]
async fn a_read_only_connection_reads_and_refuses_changes() {
    let Some(ctx) = Ctx::new("readonly").await else {
        return;
    };
    ctx.sql(SHOP).await;
    let s = ctx.schema.clone();
    let session = Session::connect(&conn(true), Some(PASSWORD)).await.unwrap();
    let db = session.postgres().unwrap();

    assert_eq!(
        table_details(db, DATABASE, &s, "users")
            .await
            .unwrap()
            .columns
            .len(),
        8
    );
    assert_eq!(count_rows(db, DATABASE, &s, "users").await.unwrap(), 2);
    assert!(
        generate(db, DATABASE, &s, "users", Generate::Insert)
            .await
            .is_ok()
    );
    let runs = Runs::default();
    let refused = [
        truncate_table(db, DATABASE, &s, "orders").await,
        drop_table(db, DATABASE, &s, "orders").await,
        rename_table(db, DATABASE, &s, "orders", "o").await,
        refresh_matview(db, &runs, "r", DATABASE, &s, "order_totals").await,
    ];
    for result in refused {
        let err = result.unwrap_err();
        assert!(err.to_string().contains("read-only"), "{err}");
    }
    assert_eq!(ctx.count("orders").await, 3);
    session.close().await;
    ctx.done().await;
}

#[tokio::test]
async fn a_foreign_table_is_marked_shown_replayed_and_dropped_as_one() {
    let Some(ctx) = Ctx::new("foreign").await else {
        return;
    };
    // file_fdw reads a file the server holds; /dev/null is an always empty one. The extension
    // goes in the test's schema, so dropping the schema removes it and the server with it.
    ctx.sql(
        "CREATE EXTENSION file_fdw SCHEMA {s};
         CREATE SERVER it_pg_table_srv FOREIGN DATA WRAPPER file_fdw;
         CREATE FOREIGN TABLE {s}.remote (id int NOT NULL, name text)
           SERVER it_pg_table_srv OPTIONS (filename '/dev/null', format 'csv');
         CREATE TABLE {s}.plain (a int)",
    )
    .await;
    let (db, s) = (ctx.db().clone(), ctx.schema.clone());

    let nodes = ctx
        .session
        .list_objects(&conn(false), &[DATABASE.into(), s.clone()], None)
        .await
        .unwrap();
    let meta = |name: &str| nodes.iter().find(|n| n.name == name).unwrap().meta.clone();
    assert_eq!(meta("remote").as_deref(), Some("foreign"));
    assert_eq!(meta("plain"), None);

    let before = json(&ctx, "remote").await;
    assert_eq!(text(&before, "kind"), "foreign");
    assert_eq!(names(&before["columns"], "name"), ["id", "name"]);
    let ddl = text(&before, "ddl");
    assert!(
        ddl.starts_with(&format!("CREATE FOREIGN TABLE \"{s}\".\"remote\" (")),
        "{ddl}"
    );
    assert!(
        ddl.contains(
            "SERVER \"it_pg_table_srv\" OPTIONS (\"filename\" '/dev/null', \"format\" 'csv')"
        ),
        "{ddl}"
    );
    assert_eq!(ctx.count("remote").await, 0);
    assert_eq!(ctx.generate(Generate::Create, "remote").await, ddl);

    // The DDL recreates it.
    ctx.sql("DROP FOREIGN TABLE {s}.remote").await;
    batch(&db, &ddl).await;
    assert_eq!(json(&ctx, "remote").await, before);

    // Drop says FOREIGN TABLE; Rename follows it.
    rename_table(&db, DATABASE, &s, "remote", "elsewhere")
        .await
        .unwrap();
    drop_table(&db, DATABASE, &s, "elsewhere").await.unwrap();
    assert!(matches!(
        table_details(&db, DATABASE, &s, "elsewhere").await,
        Err(AppError::NotFound(_))
    ));
    ctx.done().await;
}

#[tokio::test]
async fn waiting_for_a_lock_another_session_holds_is_bounded() {
    let Some(ctx) = Ctx::new("lock").await else {
        return;
    };
    ctx.sql(SHOP).await;
    let (db, s) = (ctx.db().clone(), ctx.schema.clone());
    let holder = db.get(Some(DATABASE)).await.unwrap();
    // A refresh holds the view's lock until its transaction ends (a matview cannot be LOCKed).
    holder
        .batch_execute(&format!(
            "BEGIN; REFRESH MATERIALIZED VIEW {s}.order_totals"
        ))
        .await
        .unwrap();
    let runs = Runs::default();
    let started = Instant::now();
    let (refreshed, renamed, dropped) = tokio::join!(
        refresh_matview(&db, &runs, "locked", DATABASE, &s, "order_totals"),
        rename_table(&db, DATABASE, &s, "order_totals", "renamed"),
        drop_table(&db, DATABASE, &s, "order_totals"),
    );
    let waited = started.elapsed();
    for result in [refreshed, renamed, dropped] {
        let err = result.unwrap_err();
        assert!(err.to_string().contains("lock timeout"), "{err}");
    }
    assert!(
        (Duration::from_secs(9)..Duration::from_secs(30)).contains(&waited),
        "{waited:?}"
    );
    // The holder lets go (the pool rolls it back); the view is untouched and works again.
    holder.release();
    refresh_matview(&db, &runs, "free", DATABASE, &s, "order_totals")
        .await
        .unwrap();
    ctx.done().await;
}
