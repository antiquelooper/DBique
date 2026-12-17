//! Creating a MySQL account with grants. Runs against the database in
//! dev/docker-compose.yml. Skipped unless DBIQUE_IT=1.

use dbique_lib::db::mysql::tools as mysql_tools;
use dbique_lib::db::mysql::tools::users::{NewUser, Scope, create};
use dbique_lib::db::{QueryResult, Session};
use dbique_lib::store::{Connection, Kind};

const ROOT_PASSWORD: &str = "dbique";
/// Quote, backslash and a placeholder character: all must survive the literal.
const USER_PASSWORD: &str = "p'w\\x?1";

fn enabled() -> bool {
    std::env::var("DBIQUE_IT").is_ok_and(|v| v == "1")
}

fn conn(username: &str, database: &str) -> Connection {
    Connection {
        attached: Vec::new(),
        id: String::new(),
        name: "it".into(),
        folder_id: None,
        kind: Kind::Mysql,
        host: "127.0.0.1".into(),
        port: 33306,
        username: Some(username.into()),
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

fn spec(user: &str, scope: Scope, privileges: &[&str]) -> NewUser {
    NewUser {
        user: user.into(),
        host: "%".into(),
        password: USER_PASSWORD.into(),
        scope,
        privileges: privileges.iter().map(|p| p.to_string()).collect(),
        grant_option: false,
        locked: false,
    }
}

async fn has_account(pool: &mysql_async::Pool, user: &str) -> bool {
    mysql_tools::users(pool)
        .await
        .unwrap()
        .items
        .iter()
        .any(|u| u.user == user)
}

#[tokio::test]
async fn read_only_account_logs_in_selects_and_cannot_insert() {
    if !enabled() {
        return;
    }
    let root = conn("root", "mysql");
    let session = Session::connect(&root, Some(ROOT_PASSWORD)).await.unwrap();
    let pool = session.mysql().unwrap();
    let (db, user) = ("it_mysql_users_ro", "it_mysql_users_ro_u");
    run(&session, &root, &format!("DROP DATABASE IF EXISTS {db}")).await;
    run(
        &session,
        &root,
        &format!("DROP USER IF EXISTS '{user}'@'%'"),
    )
    .await;
    run(&session, &root, &format!("CREATE DATABASE {db}")).await;
    run(&session, &root, &format!("CREATE TABLE {db}.t (id INT)")).await;
    run(&session, &root, &format!("INSERT INTO {db}.t VALUES (7)")).await;

    let new = spec(
        user,
        Scope::Database {
            database: db.into(),
        },
        &["SELECT", "SHOW VIEW"],
    );
    create(pool, &new).await.unwrap();

    let grants = mysql_tools::grants(pool, user, "%").await.unwrap().grants;
    // `_` is escaped, so the grant covers this database only.
    let on = "`it\\_mysql\\_users\\_ro`.*";
    assert!(
        grants
            .iter()
            .any(|g| g.starts_with("GRANT SELECT, SHOW VIEW ON") && g.contains(on)),
        "{grants:?}"
    );
    assert!(!grants.iter().any(|g| g.contains("WITH GRANT OPTION")));

    // The account works with the password as typed, and only reads.
    let own = conn(user, db);
    let login = Session::connect(&own, Some(USER_PASSWORD)).await.unwrap();
    let rows = run(&login, &own, "SELECT id FROM t").await;
    assert_eq!(rows.rows[0][0], serde_json::json!(7));
    let denied = login
        .execute(&own, "INSERT INTO t VALUES (8)", None)
        .await
        .unwrap_err()
        .to_string();
    assert!(denied.to_lowercase().contains("denied"), "{denied}");
    login.close().await;

    // The same user@host again says so and leaves the first account alone.
    let again = create(pool, &new).await.unwrap_err().to_string();
    assert!(again.contains("already exists"), "{again}");
    assert!(!again.contains(USER_PASSWORD));
    Session::connect(&own, Some(USER_PASSWORD))
        .await
        .unwrap()
        .close()
        .await;

    run(&session, &root, &format!("DROP USER '{user}'@'%'")).await;
    run(&session, &root, &format!("DROP DATABASE {db}")).await;
    session.close().await;
}

#[tokio::test]
async fn a_failed_grant_leaves_no_account_behind() {
    if !enabled() {
        return;
    }
    let root = conn("root", "mysql");
    let session = Session::connect(&root, Some(ROOT_PASSWORD)).await.unwrap();
    let pool = session.mysql().unwrap();
    let (db, user) = ("it_mysql_users_fail", "it_mysql_users_fail_u");
    run(&session, &root, &format!("DROP DATABASE IF EXISTS {db}")).await;
    run(
        &session,
        &root,
        &format!("DROP USER IF EXISTS '{user}'@'%'"),
    )
    .await;
    run(&session, &root, &format!("CREATE DATABASE {db}")).await;

    // The server refuses the GRANT (no such table) after CREATE USER succeeded.
    let missing = spec(
        user,
        Scope::Table {
            database: db.into(),
            table: "nope".into(),
        },
        &["SELECT"],
    );
    let err = create(pool, &missing).await.unwrap_err().to_string();
    assert!(err.contains("removed again"), "{err}");
    assert!(!err.contains(USER_PASSWORD));
    assert!(!has_account(pool, user).await);

    // A privilege that is not valid at the scope never reaches the server.
    let invalid = spec(
        user,
        Scope::Table {
            database: db.into(),
            table: "t".into(),
        },
        &["LOCK TABLES"],
    );
    let err = create(pool, &invalid).await.unwrap_err().to_string();
    assert!(err.contains("table level"), "{err}");
    assert!(!has_account(pool, user).await);

    run(&session, &root, &format!("DROP DATABASE {db}")).await;
    session.close().await;
}
