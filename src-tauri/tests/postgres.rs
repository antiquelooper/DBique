//! PostgreSQL connections, the tree, values, scripts, paging, counting, cancelling, read-only
//! connections, TLS and the SSH tunnel, against the `postgres`, `postgres-tls` and `sshd`
//! services in dev/docker-compose.yml. Skipped unless DBIQUE_IT=1.
//!
//! The sample database `shop` is only read. Writing tests work in database `dbique`, each in its
//! own schema `it_pg_<name>`, dropped first and last.

use std::time::{Duration, Instant};

use dbique_lib::db::mysql::exec::{Runs, ScriptOptions, ScriptResult, Status};
use dbique_lib::db::postgres::exec::{cancel, count_rows, run_script};
use dbique_lib::db::postgres::{self, Db};
use dbique_lib::db::{ObjectKind, QueryResult, RESULT_BYTE_LIMIT, Session};
use dbique_lib::error::AppError;
use dbique_lib::store::{Connection, Kind, Ssh, SshAuth};
use serde_json::{Value, json};

const PASSWORD: &str = "dbique";
const CA: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../dev/tls/test-ca.pem");

fn enabled() -> bool {
    std::env::var("DBIQUE_IT").is_ok_and(|v| v == "1")
}

fn conn(port: u16, database: Option<&str>) -> Connection {
    Connection {
        attached: Vec::new(),
        id: String::new(),
        name: "it-pg".into(),
        folder_id: None,
        kind: Kind::Postgres,
        host: "127.0.0.1".into(),
        port,
        username: Some("postgres".into()),
        database: database.map(Into::into),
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

fn options(page_size: usize, page: usize, continue_on_error: bool) -> ScriptOptions {
    ScriptOptions {
        continue_on_error,
        page_size,
        page,
    }
}

fn statuses(r: &ScriptResult) -> Vec<Status> {
    r.outcomes.iter().map(|o| o.status).collect()
}

fn result(r: &ScriptResult, i: usize) -> &QueryResult {
    r.outcomes[i]
        .result
        .as_ref()
        .unwrap_or_else(|| panic!("statement {i}: {:?}", r.outcomes[i].error))
}

fn error(r: &ScriptResult, i: usize) -> String {
    r.outcomes[i]
        .error
        .as_ref()
        .unwrap_or_else(|| panic!("statement {i} did not fail"))
        .to_string()
}

async fn script(
    db: &Db,
    runs: &Runs,
    conn: &Connection,
    id: &str,
    database: &str,
    statements: &[&str],
    options: ScriptOptions,
) -> ScriptResult {
    let statements: Vec<String> = statements.iter().map(ToString::to_string).collect();
    run_script(db, runs, conn, id, Some(database), &statements, options)
        .await
        .unwrap_or_else(|e| panic!("{statements:?}: {e}"))
}

/// Runs a script with a `pg_sleep` and stops it half a second in.
async fn stop_a_sleep(db: &Db, conn: &Connection, database: &str) -> ScriptResult {
    let runs = Runs::default();
    let started = Instant::now();
    let (ran, stopped) = tokio::join!(
        script(
            db,
            &runs,
            conn,
            "sleep",
            database,
            &["SELECT pg_sleep(10)", "SELECT 2"],
            options(100, 0, true),
        ),
        async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            cancel(db, &runs, "sleep").await.unwrap()
        }
    );
    assert!(stopped);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    assert!(
        !cancel(db, &runs, "sleep").await.unwrap(),
        "nothing runs any more"
    );
    ran
}

/// A session on database `dbique` with the empty schema `it_pg_<name>` to write in.
struct Ctx {
    session: Session,
    conn: Connection,
    schema: String,
    runs: Runs,
}

impl Ctx {
    async fn new(name: &str) -> Option<Self> {
        Self::with(name, conn(35432, Some("dbique"))).await
    }

    async fn with(name: &str, conn: Connection) -> Option<Self> {
        if !enabled() {
            return None;
        }
        let writable = Connection {
            read_only: false,
            ..conn.clone()
        };
        let setup = Session::connect(&writable, Some(PASSWORD)).await.unwrap();
        let schema = format!("it_pg_{name}");
        for sql in [
            format!("DROP SCHEMA IF EXISTS {schema} CASCADE"),
            format!("CREATE SCHEMA {schema}"),
        ] {
            setup.execute(&writable, &sql, None).await.unwrap();
        }
        setup.close().await;
        Some(Self {
            session: Session::connect(&conn, Some(PASSWORD)).await.unwrap(),
            conn,
            schema,
            runs: Runs::default(),
        })
    }

    fn pg(&self) -> &Db {
        self.session.postgres().unwrap()
    }

    async fn sql(&self, query: &str) -> QueryResult {
        self.session
            .execute(&self.conn, query, None)
            .await
            .unwrap_or_else(|e| panic!("{query}: {e}"))
    }

    async fn script(&self, id: &str, statements: &[&str], options: ScriptOptions) -> ScriptResult {
        script(
            self.pg(),
            &self.runs,
            &self.conn,
            id,
            "dbique",
            statements,
            options,
        )
        .await
    }

    async fn done(self) {
        let writable = Connection {
            read_only: false,
            ..self.conn.clone()
        };
        let cleanup = Session::connect(&writable, Some(PASSWORD)).await.unwrap();
        let drop = format!("DROP SCHEMA IF EXISTS {} CASCADE", self.schema);
        cleanup.execute(&writable, &drop, None).await.unwrap();
        cleanup.close().await;
        self.session.close().await;
    }
}

#[tokio::test]
async fn connects_and_lists_databases_schemas_and_tables() {
    if !enabled() {
        return;
    }
    // No database: the user's own, `postgres`.
    let c = conn(35432, None);
    let session = Session::connect(&c, Some(PASSWORD)).await.unwrap();
    session.ping().await.unwrap();
    assert_eq!(
        session
            .execute(&c, "SELECT current_database()", None)
            .await
            .unwrap()
            .rows,
        [[json!("postgres")]]
    );

    let names = |nodes: &[dbique_lib::db::ObjectNode]| -> Vec<String> {
        nodes.iter().map(|n| n.name.clone()).collect()
    };
    let databases = session.list_objects(&c, &[], None).await.unwrap();
    let listed = names(&databases);
    assert!(listed.contains(&"shop".into()) && listed.contains(&"dbique".into()));
    assert!(
        !listed.iter().any(|d| d.starts_with("template")),
        "{listed:?}"
    );
    let shop = databases.iter().find(|n| n.name == "shop").unwrap();
    assert_eq!(
        (shop.kind, shop.leaf, shop.path.clone()),
        (ObjectKind::Database, false, vec!["shop".to_string()])
    );

    let schemas = session
        .list_objects(&c, &["shop".into()], None)
        .await
        .unwrap();
    assert_eq!(names(&schemas), ["analytics", "public"]);
    assert_eq!(schemas[1].kind, ObjectKind::Schema);
    assert_eq!(schemas[1].path, ["shop", "public"]);
    assert!(!schemas[1].leaf);

    let path = ["shop".to_string(), "public".to_string()];
    let tables = session.list_objects(&c, &path, None).await.unwrap();
    let shown: Vec<_> = tables
        .iter()
        .map(|n| (n.name.as_str(), n.meta.as_deref()))
        .collect();
    assert_eq!(
        shown,
        [
            ("events", None),
            ("mv_product_sales", Some("matview")),
            ("order_items", None),
            ("orders", None),
            ("page_views", None),
            ("products", None),
            ("type_samples", None),
            ("users", None),
            ("v_order_summary", Some("view")),
        ],
        "partitions stay behind their parent"
    );
    assert!(tables.iter().all(|n| n.kind == ObjectKind::Table && n.leaf));
    assert_eq!(tables[3].path, ["shop", "public", "orders"]);
    let filtered = session.list_objects(&c, &path, Some("ORD")).await.unwrap();
    assert_eq!(
        names(&filtered),
        ["order_items", "orders", "v_order_summary"]
    );
    let analytics = ["shop".to_string(), "analytics".to_string()];
    assert_eq!(
        names(&session.list_objects(&c, &analytics, None).await.unwrap()),
        ["daily_sales"]
    );

    // Completion names, the AI's schema and the MCP tools: names and types only.
    let pg = session.postgres().unwrap();
    let completion = postgres::schema_names(pg, "shop").await.unwrap();
    let daily = completion
        .tables
        .iter()
        .find(|t| t.name == "daily_sales")
        .unwrap();
    assert_eq!(daily.schema.as_deref(), Some("analytics"));
    assert_eq!(
        completion.tables[0].schema.as_deref(),
        Some("public"),
        "public comes first"
    );
    let users = completion
        .tables
        .iter()
        .find(|t| t.name == "users")
        .unwrap();
    assert_eq!(
        (
            users.columns[0].name.as_str(),
            users.columns[0].column_type.as_str()
        ),
        ("id", "integer")
    );
    let summary = session.schema_summary(&c, Some("shop")).await.unwrap();
    assert!(
        summary.contains("public.users(id integer, email character varying(255)"),
        "{summary}"
    );
    assert!(
        summary.contains("analytics.daily_sales(day date"),
        "{summary}"
    );
    assert!(!summary.contains("pg_catalog"), "{summary}");

    let listed = postgres::list_tables(pg, Some("shop")).await.unwrap();
    assert!(
        listed
            .items
            .iter()
            .any(|t| t.name == "public.users" && t.kind == "table")
    );
    assert!(
        listed
            .items
            .iter()
            .any(|t| t.name == "public.page_views" && t.kind == "partitioned table")
    );
    let orders = postgres::describe_table(pg, Some("shop"), "orders")
        .await
        .unwrap();
    assert_eq!(orders.columns.items[0].name, "id");
    assert_eq!(
        (
            orders.columns.items[0].key.as_str(),
            orders.columns.items[0].extra.as_str()
        ),
        ("PRI", "identity")
    );
    assert!(
        orders
            .indexes
            .iter()
            .any(|i| i.name == "idx_orders_status" && i.columns == ["status", "ordered_at"])
    );
    assert_eq!(orders.foreign_keys[0].ref_table, "public.users");
    assert_eq!(orders.foreign_keys[0].columns, ["user_id"]);
    assert!(matches!(
        postgres::describe_table(pg, Some("shop"), "analytics.nope").await,
        Err(AppError::NotFound(_))
    ));
    let plan = postgres::explain_plan(pg, Some("shop"), "SELECT * FROM orders WHERE id = 7;")
        .await
        .unwrap();
    assert!(plan.contains("Scan"), "{plan}");
    // The planner's estimates come from table statistics: not for the agent.
    assert!(!plan.contains("cost=") && !plan.contains("rows="), "{plan}");
    assert!(
        postgres::explain_plan(pg, Some("shop"), "DELETE FROM orders")
            .await
            .is_err()
    );
    session.close().await;
}

#[tokio::test]
async fn a_refused_login_says_why_without_the_password() {
    if !enabled() {
        return;
    }
    let Err(AppError::Connection(message)) =
        Session::connect(&conn(35432, None), Some("wrong-secret-xyz")).await
    else {
        panic!("a wrong password must not connect");
    };
    assert!(
        message.contains("28P01") && message.contains("password"),
        "{message}"
    );
    assert!(!message.contains("wrong-secret-xyz"), "{message}");

    let Err(AppError::Connection(message)) =
        Session::connect(&conn(35432, Some("no_such_db")), Some(PASSWORD)).await
    else {
        panic!("a missing database must not connect");
    };
    assert!(
        message.contains("3D000") && message.contains("no_such_db"),
        "{message}"
    );
}

// The seed's samples hold 3.14 and e's digits, which clippy takes for π and e.
#[allow(clippy::approx_constant)]
#[tokio::test]
async fn values_follow_the_column_types() {
    if !enabled() {
        return;
    }
    let c = conn(35432, Some("shop"));
    let session = Session::connect(&c, Some(PASSWORD)).await.unwrap();
    let r = session
        .execute(
            &c,
            "SELECT label, small_val, big_val, num_val, real_val, double_val, bool_val, bytea_val, \
             json_val, jsonb_val, uuid_val, date_val, tstz_val, interval_val, int_array, text_array, \
             enum_val, inet_val FROM type_samples ORDER BY id",
            None,
        )
        .await
        .unwrap();
    let row = |label: &str| -> &Vec<Value> { r.rows.iter().find(|row| row[0] == label).unwrap() };
    assert_eq!(
        row("typical")[1..],
        [
            json!(7),
            json!(42),
            json!("1234.5678901234"),
            json!(3.14),
            json!(2.718281828459045),
            json!(true),
            json!("0xdeadbeef"),
            json!("{\"nested\": {\"a\": [1, 2, 3]}, \"ok\": true}"),
            json!("{\"a\": 1, \"b\": 2}"),
            json!("a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11"),
            json!("2026-12-03"),
            json!("2026-12-03 04:45:01+00"),
            json!("1 day 02:03:04"),
            json!("{1,2,3}"),
            json!("{\"a b\",c,NULL}"),
            json!("happy"),
            json!("192.168.0.1/24"),
        ]
    );
    let beyond = row("beyond 2^53");
    assert_eq!(
        beyond[2],
        json!("9007199254740993"),
        "bigint past 2^53 stays exact"
    );
    assert_eq!(beyond[3], json!("12345678901234567890.0123456789"));
    assert_eq!(
        (&beyond[4], &beyond[5]),
        (&json!("NaN"), &json!("Infinity"))
    );
    assert_eq!((&beyond[6], &beyond[7]), (&json!(false), &json!("0x")));
    assert_eq!(row("extremes")[4], json!("-Infinity"));
    assert!(row("all null")[1..].iter().all(Value::is_null));

    // Both columns of a name show, and types the driver has no mapping for keep the server's text.
    let r = session
        .execute(
            &c,
            "SELECT u.id, o.id, point(1, 2), ROW(1, 'x'), '[1,5)'::int4range, 'users'::regclass \
             FROM users u JOIN orders o ON o.user_id = u.id ORDER BY o.id LIMIT 1",
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        r.columns,
        ["id", "id", "point", "row", "int4range", "regclass"]
    );
    assert_eq!(
        r.rows[0][2..],
        [
            json!("(1,2)"),
            json!("(1,x)"),
            json!("[1,5)"),
            json!("users")
        ]
    );
    session.close().await;
}

#[tokio::test]
async fn domains_and_extension_like_types_read_as_their_text() {
    let Some(ctx) = Ctx::new("types").await else {
        return;
    };
    let s = &ctx.schema;
    ctx.sql(&format!(
        "CREATE DOMAIN {s}.positive AS integer CHECK (VALUE > 0)"
    ))
    .await;
    ctx.sql(&format!("CREATE TYPE {s}.pair AS (a integer, b text)"))
        .await;
    let r = ctx
        .sql(&format!(
            "SELECT 7::{s}.positive, ROW(1, 'x')::{s}.pair, 'x'::name"
        ))
        .await;
    assert_eq!(r.rows, [[json!(7), json!("(1,x)"), json!("x")]]);
    ctx.done().await;
}

#[tokio::test]
async fn scripts_run_in_order_and_roll_back_what_they_leave_open() {
    let Some(ctx) = Ctx::new("script").await else {
        return;
    };
    let t = format!("{}.t", ctx.schema);
    let r = ctx
        .script(
            "script",
            &[
                &format!("SET search_path = {}", ctx.schema),
                "CREATE TABLE t (id int PRIMARY KEY, name text)",
                "INSERT INTO t VALUES (1, 'a'), (2, 'b'), (3, 'c')",
                // Session state carries over: the whole script has one connection.
                "CREATE TEMP TABLE tmp AS SELECT 2 AS n",
                "SELECT id, name FROM t WHERE id >= (SELECT n FROM tmp) ORDER BY id",
                "UPDATE t SET name = 'z' WHERE id = 1",
                "INSERT INTO t VALUES (4, 'd') RETURNING id, name",
            ],
            options(100, 0, false),
        )
        .await;
    assert_eq!(statuses(&r), vec![Status::Ok; 7]);
    assert!(!r.rolled_back && !r.cancelled);
    assert_eq!(result(&r, 2).affected, Some(3));
    assert_eq!(
        result(&r, 4).rows,
        [[json!(2), json!("b")], [json!(3), json!("c")]]
    );
    assert_eq!(result(&r, 5).affected, Some(1));
    assert_eq!(result(&r, 6).rows, [[json!(4), json!("d")]]);

    // Text holding two statements, psql commands and COPY streams run nothing.
    let r = ctx
        .script(
            "refused",
            &[
                &format!("INSERT INTO {t} VALUES (9, 'x'); DELETE FROM {t}"),
                "\\dt",
                "\\c shop",
                &format!("COPY {t} TO STDOUT"),
            ],
            options(100, 0, true),
        )
        .await;
    assert_eq!(statuses(&r), vec![Status::Error; 4]);
    assert!(
        error(&r, 0).contains("more than one statement"),
        "{}",
        error(&r, 0)
    );
    assert!(error(&r, 1).contains("psql") && error(&r, 1).contains("information_schema"));
    assert!(error(&r, 2).contains("database picker"), "{}", error(&r, 2));
    assert!(error(&r, 3).contains("STDOUT"), "{}", error(&r, 3));

    // The server's words: SQLSTATE, the line with a caret, the hint.
    let r = ctx
        .script(
            "error",
            &[&format!("SELECT nam\nFROM {t}")],
            options(100, 0, false),
        )
        .await;
    let message = error(&r, 0);
    assert!(
        message.starts_with("ERROR 42703: column \"nam\" does not exist"),
        "{message}"
    );
    assert!(
        message.contains("\nLINE 1: SELECT nam\n               ^"),
        "{message}"
    );
    assert!(message.contains("\nHINT: "), "{message}");

    // A transaction left open is rolled back and reported.
    let r = ctx
        .script(
            "open",
            &["BEGIN", &format!("INSERT INTO {t} VALUES (5, 'e')")],
            options(100, 0, false),
        )
        .await;
    assert_eq!(statuses(&r), [Status::Ok, Status::Ok]);
    assert!(r.rolled_back);
    // One an error aborted too; the statements after the error fail with the server's reason.
    let r = ctx
        .script(
            "aborted",
            &[
                "BEGIN",
                &format!("INSERT INTO {t} VALUES (6, 'f')"),
                "SELECT 1 / 0",
                "SELECT 1",
            ],
            options(100, 0, true),
        )
        .await;
    assert_eq!(
        statuses(&r),
        [Status::Ok, Status::Ok, Status::Error, Status::Error]
    );
    assert!(error(&r, 2).contains("22012"), "{}", error(&r, 2));
    assert!(error(&r, 3).contains("25P02"), "{}", error(&r, 3));
    assert!(r.rolled_back);
    // A committed one stays.
    let r = ctx
        .script(
            "committed",
            &[
                "BEGIN",
                &format!("INSERT INTO {t} VALUES (7, 'g')"),
                "COMMIT",
            ],
            options(100, 0, false),
        )
        .await;
    assert!(!r.rolled_back);
    assert_eq!(
        ctx.sql(&format!("SELECT array_agg(id ORDER BY id)::text FROM {t}"))
            .await
            .rows,
        [[json!("{1,2,3,4,7}")]]
    );
    ctx.done().await;
}

#[tokio::test]
async fn a_connection_comes_back_as_it_started() {
    let Some(ctx) = Ctx::new("reset").await else {
        return;
    };
    let r = ctx
        .script(
            "dirty",
            &[
                "SET application_name = 'left behind'",
                "CREATE TEMP TABLE tmp (x int)",
                "PREPARE p AS SELECT 1",
                "SELECT pg_backend_pid()",
            ],
            options(100, 0, false),
        )
        .await;
    let pid = result(&r, 3).rows[0][0].clone();
    // The reset runs once the script has given the connection back.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let r = ctx
        .script(
            "clean",
            &[
                "SELECT pg_backend_pid(), current_setting('application_name'), \
                 to_regclass('pg_temp.tmp') IS NULL, (SELECT count(*) FROM pg_prepared_statements WHERE from_sql)",
                // The statements the driver prepared for itself still work.
                &format!("CREATE TYPE {}.e AS ENUM ('a')", ctx.schema),
                &format!("SELECT 'a'::{}.e", ctx.schema),
            ],
            options(100, 0, false),
        )
        .await;
    assert_eq!(statuses(&r), vec![Status::Ok; 3]);
    assert_eq!(
        result(&r, 0).rows,
        // The reset puts back the name the app connects with, not what the script set.
        [[pid.clone(), json!("DBique"), json!(true), json!(0)]],
        "the same connection, reset"
    );
    assert_eq!(result(&r, 2).rows, [[json!("a")]]);

    // DISCARD drops the driver's own prepared statements too, the enum's lookup among them:
    // that connection is closed, and the next script's new types still resolve.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let r = ctx
        .script(
            "discard",
            &["SELECT pg_backend_pid()", "DISCARD ALL"],
            options(100, 0, false),
        )
        .await;
    assert_eq!(statuses(&r), [Status::Ok, Status::Ok]);
    assert_eq!(result(&r, 0).rows, [[pid.clone()]]);
    gone(&ctx, &pid).await;
    let r = ctx
        .script(
            "after discard",
            &[
                &format!("CREATE TYPE {}.e2 AS ENUM ('b')", ctx.schema),
                &format!("SELECT 'b'::{}.e2", ctx.schema),
            ],
            options(100, 0, false),
        )
        .await;
    assert_eq!(
        statuses(&r),
        [Status::Ok, Status::Ok],
        "{:?}",
        r.outcomes[1].error
    );
    ctx.done().await;
}

/// The server connection `pid` has ended.
async fn gone(ctx: &Ctx, pid: &Value) {
    tokio::time::sleep(Duration::from_millis(300)).await;
    let alive = ctx
        .sql(&format!(
            "SELECT count(*) FROM pg_stat_activity WHERE pid = {pid}"
        ))
        .await;
    assert_eq!(alive.rows, [[json!(0)]], "connection {pid} is still open");
}

#[tokio::test]
async fn an_error_after_the_rows_fails_the_statement() {
    let Some(ctx) = Ctx::new("late").await else {
        return;
    };
    let s = &ctx.schema;
    for sql in [
        format!("CREATE TABLE {s}.parent (id int PRIMARY KEY)"),
        format!(
            "CREATE TABLE {s}.child (parent_id int REFERENCES {s}.parent \
             DEFERRABLE INITIALLY DEFERRED)"
        ),
        format!("INSERT INTO {s}.parent SELECT generate_series(1, 1500)"),
        format!("INSERT INTO {s}.child VALUES (1500)"),
    ] {
        ctx.sql(&sql).await;
    }
    // The deferred check runs at commit, after all 1500 rows went out.
    let delete = format!("DELETE FROM {s}.parent RETURNING id");
    let r = ctx.script("late", &[&delete], options(100, 0, false)).await;
    assert_eq!(statuses(&r), [Status::Error]);
    assert!(error(&r, 0).contains("23503"), "{}", error(&r, 0));
    assert_eq!(
        ctx.sql(&format!("SELECT count(*) FROM {s}.parent"))
            .await
            .rows,
        [[json!(1500)]]
    );
    ctx.done().await;
}

#[tokio::test]
async fn reads_come_a_page_at_a_time_and_count() {
    let Some(ctx) = Ctx::new("pages").await else {
        return;
    };
    let shop = |id: &str, sql: &str, size: usize, page: usize| {
        let pg = ctx.pg();
        let runs = &ctx.runs;
        let conn = &ctx.conn;
        let (id, sql) = (id.to_string(), sql.to_string());
        async move {
            script(
                pg,
                runs,
                conn,
                &id,
                "shop",
                &[&sql],
                options(size, page, false),
            )
            .await
        }
    };
    let first = shop(
        "p0",
        "SELECT id FROM events ORDER BY id; -- all of them",
        100,
        0,
    )
    .await;
    let page = result(&first, 0).paging.clone().unwrap();
    assert_eq!(result(&first, 0).rows.len(), 100);
    assert_eq!(result(&first, 0).rows[0], [json!(1)]);
    assert!(page.has_more && page.total.is_none());

    let last = shop("p49", "SELECT id FROM events ORDER BY id", 100, 49).await;
    let page = result(&last, 0).paging.clone().unwrap();
    assert_eq!(result(&last, 0).rows[99], [json!(5000)]);
    assert_eq!((page.has_more, page.total), (false, Some(5000)));
    let past = shop("p50", "SELECT id FROM events ORDER BY id", 100, 50).await;
    assert!(result(&past, 0).rows.is_empty());
    assert_eq!(result(&past, 0).paging.as_ref().unwrap().total, None);

    // The statement's own LIMIT and order hold.
    let limited = shop(
        "lim",
        "SELECT id FROM events ORDER BY id DESC LIMIT 150",
        100,
        1,
    )
    .await;
    assert_eq!(result(&limited, 0).rows.len(), 50);
    assert_eq!(result(&limited, 0).rows[0], [json!(4900)]);
    assert_eq!(
        result(&limited, 0).paging.as_ref().unwrap().total,
        Some(150)
    );

    // Not a plain read: the whole result up to the cap, not a page.
    let t = format!("{}.t", ctx.schema);
    ctx.sql(&format!("CREATE TABLE {t} (id int)")).await;
    let r = ctx
        .script(
            "write",
            &[&format!(
                "INSERT INTO {t} SELECT g FROM generate_series(1, 1500) g RETURNING id"
            )],
            options(100, 0, false),
        )
        .await;
    assert_eq!(result(&r, 0).rows.len(), 1000);
    assert!(result(&r, 0).truncated && result(&r, 0).paging.is_none());
    assert_eq!(
        ctx.sql(&format!("SELECT count(*) FROM {t}")).await.rows,
        [[json!(1500)]],
        "ran once"
    );

    let pg = ctx.pg();
    assert_eq!(
        count_rows(pg, Some("shop"), "SELECT * FROM events;")
            .await
            .unwrap(),
        5000
    );
    assert_eq!(
        count_rows(pg, Some("shop"), "SELECT 1 AS a, 2 AS a")
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        count_rows(pg, Some("shop"), "TABLE orders").await.unwrap(),
        300
    );
    assert!(matches!(
        count_rows(pg, Some("dbique"), &format!("DELETE FROM {t} RETURNING id")).await,
        Err(AppError::Invalid(_))
    ));
    ctx.done().await;
}

#[tokio::test]
async fn results_stop_at_the_byte_budget_with_whole_rows() {
    let Some(ctx) = Ctx::new("bytes").await else {
        return;
    };
    // 100 rows of one 1,000,000-byte cell: the budget runs out inside row 68, which is kept.
    const CELL: usize = 1_000_000;
    let whole = RESULT_BYTE_LIMIT.div_ceil(CELL);
    let t = format!("{}.t", ctx.schema);
    ctx.sql(&format!("CREATE TABLE {t} (v text)")).await;
    let r = ctx
        .script(
            "bytes",
            &[
                &format!("SELECT repeat('x', {CELL}) FROM generate_series(1, 100)"),
                &format!(
                    "INSERT INTO {t} SELECT repeat('x', {CELL}) FROM generate_series(1, 100) \
                     RETURNING v"
                ),
            ],
            options(100, 0, false),
        )
        .await;
    let whole_rows = |q: &QueryResult| {
        q.rows.len() == whole && q.rows.iter().all(|r| r[0].as_str().unwrap().len() == CELL)
    };

    // A page the budget cut short: no next page reaches the rows past it.
    let read = result(&r, 0);
    assert!(
        whole_rows(read) && read.truncated,
        "{} rows",
        read.rows.len()
    );
    let paging = read.paging.as_ref().unwrap();
    assert!(!paging.has_more && paging.total.is_none());

    // A write is read to its end, keeping no more rows.
    let write = result(&r, 1);
    assert!(
        whole_rows(write) && write.truncated && write.paging.is_none(),
        "{} rows",
        write.rows.len()
    );
    assert_eq!(
        ctx.sql(&format!("SELECT count(*) FROM {t}")).await.rows,
        [[json!(100)]]
    );
    ctx.done().await;
}

/// The server processes among `pids` still connected, seen from `observer`.
async fn connected(observer: &Db, pids: &[i32]) -> Vec<i32> {
    let c = observer.get(None).await.unwrap();
    let rows = c
        .query(
            "SELECT pid FROM pg_stat_activity WHERE pid = ANY($1) ORDER BY pid",
            &[&pids],
        )
        .await
        .unwrap();
    c.release();
    rows.iter().map(|r| r.try_get(0).unwrap()).collect()
}

/// Over five minutes: `DBIQUE_IT=1 cargo test --test postgres -- --ignored`.
#[tokio::test]
#[ignore = "waits out the five-minute idle limit"]
async fn connections_idle_for_five_minutes_close_on_the_next_use() {
    if !enabled() {
        return;
    }
    let db = Db::new(&conn(35432, Some("dbique")), Some(PASSWORD)).unwrap();
    // A session of its own, so looking does not use the pools it looks at.
    let observer = Db::new(&conn(35432, Some("postgres")), Some(PASSWORD)).unwrap();
    let mut idle = Vec::new();
    for database in ["dbique", "shop"] {
        let c = db.get(Some(database)).await.unwrap();
        let row = c.query_one("SELECT pg_backend_pid()", &[]).await.unwrap();
        idle.push(row.try_get(0).unwrap());
        c.release();
    }
    idle.sort_unstable();
    tokio::time::sleep(Duration::from_secs(5 * 60 + 5)).await;
    // Only a use of the session looks at its pools.
    assert_eq!(connected(&observer, &idle).await, idle);

    // The periodic alive check is one: it closes both, the other database's too, and connects
    // anew instead of handing out the old one.
    postgres::ping(&db).await.unwrap();
    assert!(idle.iter().all(|&pid| !db.is_own_backend(pid)));
    let until = Instant::now() + Duration::from_secs(5);
    while !connected(&observer, &idle).await.is_empty() {
        assert!(Instant::now() < until, "{idle:?} stayed connected");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    db.close();
    observer.close();
}

#[tokio::test]
async fn stop_cancels_the_running_statement_and_its_transaction() {
    let Some(ctx) = Ctx::new("cancel").await else {
        return;
    };
    let t = format!("{}.t", ctx.schema);
    ctx.sql(&format!("CREATE TABLE {t} (id int)")).await;
    let insert = format!("INSERT INTO {t} VALUES (1)");
    let statements = [
        "SELECT pg_backend_pid()",
        "BEGIN",
        &insert,
        "SELECT pg_sleep(10)",
        "SELECT 2",
    ];
    let started = Instant::now();
    let (ran, stopped) = tokio::join!(
        ctx.script("slow", &statements, options(100, 0, true)),
        async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            cancel(ctx.pg(), &ctx.runs, "slow").await.unwrap()
        }
    );
    assert!(stopped);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    // The stopped statement says so, the next one never ran, even with continue on error.
    assert_eq!(
        statuses(&ran),
        [Status::Ok, Status::Ok, Status::Ok, Status::Cancelled]
    );
    assert!(ran.outcomes[3].error.is_none());
    assert!(ran.cancelled && ran.rolled_back);
    // A cancel request still on its way must not reach whoever borrows it next.
    gone(&ctx, &result(&ran, 0).rows[0][0]).await;
    assert_eq!(
        ctx.sql(&format!("SELECT count(*) FROM {t}")).await.rows,
        [[json!(0)]]
    );
    assert!(
        !cancel(ctx.pg(), &ctx.runs, "slow").await.unwrap(),
        "it already finished"
    );
    let after = ctx
        .script("after", &["SELECT 1"], options(100, 0, false))
        .await;
    assert_eq!(statuses(&after), [Status::Ok]);
    ctx.done().await;
}

#[tokio::test]
async fn read_only_refuses_writes_here_and_on_the_server() {
    let Some(ctx) = Ctx::with(
        "ro",
        Connection {
            read_only: true,
            ..conn(35432, Some("dbique"))
        },
    )
    .await
    else {
        return;
    };
    let s = ctx.schema.clone();
    let setup = Connection {
        read_only: false,
        ..ctx.conn.clone()
    };
    let writer = Session::connect(&setup, Some(PASSWORD)).await.unwrap();
    writer
        .execute(&setup, &format!("CREATE SEQUENCE {s}.seq"), None)
        .await
        .unwrap();
    writer.close().await;

    let statements = vec![format!("CREATE TABLE {s}.t (id int)")];
    let refused = run_script(
        ctx.pg(),
        &ctx.runs,
        &ctx.conn,
        "w",
        None,
        &statements,
        options(100, 0, false),
    )
    .await;
    assert!(matches!(refused, Err(AppError::Invalid(m)) if m.contains("read-only")));

    // nextval() writes but reads like a SELECT: the server refuses it.
    let nextval = format!("SELECT nextval('{s}.seq')");
    let r = ctx
        .script("server", &[&nextval], options(100, 0, false))
        .await;
    assert!(error(&r, 0).contains("25006"), "{}", error(&r, 0));

    // Lifted inside one script, read-only is back for the next.
    let r = ctx
        .script(
            "lifted",
            &[
                "SELECT set_config('default_transaction_read_only', 'off', false)",
                &nextval,
            ],
            options(100, 0, false),
        )
        .await;
    assert_eq!(statuses(&r), [Status::Ok, Status::Ok]);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let r = ctx
        .script("again", &[&nextval], options(100, 0, false))
        .await;
    assert!(error(&r, 0).contains("25006"), "{}", error(&r, 0));
    ctx.done().await;
}

/// What DBique says when the server asks for a login it does not offer: the server's own refusal
/// for a missing client certificate, the driver's for GSSAPI and SSPI. SSPI is a Windows-server
/// method, so a stand-in server asks for it: it answers the startup packet with that request.
#[tokio::test]
async fn logins_dbique_does_not_offer_fail_with_a_reason() {
    if !enabled() {
        return;
    }
    let tls = |user: &str| Connection {
        tls: true,
        tls_ca_file: Some(CA.into()),
        username: Some(user.into()),
        ..conn(35433, Some("postgres"))
    };
    let refusal = |c: Connection| async move {
        match Session::connect(&c, Some(PASSWORD)).await {
            Err(AppError::Connection(message)) => message,
            Err(e) => panic!("{:?}: not a connection error: {e}", c.username),
            Ok(_) => panic!("{:?} must not log in with a password", c.username),
        }
    };

    let message = refusal(tls("certuser")).await;
    assert!(message.contains("certificate"), "{message}");
    let message = refusal(tls("gssuser")).await;
    assert!(message.contains("not support"), "{message}");
    assert!(message.contains("GSSAPI"), "{message}");

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        use std::io::{Read, Write};
        let (mut socket, _) = listener.accept().unwrap();
        let mut len = [0; 4];
        socket.read_exact(&mut len).unwrap();
        let mut startup = vec![0; u32::from_be_bytes(len) as usize - 4];
        socket.read_exact(&mut startup).unwrap();
        // AuthenticationSSPI: 'R', length 8, request code 9.
        socket.write_all(b"R\0\0\0\x08\0\0\0\x09").unwrap();
    });
    let message = refusal(conn(port, Some("postgres"))).await;
    server.join().unwrap();
    assert!(message.contains("not support"), "{message}");
    assert!(message.contains("SSPI"), "{message}");
}

#[tokio::test]
async fn tls_trusts_the_given_ca_and_cancels_over_tls() {
    if !enabled() {
        return;
    }
    let base = conn(35433, None);
    let Err(AppError::Connection(message)) = Session::connect(&base, Some(PASSWORD)).await else {
        panic!("the server takes TLS connections only");
    };
    assert!(
        message.contains("no encryption") || message.contains("pg_hba"),
        "{message}"
    );

    let tls = Connection {
        tls: true,
        ..base.clone()
    };
    let Err(AppError::Connection(message)) = Session::connect(&tls, Some(PASSWORD)).await else {
        panic!("the system roots do not trust the test CA");
    };
    // The handshake error says why, not only that it failed.
    assert!(message.contains("certificate"), "{message}");

    let with_ca = Connection {
        tls_ca_file: Some(CA.into()),
        ..tls.clone()
    };
    let session = Session::connect(&with_ca, Some(PASSWORD))
        .await
        .unwrap_or_else(|e| panic!("with the CA file: {e}"));
    let r = session
        .execute(
            &with_ca,
            "SELECT ssl FROM pg_stat_ssl WHERE pid = pg_backend_pid()",
            None,
        )
        .await
        .unwrap();
    assert_eq!(r.rows, [[json!(true)]]);
    let ran = stop_a_sleep(session.postgres().unwrap(), &with_ca, "postgres").await;
    assert_eq!(statuses(&ran), [Status::Cancelled]);
    session.close().await;

    let skip = Connection {
        tls_skip_verify: true,
        ..tls.clone()
    };
    Session::connect(&skip, Some(PASSWORD))
        .await
        .unwrap_or_else(|e| panic!("without verification: {e}"))
        .close()
        .await;

    let not_pem = Connection {
        tls_ca_file: Some(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml").into()),
        ..tls
    };
    assert!(matches!(
        Session::connect(&not_pem, Some(PASSWORD)).await,
        Err(AppError::Invalid(_))
    ));
}

#[tokio::test]
async fn works_and_cancels_through_the_ssh_tunnel() {
    if !enabled() {
        return;
    }
    let target = Connection {
        host: "postgres".into(),
        port: 5432,
        ssh: Some(Ssh {
            host: "127.0.0.1".into(),
            port: 32222,
            username: "dbique".into(),
            auth: SshAuth::Password,
            key_path: None,
            verify_host_key: false,
            host_key: None,
            routed_host: None,
        }),
        ..conn(0, Some("shop"))
    };
    let (session, tunnel) = Session::connect_tunneled(&target, Some(PASSWORD), Some(PASSWORD))
        .await
        .unwrap();
    assert!(tunnel.is_some());
    let databases = session.list_objects(&target, &[], None).await.unwrap();
    assert!(databases.iter().any(|d| d.name == "dbique"));
    // Another database gets a pool of its own, through the same tunnel.
    let r = session
        .execute(&target, "SELECT current_database()", Some("dbique"))
        .await
        .unwrap();
    assert_eq!(r.rows, [[json!("dbique")]]);
    let ran = stop_a_sleep(session.postgres().unwrap(), &target, "shop").await;
    assert_eq!(statuses(&ran), [Status::Cancelled]);
    session.close().await;
    drop(tunnel);
}
