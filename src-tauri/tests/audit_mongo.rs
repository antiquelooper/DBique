//! MongoDB behavior fixed by the audit, against the MongoDB in dev/docker-compose.yml: a write
//! the server refuses is a failed statement, a script the protection cannot read counts as a
//! write, `system.*` collections are not dropped, a CSV with an unclosed quote is stopped at the
//! record cap, and a duplicate copies documents its validator refuses only with the right to.
//! Each test works in a database of its own. Skipped unless DBIQUE_IT=1.

use std::io::Write;

use dbique_lib::db::mongo::exec::{Job, Runs, cancel, run_script};
use dbique_lib::db::mongo::tools::{
    ExportFormat, ImportFormat, drop_collection, duplicate_collection, export_collection,
    import_file,
};
use dbique_lib::db::mysql::exec::{ScriptOptions, ScriptResult, Status};
use dbique_lib::db::{Session, protect};
use dbique_lib::error::AppError;
use dbique_lib::store::{Connection, Kind};
use mongodb::Client;
use mongodb::bson::{Document, doc};

const PASSWORD: &str = "dbique";

fn enabled() -> bool {
    std::env::var("DBIQUE_IT").is_ok_and(|v| v == "1")
}

fn root(read_only: bool) -> Connection {
    Connection {
        attached: Vec::new(),
        id: String::new(),
        name: "it".into(),
        folder_id: None,
        kind: Kind::Mongodb,
        host: "127.0.0.1".into(),
        port: 37017,
        username: Some("root".into()),
        database: None,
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

/// A connection and a database no other run uses; `finish` drops the database.
struct Fixture {
    session: Session,
    client: Client,
    db: String,
}

async fn fixture(tag: &str) -> Fixture {
    let session = Session::connect(&root(false), Some(PASSWORD))
        .await
        .unwrap();
    let client = session.mongo().unwrap().clone();
    let db = format!(
        "it_mongo_audit_{tag}_{}",
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    );
    Fixture {
        session,
        client,
        db,
    }
}

impl Fixture {
    async fn finish(self) {
        self.client.database(&self.db).drop().await.unwrap();
    }

    /// The statements as the editor runs them, in one script.
    async fn script(
        &self,
        conn: &Connection,
        statements: &[&str],
        continue_on_error: bool,
    ) -> ScriptResult {
        let statements: Vec<String> = statements.iter().map(|s| s.to_string()).collect();
        run_script(
            &self.client,
            &Runs::default(),
            conn,
            "it-request",
            Some(&self.db),
            &statements,
            ScriptOptions {
                continue_on_error,
                page_size: 50,
                page: 0,
            },
        )
        .await
        .unwrap()
    }

    async fn count(&self, collection: &str) -> u64 {
        self.client
            .database(&self.db)
            .collection::<Document>(collection)
            .count_documents(doc! {})
            .await
            .unwrap()
    }
}

fn statuses(result: &ScriptResult) -> Vec<Status> {
    result.outcomes.iter().map(|o| o.status).collect()
}

fn error_text(result: &ScriptResult, statement: usize) -> String {
    match &result.outcomes[statement].error {
        Some(AppError::Query(message)) => message.clone(),
        other => panic!("statement {statement} should fail with a query error, got {other:?}"),
    }
}

fn is_cancelled<T>(outcome: &Result<T, AppError>) -> bool {
    matches!(outcome, Err(AppError::Query(m)) if m == "Cancelled")
}

#[tokio::test]
async fn a_refused_write_is_a_failed_statement() {
    if !enabled() {
        return;
    }
    let fx = fixture("refused").await;
    let conn = root(false);
    fx.client
        .database(&fx.db)
        .run_command(doc! {
            "create": "checked",
            "validator": { "qty": { "$gte": 0 } },
            "validationAction": "error",
        })
        .await
        .unwrap();

    // Duplicate `_id`: the server answers `ok: 1` with `writeErrors`, which is still a failure.
    let stopped = fx
        .script(
            &conn,
            &[
                "db.dup.insertOne({_id: 1})",
                "db.dup.insertOne({_id: 1})",
                "db.dup.insertOne({_id: 2})",
            ],
            false,
        )
        .await;
    assert_eq!(statuses(&stopped), [Status::Ok, Status::Error]);
    let message = error_text(&stopped, 1);
    assert!(message.contains("E11000"), "{message}");
    // Stopped at the failure: the next statement never ran.
    assert_eq!(fx.count("dup").await, 1);

    let carried_on = fx
        .script(
            &conn,
            &["db.dup.insertOne({_id: 1})", "db.dup.insertOne({_id: 2})"],
            true,
        )
        .await;
    assert_eq!(statuses(&carried_on), [Status::Error, Status::Ok]);
    assert_eq!(fx.count("dup").await, 2);

    // A document the collection's validator refuses.
    let stopped = fx
        .script(
            &conn,
            &[
                "db.checked.insertOne({qty: -1})",
                "db.checked.insertOne({qty: 1})",
            ],
            false,
        )
        .await;
    assert_eq!(statuses(&stopped), [Status::Error]);
    let message = error_text(&stopped, 0);
    assert!(message.contains("validation"), "{message}");
    assert_eq!(fx.count("checked").await, 0);

    // An update or delete that matches nothing is not a failure.
    let quiet = fx
        .script(
            &conn,
            &[
                "db.dup.deleteMany({_id: 99})",
                "db.dup.updateOne({_id: 99}, {$set: {a: 1}})",
            ],
            false,
        )
        .await;
    assert_eq!(statuses(&quiet), [Status::Ok, Status::Ok]);

    fx.finish().await;
}

#[tokio::test]
async fn a_script_that_does_not_parse_is_not_run_on_a_read_only_connection() {
    if !enabled() {
        return;
    }
    let script = "db.a.find({x: });\ndb.users.deleteMany({})";
    assert!(protect::is_write(Kind::Mongodb, script));

    let fx = fixture("readonly").await;
    fx.client
        .database(&fx.db)
        .collection::<Document>("users")
        .insert_many([doc! { "_id": 1 }, doc! { "_id": 2 }])
        .await
        .unwrap();
    let conn = root(true);

    // The whole text through `Session::execute`, as the AI Run card sends it.
    let refused = fx.session.execute(&conn, script, Some(&fx.db)).await;
    assert!(
        matches!(&refused, Err(AppError::Invalid(m)) if m.contains("read-only")),
        "{refused:?}"
    );
    assert_eq!(fx.count("users").await, 2);

    // The editor sends the statements one by one and carries on past a failure.
    let split = fx
        .script(
            &conn,
            &["db.a.find({x: })", "db.users.deleteMany({})"],
            true,
        )
        .await;
    assert_eq!(statuses(&split), [Status::Error, Status::Error]);
    assert_eq!(fx.count("users").await, 2);
    // The same text as one statement is not run either.
    let whole = fx.script(&conn, &[script], true).await;
    assert_eq!(statuses(&whole), [Status::Error]);
    assert_eq!(fx.count("users").await, 2);

    // A read still runs there.
    let read = fx.script(&conn, &["db.users.find({})"], false).await;
    assert_eq!(statuses(&read), [Status::Ok]);

    fx.finish().await;
}

#[tokio::test]
async fn a_system_collection_is_not_dropped() {
    if !enabled() {
        return;
    }
    let fx = fixture("system").await;
    let database = fx.client.database(&fx.db);
    database
        .collection::<Document>("src")
        .insert_one(doc! { "_id": 1 })
        .await
        .unwrap();
    // A view makes the database's `system.views`, which holds the view's definition.
    database
        .run_command(doc! { "create": "src_view", "viewOn": "src", "pipeline": [] })
        .await
        .unwrap();
    // Reading `system.views` is not allowed even to root, so its presence is read from the list.
    let has_views = || async {
        let names = database
            .list_collection_names()
            .filter(doc! { "name": "system.views" })
            .await
            .unwrap();
        !names.is_empty()
    };
    assert!(has_views().await);

    let dropped = drop_collection(&fx.client, &fx.db, "system.views").await;
    assert!(
        matches!(&dropped, Err(AppError::Invalid(m)) if m.contains("reserved")),
        "{dropped:?}"
    );
    assert!(has_views().await);
    assert_eq!(fx.count("src_view").await, 1);

    // Any other name still drops.
    drop_collection(&fx.client, &fx.db, "src").await.unwrap();
    assert_eq!(fx.count("src").await, 0);

    fx.finish().await;
}

#[tokio::test]
async fn a_csv_with_an_unclosed_quote_stops_at_the_record_cap() {
    if !enabled() {
        return;
    }
    let fx = fixture("csv").await;
    let dir = std::env::temp_dir();
    let id = uuid::Uuid::new_v4().simple();

    // Past the 32 MiB cap of one record, written in pieces so the test holds none of it.
    let broken = dir.join(format!("dbique_audit_mongo_{id}_broken.csv"));
    let mut file = std::fs::File::create(&broken).unwrap();
    file.write_all(b"name,note\nann,\"never closed\n").unwrap();
    let line = vec![b'x'; 1 << 20];
    for _ in 0..34 {
        file.write_all(&line).unwrap();
        file.write_all(b"\n").unwrap();
    }
    drop(file);
    let imported = import_file(
        &fx.client,
        &fx.db,
        "csv",
        ImportFormat::Csv,
        &broken,
        &Job::default(),
    )
    .await;
    let _ = std::fs::remove_file(&broken);
    assert!(
        matches!(&imported, Err(AppError::Invalid(m)) if m.contains("A CSV record is too large")),
        "{imported:?}"
    );
    assert_eq!(fx.count("csv").await, 0);

    // A quoted cell with a line break, a comma and a quote still reads as one record.
    let fine = dir.join(format!("dbique_audit_mongo_{id}_fine.csv"));
    std::fs::write(
        &fine,
        "name,note\nann,\"two\nlines, \"\"quoted\"\"\"\nbob,plain\n",
    )
    .unwrap();
    let report = import_file(
        &fx.client,
        &fx.db,
        "csv",
        ImportFormat::Csv,
        &fine,
        &Job::default(),
    )
    .await
    .unwrap();
    let _ = std::fs::remove_file(&fine);
    assert_eq!(report.inserted, 2);
    let ann = fx
        .client
        .database(&fx.db)
        .collection::<Document>("csv")
        .find_one(doc! { "name": "ann" })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ann.get_str("note").unwrap(), "two\nlines, \"quoted\"");

    fx.finish().await;
}

#[tokio::test]
async fn a_cancelled_export_import_or_copy_stops_and_leaves_nothing() {
    if !enabled() {
        return;
    }
    let fx = fixture("cancel").await;
    let database = fx.client.database(&fx.db);
    database
        .collection::<Document>("src")
        .insert_many((0..50).map(|i| doc! { "_id": i, "a": i }))
        .await
        .unwrap();
    let dir = std::env::temp_dir();
    let id = uuid::Uuid::new_v4().simple();
    let target = dir.join(format!("dbique_audit_mongo_{id}_export.json"));
    let input = dir.join(format!("dbique_audit_mongo_{id}_input.jsonl"));
    std::fs::write(&input, "{\"a\": 1}\n{\"a\": 2}\n").unwrap();

    // A job that runs under a request id works as before: the id goes into each command's
    // `comment`, which the server accepts.
    let runs = Runs::default();
    let live = runs.start("it-live", &fx.client);
    let report = export_collection(
        &fx.client,
        &fx.db,
        "src",
        ExportFormat::Json,
        &target,
        &live,
    )
    .await
    .unwrap();
    assert_eq!(report.documents, 50);
    let imported = import_file(&fx.client, &fx.db, "dst", ImportFormat::Json, &input, &live)
        .await
        .unwrap();
    assert_eq!(imported.inserted, 2);
    let copy = duplicate_collection(&fx.client, &fx.db, "src", "src_live", &live)
        .await
        .unwrap();
    assert_eq!(copy.documents, 50);
    let _ = std::fs::remove_file(&target);

    // Stop pressed: each stops at its next step and leaves no file, no rows, no half-made copy.
    let job = runs.start("it-cancel", &fx.client);
    assert!(cancel(&runs, "it-cancel").await.unwrap());
    let exported =
        export_collection(&fx.client, &fx.db, "src", ExportFormat::Json, &target, &job).await;
    assert!(is_cancelled(&exported), "{exported:?}");
    assert!(!target.exists());
    let imported = import_file(&fx.client, &fx.db, "dst2", ImportFormat::Json, &input, &job).await;
    assert!(is_cancelled(&imported), "{imported:?}");
    assert_eq!(fx.count("dst2").await, 0);
    let copied = duplicate_collection(&fx.client, &fx.db, "src", "src_cancelled", &job).await;
    assert!(is_cancelled(&copied), "{copied:?}");
    let names = database.list_collection_names().await.unwrap();
    assert!(!names.contains(&"src_cancelled".to_string()), "{names:?}");
    let leftovers = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().contains(&id.to_string()))
        .count();
    assert_eq!(leftovers, 1, "only the import input remains");
    let _ = std::fs::remove_file(&input);
    fx.finish().await;
}

#[tokio::test]
async fn a_duplicate_copies_documents_its_validator_refuses() {
    if !enabled() {
        return;
    }
    let fx = fixture("dup").await;
    let database = fx.client.database(&fx.db);
    let docs = database.collection::<Document>("strict");
    docs.insert_many((0..500).map(|i| doc! { "_id": i, "a": i }))
        .await
        .unwrap();
    // Older documents the validator added later refuses, after some that pass.
    docs.insert_one(doc! { "_id": 500 }).await.unwrap();
    let validator =
        doc! { "collMod": "strict", "validator": { "$jsonSchema": { "required": ["a"] } } };
    database.run_command(validator).await.unwrap();
    database
        .collection::<Document>("plain")
        .insert_one(doc! { "_id": 1 })
        .await
        .unwrap();
    database
        .run_command(doc! { "create": "metrics", "timeseries": { "timeField": "t" } })
        .await
        .unwrap();

    // Root may bypass validation: every document arrives once.
    let copy = duplicate_collection(&fx.client, &fx.db, "strict", "strict_copy", &Job::default())
        .await
        .unwrap();
    assert_eq!(copy.documents, 501);
    assert_eq!(fx.count("strict_copy").await, 501);

    let refused = duplicate_collection(
        &fx.client,
        &fx.db,
        "metrics",
        "metrics_copy",
        &Job::default(),
    )
    .await;
    assert!(
        matches!(&refused, Err(AppError::Invalid(m)) if m.contains("time-series")),
        "{refused:?}"
    );

    // A readWrite user copies normal collections, and hears why the refused documents cannot be.
    let user = format!("{}_rw", fx.db);
    database
        .run_command(doc! { "createUser": &user, "pwd": PASSWORD, "roles": ["readWrite"] })
        .await
        .unwrap();
    let conn = Connection {
        username: Some(user.clone()),
        auth_database: Some(fx.db.clone()),
        file: None,
        ..root(false)
    };
    let rw = Session::connect(&conn, Some(PASSWORD)).await.unwrap();
    let rw = rw.mongo().unwrap();
    duplicate_collection(rw, &fx.db, "plain", "plain_copy", &Job::default())
        .await
        .unwrap();
    let refused = duplicate_collection(rw, &fx.db, "strict", "strict_rw", &Job::default()).await;
    assert!(
        matches!(&refused, Err(AppError::Invalid(m)) if m.contains("dbAdmin")),
        "{refused:?}"
    );
    let names = database.list_collection_names().await.unwrap();
    assert!(!names.contains(&"strict_rw".to_string()), "{names:?}");
    assert!(!names.contains(&"metrics_copy".to_string()), "{names:?}");

    database
        .run_command(doc! { "dropUser": &user })
        .await
        .unwrap();
    fx.finish().await;
}
