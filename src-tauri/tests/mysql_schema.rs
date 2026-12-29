//! MySQL database info and table structure edits against the MySQL in
//! dev/docker-compose.yml. Skipped unless DBIQUE_IT=1. Every test works in its own
//! `it_mysql_schema_*` database and drops it at the end; nothing is seeded.

use dbique_lib::db::mysql::tools::alter::{
    self, ColumnDef, ColumnDefault, Generated, IndexColumn, IndexDef, IndexKind, TableDef,
    TableOptions,
};
use dbique_lib::db::mysql::tools::database_info;
use dbique_lib::db::{QueryResult, Session};
use dbique_lib::error::AppError;
use dbique_lib::store::{Connection, Kind};
use serde_json::{Value, json};

const PASSWORD: &str = "dbique";

fn enabled() -> bool {
    std::env::var("DBIQUE_IT").is_ok_and(|v| v == "1")
}

fn conn(kind: Kind, port: u16, username: Option<&str>, database: &str) -> Connection {
    Connection {
        attached: Vec::new(),
        id: String::new(),
        name: "it".into(),
        folder_id: None,
        kind,
        host: "127.0.0.1".into(),
        port,
        username: username.map(Into::into),
        database: Some(database.into()),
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

async fn run(session: &Session, conn: &Connection, query: &str) -> QueryResult {
    session
        .execute(conn, query, None)
        .await
        .unwrap_or_else(|e| panic!("{query}: {e}"))
}

/// Starts from an empty `it_mysql_schema_<name>` database and returns the session around it.
async fn fresh(name: &str) -> (Session, Connection, String) {
    let conn = conn(Kind::Mysql, 33306, Some("root"), "mysql");
    let session = Session::connect(&conn, Some(PASSWORD)).await.unwrap();
    let db = format!("it_mysql_schema_{name}");
    run(&session, &conn, &format!("DROP DATABASE IF EXISTS {db}")).await;
    run(
        &session,
        &conn,
        &format!("CREATE DATABASE {db} CHARACTER SET utf8mb4 COLLATE utf8mb4_0900_ai_ci"),
    )
    .await;
    (session, conn, db)
}

async fn done(session: Session, conn: &Connection, db: &str) {
    run(&session, conn, &format!("DROP DATABASE IF EXISTS {db}")).await;
    session.close().await;
}

async fn exec_all(session: &Session, conn: &Connection, db: &str, statements: &[&str]) {
    for statement in statements {
        session
            .execute(conn, statement, Some(db))
            .await
            .unwrap_or_else(|e| panic!("{statement}: {e}"));
    }
}

async fn rows(session: &Session, conn: &Connection, db: &str, query: &str) -> Vec<Vec<Value>> {
    session
        .execute(conn, query, Some(db))
        .await
        .unwrap_or_else(|e| panic!("{query}: {e}"))
        .rows
}

fn column<'a>(def: &'a TableDef, name: &str) -> &'a ColumnDef {
    def.columns
        .iter()
        .find(|c| c.name == name)
        .unwrap_or_else(|| panic!("no column {name} in {:?}", names(def)))
}

fn names(def: &TableDef) -> Vec<&str> {
    def.columns.iter().map(|c| c.name.as_str()).collect()
}

fn new_column(name: &str, column_type: &str) -> ColumnDef {
    ColumnDef {
        name: name.into(),
        renamed_from: None,
        column_type: column_type.into(),
        nullable: true,
        default: ColumnDefault::Null,
        auto_increment: false,
        on_update: None,
        invisible: false,
        generated: None,
        comment: String::new(),
        collation: None,
        srid: None,
        check: None,
    }
}

fn part(name: &str) -> IndexColumn {
    IndexColumn {
        name: name.into(),
        prefix: None,
        desc: false,
        expression: None,
    }
}

/// What a reload of `desired` should give back: the structure as written, nothing pending.
fn settled(desired: &TableDef, live: &TableDef) -> TableDef {
    let mut want = desired.clone();
    for c in &mut want.columns {
        c.renamed_from = None;
    }
    want.options.auto_increment = live.options.auto_increment;
    want.options.convert = false;
    want
}

#[tokio::test]
async fn mysql_schema_table_def_reads_columns_keys_and_options() {
    if !enabled() {
        return;
    }
    let (session, conn, db) = fresh("def").await;
    let pool = session.mysql().unwrap();
    exec_all(
        &session,
        &conn,
        &db,
        &["CREATE TABLE t (\
               id BIGINT UNSIGNED NOT NULL AUTO_INCREMENT, \
               code VARCHAR(20) CHARACTER SET latin1 COLLATE latin1_bin NOT NULL DEFAULT 'a b', \
               kind ENUM('x','y z','it''s') NOT NULL DEFAULT 'y z', \
               price DECIMAL(10,2) NOT NULL DEFAULT 0.00, \
               note TEXT NULL, \
               seen DATETIME(3) NULL DEFAULT NULL, \
               stamp TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP, \
               token VARCHAR(36) NOT NULL DEFAULT (UUID()), \
               total DECIMAL(12,2) GENERATED ALWAYS AS (price * 2) STORED, \
               hidden INT NULL INVISIBLE, \
               blank VARCHAR(5) NOT NULL DEFAULT '' COMMENT 'it''s blank', \
               PRIMARY KEY (id), \
               UNIQUE KEY u_code (code(10)), \
               KEY k_multi (kind, price DESC), \
               FULLTEXT KEY ft_note (note) COMMENT 'search'\
             ) ENGINE=InnoDB COMMENT='the table' AUTO_INCREMENT=77"],
    )
    .await;

    let def = alter::load::table_def(pool, &db, "t").await.unwrap();
    assert_eq!(
        names(&def),
        [
            "id", "code", "kind", "price", "note", "seen", "stamp", "token", "total", "hidden",
            "blank"
        ]
    );
    assert_eq!(def.primary_key, ["id"]);
    assert_eq!(def.options.engine.as_deref(), Some("InnoDB"));
    assert_eq!(def.options.collation.as_deref(), Some("utf8mb4_0900_ai_ci"));
    assert_eq!(def.options.comment, "the table");
    assert_eq!(def.options.auto_increment, Some(77));

    let id = column(&def, "id");
    assert!(id.auto_increment && !id.nullable);
    assert_eq!(id.column_type, "bigint unsigned");
    assert_eq!(id.default, ColumnDefault::Absent);
    let code = column(&def, "code");
    assert_eq!(code.collation.as_deref(), Some("latin1_bin"));
    assert_eq!(code.default, ColumnDefault::Literal("a b".into()));
    assert_eq!(column(&def, "kind").column_type, "enum('x','y z','it''s')");
    assert_eq!(
        column(&def, "price").default,
        ColumnDefault::Literal("0.00".into())
    );
    assert_eq!(column(&def, "note").default, ColumnDefault::Null);
    assert_eq!(column(&def, "seen").default, ColumnDefault::Null);
    let stamp = column(&def, "stamp");
    assert_eq!(
        stamp.default,
        ColumnDefault::Expr("CURRENT_TIMESTAMP".into())
    );
    assert_eq!(stamp.on_update.as_deref(), Some("CURRENT_TIMESTAMP"));
    assert!(matches!(
        column(&def, "token").default,
        ColumnDefault::Expr(_)
    ));
    assert_eq!(
        column(&def, "total").generated,
        Some(Generated {
            expression: column(&def, "total")
                .generated
                .as_ref()
                .unwrap()
                .expression
                .clone(),
            stored: true
        })
    );
    assert!(column(&def, "hidden").invisible);
    let blank = column(&def, "blank");
    assert_eq!(blank.default, ColumnDefault::Literal(String::new()));
    assert_eq!(blank.comment, "it's blank");

    let by_name = |n: &str| def.indexes.iter().find(|i| i.name == n).unwrap();
    assert_eq!(def.indexes.len(), 3, "{:?}", def.indexes);
    let u = by_name("u_code");
    assert_eq!(u.kind, IndexKind::Unique);
    assert_eq!(u.columns[0].prefix, Some(10));
    let k = by_name("k_multi");
    assert_eq!(k.kind, IndexKind::Index);
    assert_eq!(
        k.columns
            .iter()
            .map(|c| (c.name.as_str(), c.desc))
            .collect::<Vec<_>>(),
        [("kind", false), ("price", true)]
    );
    let ft = by_name("ft_note");
    assert_eq!(
        (ft.kind, ft.comment.as_str()),
        (IndexKind::Fulltext, "search")
    );

    // Reading changes nothing: the table against itself needs no statement.
    assert!(alter::diff(&def, &def).unwrap().is_empty());

    // The wire format survives a trip through JSON.
    let again: TableDef = serde_json::from_value(serde_json::to_value(&def).unwrap()).unwrap();
    assert_eq!(again, def);

    // Not a table, no table, a system schema.
    exec_all(&session, &conn, &db, &["CREATE VIEW v AS SELECT id FROM t"]).await;
    assert!(matches!(
        alter::load::table_def(pool, &db, "v").await,
        Err(AppError::Invalid(_))
    ));
    assert!(matches!(
        alter::load::table_def(pool, &db, "missing").await,
        Err(AppError::NotFound(_))
    ));
    assert!(matches!(
        alter::load::table_def(pool, "mysql", "user").await,
        Err(AppError::Invalid(_))
    ));
    done(session, &conn, &db).await;
}

#[tokio::test]
async fn mysql_schema_one_alter_applies_many_changes_and_keeps_the_data() {
    if !enabled() {
        return;
    }
    let (session, conn, db) = fresh("alter").await;
    let pool = session.mysql().unwrap();
    exec_all(
        &session,
        &conn,
        &db,
        &[
            "CREATE TABLE t (\
               id INT NOT NULL AUTO_INCREMENT, \
               name VARCHAR(50) NULL, \
               qty INT NOT NULL DEFAULT 0, \
               note TEXT NULL, \
               legacy VARCHAR(10) NULL, \
               PRIMARY KEY (id), \
               KEY idx_name (name), \
               KEY idx_legacy (legacy)\
             ) ENGINE=InnoDB",
            "INSERT INTO t (name, qty, note, legacy) VALUES ('a', 5, 'n1', 'l1'), ('b', 6, 'n2', 'l2')",
        ],
    )
    .await;

    let current = alter::load::table_def(pool, &db, "t").await.unwrap();
    let mut d = current.clone();
    // name -> title: renamed, NOT NULL, longer, with a default and a comment; its index follows.
    {
        let c = &mut d.columns[1];
        c.name = "title".into();
        c.renamed_from = Some("name".into());
        c.column_type = "varchar(80)".into();
        c.nullable = false;
        c.default = ColumnDefault::Literal("untitled".into());
        c.comment = "Title".into();
    }
    d.indexes[0].columns[0].name = "title".into();
    // qty: bigger and unsigned, other default.
    d.columns[2].column_type = "bigint unsigned".into();
    d.columns[2].default = ColumnDefault::Literal("1".into());
    // legacy and its index are gone.
    d.columns.remove(4);
    d.indexes.remove(1);
    // price after qty; updated at the end; note moves up behind id.
    let mut price = new_column("price", "decimal(10,2)");
    price.nullable = false;
    price.default = ColumnDefault::Literal("0.00".into());
    d.columns.insert(3, price);
    let mut updated = new_column("updated", "timestamp");
    updated.nullable = false;
    updated.default = ColumnDefault::Expr("CURRENT_TIMESTAMP".into());
    updated.on_update = Some("CURRENT_TIMESTAMP".into());
    d.columns.push(updated);
    let note = d.columns.remove(4);
    d.columns.insert(1, note);
    // A wider primary key, a new unique index and table options.
    d.primary_key = vec!["id".into(), "qty".into()];
    d.indexes.push(IndexDef {
        name: "uniq_title_qty".into(),
        kind: IndexKind::Unique,
        columns: vec![
            IndexColumn {
                prefix: Some(20),
                ..part("title")
            },
            IndexColumn {
                desc: true,
                ..part("qty")
            },
        ],
        comment: String::new(),
    });
    d.options.comment = "Edited".into();

    let plan = alter::diff(&current, &d).unwrap();
    assert!(plan.convert.is_none());
    let statements = plan.statements(&db, "t");
    assert_eq!(statements.len(), 1, "{statements:?}");
    assert!(plan.destructive, "drops a column and an index");

    let preview = alter::apply::preview(pool, &db, "t", &current, &d)
        .await
        .unwrap();
    assert!(preview.destructive);
    assert!(
        preview.sql.contains("-- WARNING: Dropping column legacy"),
        "{}",
        preview.sql
    );
    assert!(preview.sql.contains(&statements[0]), "{}", preview.sql);

    alter::apply::apply(pool, &db, "t", &current, &d)
        .await
        .unwrap();

    let live = alter::load::table_def(pool, &db, "t").await.unwrap();
    assert_eq!(
        names(&live),
        ["id", "note", "title", "qty", "price", "updated"]
    );
    let want = settled(&d, &live);
    assert_eq!(live.columns, want.columns);
    assert_eq!(live.primary_key, want.primary_key);
    assert_eq!(live.indexes, want.indexes);
    assert!(live.same_structure(&want), "{live:#?}\n{want:#?}");
    // The data went along: the rename kept the values, the new columns took their defaults.
    let data = rows(
        &session,
        &conn,
        &db,
        "SELECT id, note, title, qty, price FROM t ORDER BY id",
    )
    .await;
    assert_eq!(
        data,
        [
            [json!(1), json!("n1"), json!("a"), json!(5), json!("0.00")],
            [json!(2), json!("n2"), json!("b"), json!(6), json!("0.00")]
        ]
    );
    // A second diff of the result against the same wish is empty.
    assert!(alter::diff(&live, &settled(&d, &live)).unwrap().is_empty());

    // AUTO_INCREMENT is an option, not structure.
    let mut next = live.clone();
    next.options.auto_increment = Some(500);
    alter::apply::apply(pool, &db, "t", &live, &next)
        .await
        .unwrap();
    exec_all(
        &session,
        &conn,
        &db,
        &["INSERT INTO t (title) VALUES ('c')"],
    )
    .await;
    let last = rows(&session, &conn, &db, "SELECT MAX(id) FROM t").await;
    assert_eq!(last[0][0], json!(500));
    done(session, &conn, &db).await;
}

#[tokio::test]
async fn mysql_schema_alter_refuses_when_the_table_changed_meanwhile() {
    if !enabled() {
        return;
    }
    let (session, conn, db) = fresh("race").await;
    let pool = session.mysql().unwrap();
    exec_all(
        &session,
        &conn,
        &db,
        &["CREATE TABLE t (id INT PRIMARY KEY, v VARCHAR(10) NULL)"],
    )
    .await;
    let current = alter::load::table_def(pool, &db, "t").await.unwrap();
    let mut desired = current.clone();
    desired.columns[1].comment = "mine".into();

    // Someone else adds a column after our def was read.
    exec_all(
        &session,
        &conn,
        &db,
        &["ALTER TABLE t ADD COLUMN other INT"],
    )
    .await;
    let err = alter::apply::apply(pool, &db, "t", &current, &desired)
        .await
        .unwrap_err();
    assert!(
        matches!(&err, AppError::Invalid(m) if m.contains("changed by someone else")),
        "{err:?}"
    );
    // Nothing was written.
    let live = alter::load::table_def(pool, &db, "t").await.unwrap();
    assert_eq!(names(&live), ["id", "v", "other"]);
    assert_eq!(column(&live, "v").comment, "");

    // The next auto-increment value alone is no change by someone else.
    exec_all(
        &session,
        &conn,
        &db,
        &["CREATE TABLE u (id INT AUTO_INCREMENT PRIMARY KEY, v INT NULL)"],
    )
    .await;
    let current = alter::load::table_def(pool, &db, "u").await.unwrap();
    exec_all(&session, &conn, &db, &["INSERT INTO u (v) VALUES (1), (2)"]).await;
    let mut desired = current.clone();
    desired.columns[1].comment = "ok".into();
    alter::apply::apply(pool, &db, "u", &current, &desired)
        .await
        .unwrap();
    assert_eq!(
        column(&alter::load::table_def(pool, &db, "u").await.unwrap(), "v").comment,
        "ok"
    );

    // Nothing to change, and a missing table.
    let live = alter::load::table_def(pool, &db, "u").await.unwrap();
    assert!(matches!(
        alter::apply::apply(pool, &db, "u", &live, &live).await,
        Err(AppError::Invalid(_))
    ));
    assert!(
        alter::apply::preview(pool, &db, "u", &live, &live)
            .await
            .unwrap()
            .sql
            .is_empty()
    );
    let mut other = live.clone();
    other.columns[1].comment = "other".into();
    assert!(matches!(
        alter::apply::apply(pool, &db, "missing", &live, &other).await,
        Err(AppError::NotFound(_))
    ));
    done(session, &conn, &db).await;
}

#[tokio::test]
async fn mysql_schema_collation_changes_the_default_or_converts_the_data() {
    if !enabled() {
        return;
    }
    let (session, conn, db) = fresh("collation").await;
    let pool = session.mysql().unwrap();
    exec_all(
        &session,
        &conn,
        &db,
        &[
            "CREATE TABLE t (id INT PRIMARY KEY, v VARCHAR(20) NULL, b VARCHAR(20) COLLATE utf8mb4_bin NULL) \
             DEFAULT CHARSET utf8mb4 COLLATE utf8mb4_0900_ai_ci",
            "INSERT INTO t VALUES (1, 'café', 'café')",
        ],
    )
    .await;
    let collation_of = |column: &'static str| {
        let (session, conn, db) = (&session, &conn, &db);
        async move {
            rows(
                session,
                conn,
                db,
                &format!(
                    "SELECT COLLATION_NAME FROM information_schema.COLUMNS \
                     WHERE TABLE_SCHEMA = '{db}' AND TABLE_NAME = 't' AND COLUMN_NAME = '{column}'"
                ),
            )
            .await[0][0]
                .clone()
        }
    };

    // Default only: the table's collation changes, the columns keep theirs.
    let current = alter::load::table_def(pool, &db, "t").await.unwrap();
    let mut d = current.clone();
    d.options.collation = Some("latin1_swedish_ci".into());
    let plan = alter::diff(&current, &d).unwrap();
    assert!(plan.convert.is_none() && !plan.destructive);
    alter::apply::apply(pool, &db, "t", &current, &d)
        .await
        .unwrap();
    let live = alter::load::table_def(pool, &db, "t").await.unwrap();
    assert_eq!(live.options.collation.as_deref(), Some("latin1_swedish_ci"));
    assert_eq!(collation_of("v").await, json!("utf8mb4_0900_ai_ci"));
    assert_eq!(collation_of("b").await, json!("utf8mb4_bin"));

    // CONVERT TO: every text column follows, the data is rewritten, and an added column in the
    // same change takes the new collation.
    let mut d = live.clone();
    d.options.collation = Some("utf8mb4_unicode_ci".into());
    d.options.convert = true;
    d.columns.push(new_column("extra", "varchar(5)"));
    let preview = alter::apply::preview(pool, &db, "t", &live, &d)
        .await
        .unwrap();
    assert!(preview.destructive);
    assert!(
        preview
            .sql
            .contains("CONVERT TO CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci;"),
        "{}",
        preview.sql
    );
    assert!(
        preview.sql.contains("-- WARNING: CONVERT TO"),
        "{}",
        preview.sql
    );
    assert_eq!(
        preview.sql.matches("ALTER TABLE").count(),
        2,
        "{}",
        preview.sql
    );
    alter::apply::apply(pool, &db, "t", &live, &d)
        .await
        .unwrap();
    let after = alter::load::table_def(pool, &db, "t").await.unwrap();
    assert_eq!(
        after.options.collation.as_deref(),
        Some("utf8mb4_unicode_ci")
    );
    for c in ["v", "b", "extra"] {
        assert_eq!(
            column(&after, c).collation.as_deref(),
            Some("utf8mb4_unicode_ci"),
            "{c}"
        );
    }
    // Column types came through the conversion as they were, and the new column is there.
    assert_eq!(column(&after, "v").column_type, "varchar(20)");
    assert_eq!(column(&after, "extra").column_type, "varchar(5)");
    let data = rows(&session, &conn, &db, "SELECT v, b FROM t").await;
    assert_eq!(data, [[json!("café"), json!("café")]]);

    // A character set that cannot hold the data is the server's to refuse; the table stays as it was.
    exec_all(
        &session,
        &conn,
        &db,
        &["INSERT INTO t (id, v) VALUES (2, '한글')"],
    )
    .await;
    let mut d = after.clone();
    d.options.collation = Some("latin1_swedish_ci".into());
    d.options.convert = true;
    alter::apply::apply(pool, &db, "t", &after, &d)
        .await
        .unwrap_err();
    let still = alter::load::table_def(pool, &db, "t").await.unwrap();
    assert_eq!(
        still.options.collation.as_deref(),
        Some("utf8mb4_unicode_ci")
    );
    done(session, &conn, &db).await;
}

#[tokio::test]
async fn mysql_schema_defaults_keep_their_four_meanings() {
    if !enabled() {
        return;
    }
    let (session, conn, db) = fresh("defaults").await;
    let pool = session.mysql().unwrap();
    exec_all(
        &session,
        &conn,
        &db,
        &["CREATE TABLE t (id INT AUTO_INCREMENT PRIMARY KEY)"],
    )
    .await;
    let current = alter::load::table_def(pool, &db, "t").await.unwrap();
    let mut d = current.clone();
    let add = |d: &mut TableDef, name: &str, ty: &str, nullable: bool, default: ColumnDefault| {
        let mut c = new_column(name, ty);
        c.nullable = nullable;
        c.default = default;
        d.columns.push(c);
    };
    add(&mut d, "none", "varchar(10)", false, ColumnDefault::Absent);
    add(&mut d, "nul", "varchar(10)", true, ColumnDefault::Null);
    add(
        &mut d,
        "empty",
        "varchar(10)",
        false,
        ColumnDefault::Literal(String::new()),
    );
    add(
        &mut d,
        "quote",
        "varchar(20)",
        false,
        ColumnDefault::Literal("it's \\ NULL".into()),
    );
    add(
        &mut d,
        "ts",
        "datetime(3)",
        false,
        ColumnDefault::Expr("now(3)".into()),
    );
    add(
        &mut d,
        "six",
        "int",
        false,
        ColumnDefault::Expr("2*3".into()),
    );
    add(
        &mut d,
        "bits",
        "bit(3)",
        false,
        ColumnDefault::Literal("b'101'".into()),
    );
    d.columns.last_mut().unwrap().comment = "bit".into();
    alter::apply::apply(pool, &db, "t", &current, &d)
        .await
        .unwrap();

    let live = alter::load::table_def(pool, &db, "t").await.unwrap();
    assert_eq!(column(&live, "none").default, ColumnDefault::Absent);
    assert_eq!(column(&live, "nul").default, ColumnDefault::Null);
    assert_eq!(
        column(&live, "empty").default,
        ColumnDefault::Literal(String::new())
    );
    assert_eq!(
        column(&live, "quote").default,
        ColumnDefault::Literal("it's \\ NULL".into())
    );
    assert_eq!(
        column(&live, "ts").default,
        ColumnDefault::Expr("CURRENT_TIMESTAMP(3)".into())
    );
    assert!(matches!(
        column(&live, "six").default,
        ColumnDefault::Expr(_)
    ));
    assert_eq!(
        column(&live, "bits").default,
        ColumnDefault::Literal("b'101'".into())
    );
    // What was written is what reads back: no pending change.
    assert!(alter::diff(&live, &settled(&d, &live)).unwrap().is_empty());
    // And the defaults work.
    exec_all(&session, &conn, &db, &["INSERT INTO t (none) VALUES ('x')"]).await;
    let row = rows(
        &session,
        &conn,
        &db,
        "SELECT nul, `empty`, quote, six, bits + 0 FROM t",
    )
    .await;
    assert_eq!(
        row,
        [[
            Value::Null,
            json!(""),
            json!("it's \\ NULL"),
            json!(6),
            json!(5)
        ]]
    );
    done(session, &conn, &db).await;
}

#[tokio::test]
async fn mysql_schema_generated_columns_and_expression_keys_survive_an_edit() {
    if !enabled() {
        return;
    }
    let (session, conn, db) = fresh("generated").await;
    let pool = session.mysql().unwrap();
    exec_all(
        &session,
        &conn,
        &db,
        &[
            "CREATE TABLE t (id INT PRIMARY KEY, first VARCHAR(20) NOT NULL, last VARCHAR(20) NOT NULL, \
             full VARCHAR(50) GENERATED ALWAYS AS (CONCAT(first, ' ', last)) STORED, \
             tag VARCHAR(20) NOT NULL DEFAULT (CONCAT('a b', 'c''d')), \
             score INT NOT NULL DEFAULT (1 + 1), \
             KEY k_expr ((id + 1)), KEY k_last (last))",
            "INSERT INTO t (id, first, last) VALUES (1, 'Ada', 'Lovelace')",
        ],
    )
    .await;
    let current = alter::load::table_def(pool, &db, "t").await.unwrap();
    // The server prints string literals escaped; they are read back as plain SQL.
    let generated = column(&current, "full").generated.clone().unwrap();
    assert!(
        generated.stored && generated.expression.contains("' '"),
        "{generated:?}"
    );
    let k_expr = current.indexes.iter().find(|i| i.name == "k_expr").unwrap();
    assert!(k_expr.columns[0].expression.is_some() && k_expr.columns[0].name.is_empty());
    assert!(alter::diff(&current, &current).unwrap().is_empty());

    // Comments on the generated and the expression-default column, one moves up, one key goes,
    // one column comes: those columns are written out again, expressions included.
    let mut d = current.clone();
    d.columns[3].comment = "who".into();
    d.columns[4].comment = "label".into();
    let tag = d.columns.remove(4);
    d.columns.insert(1, tag);
    d.indexes.retain(|i| i.name != "k_last");
    d.columns.push(new_column("extra", "int"));
    alter::apply::apply(pool, &db, "t", &current, &d)
        .await
        .unwrap();

    let live = alter::load::table_def(pool, &db, "t").await.unwrap();
    assert_eq!(
        names(&live),
        ["id", "tag", "first", "last", "full", "score", "extra"]
    );
    assert_eq!(
        column(&live, "full").generated,
        column(&current, "full").generated
    );
    assert_eq!(column(&live, "full").comment, "who");
    assert_eq!(
        column(&live, "tag").default,
        column(&current, "tag").default
    );
    assert_eq!(column(&live, "tag").comment, "label");
    assert_eq!(
        column(&live, "score").default,
        column(&current, "score").default
    );
    assert_eq!(live.indexes.len(), 1);
    assert_eq!(live.indexes[0], *k_expr);
    let row = rows(&session, &conn, &db, "SELECT full, tag FROM t").await;
    assert_eq!(row, [[json!("Ada Lovelace"), json!("a bc'd")]]);
    done(session, &conn, &db).await;
}

#[tokio::test]
async fn mysql_schema_preview_counts_nulls_and_warns_before_data_is_touched() {
    if !enabled() {
        return;
    }
    let (session, conn, db) = fresh("warn").await;
    let pool = session.mysql().unwrap();
    exec_all(
        &session,
        &conn,
        &db,
        &[
            "CREATE TABLE t (id INT PRIMARY KEY, v VARCHAR(100) NULL, w INT NULL, ok INT NULL)",
            "INSERT INTO t VALUES (1, 'long value here', NULL, 1), (2, NULL, 2, 2), (3, 'x', NULL, 3)",
        ],
    )
    .await;
    let current = alter::load::table_def(pool, &db, "t").await.unwrap();
    let mut d = current.clone();
    d.columns[1].column_type = "varchar(5)".into();
    d.columns[1].nullable = false;
    d.columns[1].default = ColumnDefault::Absent;
    d.columns[2].nullable = false;
    d.columns[2].default = ColumnDefault::Absent;
    d.columns[3].nullable = false;
    d.columns[3].default = ColumnDefault::Absent; // no NULLs: no warning
    let preview = alter::apply::preview(pool, &db, "t", &current, &d)
        .await
        .unwrap();
    let sql = &preview.sql;
    assert!(!preview.destructive);
    assert!(
        sql.contains("-- WARNING: Column v: Column type changes from varchar(100) to varchar(5)"),
        "{sql}"
    );
    assert!(
        sql.contains("Column v becomes NOT NULL but 1 rows hold NULL"),
        "{sql}"
    );
    assert!(
        sql.contains("Column w becomes NOT NULL but 2 rows hold NULL"),
        "{sql}"
    );
    assert!(!sql.contains("Column ok becomes NOT NULL"), "{sql}");
    // The review itself changed nothing.
    assert_eq!(
        alter::load::table_def(pool, &db, "t").await.unwrap(),
        current
    );

    // Hostile definitions never reach the server.
    let mut bad = current.clone();
    bad.columns[1].column_type = "int); DROP TABLE t; --".into();
    assert!(matches!(
        alter::apply::apply(pool, &db, "t", &current, &bad).await,
        Err(AppError::Invalid(_))
    ));
    let mut bad = current.clone();
    bad.columns[1].default = ColumnDefault::Expr("1); DROP TABLE t; (1".into());
    assert!(matches!(
        alter::apply::preview(pool, &db, "t", &current, &bad).await,
        Err(AppError::Invalid(_))
    ));
    assert_eq!(
        alter::load::table_def(pool, &db, "t").await.unwrap(),
        current
    );
    done(session, &conn, &db).await;
}

#[tokio::test]
async fn mysql_schema_database_info_lists_tables_views_triggers_routines_and_events() {
    if !enabled() {
        return;
    }
    let (session, conn, db) = fresh("info").await;
    let pool = session.mysql().unwrap();
    exec_all(
        &session,
        &conn,
        &db,
        &[
            "CREATE TABLE t (id INT PRIMARY KEY, v VARCHAR(10)) COMMENT 'first'",
            "CREATE TABLE a (id INT PRIMARY KEY) ENGINE=MyISAM",
            "INSERT INTO t VALUES (1, 'a'), (2, 'b')",
            "CREATE VIEW vw AS SELECT id FROM t",
            "CREATE TRIGGER trg BEFORE INSERT ON t FOR EACH ROW SET NEW.v = 'x'",
            "CREATE PROCEDURE p() SELECT 1",
            "CREATE FUNCTION f() RETURNS INT DETERMINISTIC RETURN 1",
            "CREATE EVENT ev ON SCHEDULE EVERY 1 DAY DISABLE DO SELECT 1",
            "CREATE EVENT ev_once ON SCHEDULE AT '2099-01-01 00:00:00' DISABLE DO SELECT 1",
        ],
    )
    .await;
    let info = database_info(pool, &db).await.unwrap();
    assert_eq!((info.tables, info.views), (2, 1));
    assert_eq!(info.collation, "utf8mb4_0900_ai_ci");
    assert!(!info.truncated);
    let tables: Vec<(&str, Option<&str>)> = info
        .table_list
        .iter()
        .map(|t| (t.name.as_str(), t.engine.as_deref()))
        .collect();
    assert_eq!(tables, [("a", Some("MyISAM")), ("t", Some("InnoDB"))]);
    let t = &info.table_list[1];
    assert_eq!(t.comment, "first");
    assert_eq!(t.collation.as_deref(), Some("utf8mb4_0900_ai_ci"));
    assert!(t.data_bytes.is_some_and(|b| b > 0) && t.index_bytes.is_some());
    assert_eq!(info.view_names, ["vw"]);
    assert_eq!(info.triggers.len(), 1);
    let trigger = &info.triggers[0];
    assert_eq!(
        (
            trigger.name.as_str(),
            trigger.table.as_str(),
            trigger.timing.as_str(),
            trigger.event.as_str()
        ),
        ("trg", "t", "BEFORE", "INSERT")
    );
    let routines: Vec<(&str, &str)> = info
        .routines
        .iter()
        .map(|r| (r.name.as_str(), r.kind.as_str()))
        .collect();
    assert_eq!(routines, [("f", "FUNCTION"), ("p", "PROCEDURE")]);
    let events: Vec<(&str, &str, &str)> = info
        .events
        .iter()
        .map(|e| (e.name.as_str(), e.status.as_str(), e.schedule.as_str()))
        .collect();
    assert_eq!(
        events,
        [
            ("ev", "DISABLED", "every 1 DAY"),
            ("ev_once", "DISABLED", "at 2099-01-01 00:00:00")
        ]
    );
    assert!(matches!(
        database_info(pool, "it_mysql_schema_missing").await,
        Err(AppError::NotFound(_))
    ));
    done(session, &conn, &db).await;
}

#[tokio::test]
async fn mysql_schema_create_builds_a_table_that_reads_back_the_same() {
    if !enabled() {
        return;
    }
    let (session, conn, db) = fresh("create").await;
    let pool = session.mysql().unwrap();

    let mut id = new_column("id", "bigint unsigned");
    id.nullable = false;
    id.default = ColumnDefault::Absent;
    id.auto_increment = true;
    let mut code = new_column("code", "varchar(20)");
    code.nullable = false;
    code.default = ColumnDefault::Literal("a b".into());
    code.collation = Some("utf8mb4_bin".into());
    let mut stamp = new_column("stamp", "timestamp");
    stamp.nullable = false;
    stamp.default = ColumnDefault::Expr("CURRENT_TIMESTAMP".into());
    stamp.on_update = Some("CURRENT_TIMESTAMP".into());
    let mut note = new_column("note", "text");
    note.comment = "it's a note".into();
    // The reader reports a text column's inherited collation; the statement leaves it out.
    note.collation = Some("utf8mb4_0900_ai_ci".into());
    let mut by_code = IndexDef {
        name: "k_code".into(),
        kind: IndexKind::Index,
        columns: vec![part("code"), part("stamp")],
        comment: String::new(),
    };
    by_code.columns[0].prefix = Some(8);
    by_code.columns[1].desc = true;
    let mut def = TableDef {
        columns: vec![id, code, stamp, note],
        primary_key: vec!["id".into()],
        // In name order, as the reader lists them.
        indexes: vec![
            IndexDef {
                name: "ft_note".into(),
                kind: IndexKind::Fulltext,
                columns: vec![part("note")],
                comment: String::new(),
            },
            by_code,
            IndexDef {
                name: "u_code".into(),
                kind: IndexKind::Unique,
                columns: vec![part("code")],
                comment: String::new(),
            },
        ],
        options: TableOptions {
            engine: Some("InnoDB".into()),
            collation: Some("utf8mb4_0900_ai_ci".into()),
            comment: "made here".into(),
            auto_increment: Some(100),
            convert: false,
        },
    };

    alter::apply::create(pool, &db, "made", &def).await.unwrap();
    let live = alter::load::table_def(pool, &db, "made").await.unwrap();
    assert!(
        live.same_structure(&settled(&def, &live)),
        "{live:?}\n{def:?}"
    );
    assert_eq!(live.options.auto_increment, Some(100));

    // The same table again is the server's error; a system schema is refused before it.
    assert!(matches!(
        alter::apply::create(pool, &db, "made", &def).await,
        Err(AppError::Query(_))
    ));
    assert!(matches!(
        alter::apply::create(pool, "mysql", "made", &def).await,
        Err(AppError::Invalid(_))
    ));

    // A table the server made, with every kind of column, can be made again from its read-back.
    exec_all(
        &session,
        &conn,
        &db,
        &["CREATE TABLE src (\
               id INT NOT NULL AUTO_INCREMENT, \
               kind ENUM('x','y z','it''s') NOT NULL DEFAULT 'y z', \
               token VARCHAR(36) NOT NULL DEFAULT (UUID()), \
               price DECIMAL(10,2) NOT NULL DEFAULT 0, \
               total DECIMAL(12,2) GENERATED ALWAYS AS (price * 2) STORED, \
               hidden INT NULL INVISIBLE, \
               PRIMARY KEY (id), \
               KEY k_multi (kind, price DESC)\
             ) ENGINE=InnoDB COMMENT='source'"],
    )
    .await;
    def = alter::load::table_def(pool, &db, "src").await.unwrap();
    alter::apply::create(pool, &db, "copy", &def).await.unwrap();
    let copy = alter::load::table_def(pool, &db, "copy").await.unwrap();
    assert!(copy.same_structure(&def), "{copy:?}\n{def:?}");
    done(session, &conn, &db).await;
}
