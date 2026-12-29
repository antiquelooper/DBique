//! The MySQL features against a MariaDB server. Skipped unless DBIQUE_MARIADB=host:port is set
//! (the `mariadb` service of dev/docker-compose.yml is `127.0.0.1:33309`). Every test works in its
//! own `it_mariadb_<name>_a` / `_b` databases and `it_mariadb_<name>_*` accounts and drops them
//! first and last.
//!
//! MariaDB differs from MySQL where this app reads the catalog: `uca1400` collations without a
//! character set (a NULL where the code read a String, which used to abort the process), a ninth
//! `Progress` column in the process list, column defaults that are SQL text, password hashes in
//! `SHOW GRANTS`.

use dbique_lib::db::mysql::dump::{dump, dump_plan, restore, schema_ddl};
use dbique_lib::db::mysql::exec::Job;
use dbique_lib::db::mysql::schema_names;
use dbique_lib::db::mysql::tools::alter::{self, ColumnDefault};
use dbique_lib::db::mysql::tools::edit::{RowEdit, apply};
use dbique_lib::db::mysql::tools::sync::{self, SchemaDefs, SyncOptions};
use dbique_lib::db::mysql::tools::{self as tools, Generate, mariadb};
use dbique_lib::db::mysql::{describe_table, list_databases, list_objects, list_tables};
use dbique_lib::db::{QueryResult, Session};
use dbique_lib::store::{Connection, Kind};
use mysql_async::prelude::Queryable;
use serde_json::Value;

const PASSWORD: &str = "dbique";

/// `host:port` of the MariaDB under test.
fn server() -> Option<(String, u16)> {
    let value = std::env::var("DBIQUE_MARIADB").ok()?;
    let (host, port) = value.rsplit_once(':')?;
    Some((host.to_string(), port.parse().ok()?))
}

struct Ctx {
    session: Session,
    conn: Connection,
    a: String,
    b: String,
}

impl Ctx {
    async fn new(name: &str) -> Option<Self> {
        let (host, port) = server()?;
        let conn = Connection {
            attached: Vec::new(),
            id: String::new(),
            name: "it".into(),
            folder_id: None,
            kind: Kind::Mariadb,
            host,
            port,
            username: Some("root".into()),
            database: Some("mysql".into()),
            tls: false,
            tls_ca_file: None,
            tls_skip_verify: false,
            srv: false,
            production: false,
            read_only: false,
            auth_database: None,
            file: None,
            ssh: None,
        };
        let ctx = Self {
            session: Session::connect(&conn, Some(PASSWORD)).await.unwrap(),
            conn,
            a: format!("it_mariadb_{name}_a"),
            b: format!("it_mariadb_{name}_b"),
        };
        for db in [&ctx.a, &ctx.b] {
            ctx.sql("mysql", &format!("DROP DATABASE IF EXISTS {db}"))
                .await;
            ctx.sql("mysql", &format!("CREATE DATABASE {db}")).await;
        }
        Some(ctx)
    }

    fn pool(&self) -> &mysql_async::Pool {
        self.session.mysql().unwrap()
    }

    async fn sql(&self, db: &str, query: &str) -> QueryResult {
        self.session
            .execute(&self.conn, query, Some(db))
            .await
            .unwrap_or_else(|e| panic!("{query}: {e}"))
    }

    async fn many(&self, db: &str, statements: &[&str]) {
        for statement in statements {
            self.sql(db, statement).await;
        }
    }

    async fn rows(&self, query: &str) -> Vec<Vec<Value>> {
        self.sql("mysql", query).await.rows
    }

    async fn defs(&self, db: &str, with_create: bool) -> SchemaDefs {
        sync::load::schema_defs(self.pool(), db, None, with_create)
            .await
            .unwrap_or_else(|e| panic!("{db}: {e}"))
    }

    /// The catalog rows that say how `table`'s columns are declared, in column order.
    async fn columns(&self, db: &str, table: &str) -> Vec<Vec<Value>> {
        self.rows(&format!(
            "SELECT COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, COLUMN_DEFAULT, EXTRA, \
             GENERATION_EXPRESSION FROM information_schema.COLUMNS \
             WHERE TABLE_SCHEMA = '{db}' AND TABLE_NAME = '{table}' ORDER BY ORDINAL_POSITION"
        ))
        .await
    }

    /// Applies every item of the plan A → B to B; returns the statements that ran.
    async fn sync_b(&self) -> Vec<String> {
        let (a, b) = (
            self.defs(&self.a, true).await,
            self.defs(&self.b, false).await,
        );
        let options = SyncOptions::default();
        let plan = sync::plan(&a, &b, &options).unwrap();
        let ids: Vec<String> = plan.items.iter().map(|i| i.id.clone()).collect();
        let report = sync::apply::apply(
            self.pool(),
            &self.b,
            &a,
            &b,
            &options,
            &ids,
            &Job::default(),
        )
        .await
        .unwrap();
        assert_eq!(report.error, None, "{:?}", report.statements);
        report.statements
    }

    /// Comparing A with B again finds nothing to do.
    async fn assert_clean(&self) {
        let (a, b) = (
            self.defs(&self.a, true).await,
            self.defs(&self.b, false).await,
        );
        let plan = sync::plan(&a, &b, &SyncOptions::default()).unwrap();
        assert!(
            plan.items.is_empty(),
            "still differs: {:#?}",
            plan.items.iter().map(|i| &i.id).collect::<Vec<_>>()
        );
        assert_eq!(plan.script(&[]), "-- Already identical: nothing to sync.");
    }

    async fn done(self) {
        for db in [&self.a, &self.b] {
            self.sql("mysql", &format!("DROP DATABASE IF EXISTS {db}"))
                .await;
        }
        self.session.close().await;
    }
}

/// Every kind of default MariaDB reports in its own spelling.
const DEFAULTS_TABLE: &str = "CREATE TABLE defaults_t (\
    id INT NOT NULL AUTO_INCREMENT PRIMARY KEY, \
    plain VARCHAR(50) NULL DEFAULT 'x@y', \
    unset VARCHAR(50) NULL, \
    required VARCHAR(50) NOT NULL, \
    empty VARCHAR(50) NOT NULL DEFAULT '', \
    word VARCHAR(50) NULL DEFAULT 'NULL', \
    zero INT NOT NULL DEFAULT 0, \
    negative INT NULL DEFAULT -5, \
    explicit_null INT NULL DEFAULT NULL, \
    price DECIMAL(5,2) NOT NULL DEFAULT 1.50, \
    awkward VARCHAR(30) NULL DEFAULT 'it''s \\\\ \"q\" \\n x', \
    flags BIT(3) NULL DEFAULT b'101', \
    kind ENUM('a','b') NULL DEFAULT 'b', \
    made DATETIME NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP, \
    token VARCHAR(40) NULL DEFAULT (uuid()), \
    two INT NULL DEFAULT (1 + 1), \
    day DATE NULL DEFAULT (curdate()))";

#[tokio::test]
async fn mariadb_collations_without_a_character_set_do_not_abort_the_app() {
    let Some(ctx) = Ctx::new("collations").await else {
        return;
    };
    let without_charset = ctx
        .rows("SELECT COUNT(*) FROM information_schema.COLLATIONS WHERE CHARACTER_SET_NAME IS NULL")
        .await[0][0]
        .as_i64()
        .unwrap();

    let sets = tools::charsets(ctx.pool()).await.unwrap();
    let utf8mb4 = sets
        .iter()
        .find(|s| s.name == "utf8mb4")
        .expect("utf8mb4 is listed");
    assert!(
        utf8mb4.collations.contains(&utf8mb4.default_collation),
        "{utf8mb4:?}"
    );
    assert!(sets.iter().all(|s| !s.collations.is_empty()));
    if without_charset > 0 {
        // MariaDB 11.3+: the uca1400 collations come back under each character set they fit.
        assert!(
            utf8mb4
                .collations
                .iter()
                .any(|c| c == "utf8mb4_uca1400_ai_ci"),
            "{:?}",
            utf8mb4.collations
        );
        let server_default = ctx
            .rows("SELECT @@character_set_server, @@collation_server")
            .await;
        if server_default[0][0].as_str() == Some("utf8mb4") {
            assert_eq!(
                Value::from(utf8mb4.default_collation.clone()),
                server_default[0][1]
            );
        }
        // A database with such a collation is created as asked.
        let name = format!("{}_uca", ctx.a);
        ctx.sql("mysql", &format!("DROP DATABASE IF EXISTS {name}"))
            .await;
        tools::create_database(
            ctx.pool(),
            &name,
            Some("utf8mb4"),
            Some("utf8mb4_uca1400_ai_ci"),
        )
        .await
        .unwrap();
        let info = tools::database_info(ctx.pool(), &name).await.unwrap();
        assert_eq!(info.collation, "utf8mb4_uca1400_ai_ci");
        ctx.sql("mysql", &format!("DROP DATABASE {name}")).await;
    }
    ctx.done().await;
}

#[tokio::test]
async fn mariadb_process_list_reads_its_nine_columns() {
    let Some(ctx) = Ctx::new("processes").await else {
        return;
    };
    let list = tools::processlist(ctx.pool()).await.unwrap();
    let own = list
        .rows
        .iter()
        .find(|p| p.id == list.own_id)
        .expect("the listing connection is in the list");
    assert_eq!(own.command, "Query");
    assert_eq!(own.info.as_deref(), Some("SHOW FULL PROCESSLIST"));
    ctx.done().await;
}

#[tokio::test]
async fn mariadb_sync_converges_whatever_the_default_looks_like() {
    let Some(ctx) = Ctx::new("sync").await else {
        return;
    };
    // The case that was reported: a column with a string default added to B.
    ctx.many(
        &ctx.a,
        &[
            "CREATE TABLE users_t (id INT NOT NULL PRIMARY KEY, name VARCHAR(20) NOT NULL, \
           email VARCHAR(50) NULL DEFAULT 'x@y')",
        ],
    )
    .await;
    ctx.many(
        &ctx.b,
        &[
            "CREATE TABLE users_t (id INT NOT NULL PRIMARY KEY, name VARCHAR(20) NOT NULL, \
           legacy INT NULL)",
        ],
    )
    .await;
    let (a, b) = (ctx.defs(&ctx.a, true).await, ctx.defs(&ctx.b, false).await);
    let plan = sync::plan(&a, &b, &SyncOptions::default()).unwrap();
    let ids: Vec<String> = plan.items.iter().map(|i| i.id.clone()).collect();
    let script = plan.script(&ids);
    assert!(
        script.contains("ADD COLUMN `email` varchar(50) NULL DEFAULT 'x@y'"),
        "{script}"
    );
    let statements = ctx.sync_b().await;
    assert!(
        statements.iter().all(|s| !s.contains("\\'x@y")),
        "{statements:?}"
    );
    let created = ctx.sql(&ctx.b, "SHOW CREATE TABLE users_t").await.rows[0][1]
        .as_str()
        .unwrap()
        .to_string();
    assert!(created.contains("DEFAULT 'x@y'"), "{created}");
    assert!(!created.contains("'''x@y'''"), "{created}");
    ctx.assert_clean().await;

    // Every other default: added to B, changed in B, and read back the same on both sides.
    ctx.many(&ctx.a, &[DEFAULTS_TABLE]).await;
    ctx.many(
        &ctx.b,
        &[
            "CREATE TABLE defaults_t (id INT NOT NULL AUTO_INCREMENT PRIMARY KEY, \
           plain VARCHAR(50) NOT NULL DEFAULT 'old', zero INT NOT NULL DEFAULT 7, \
           price DECIMAL(5,2) NULL DEFAULT 9.99)",
        ],
    )
    .await;
    ctx.sync_b().await;
    assert_eq!(
        ctx.columns(&ctx.a, "defaults_t").await,
        ctx.columns(&ctx.b, "defaults_t").await
    );
    ctx.assert_clean().await;

    // The same table as the editor reads it: defaults are values, not SQL text.
    let def = alter::load::table_def(ctx.pool(), &ctx.a, "defaults_t")
        .await
        .unwrap();
    let default = |name: &str| {
        def.columns
            .iter()
            .find(|c| c.name == name)
            .unwrap()
            .default
            .clone()
    };
    assert_eq!(default("plain"), ColumnDefault::Literal("x@y".into()));
    assert_eq!(default("unset"), ColumnDefault::Null);
    assert_eq!(default("required"), ColumnDefault::Absent);
    assert_eq!(default("word"), ColumnDefault::Literal("NULL".into()));
    assert_eq!(
        default("awkward"),
        ColumnDefault::Literal("it's \\ \"q\" \n x".into())
    );
    assert!(matches!(default("token"), ColumnDefault::Expr(_)));
    // Saving the table as it was changes nothing; changing one default changes just that.
    let same = alter::apply::preview(ctx.pool(), &ctx.a, "defaults_t", &def, &def)
        .await
        .unwrap();
    assert!(same.sql.is_empty(), "{}", same.sql);
    let mut edited = def.clone();
    edited
        .columns
        .iter_mut()
        .find(|c| c.name == "plain")
        .unwrap()
        .default = ColumnDefault::Literal("a'b".into());
    let preview = alter::apply::preview(ctx.pool(), &ctx.a, "defaults_t", &def, &edited)
        .await
        .unwrap();
    assert!(preview.sql.contains("DEFAULT 'a\\'b'"), "{}", preview.sql);
    alter::apply::apply(ctx.pool(), &ctx.a, "defaults_t", &def, &edited)
        .await
        .unwrap();
    let after = alter::load::table_def(ctx.pool(), &ctx.a, "defaults_t")
        .await
        .unwrap();
    assert_eq!(
        after
            .columns
            .iter()
            .find(|c| c.name == "plain")
            .unwrap()
            .default,
        ColumnDefault::Literal("a'b".into())
    );
    ctx.done().await;
}

#[tokio::test]
async fn mariadb_sync_reads_and_writes_ref_system_id() {
    let Some(ctx) = Ctx::new("srid").await else {
        return;
    };
    // MariaDB's SRID shows in neither COLUMNS nor SHOW CREATE TABLE, only in GEOMETRY_COLUMNS.
    ctx.many(
        &ctx.a,
        &["CREATE TABLE place (id INT NOT NULL PRIMARY KEY, at POINT REF_SYSTEM_ID=4326 NOT NULL)"],
    )
    .await;
    ctx.many(
        &ctx.b,
        &["CREATE TABLE place (id INT NOT NULL PRIMARY KEY, at POINT NOT NULL)"],
    )
    .await;
    let a = ctx.defs(&ctx.a, false).await;
    assert!(a.srids);
    assert_eq!(a.tables[0].def.columns[1].srid, Some(4326));
    assert_eq!(
        ctx.defs(&ctx.b, false).await.tables[0].def.columns[1].srid,
        None
    );
    let ran = ctx.sync_b().await;
    assert!(
        ran.iter().any(|s| s.contains("REF_SYSTEM_ID=4326")),
        "{ran:?}"
    );
    ctx.assert_clean().await;
    ctx.done().await;
}

#[tokio::test]
async fn mariadb_generated_user_script_carries_no_credentials() {
    let Some(ctx) = Ctx::new("users").await else {
        return;
    };
    let accounts = [
        (
            "it_mariadb_users_pw",
            "localhost",
            "IDENTIFIED BY 'secret-1'",
        ),
        (
            "it_mariadb_users_ssl",
            "%",
            "IDENTIFIED BY 'secret-2' REQUIRE SSL",
        ),
        ("it_mariadb_users_sock", "%", "IDENTIFIED VIA unix_socket"),
    ];
    for (user, host, how) in accounts {
        ctx.sql("mysql", &format!("DROP USER IF EXISTS '{user}'@'{host}'"))
            .await;
        ctx.sql("mysql", &format!("CREATE USER '{user}'@'{host}' {how}"))
            .await;
        ctx.sql(
            "mysql",
            &format!("GRANT SELECT ON {}.* TO '{user}'@'{host}'", ctx.a),
        )
        .await;
    }
    ctx.sql(
        "mysql",
        "GRANT USAGE ON *.* TO 'it_mariadb_users_ssl'@'%' WITH GRANT OPTION",
    )
    .await;

    let listed = tools::users(ctx.pool()).await.unwrap();
    for (user, ..) in accounts {
        assert!(listed.items.iter().any(|u| u.user == user), "{user}");
    }
    for (user, host, how) in accounts {
        // The server does put the credential into SHOW GRANTS, which is what this guards against.
        let raw = ctx
            .sql("mysql", &format!("SHOW GRANTS FOR '{user}'@'{host}'"))
            .await;
        let raw: Vec<String> = raw
            .rows
            .iter()
            .map(|r| r[0].as_str().unwrap().to_string())
            .collect();
        assert!(
            raw.iter().any(|g| g.contains("IDENTIFIED")),
            "{user}: {raw:?}"
        );

        let grants = tools::grants(ctx.pool(), user, host).await.unwrap();
        let everything = format!("{}\n{}", grants.grants.join("\n"), grants.script);
        assert!(!everything.contains("PASSWORD '"), "{everything}");
        assert!(!everything.contains("IDENTIFIED VIA"), "{everything}");
        assert!(!everything.contains("secret-"), "{everything}");
        assert!(
            !everything
                .as_bytes()
                .windows(41)
                .any(|w| w[0] == b'*' && w[1..].iter().all(u8::is_ascii_hexdigit)),
            "a password hash is in:\n{everything}"
        );
        // The placeholder is the only credential, and the privileges are all there.
        assert_eq!(
            grants.script.matches("IDENTIFIED").count(),
            1,
            "{}",
            grants.script
        );
        assert!(
            grants.script.contains("IDENTIFIED BY '<password>';"),
            "{}",
            grants.script
        );
        assert!(
            grants.script.contains(&format!(
                "GRANT SELECT ON `{}`.* TO `{user}`@`{host}`;",
                ctx.a
            )),
            "{}",
            grants.script
        );
        if how.contains("REQUIRE SSL") {
            assert!(
                grants
                    .script
                    .contains("TO `it_mariadb_users_ssl`@`%` REQUIRE SSL WITH GRANT OPTION;"),
                "{}",
                grants.script
            );
        }
    }
    for (user, host, _) in accounts {
        ctx.sql("mysql", &format!("DROP USER IF EXISTS '{user}'@'{host}'"))
            .await;
    }
    ctx.done().await;
}

/// Sequences and system-versioned tables are neither `BASE TABLE` nor `VIEW` in the catalog.
#[tokio::test]
async fn mariadb_sequences_and_versioned_tables_are_told_apart() {
    let Some(ctx) = Ctx::new("kinds").await else {
        return;
    };
    let (pool, a, b) = (ctx.pool(), ctx.a.as_str(), ctx.b.as_str());
    ctx.many(
        a,
        &[
            "CREATE SEQUENCE z_seq START WITH 100 INCREMENT BY 10",
            // Before the sequence it uses by name; the text looks like a qualifier and is none.
            &format!(
                "CREATE TABLE a_uses (id INT PRIMARY KEY DEFAULT NEXTVAL(z_seq), \
                 note VARCHAR(60) DEFAULT '`{a}`.x')"
            ),
            "INSERT INTO a_uses () VALUES ()",
            "CREATE TABLE price (id INT PRIMARY KEY, amount INT) WITH SYSTEM VERSIONING",
            "INSERT INTO price VALUES (1, 10), (2, 20)",
            "UPDATE price SET amount = 11 WHERE id = 1",
            "DELETE FROM price WHERE id = 2",
        ],
    )
    .await;

    let nodes = list_objects(pool, std::slice::from_ref(&ctx.a))
        .await
        .unwrap();
    let meta: Vec<_> = nodes
        .iter()
        .map(|n| (n.name.as_str(), n.meta.as_deref()))
        .collect();
    assert_eq!(
        meta,
        [
            ("a_uses", None),
            ("price", Some("versioned")),
            ("z_seq", Some("sequence"))
        ]
    );
    let info = tools::database_info(pool, a).await.unwrap();
    assert_eq!((info.tables, info.table_list.len()), (2, 2));
    let sequence = tools::table_details(pool, a, "z_seq").await.unwrap();
    assert!(
        sequence.ddl.starts_with("CREATE SEQUENCE"),
        "{}",
        sequence.ddl
    );
    for (name, what) in [("price", "system-versioned"), ("z_seq", "sequence")] {
        let refused = alter::load::table_def(pool, a, name).await.unwrap_err();
        assert!(refused.to_string().contains(what), "{refused}");
    }
    // The sync leaves the versioned table out and says so.
    let defs = ctx.defs(a, true).await;
    let skipped: Vec<_> = defs.skipped.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(skipped, ["price"]);

    let plan = dump_plan(pool, a).await.unwrap();
    let tables: Vec<_> = plan
        .tables
        .iter()
        .map(|t| (t.name.as_str(), t.versioned))
        .collect();
    assert_eq!(tables, [("a_uses", false), ("price", true)]);
    let file = std::env::temp_dir().join(format!("{a}.sql"));
    let report = dump(pool, a, &file).await.unwrap();
    assert_eq!((report.tables, report.sequences, report.rows), (2, 1, 2));
    let before = ctx
        .rows(&format!("SELECT next_not_cached_value FROM {a}.z_seq"))
        .await;
    restore(pool, b, &file).await.unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    let _ = std::fs::remove_file(&file);
    let note = "current rows only, not their history.\nDROP TABLE IF EXISTS `price`";
    assert_eq!(text.matches(note).count(), 1, "{text}");
    assert_eq!(text.matches("their history").count(), 1, "{text}");
    assert_eq!(
        ctx.rows(&format!("SELECT next_not_cached_value FROM {b}.z_seq"))
            .await,
        before
    );
    let created = ctx.rows(&format!("SHOW CREATE TABLE {b}.a_uses")).await;
    let created = created[0][1].as_str().unwrap();
    assert!(
        created.contains(&format!("nextval(`{b}`.`z_seq`)"))
            && created.contains(&format!("'`{a}`.x'")),
        "{created}"
    );
    assert_eq!(
        ctx.rows(&format!("SELECT id, amount FROM {b}.price")).await,
        ctx.rows(&format!("SELECT id, amount FROM {a}.price")).await
    );

    // A synced table takes its numbers from its own database too, and then nothing differs. The
    // sequence it needs comes along, from its start value.
    ctx.many(b, &["DROP TABLE a_uses", "DROP SEQUENCE z_seq"])
        .await;
    ctx.sync_b().await;
    assert_eq!(ctx.sync_b().await, Vec::<String>::new());
    ctx.sql(b, "INSERT INTO a_uses (note) VALUES ('synced')")
        .await;
    assert_eq!(
        ctx.rows(&format!("SELECT id FROM {b}.a_uses")).await,
        [[Value::from(100)]]
    );
    assert_eq!(
        ctx.rows(&format!("SELECT next_not_cached_value FROM {a}.z_seq"))
            .await,
        before
    );
    tools::drop_table(pool, b, "z_seq").await.unwrap();
    ctx.done().await;
}

/// Period columns of the user's own and history partitions, and what a pair of tables says about a
/// sequence B lacks.
#[tokio::test]
async fn mariadb_partitioned_history_dumps_and_a_table_pair_names_its_sequence() {
    let Some(ctx) = Ctx::new("history").await else {
        return;
    };
    let (pool, a, b) = (ctx.pool(), ctx.a.as_str(), ctx.b.as_str());
    ctx.many(
        a,
        &[
            "CREATE TABLE audited (id INT PRIMARY KEY, amount INT, \
             since TIMESTAMP(6) GENERATED ALWAYS AS ROW START, \
             until TIMESTAMP(6) GENERATED ALWAYS AS ROW END, \
             PERIOD FOR SYSTEM_TIME (since, until)) WITH SYSTEM VERSIONING \
             PARTITION BY SYSTEM_TIME (PARTITION old HISTORY, PARTITION cur CURRENT)",
            "INSERT INTO audited (id, amount) VALUES (1, 10), (2, 20)",
            "UPDATE audited SET amount = 11 WHERE id = 1",
            "CREATE SEQUENCE s",
            "CREATE TABLE n (id INT PRIMARY KEY DEFAULT NEXTVAL(s))",
        ],
    )
    .await;
    let file = std::env::temp_dir().join(format!("{a}.sql"));
    dump(pool, a, &file).await.unwrap();
    restore(pool, b, &file).await.unwrap();
    let _ = std::fs::remove_file(&file);
    let current = |db: &str| format!("SELECT id, amount FROM {db}.audited ORDER BY id");
    assert_eq!(ctx.rows(&current(b)).await, ctx.rows(&current(a)).await);

    ctx.many(
        b,
        &[
            "DROP TABLE n",
            "DROP SEQUENCE s",
            "CREATE TABLE n (id INT PRIMARY KEY)",
        ],
    )
    .await;
    let only = ["n".to_string()];
    let defs = async |db: &str| {
        sync::load::schema_defs(pool, db, Some(&only), true)
            .await
            .unwrap()
    };
    let options = SyncOptions {
        pair: Some(("n".into(), "n".into())),
        ..SyncOptions::default()
    };
    let notes = sync::plan(&defs(a).await, &defs(b).await, &options)
        .unwrap()
        .notes;
    assert!(
        notes.len() == 1 && notes[0].contains("sequence s, which B lacks"),
        "{notes:?}"
    );
    ctx.done().await;
}

/// UUID (10.7) and INET6 are types MySQL lacks: the grid must show their text and write it back,
/// also as the key.
#[tokio::test]
async fn mariadb_uuid_and_inet_cells_are_shown_and_edited_as_text() {
    let Some(ctx) = Ctx::new("types").await else {
        return;
    };
    let (pool, a) = (ctx.pool(), ctx.a.as_str());
    let version = ctx.rows("SELECT VERSION()").await;
    let key_type = if version[0][0].as_str().unwrap().starts_with("10.6") {
        "CHAR(36)"
    } else {
        "UUID"
    };
    let id = "123e4567-e89b-12d3-a456-426655440000";
    ctx.many(
        a,
        &[
            &format!("CREATE TABLE host (id {key_type} PRIMARY KEY, ip INET6, doc JSON)"),
            &format!("INSERT INTO host VALUES ('{id}', '::1', '{{\"a\": 1}}')"),
        ],
    )
    .await;
    let all = format!("SELECT * FROM {a}.host");
    assert_eq!(
        ctx.rows(&all).await,
        [[Value::from(id), "::1".into(), "{\"a\": 1}".into()]]
    );
    let edits: Vec<RowEdit> = serde_json::from_value(serde_json::json!([{
        "key": [{ "column": "id", "kind": "text", "value": id }],
        "set": [
            { "column": "ip", "kind": "text", "value": "2001:db8::2" },
            { "column": "doc", "kind": "text", "value": "{\"a\": 2}" },
        ],
    }]))
    .unwrap();
    assert_eq!(apply(pool, a, "host", &edits).await.unwrap().updated, 1);
    assert_eq!(
        ctx.rows(&all).await,
        [[Value::from(id), "2001:db8::2".into(), "{\"a\": 2}".into()]]
    );
    ctx.done().await;
}

#[tokio::test]
async fn mariadb_accounts_show_their_lock_and_expiry() {
    let Some(ctx) = Ctx::new("accounts").await else {
        return;
    };
    let accounts = [
        ("it_mariadb_accounts_locked", "ACCOUNT LOCK", true, false),
        ("it_mariadb_accounts_old", "PASSWORD EXPIRE", false, true),
        ("it_mariadb_accounts_plain", "", false, false),
    ];
    for (user, option, ..) in accounts {
        ctx.sql("mysql", &format!("DROP USER IF EXISTS {user}"))
            .await;
        ctx.sql(
            "mysql",
            &format!("CREATE USER {user} IDENTIFIED BY 'x' {option}"),
        )
        .await;
    }
    let users = tools::users(ctx.pool()).await.unwrap().items;
    for (user, _, locked, expired) in accounts {
        let found = users.iter().find(|u| u.user == user).unwrap();
        assert_eq!(
            (found.locked, found.expired),
            (Some(locked), Some(expired)),
            "{user}"
        );
        ctx.sql("mysql", &format!("DROP USER {user}")).await;
    }
    ctx.done().await;
}

/// The panels and tree read information_schema in many places; none of them may fail or abort on
/// what MariaDB answers.
#[tokio::test]
async fn mariadb_panels_read_their_catalogs() {
    let Some(ctx) = Ctx::new("panels").await else {
        return;
    };
    ctx.many(
        &ctx.a,
        &[
            "CREATE TABLE parent (id INT NOT NULL AUTO_INCREMENT PRIMARY KEY, code VARCHAR(20) NOT NULL, \
             UNIQUE KEY uq_code (code))",
            "CREATE TABLE child (id INT NOT NULL AUTO_INCREMENT PRIMARY KEY, parent_id INT NOT NULL, \
             note VARCHAR(40) NULL DEFAULT 'it''s', KEY idx_parent (parent_id), \
             CONSTRAINT fk_child_parent FOREIGN KEY (parent_id) REFERENCES parent (id) ON DELETE CASCADE)",
            "INSERT INTO parent (code) VALUES ('a'), ('b')",
            "CREATE VIEW v_parent AS SELECT id, code FROM parent",
            "CREATE TRIGGER trg_child BEFORE INSERT ON child FOR EACH ROW SET NEW.note = 'x'",
            "CREATE PROCEDURE p_one() SELECT 1",
            "CREATE FUNCTION f_one() RETURNS INT DETERMINISTIC RETURN 1",
            "CREATE EVENT ev_never ON SCHEDULE EVERY 1 DAY DISABLE DO SELECT 1",
        ],
    )
    .await;
    let (pool, db) = (ctx.pool(), ctx.a.as_str());

    let server = tools::server_info(pool, tools::PAIR_LIMIT).await.unwrap();
    assert!(server.version.contains("MariaDB"), "{}", server.version);
    assert!(!server.status.is_empty() && !server.variables.is_empty());
    assert!(tools::users(pool).await.unwrap().items.len() >= 2);

    let info = tools::database_info(pool, db).await.unwrap();
    assert_eq!((info.tables, info.views), (2, 1));
    assert_eq!(info.table_list.len(), 2);
    assert_eq!(info.view_names, ["v_parent"]);
    assert_eq!(info.triggers.len(), 1);
    assert_eq!(info.routines.len(), 2);
    assert_eq!(info.events.len(), 1);

    let details = tools::table_details(pool, db, "child").await.unwrap();
    let note = details.columns.iter().find(|c| c.name == "note").unwrap();
    assert_eq!(note.default.as_deref(), Some("it's"));
    let parent_id = details
        .columns
        .iter()
        .find(|c| c.name == "parent_id")
        .unwrap();
    assert_eq!(parent_id.default, None);
    assert_eq!(details.foreign_keys.len(), 1);
    assert_eq!(
        details
            .indexes
            .iter()
            .filter(|i| i.name == "idx_parent")
            .count(),
        1
    );
    let keys = tools::table_keys(pool, db, "parent").await.unwrap();
    assert_eq!(keys.primary_key, ["id"]);
    assert_eq!(keys.referenced_by.len(), 1);
    assert_eq!(tools::count_rows(pool, db, "parent").await.unwrap(), 2);
    for what in [
        Generate::Select,
        Generate::Insert,
        Generate::Update,
        Generate::Delete,
        Generate::Create,
    ] {
        tools::generate(pool, db, "parent", what).await.unwrap();
    }

    let described = describe_table(pool, db, "child").await.unwrap();
    let note = described
        .columns
        .items
        .iter()
        .find(|c| c.name == "note")
        .unwrap();
    assert_eq!(note.default.as_deref(), Some("it's"));
    assert_eq!(described.foreign_keys.len(), 1);
    assert_eq!(list_tables(pool, db).await.unwrap().items.len(), 3);
    assert!(list_databases(pool).await.unwrap().contains(&ctx.a));
    let top = list_objects(pool, &[]).await.unwrap();
    assert!(top.iter().any(|n| n.name == ctx.a));
    let inside = list_objects(pool, std::slice::from_ref(&ctx.a))
        .await
        .unwrap();
    assert_eq!(inside.len(), 3);
    let names = schema_names::mysql(pool, db).await.unwrap();
    assert_eq!(names.tables.len(), 3);
    let summary = pool_summary(&ctx).await;
    assert!(
        summary.contains(&format!("{db}.parent(id int(11), code varchar(20))")),
        "{summary}"
    );

    let plan = dump_plan(pool, db).await.unwrap();
    assert_eq!(
        (
            plan.tables.len(),
            plan.views,
            plan.triggers,
            plan.routines,
            plan.events
        ),
        (2, 1, 1, 2, 1)
    );
    let ddl = schema_ddl(pool, db, None).await.unwrap();
    assert_eq!((ddl.shown, ddl.total), (3, 3));
    assert!(ddl.ddl.contains("CREATE TABLE `parent`"));
    ctx.done().await;
}

async fn pool_summary(ctx: &Ctx) -> String {
    dbique_lib::db::mysql::schema_summary(ctx.pool(), Some(&ctx.a))
        .await
        .unwrap()
}

/// MariaDB drops the CHECK of a column from a `MODIFY` that does not repeat it.
#[tokio::test]
async fn mariadb_edits_and_syncs_keep_the_checks_of_columns() {
    let Some(ctx) = Ctx::new("checks").await else {
        return;
    };
    let (pool, a) = (ctx.pool(), ctx.a.as_str());
    ctx.many(
        a,
        &[
            "CREATE TABLE t (id INT PRIMARY KEY, a INT CHECK (a > 0 AND a <> 7), \
           b INT CHECK (b > a), doc JSON, CONSTRAINT top CHECK (b < 100))",
        ],
    )
    .await;
    ctx.many(
        &ctx.b,
        &["CREATE TABLE t (id INT PRIMARY KEY, a INT, b INT CHECK (b > 5), doc LONGTEXT)"],
    )
    .await;
    let checks = async |db: &str| {
        ctx.rows(&format!(
            "SELECT CONSTRAINT_NAME, CHECK_CLAUSE FROM information_schema.CHECK_CONSTRAINTS \
             WHERE CONSTRAINT_SCHEMA = '{db}' ORDER BY CONSTRAINT_NAME"
        ))
        .await
    };
    let before = checks(a).await;
    assert_eq!(before.len(), 4, "{before:?}");

    let def = alter::load::table_def(pool, a, "t").await.unwrap();
    let mut edited = def.clone();
    for c in &mut edited.columns {
        c.comment = "edited".into();
    }
    alter::apply::apply(pool, a, "t", &def, &edited)
        .await
        .unwrap();
    assert_eq!(checks(a).await, before);

    // Two columns renamed at once, one of them named in the other's check.
    let def = alter::load::table_def(pool, a, "t").await.unwrap();
    let mut renamed = def.clone();
    for (at, to) in [(1, "low"), (3, "json")] {
        let c = &mut renamed.columns[at];
        c.renamed_from = Some(std::mem::replace(&mut c.name, to.into()));
    }
    alter::apply::apply(pool, a, "t", &def, &renamed)
        .await
        .unwrap();
    let after = format!("{:?}", checks(a).await);
    for part in [
        "`low` > 0",
        "`b` > `low`",
        "json_valid(`json`)",
        "`b` < 100",
    ] {
        assert!(after.contains(part), "{part}: {after}");
    }

    // B gets A's checks, with its columns paired as renamed.
    let (from, to) = (ctx.defs(a, true).await, ctx.defs(&ctx.b, false).await);
    let options = SyncOptions {
        renames: [("a", "low"), ("doc", "json")]
            .map(|(from, to)| sync::ColumnPair {
                table: "t".into(),
                from: from.into(),
                to: to.into(),
            })
            .into(),
        ..SyncOptions::default()
    };
    let plan = sync::plan(&from, &to, &options).unwrap();
    assert!(
        plan.notes.iter().any(|n| n.contains("top")),
        "{:?}",
        plan.notes
    );
    let ids: Vec<String> = plan.items.iter().map(|i| i.id.clone()).collect();
    let report = sync::apply::apply(pool, &ctx.b, &from, &to, &options, &ids, &Job::default())
        .await
        .unwrap();
    assert_eq!(report.error, None, "{:?}", report.statements);
    let synced = format!("{:?}", checks(&ctx.b).await);
    for part in ["`low` > 0", "`b` > `low`", "json_valid(`json`)"] {
        assert!(synced.contains(part), "{part}: {synced}");
    }
    ctx.sql(&ctx.b, "ALTER TABLE t ADD CONSTRAINT top CHECK (b < 100)")
        .await;
    ctx.assert_clean().await;
    ctx.done().await;
}

#[tokio::test]
async fn mariadb_packages_survive_a_dump() {
    let Some(ctx) = Ctx::new("packages").await else {
        return;
    };
    let (pool, a) = (ctx.pool(), ctx.a.as_str());
    let mut c = pool.get_conn().await.unwrap();
    for statement in [
        format!("USE {a}"),
        "SET sql_mode = ORACLE".into(),
        "CREATE PACKAGE pk AS FUNCTION seven RETURN INT; END".into(),
        "CREATE PACKAGE BODY pk AS FUNCTION seven RETURN INT AS BEGIN RETURN 7; END; END".into(),
        "SET sql_mode = DEFAULT".into(),
    ] {
        c.query_drop(&statement)
            .await
            .unwrap_or_else(|e| panic!("{statement}: {e}"));
    }
    drop(c);
    let file = std::env::temp_dir().join(format!("{a}.sql"));
    dump(pool, a, &file).await.unwrap();
    // Twice: the second one drops what the first made.
    for _ in 0..2 {
        restore(pool, &ctx.b, &file).await.unwrap();
    }
    std::fs::remove_file(&file).unwrap();
    // Before 11.4 only Oracle mode can call into a package.
    let mut c = pool.get_conn().await.unwrap();
    c.query_drop(format!("USE {}", ctx.b)).await.unwrap();
    c.query_drop("SET sql_mode = ORACLE").await.unwrap();
    c.query_drop("CREATE TABLE got AS SELECT pk.seven() AS n")
        .await
        .unwrap();
    drop(c);
    assert_eq!(ctx.sql(&ctx.b, "SELECT n FROM got").await.rows[0][0], 7);
    ctx.done().await;
}

#[tokio::test]
async fn mariadb_roles_show_their_grants() {
    let Some(ctx) = Ctx::new("roles").await else {
        return;
    };
    let pool = ctx.pool();
    ctx.many(
        "mysql",
        &[
            "DROP ROLE IF EXISTS it_mariadb_reader",
            "CREATE ROLE it_mariadb_reader",
            &format!("GRANT SELECT ON {}.* TO it_mariadb_reader", ctx.a),
        ],
    )
    .await;
    let listed = tools::users(pool).await.unwrap().items;
    let role = listed
        .iter()
        .find(|u| u.user == "it_mariadb_reader")
        .unwrap();
    assert!(role.role && role.host.is_empty());
    assert!(listed.iter().any(|u| u.user == "root" && !u.role));
    let shown = tools::grants(pool, &role.user, &role.host).await.unwrap();
    assert!(shown.grants.iter().any(|g| g.contains("SELECT")));
    assert!(shown.script.contains("CREATE ROLE `it_mariadb_reader`;"));
    ctx.sql("mysql", "DROP ROLE it_mariadb_reader").await;
    ctx.done().await;
}

#[tokio::test]
async fn mariadb_sequences_are_made_and_restarted() {
    let Some(ctx) = Ctx::new("numbers").await else {
        return;
    };
    let (pool, a) = (ctx.pool(), ctx.a.as_str());
    let sequence = mariadb::NewSequence {
        name: "s".into(),
        start: "5".into(),
        increment: "2".into(),
        ..Default::default()
    };
    mariadb::create_sequence(pool, a, &sequence).await.unwrap();
    let next = async || ctx.sql(a, "SELECT NEXTVAL(s) AS n").await.rows[0][0].clone();
    assert_eq!(next().await, 5);
    assert_eq!(next().await, 7);
    mariadb::restart_sequence(pool, a, "s", "3").await.unwrap();
    assert_eq!(next().await, 3);
    ctx.done().await;
}

#[tokio::test]
async fn mariadb_row_history_is_listed() {
    let Some(ctx) = Ctx::new("versions").await else {
        return;
    };
    let (pool, a) = (ctx.pool(), ctx.a.as_str());

    ctx.many(
        a,
        &[
            "CREATE TABLE plain (id INT PRIMARY KEY, v INT) WITH SYSTEM VERSIONING",
            "CREATE TABLE named (id INT PRIMARY KEY, v INT, \
             since TIMESTAMP(6) GENERATED ALWAYS AS ROW START, \
             till TIMESTAMP(6) GENERATED ALWAYS AS ROW END, \
             PERIOD FOR SYSTEM_TIME (since, till)) WITH SYSTEM VERSIONING",
        ],
    )
    .await;
    for table in ["plain", "named"] {
        ctx.many(
            a,
            &[
                &format!("INSERT INTO {table} (id, v) VALUES (1, 1)"),
                &format!("UPDATE {table} SET v = 2"),
            ],
        )
        .await;
        let sql = mariadb::history_sql(pool, a, table).await.unwrap();
        let r = ctx.sql(a, &sql).await;
        assert_eq!(r.columns.len(), 4, "{sql}");
        let versions: Vec<_> = r.rows.iter().map(|row| row[1].clone()).collect();
        assert_eq!(versions, [1, 2], "{sql}");
    }
    ctx.done().await;
}
