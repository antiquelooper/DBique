//! MongoDB administration from the panels: server status figures, creating a user with roles,
//! emptying a collection. Runs against the MongoDB in
//! dev/docker-compose.yml. Skipped unless DBIQUE_IT=1.

use std::time::Duration;

use dbique_lib::db::Session;
use dbique_lib::db::mongo::tools::{
    self as mongo_tools, CollectionOptions, IndexSpec, NewUser, RoleRef, Validation,
};
use dbique_lib::error::AppError;
use dbique_lib::store::{Connection, Kind};
use mongodb::bson::{Document, doc};
use mongodb::options::{ClientOptions, Credential};
use mongodb::{Client, Collection};

const PORT: u16 = 37017;
const ROOT_PASSWORD: &str = "dbique";

fn enabled() -> bool {
    std::env::var("DBIQUE_IT").is_ok_and(|v| v == "1")
}

async fn root() -> Session {
    let conn = Connection {
        attached: Vec::new(),
        id: String::new(),
        name: "it".into(),
        folder_id: None,
        kind: Kind::Mongodb,
        host: "127.0.0.1".into(),
        port: PORT,
        username: Some("root".into()),
        database: Some("admin".into()),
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
    Session::connect(&conn, Some(ROOT_PASSWORD)).await.unwrap()
}

/// A database name no other run uses.
fn unique_db(tag: &str) -> String {
    format!(
        "it_mongo_admin_{tag}_{}",
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    )
}

/// A client logged in as `user` of `source`, the way an application would. Errors on a wrong
/// password: nothing is checked before the first command.
async fn login(source: &str, user: &str, password: &str) -> Result<Client, mongodb::error::Error> {
    let mut options = ClientOptions::parse(format!("mongodb://127.0.0.1:{PORT}/")).await?;
    options.credential = Some(
        Credential::builder()
            .username(user.to_string())
            .password(password.to_string())
            .source(source.to_string())
            .build(),
    );
    options.server_selection_timeout = Some(Duration::from_secs(5));
    let client = Client::with_options(options)?;
    client
        .database(source)
        .run_command(doc! { "ping": 1 })
        .await?;
    Ok(client)
}

fn role(role: &str, db: &str) -> RoleRef {
    RoleRef {
        role: role.into(),
        db: db.into(),
    }
}

fn user(db: &str, name: &str, password: &str, roles: Vec<RoleRef>) -> NewUser {
    NewUser {
        db: db.into(),
        user: name.into(),
        password: password.into(),
        roles,
    }
}

async fn count(collection: &Collection<Document>) -> u64 {
    collection.count_documents(doc! {}).await.unwrap()
}

#[tokio::test]
async fn server_status_has_every_figure_the_cards_show() {
    if !enabled() {
        return;
    }
    let session = root().await;
    let client = session.mongo().unwrap();
    let status = mongo_tools::server_status(client).await.unwrap();

    assert!(!status.version.is_empty());
    assert_eq!(status.process, "mongod");
    assert!(status.uptime_secs > 0);
    let get = |pairs: &[(String, i64)], name: &str| {
        pairs
            .iter()
            .find(|(k, _)| k == name)
            .unwrap_or_else(|| panic!("no {name} in {pairs:?}"))
            .1
    };
    // Connections: this client is one of them, and the cap is current + available.
    assert!(get(&status.connections, "current") > 0);
    assert!(get(&status.connections, "available") > 0);
    get(&status.connections, "active");
    // Counters the panel turns into rates, and only the ones it shows.
    let counters: Vec<&str> = status.opcounters.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(
        counters,
        ["insert", "query", "update", "delete", "getmore", "command"]
    );
    assert!(get(&status.opcounters, "command") > 0);
    assert!(get(&status.network, "bytesIn") > 0 && get(&status.network, "bytesOut") > 0);
    assert!(get(&status.memory, "resident") > 0);
    assert!(status.network.iter().all(|(k, _)| k != "numRequests"));
    assert!(status.memory.iter().all(|(k, _)| k != "virtual"));
    // Latency counters per kind: time and operations since start.
    for kind in ["reads", "writes", "commands"] {
        let latency = status
            .op_latencies
            .iter()
            .find(|l| l.name == kind)
            .unwrap_or_else(|| panic!("no latency for {kind}"));
        assert!(latency.micros >= 0 && latency.ops >= 0);
    }
    // Lock queues and the WiredTiger cache.
    get(&status.queued, "readers");
    get(&status.queued, "writers");
    get(&status.active_clients, "readers");
    let cache = status.cache.expect("the dev server runs WiredTiger");
    assert!(cache.max > 0 && cache.used > 0 && cache.dirty >= 0 && cache.used <= cache.max * 2);
    // The dev server is a standalone: no replica set card.
    assert!(status.repl.is_none());

    // The header's machine line comes from hostInfo, asked for separately.
    let host = mongo_tools::host_info(client)
        .await
        .expect("root may run hostInfo");
    assert!(host.cores.unwrap_or(0) > 0 && host.memory_mb.unwrap_or(0) > 0);
    assert!(host.os.is_some());

    // Two samples: the counters only go up, so the panel's rates are never negative.
    let again = mongo_tools::server_status(client).await.unwrap();
    assert!(again.uptime_secs >= status.uptime_secs);
    assert!(get(&again.opcounters, "command") >= get(&status.opcounters, "command"));
}

#[tokio::test]
async fn a_new_user_logs_in_with_its_roles_and_an_existing_one_is_left_alone() {
    if !enabled() {
        return;
    }
    let session = root().await;
    let client = session.mongo().unwrap();
    let db = unique_db("user");
    let data: Collection<Document> = client.database(&db).collection("items");
    data.insert_one(doc! { "n": 1 }).await.unwrap();

    // A custom role of this database is listed, and can be granted.
    client
        .database(&db)
        .run_command(doc! {
            "createRole": "it_reader_role",
            "privileges": [{ "resource": { "db": db.as_str(), "collection": "items" }, "actions": ["find"] }],
            "roles": [],
        })
        .await
        .unwrap();
    assert_eq!(
        mongo_tools::custom_roles(client, &db).await.unwrap(),
        ["it_reader_role"]
    );

    // Read-only: the user logs in with this database as authSource, reads and cannot write.
    let reader = user(&db, "it_reader", "reader-pw-1", vec![role("read", &db)]);
    mongo_tools::create_user(client, &reader).await.unwrap();
    let listed = mongo_tools::users(client, &db).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(
        (listed[0].user.as_str(), listed[0].db.as_str()),
        ("it_reader", db.as_str())
    );
    assert_eq!(listed[0].roles[0].role, "read");
    let as_reader = login(&db, "it_reader", "reader-pw-1").await.unwrap();
    let theirs: Collection<Document> = as_reader.database(&db).collection("items");
    assert_eq!(count(&theirs).await, 1);
    assert!(theirs.insert_one(doc! { "n": 2 }).await.is_err());
    // Logging in against another authentication database does not work.
    assert!(login("admin", "it_reader", "reader-pw-1").await.is_err());

    // Read-write plus the custom role.
    let writer = user(
        &db,
        "it_writer",
        "writer-pw-1",
        vec![role("readWrite", &db), role("it_reader_role", &db)],
    );
    mongo_tools::create_user(client, &writer).await.unwrap();
    let as_writer = login(&db, "it_writer", "writer-pw-1").await.unwrap();
    let theirs: Collection<Document> = as_writer.database(&db).collection("items");
    theirs.insert_one(doc! { "n": 3 }).await.unwrap();
    assert_eq!(count(&data).await, 2);

    // The same name again, with another password: refused, and nothing changed.
    let again = user(
        &db,
        "it_reader",
        "intruder-pw-9",
        vec![role("dbOwner", &db)],
    );
    let refusal = mongo_tools::create_user(client, &again).await.unwrap_err();
    assert!(
        matches!(&refusal, AppError::Invalid(m) if m.contains("already exists") && m.contains("it_reader")),
        "{refusal:?}"
    );
    assert!(!refusal.to_string().contains("intruder-pw-9"));
    assert!(login(&db, "it_reader", "reader-pw-1").await.is_ok());
    assert!(login(&db, "it_reader", "intruder-pw-9").await.is_err());
    let roles = &mongo_tools::users(client, &db)
        .await
        .unwrap()
        .into_iter()
        .find(|u| u.user == "it_reader")
        .unwrap()
        .roles;
    assert_eq!(roles.len(), 1);
    assert_eq!(roles[0].role, "read");

    // A server refusal (no such role) names the role and never the password.
    let secret = "never-in-an-error-4711";
    let bad = user(&db, "it_nobody", secret, vec![role("noSuchRole", &db)]);
    let refusal = mongo_tools::create_user(client, &bad).await.unwrap_err();
    assert!(refusal.to_string().contains("noSuchRole"), "{refusal}");
    assert!(!format!("{refusal:?}").contains(secret));
    assert!(
        mongo_tools::users(client, &db)
            .await
            .unwrap()
            .iter()
            .all(|u| u.user != "it_nobody")
    );

    // Roles that exist only on admin are refused for a user of another database.
    let any = user(
        &db,
        "it_any",
        "any-pw-1",
        vec![role("readAnyDatabase", &db)],
    );
    assert!(mongo_tools::create_user(client, &any).await.is_err());

    // In admin the same roles work: a monitoring user reads serverStatus.
    let monitor_name = format!("it_monitor_{}", &db[db.len() - 8..]);
    let monitor = user(
        "admin",
        &monitor_name,
        "monitor-pw-1",
        vec![role("clusterMonitor", "admin")],
    );
    mongo_tools::create_user(client, &monitor).await.unwrap();
    let as_monitor = login("admin", &monitor_name, "monitor-pw-1").await.unwrap();
    assert!(
        mongo_tools::server_status(&as_monitor)
            .await
            .unwrap()
            .uptime_secs
            > 0
    );
    client
        .database("admin")
        .run_command(doc! { "dropUser": &monitor_name })
        .await
        .unwrap();

    // Users and roles are kept in admin, so dropping the database does not remove them.
    let database = client.database(&db);
    database
        .run_command(doc! { "dropAllUsersFromDatabase": 1 })
        .await
        .unwrap();
    database
        .run_command(doc! { "dropAllRolesFromDatabase": 1 })
        .await
        .unwrap();
    mongo_tools::drop_database(client, &db).await.unwrap();
    assert!(mongo_tools::users(client, &db).await.unwrap().is_empty());
}

#[tokio::test]
async fn emptying_a_collection_keeps_its_indexes_and_validator() {
    if !enabled() {
        return;
    }
    let session = root().await;
    let client = session.mongo().unwrap();
    let db = unique_db("empty");
    mongo_tools::create_collection(
        client,
        &db,
        "items",
        &CollectionOptions {
            validator: Some(r#"{"$jsonSchema": {"required": ["n"]}}"#.into()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    mongo_tools::create_index(
        client,
        &db,
        "items",
        &IndexSpec {
            keys: r#"{"n": 1}"#.into(),
            name: None,
            unique: true,
            sparse: false,
            ttl_seconds: None,
            partial_filter: None,
        },
    )
    .await
    .unwrap();
    let items: Collection<Document> = client.database(&db).collection("items");
    items
        .insert_many((0..7).map(|n| doc! { "n": n }))
        .await
        .unwrap();
    // A neighbour must not be touched.
    let other: Collection<Document> = client.database(&db).collection("other");
    other.insert_one(doc! { "n": 1 }).await.unwrap();

    assert_eq!(
        mongo_tools::empty_collection(client, &db, "items")
            .await
            .unwrap(),
        7
    );
    assert_eq!(count(&items).await, 0);
    assert_eq!(count(&other).await, 1);
    // Same collection: the index and the validator are still there and still enforced.
    let names: Vec<String> = mongo_tools::list_indexes(client, &db, "items")
        .await
        .unwrap()
        .into_iter()
        .map(|ix| ix.name)
        .collect();
    assert_eq!(names, ["_id_", "n_1"]);
    let Validation { validator, .. } = mongo_tools::get_validation(client, &db, "items")
        .await
        .unwrap();
    assert!(validator.contains("$jsonSchema"), "{validator}");
    assert!(items.insert_one(doc! { "other": true }).await.is_err());
    items.insert_one(doc! { "n": 1 }).await.unwrap();
    assert!(
        items.insert_one(doc! { "n": 1 }).await.is_err(),
        "the unique index still works"
    );

    // Emptying an empty collection is fine and says zero.
    items.delete_many(doc! {}).await.unwrap();
    assert_eq!(
        mongo_tools::empty_collection(client, &db, "items")
            .await
            .unwrap(),
        0
    );

    // `system.*` is refused before the server is asked: admin.system.users holds every user.
    let refusal = mongo_tools::empty_collection(client, "admin", "system.users")
        .await
        .unwrap_err();
    assert!(matches!(refusal, AppError::Invalid(_)), "{refusal:?}");
    assert!(
        mongo_tools::users(client, "admin")
            .await
            .unwrap()
            .iter()
            .any(|u| u.user == "root")
    );

    mongo_tools::drop_database(client, &db).await.unwrap();
}
