//! PostgreSQL roles, what they may do, and extensions, against the `postgres` service in
//! dev/docker-compose.yml. Skipped unless DBIQUE_IT=1.
//!
//! Roles belong to the whole server, so each test owns roles named `it_pg_roles_<test>_…`,
//! dropped first and last; schemas are `it_pg_roles_<test>` in database `dbique`.

use dbique_lib::db::Session;
use dbique_lib::db::postgres::tools::roles::{self, NewRole};
use dbique_lib::error::AppError;
use dbique_lib::store::{Connection, Kind};

const PASSWORD: &str = "dbique";
/// Quote, backslash, double quote, semicolon and a space: all must survive the literal.
const ROLE_PASSWORD: &str = "p'w\\x\"1 ;--";

fn enabled() -> bool {
    std::env::var("DBIQUE_IT").is_ok_and(|v| v == "1")
}

fn conn(user: &str) -> Connection {
    Connection {
        attached: Vec::new(),
        id: String::new(),
        name: "it-pg-roles".into(),
        folder_id: None,
        kind: Kind::Postgres,
        host: "127.0.0.1".into(),
        port: 35432,
        username: Some(user.into()),
        database: Some("dbique".into()),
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

fn spec(name: &str) -> NewRole {
    NewRole {
        name: name.into(),
        login: true,
        password: ROLE_PASSWORD.into(),
        superuser: false,
        create_db: false,
        create_role: false,
        replication: false,
        connection_limit: None,
        valid_until: String::new(),
        member_of: Vec::new(),
    }
}

/// A superuser session on `dbique` that first runs `setup`.
async fn admin(setup: &[&str]) -> Session {
    let root = conn("postgres");
    let session = Session::connect(&root, Some(PASSWORD)).await.unwrap();
    for sql in setup {
        session
            .execute(&root, sql, None)
            .await
            .unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
    session
}

async fn run(session: &Session, sql: &str) {
    session
        .execute(&conn("postgres"), sql, None)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
}

#[tokio::test]
async fn a_new_login_role_with_a_password_and_membership_logs_in_and_can_be_dropped() {
    if !enabled() {
        return;
    }
    let (group, role) = ("it_pg_roles_login_group", "it_pg_roles_login_app");
    let session = admin(&[
        &format!("DROP ROLE IF EXISTS {role}"),
        &format!("DROP ROLE IF EXISTS {group}"),
        &format!("CREATE ROLE {group}"),
    ])
    .await;
    let db = session.postgres().unwrap();

    let listed = roles::roles(db).await.unwrap();
    assert!(!listed.truncated);
    let postgres = listed.items.iter().find(|r| r.name == "postgres").unwrap();
    assert!(postgres.can_login && postgres.superuser && postgres.connection_limit == -1);
    assert!(postgres.valid_until.is_none() && postgres.member_of.is_empty());
    // The server's own `pg_…` roles come after the user's.
    let first_server_role = listed.items.iter().position(|r| r.name.starts_with("pg_"));
    assert!(
        listed.items[first_server_role.unwrap()..]
            .iter()
            .all(|r| r.name.starts_with("pg_"))
    );

    let mut new = spec(role);
    new.create_db = true;
    new.connection_limit = Some(3);
    new.valid_until = "2099-01-01".into();
    new.member_of = vec![group.into()];
    let shown = roles::preview(&new).unwrap();
    assert!(
        shown.contains("PASSWORD '***'") && !shown.contains("p'w"),
        "{shown}"
    );
    roles::create(db, &new).await.unwrap();

    let created = roles::roles(db)
        .await
        .unwrap()
        .items
        .into_iter()
        .find(|r| r.name == role)
        .expect("the new role is listed");
    assert!(created.can_login && created.create_db);
    assert!(!created.superuser && !created.create_role && !created.replication);
    assert_eq!(created.connection_limit, 3);
    assert!(
        created
            .valid_until
            .is_some_and(|v| v.starts_with("2099-01-01"))
    );
    assert_eq!(created.member_of, [group]);

    // The server stored a verifier, and never saw the password.
    let stored = session
        .execute(
            &conn("postgres"),
            &format!("SELECT rolpassword FROM pg_authid WHERE rolname = '{role}'"),
            None,
        )
        .await
        .unwrap();
    let stored = stored.rows[0][0].as_str().unwrap();
    assert!(stored.starts_with("SCRAM-SHA-256$") && !stored.contains("p'w"));

    // It logs in with the password as typed, and only with it.
    let login = Session::connect(&conn(role), Some(ROLE_PASSWORD))
        .await
        .unwrap();
    login.close().await;
    let Err(AppError::Connection(message)) = Session::connect(&conn(role), Some("wrong")).await
    else {
        panic!("a wrong password must not connect");
    };
    assert!(message.contains("28P01"), "{message}");

    // Creating it again fails in the server's words, without the password.
    let again = roles::create(db, &new).await.unwrap_err().to_string();
    assert!(again.contains("42710") && !again.contains("p'w"), "{again}");

    roles::drop_role(db, role).await.unwrap();
    assert!(
        roles::roles(db)
            .await
            .unwrap()
            .items
            .iter()
            .all(|r| r.name != role)
    );
    assert!(
        Session::connect(&conn(role), Some(ROLE_PASSWORD))
            .await
            .is_err()
    );
    // A role that is gone cannot be dropped again.
    assert!(
        roles::drop_role(db, role)
            .await
            .unwrap_err()
            .to_string()
            .contains("42704")
    );

    run(&session, &format!("DROP ROLE {group}")).await;
    session.close().await;
}

#[tokio::test]
async fn privileges_show_what_a_role_holds_directly_or_through_membership() {
    if !enabled() {
        return;
    }
    let schema = "it_pg_roles_priv";
    let (reader, member, nobody) = (
        "it_pg_roles_priv_reader",
        "it_pg_roles_priv_member",
        "it_pg_roles_priv_nobody",
    );
    let session = admin(&[
        &format!("DROP SCHEMA IF EXISTS {schema} CASCADE"),
        &format!("DROP ROLE IF EXISTS {member}"),
        &format!("DROP ROLE IF EXISTS {reader}"),
        &format!("DROP ROLE IF EXISTS {nobody}"),
        &format!("CREATE SCHEMA {schema}"),
        &format!("CREATE TABLE {schema}.granted (id int)"),
        &format!("CREATE TABLE {schema}.ungranted (id int)"),
        &format!("CREATE TABLE {schema}.colonly (id int, \"Full Name\" text, secret text)"),
        &format!("CREATE TABLE {schema}.mixed (id int, name text)"),
        &format!("CREATE VIEW {schema}.seen AS SELECT id FROM {schema}.granted"),
        &format!("CREATE ROLE {reader}"),
        &format!("CREATE ROLE {member} IN ROLE {reader}"),
        &format!("CREATE ROLE {nobody}"),
        &format!("GRANT USAGE ON SCHEMA {schema} TO {reader}"),
        &format!("GRANT SELECT, INSERT ON {schema}.granted TO {reader}"),
        &format!("GRANT SELECT ON {schema}.seen TO {reader}"),
        &format!("GRANT SELECT (id, \"Full Name\"), UPDATE (\"Full Name\") ON {schema}.colonly TO {reader}"),
        &format!("GRANT SELECT ON {schema}.mixed TO {reader}"),
        &format!("GRANT UPDATE (name) ON {schema}.mixed TO {reader}"),
    ])
    .await;
    let db = session.postgres().unwrap();

    let direct = roles::privileges(db, reader, Some("dbique")).await.unwrap();
    assert_eq!(direct.database, "dbique");
    assert!(!direct.truncated);
    let granted = direct
        .tables
        .iter()
        .find(|t| t.schema == schema && t.name == "granted")
        .expect("the granted table is listed");
    assert_eq!(granted.kind, "table");
    assert_eq!(granted.privileges, ["SELECT", "INSERT"]);
    // Column grants show per privilege with their columns; a column the table-level privilege
    // already covers is not repeated.
    let privileges_of = |name: &str| {
        direct
            .tables
            .iter()
            .find(|t| t.name == name)
            .unwrap_or_else(|| panic!("{name} is listed"))
            .privileges
            .clone()
    };
    assert_eq!(
        privileges_of("colonly"),
        ["SELECT (id, \"Full Name\")", "UPDATE (\"Full Name\")"]
    );
    assert_eq!(privileges_of("mixed"), ["SELECT", "UPDATE (name)"]);
    let seen = direct.tables.iter().find(|t| t.name == "seen").unwrap();
    assert_eq!(seen.kind, "view");
    assert!(
        direct.tables.iter().all(|t| t.name != "ungranted"),
        "a table the role holds nothing on is not listed"
    );
    let schema_row = direct.schemas.iter().find(|s| s.name == schema).unwrap();
    assert!(schema_row.usage && !schema_row.create);
    // Every login may connect to a database until it is revoked from PUBLIC.
    let dbique = direct
        .databases
        .iter()
        .find(|d| d.name == "dbique")
        .unwrap();
    assert!(dbique.connect && dbique.temp && !dbique.create);
    assert!(direct.databases.iter().all(|d| d.name != "template0"));

    // A member inherits what the group holds.
    let inherited = roles::privileges(db, member, None).await.unwrap();
    assert!(
        inherited
            .tables
            .iter()
            .any(|t| t.name == "granted" && t.privileges.contains(&"INSERT".to_string()))
    );
    assert!(
        inherited
            .schemas
            .iter()
            .any(|s| s.name == schema && s.usage)
    );

    // A role with nothing sees no table of the schema, and no usage of it.
    let none = roles::privileges(db, nobody, None).await.unwrap();
    assert!(none.tables.iter().all(|t| t.schema != schema));
    assert!(none.schemas.iter().any(|s| s.name == schema && !s.usage));

    // A superuser may do everything.
    let root = roles::privileges(db, "postgres", None).await.unwrap();
    let all = root.tables.iter().find(|t| t.name == "ungranted").unwrap();
    assert_eq!(all.privileges.len(), 7);

    let missing = roles::privileges(db, "it_pg_roles_priv_missing", None).await;
    assert!(missing.unwrap_err().to_string().contains("42704"));

    for sql in [
        format!("DROP SCHEMA {schema} CASCADE"),
        format!("DROP ROLE {member}"),
        format!("DROP ROLE {reader}"),
        format!("DROP ROLE {nobody}"),
    ] {
        run(&session, &sql).await;
    }
    session.close().await;
}

#[tokio::test]
async fn an_available_extension_can_be_created_in_a_schema_and_dropped() {
    if !enabled() {
        return;
    }
    let schema = "it_pg_roles_ext";
    let session = admin(&[
        &format!("DROP SCHEMA IF EXISTS {schema} CASCADE"),
        &format!("CREATE SCHEMA {schema}"),
    ])
    .await;
    let db = session.postgres().unwrap();

    let before = roles::extensions(db, "dbique").await.unwrap();
    assert!(
        before
            .installed
            .iter()
            .any(|e| e.name == "plpgsql" && e.schema == "pg_catalog")
    );
    // One that is on the image and that nobody has installed.
    let Some(name) = ["pg_trgm", "hstore", "citext"]
        .into_iter()
        .find(|n| before.available.iter().any(|a| a.name == *n))
    else {
        eprintln!("skipped: no pg_trgm, hstore or citext available on this server");
        run(&session, &format!("DROP SCHEMA {schema} CASCADE")).await;
        session.close().await;
        return;
    };
    let offered = before.available.iter().find(|a| a.name == name).unwrap();
    assert!(offered.default_version.is_some());

    roles::create_extension(db, "dbique", name, Some(schema))
        .await
        .unwrap();
    let after = roles::extensions(db, "dbique").await.unwrap();
    let installed = after.installed.iter().find(|e| e.name == name).unwrap();
    assert_eq!(installed.schema, schema);
    assert_eq!(Some(&installed.version), offered.default_version.as_ref());
    assert!(
        after.available.iter().all(|a| a.name != name),
        "installed ones are not offered"
    );
    // Installing twice is the server's error.
    assert!(
        roles::create_extension(db, "dbique", name, None)
            .await
            .unwrap_err()
            .to_string()
            .contains("42710")
    );

    // Dropping the schema's extension needs no CASCADE here; an unknown one is an error.
    roles::drop_extension(db, "dbique", name).await.unwrap();
    let gone = roles::extensions(db, "dbique").await.unwrap();
    assert!(gone.installed.iter().all(|e| e.name != name));
    assert!(gone.available.iter().any(|a| a.name == name));
    assert!(roles::drop_extension(db, "dbique", name).await.is_err());

    run(&session, &format!("DROP SCHEMA {schema} CASCADE")).await;
    session.close().await;
}
