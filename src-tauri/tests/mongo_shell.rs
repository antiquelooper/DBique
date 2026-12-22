//! MongoDB shell syntax, paged results, totals, stopping and the auth database. Runs
//! against the MongoDB in dev/docker-compose.yml, each test in a
//! database of its own. Skipped unless DBIQUE_IT=1.

use std::sync::Arc;
use std::time::Duration;

use dbique_lib::db::mongo::exec::{self as mongo_exec, Runs};
use dbique_lib::db::mysql::exec::{ScriptOptions, ScriptResult, Status};
use dbique_lib::db::{QueryResult, RESULT_BYTE_LIMIT, Session, TotalKind};
use dbique_lib::error::AppError;
use dbique_lib::store::{Connection, Kind};
use mongodb::Client;
use mongodb::bson::{Document, doc};
use serde_json::{Value, json};

const PASSWORD: &str = "dbique";

fn enabled() -> bool {
    std::env::var("DBIQUE_IT").is_ok_and(|v| v == "1")
}

fn root() -> Connection {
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
        read_only: false,
        auth_database: None,
        file: None,
        ssh: None,
    }
}

/// A connection and a database no other run uses; `finish` drops the database.
struct Fixture {
    session: Session,
    client: Client,
    conn: Connection,
    db: String,
}

async fn fixture(tag: &str) -> Fixture {
    let conn = root();
    let session = Session::connect(&conn, Some(PASSWORD)).await.unwrap();
    let client = session.mongo().unwrap().clone();
    let db = format!(
        "it_mongo_shell_{tag}_{}",
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    );
    Fixture {
        session,
        client,
        conn,
        db,
    }
}

impl Fixture {
    async fn finish(self) {
        self.client.database(&self.db).drop().await.unwrap();
    }

    /// One statement, whole, the way `Session::execute` runs it.
    async fn exec(&self, text: &str) -> QueryResult {
        self.session
            .execute(&self.conn, text, Some(&self.db))
            .await
            .unwrap_or_else(|e| panic!("{text}: {e}"))
    }

    /// The statements as the editor runs them: one script, page `page` of `size`.
    async fn script(&self, statements: &[&str], page: usize, size: usize) -> ScriptResult {
        self.script_as(&self.conn, statements, options(page, size, false))
            .await
    }

    async fn script_as(
        &self,
        conn: &Connection,
        statements: &[&str],
        options: ScriptOptions,
    ) -> ScriptResult {
        let statements: Vec<String> = statements.iter().map(|s| s.to_string()).collect();
        mongo_exec::run_script(
            &self.client,
            &Runs::default(),
            conn,
            "it-request",
            Some(&self.db),
            &statements,
            options,
        )
        .await
        .unwrap()
    }

    /// Page `page` of one `find`/`aggregate`.
    async fn page(&self, statement: &str, page: usize, size: usize) -> QueryResult {
        let mut result = self.script(&[statement], page, size).await;
        let outcome = result.outcomes.remove(0);
        if let Some(error) = outcome.error {
            panic!("{statement}: {error}");
        }
        outcome.result.unwrap()
    }
}

fn options(page: usize, page_size: usize, continue_on_error: bool) -> ScriptOptions {
    ScriptOptions {
        continue_on_error,
        page_size,
        page,
    }
}

fn documents(result: &QueryResult) -> &[Value] {
    result.documents.as_deref().expect("documents")
}

/// The `_id`s of a page of documents numbered with plain integers.
fn ids(result: &QueryResult) -> Vec<i64> {
    documents(result)
        .iter()
        .map(|d| d["_id"]["$numberInt"].as_str().unwrap().parse().unwrap())
        .collect()
}

#[tokio::test]
async fn every_shell_form_runs_like_its_command_document() {
    if !enabled() {
        return;
    }
    let fx = fixture("forms").await;
    let inserted = fx
        .exec(
            r#"db.people.insertMany([
                {_id: 1, name: "Ann", age: 31, city: "Seoul", tags: ["a", "b"]},
                {_id: 2, name: "Bob", age: 25, city: "Busan"},
                {_id: 3, name: "Cy", age: 40, city: "Seoul"},
                {_id: 4, name: "Di", age: 25, city: "Daegu"},
            ])"#,
        )
        .await;
    assert_eq!(inserted.affected, Some(4));

    // Reads: the shell form and the command it stands for answer the same.
    for (shell, command) in [
        (
            r#"db.people.find({city: "Seoul"}, {name: 1}).sort({age: -1}).limit(5).skip(0)"#,
            r#"{"find": "people", "filter": {"city": "Seoul"}, "projection": {"name": 1}, "sort": {"age": -1}, "limit": 5, "skip": 0}"#,
        ),
        ("db.people.find()", r#"{"find": "people", "filter": {}}"#),
        (
            "db.people.findOne({_id: 2})",
            r#"{"find": "people", "filter": {"_id": 2}, "limit": 1}"#,
        ),
        (
            r#"db.people.aggregate([{$group: {_id: "$city", n: {$sum: 1}}}, {$sort: {_id: 1}}])"#,
            r#"{"aggregate": "people", "pipeline": [{"$group": {"_id": "$city", "n": {"$sum": 1}}}, {"$sort": {"_id": 1}}], "cursor": {}}"#,
        ),
        (
            "db.people.countDocuments({age: {$gte: 30}})",
            r#"{"count": "people", "query": {"age": {"$gte": 30}}}"#,
        ),
        (
            "db.people.estimatedDocumentCount()",
            r#"{"count": "people"}"#,
        ),
        (
            r#"db.people.distinct("city", {age: {$lt: 40}})"#,
            r#"{"distinct": "people", "key": "city", "query": {"age": {"$lt": 40}}}"#,
        ),
        ("db.people.getIndexes()", r#"{"listIndexes": "people"}"#),
        (
            "db.getCollection('people').find({_id: 1})",
            r#"{"find": "people", "filter": {"_id": 1}}"#,
        ),
        (
            r#"db["people"].find({_id: 1})"#,
            r#"{"find": "people", "filter": {"_id": 1}}"#,
        ),
        (
            r#"db.runCommand({count: "people"})"#,
            r#"{"count": "people"}"#,
        ),
        (
            "show collections",
            r#"{"listCollections": 1, "nameOnly": true}"#,
        ),
        (
            "db.people.find({age: 25}).explain()",
            r#"{"explain": {"find": "people", "filter": {"age": 25}}, "verbosity": "queryPlanner"}"#,
        ),
    ] {
        let by_shell = fx.exec(shell).await;
        let by_json = fx.exec(command).await;
        assert_eq!(by_shell.documents, by_json.documents, "{shell}");
        assert_eq!(by_shell.columns, by_json.columns, "{shell}");
        assert!(!documents(&by_shell).is_empty(), "{shell}");
    }
    let cities = fx.exec(r#"db.people.distinct("city")"#).await;
    assert_eq!(
        cities.documents.unwrap()[0]["values"],
        json!(["Busan", "Daegu", "Seoul"])
    );

    // Writes, each checked by what it did.
    let one = fx
        .exec(r#"db.people.insertOne({_id: 5, name: "Eve", age: 22, city: "Seoul"})"#)
        .await;
    assert_eq!(one.affected, Some(1));
    let updated = fx
        .exec("db.people.updateOne({_id: 5}, {$set: {age: 23}})")
        .await;
    assert_eq!(updated.affected, Some(1));
    let many = fx
        .exec(r#"db.people.updateMany({city: "Seoul"}, {$inc: {age: 1}})"#)
        .await;
    assert_eq!(many.affected, Some(3));
    let eve = fx.exec("db.people.findOne({_id: 5})").await;
    assert_eq!(
        eve.documents.unwrap()[0]["age"],
        json!({"$numberInt": "24"})
    );
    let replaced = fx
        .exec(r#"db.people.replaceOne({_id: 5}, {name: "Eve2"})"#)
        .await;
    assert_eq!(replaced.affected, Some(1));
    let eve = fx.exec("db.people.findOne({_id: 5})").await;
    assert_eq!(
        eve.documents.unwrap()[0],
        json!({"_id": {"$numberInt": "5"}, "name": "Eve2"})
    );
    // An upsert creates the document; the shell form of a replacement without operators is refused.
    fx.exec("db.people.updateOne({_id: 99}, {$set: {x: 1}}, {upsert: true})")
        .await;
    assert_eq!(
        fx.exec("db.people.countDocuments({_id: 99})")
            .await
            .documents
            .unwrap()[0]["n"],
        json!({"$numberInt": "1"})
    );
    let refused = fx
        .session
        .execute(
            &fx.conn,
            "db.people.updateOne({_id: 1}, {name: 'x'})",
            Some(&fx.db),
        )
        .await
        .unwrap_err();
    assert!(matches!(&refused, AppError::Invalid(m) if m.contains("replaceOne()")));
    assert_eq!(
        fx.exec("db.people.deleteOne({_id: 99})").await.affected,
        Some(1)
    );
    assert_eq!(
        fx.exec("db.people.deleteMany({age: 25})").await.affected,
        Some(2)
    );
    // Indexes.
    fx.exec("db.people.createIndex({name: 1, age: -1}, {unique: true})")
        .await;
    let indexes = fx.exec("db.people.getIndexes()").await;
    assert!(
        documents(&indexes)
            .iter()
            .any(|i| i["name"] == "name_1_age_-1" && i["unique"] == json!(true)),
        "{:?}",
        indexes.documents
    );
    fx.exec(r#"db.people.dropIndex("name_1_age_-1")"#).await;
    assert_eq!(documents(&fx.exec("db.people.getIndexes()").await).len(), 1);
    fx.finish().await;
}

#[tokio::test]
async fn literals_keep_their_bson_types() {
    if !enabled() {
        return;
    }
    let fx = fixture("types").await;
    fx.exec(
        r#"db.types.insertOne({
            _id: ObjectId("65a1b2c3d4e5f60718293a4b"),
            at: ISODate("2024-01-01T00:00:00Z"),
            at2: new Date("2024-01-01"),
            big: NumberLong("9007199254740993"),
            long_int: 3000000000,
            small: NumberInt(5),
            int: 7,
            double: 1.5,
            whole_double: 2.0,
            dec: NumberDecimal("1.25"),
            id: UUID("123e4567-e89b-12d3-a456-426614174000"),
            ts: Timestamp(1, 2),
            re: /^a.c/is,
            nothing: null,
            list: [1, "two", {three: 3},],
            // a comment
            "quoted key": 'single \'quoted\'',
        })"#,
    )
    .await;
    let found = fx.exec("db.types.find()").await;
    let d = &documents(&found)[0];
    assert_eq!(d["_id"], json!({"$oid": "65a1b2c3d4e5f60718293a4b"}));
    assert_eq!(d["at"], json!({"$date": {"$numberLong": "1704067200000"}}));
    assert_eq!(d["at2"], d["at"]);
    assert_eq!(d["big"], json!({"$numberLong": "9007199254740993"}));
    assert_eq!(d["long_int"], json!({"$numberLong": "3000000000"}));
    assert_eq!(d["small"], json!({"$numberInt": "5"}));
    assert_eq!(d["int"], json!({"$numberInt": "7"}));
    assert_eq!(d["double"], json!({"$numberDouble": "1.5"}));
    assert_eq!(d["whole_double"], json!({"$numberDouble": "2.0"}));
    assert_eq!(d["dec"], json!({"$numberDecimal": "1.25"}));
    assert_eq!(d["id"]["$binary"]["subType"], "04");
    assert_eq!(d["ts"], json!({"$timestamp": {"t": 1, "i": 2}}));
    assert_eq!(
        d["re"],
        json!({"$regularExpression": {"pattern": "^a.c", "options": "is"}})
    );
    assert_eq!(d["nothing"], Value::Null);
    assert_eq!(d["quoted key"], "single 'quoted'");
    // A filter with the same literals finds it again.
    let again = fx
        .exec(
            r#"db.types.find({_id: ObjectId("65a1b2c3d4e5f60718293a4b"), at: {$gte: ISODate("2023-12-31T23:59:59.999Z")}, id: UUID("123e4567-e89b-12d3-a456-426614174000")})"#,
        )
        .await;
    assert_eq!(documents(&again).len(), 1);
    fx.finish().await;
}

#[tokio::test]
async fn use_show_and_get_name_run_in_a_script() {
    if !enabled() {
        return;
    }
    let fx = fixture("use").await;
    fx.exec("db.c.insertOne({a: 1})").await;
    let other = format!("{}_other", fx.db);
    // The script starts without a database and moves between two.
    let statements: Vec<String> = [
        format!("use {}", fx.db),
        "db.getName()".to_string(),
        "db.c.find()".to_string(),
        format!("use {other}"),
        "db.getName()".to_string(),
        "db.c.find()".to_string(),
        "show dbs".to_string(),
    ]
    .into();
    let result = mongo_exec::run_script(
        &fx.client,
        &Runs::default(),
        &fx.conn,
        "it-use",
        None,
        &statements,
        options(0, 100, false),
    )
    .await
    .unwrap();
    assert_eq!(result.outcomes.len(), 7);
    let out = |i: usize| result.outcomes[i].result.as_ref().unwrap();
    assert_eq!(
        out(0).mongo.as_ref().unwrap().select.as_deref(),
        Some(fx.db.as_str())
    );
    assert!(out(0).columns.is_empty());
    assert_eq!(documents(out(1))[0]["value"], json!(fx.db));
    assert_eq!(documents(out(2)).len(), 1);
    assert_eq!(
        out(3).mongo.as_ref().unwrap().select.as_deref(),
        Some(other.as_str())
    );
    assert_eq!(documents(out(4))[0]["value"], json!(other));
    // Each result remembers the database it came from, so a later page asks the same one.
    assert_eq!(out(2).mongo.as_ref().unwrap().database, fx.db);
    assert_eq!(out(5).mongo.as_ref().unwrap().database, other);
    assert!(documents(out(5)).is_empty());
    assert!(
        documents(out(6)).iter().any(|d| d["name"] == json!(fx.db)),
        "show dbs lists the database that has data"
    );
    // Without a database a collection command is refused; `use` and `show dbs` are not.
    let none = mongo_exec::run_script(
        &fx.client,
        &Runs::default(),
        &fx.conn,
        "it-none",
        None,
        &["db.c.find()".to_string()],
        options(0, 100, false),
    )
    .await
    .unwrap();
    assert!(matches!(
        &none.outcomes[0].error,
        Some(AppError::Invalid(m)) if m.contains("Select a database")
    ));
    fx.finish().await;
}

#[tokio::test]
async fn a_script_stops_at_the_first_error_unless_told_to_go_on() {
    if !enabled() {
        return;
    }
    let fx = fixture("errors").await;
    fx.exec("db.c.insertOne({a: 1})").await;
    let statements = ["db.c.find()", "db.c.oops()", r#"{"count": "c"}"#];
    let stopped = fx.script(&statements, 0, 100).await;
    assert_eq!(stopped.outcomes.len(), 2);
    assert_eq!(stopped.outcomes[0].status, Status::Ok);
    assert_eq!(stopped.outcomes[1].status, Status::Error);
    // The error says where in the statement.
    assert!(matches!(
        &stopped.outcomes[1].error,
        Some(AppError::Invalid(m)) if m.starts_with("line 1, column 6:") && m.contains("oops")
    ));
    let went_on = fx
        .script_as(&fx.conn, &statements, options(0, 100, true))
        .await;
    assert_eq!(went_on.outcomes.len(), 3);
    assert_eq!(went_on.outcomes[2].status, Status::Ok);
    // A server error is an outcome too.
    let server = fx.script(&[r#"{"find": 5}"#], 0, 100).await;
    assert!(matches!(server.outcomes[0].error, Some(AppError::Query(_))));
    fx.finish().await;
}

#[tokio::test]
async fn pages_of_a_thousand_documents_neither_overlap_nor_skip() {
    if !enabled() {
        return;
    }
    let fx = fixture("paging").await;
    let n = fx.client.database(&fx.db).collection::<Document>("n");
    n.insert_many((0..1000).map(|i| doc! { "_id": i, "grp": i % 7, "even": i % 2 == 0 }))
        .await
        .unwrap();

    // Every page size, no sort of its own: all the documents once, in `_id` order.
    for size in [50, 100, 200] {
        let mut seen = Vec::new();
        for page in 0.. {
            let result = fx.page("db.n.find()", page, size).await;
            let paging = result.paging.as_ref().unwrap();
            assert_eq!((paging.page, paging.page_size), (page, size));
            assert!(result.row_count() <= size);
            seen.extend(ids(&result));
            if !paging.has_more {
                assert_eq!(paging.total, Some(1000), "the last page knows the total");
                assert_eq!(paging.total_kind, TotalKind::Exact);
                break;
            }
            assert_eq!(result.row_count(), size);
        }
        assert_eq!(seen, (0..1000).collect::<Vec<_>>(), "page size {size}");
    }

    // A sort of the user's own runs as given; with `_id` breaking its ties, pages tile the result.
    let mut seen = Vec::new();
    for page in 0..10 {
        seen.extend(ids(&fx
            .page("db.n.find().sort({grp: -1, _id: 1})", page, 100)
            .await));
    }
    let mut expected: Vec<i64> = (0..1000).collect();
    expected.sort_by_key(|i| (-(i % 7), *i));
    assert_eq!(seen, expected);

    // An aggregate gets $skip/$limit after its pipeline.
    let mut seen = Vec::new();
    for page in 0.. {
        let result = fx
            .page("db.n.aggregate([{$match: {even: true}}])", page, 200)
            .await;
        seen.extend(ids(&result));
        if !result.paging.as_ref().unwrap().has_more {
            assert_eq!(result.paging.unwrap().total, Some(500));
            break;
        }
    }
    assert_eq!(seen, (0..1000).step_by(2).collect::<Vec<_>>());
    // A pipeline of its own that sorts keeps its order.
    let top = fx
        .page(
            "db.n.aggregate([{$group: {_id: '$grp', n: {$sum: 1}}}, {$sort: {n: -1, _id: -1}}])",
            0,
            3,
        )
        .await;
    assert!(top.paging.as_ref().unwrap().has_more);
    assert_eq!(
        documents(&top)
            .iter()
            .map(|d| d["_id"]["$numberInt"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["5", "4", "3"]
    );

    // The query's own skip and limit bound the pages: 10..260 in pages of 100, 100 and 50.
    let mut seen = Vec::new();
    for (page, rows) in [(0, 100), (1, 100), (2, 50)] {
        let result = fx.page("db.n.find().skip(10).limit(250)", page, 100).await;
        assert_eq!(result.row_count(), rows, "page {page}");
        let paging = result.paging.as_ref().unwrap();
        assert_eq!(paging.has_more, page < 2);
        if page == 0 {
            assert_eq!(paging.total, Some(250));
            assert_eq!(paging.total_kind, TotalKind::Exact);
        }
        seen.extend(ids(&result));
    }
    assert_eq!(seen, (10..260).collect::<Vec<_>>());
    let beyond = fx.page("db.n.find().skip(10).limit(250)", 3, 100).await;
    assert_eq!(beyond.row_count(), 0);
    assert_eq!(beyond.paging.unwrap().total, None);

    // A page past the end is empty and knows nothing; the empty first page knows it is empty.
    let past = fx.page("db.n.find()", 99, 100).await;
    assert_eq!(past.row_count(), 0);
    let paging = past.paging.unwrap();
    assert!(!paging.has_more);
    assert_eq!(paging.total, None);
    let none = fx.page("db.n.find({grp: 99})", 0, 100).await;
    assert_eq!(none.paging.unwrap().total, Some(0));

    // The same pages come from a JSON command document.
    let by_json = fx.page(r#"{"find": "n", "filter": {}}"#, 2, 100).await;
    assert_eq!(ids(&by_json), (200..300).collect::<Vec<_>>());
    fx.finish().await;
}

// On a worker thread, as the app runs commands: there the driver may not have its session back in
// the pool when the next command starts, so a page that read its later batches outside the
// session of its cursor failed on some runs. The test's own thread never shows it.
#[tokio::test(flavor = "multi_thread")]
async fn pages_stop_at_the_byte_budget_with_whole_documents() {
    if !enabled() {
        return;
    }
    tokio::spawn(async {
        let fx = fixture("bytes").await;
        // 100 documents of one 1,000,000-byte string: the budget runs out inside document 68,
        // which is kept.
        const TEXT: usize = 1_000_000;
        let whole = RESULT_BYTE_LIMIT.div_ceil(TEXT);
        let text = "x".repeat(TEXT);
        fx.client
            .database(&fx.db)
            .collection::<Document>("big")
            .insert_many((0..100).map(|i| doc! { "_id": i, "v": text.as_str() }))
            .await
            .unwrap();

        for _ in 0..8 {
            // A page the budget cut short: no next page reaches the documents past it.
            let cut = fx.page("db.big.find()", 0, 100).await;
            assert_eq!(ids(&cut), (0..whole as i64).collect::<Vec<_>>());
            assert!(cut.truncated);
            let paging = cut.paging.unwrap();
            assert!(!paging.has_more && paging.total.is_none());
        }

        // The budget leaving out only the document asked for past the page: a whole page.
        let full = fx.page("db.big.find()", 0, whole).await;
        assert_eq!(ids(&full).len(), whole);
        assert!(!full.truncated && full.paging.unwrap().has_more);
        fx.finish().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn totals_are_estimated_without_a_filter_and_counted_with_one() {
    if !enabled() {
        return;
    }
    let fx = fixture("totals").await;
    let n = fx.client.database(&fx.db).collection::<Document>("n");
    n.insert_many((0..1000).map(|i| doc! { "_id": i, "even": i % 2 == 0, "third": i % 3 == 0 }))
        .await
        .unwrap();

    // No filter: the collection's metadata, `~N`.
    let all = fx.page("db.n.find()", 0, 100).await;
    let paging = all.paging.unwrap();
    assert_eq!(
        (paging.total, paging.total_kind),
        (Some(1000), TotalKind::Estimate)
    );
    // A filter: counted, exact.
    let even = fx.page("db.n.find({even: true})", 0, 100).await;
    let paging = even.paging.unwrap();
    assert_eq!(
        (paging.total, paging.total_kind),
        (Some(500), TotalKind::Exact)
    );
    let third = fx
        .page("db.n.find({third: true}).sort({_id: -1})", 0, 50)
        .await;
    assert_eq!(third.paging.unwrap().total, Some(334));
    // The estimate follows the collection, the exact count follows the filter.
    n.delete_many(doc! { "_id": { "$gte": 900 } })
        .await
        .unwrap();
    let after = fx.page("db.n.find()", 0, 100).await;
    assert_eq!(after.paging.unwrap().total, Some(900));
    // Page 2 onwards does not count again: the view keeps the first answer.
    let later = fx.page("db.n.find({even: true})", 1, 100).await;
    assert_eq!(later.paging.unwrap().total, None);
    fx.finish().await;
}

#[tokio::test]
async fn a_count_that_takes_too_long_gives_a_lower_bound() {
    if !enabled() {
        return;
    }
    let fx = fixture("slowcount").await;
    let c = fx.client.database(&fx.db).collection::<Document>("slow");
    c.insert_many((0..300).map(|i| doc! { "_id": i }))
        .await
        .unwrap();
    // 30 ms per document: a page of 10 takes about a third of a second, counting 300 takes 9 s.
    let result = fx
        .page(
            r#"db.slow.find({$expr: {$function: {body: "function() { sleep(30); return true; }", args: [], lang: "js"}}})"#,
            0,
            10,
        )
        .await;
    let paging = result.paging.unwrap();
    assert!(paging.has_more);
    assert_eq!(
        (paging.total, paging.total_kind),
        (Some(10), TotalKind::AtLeast)
    );
    fx.finish().await;
}

#[tokio::test]
async fn stop_kills_the_running_statement() {
    if !enabled() {
        return;
    }
    let fx = fixture("stop").await;
    let c = fx.client.database(&fx.db).collection::<Document>("slow");
    c.insert_many((0..500).map(|i| doc! { "_id": i }))
        .await
        .unwrap();
    let runs = Arc::new(Runs::default());
    let statements: Vec<String> = [
        // Scans 500 documents at 100 ms each unless it is stopped.
        r#"db.slow.find({$expr: {$function: {body: "function() { sleep(100); return true; }", args: [], lang: "js"}}})"#,
        "db.slow.find()",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let job = {
        let (client, runs, conn, db) = (
            fx.client.clone(),
            runs.clone(),
            fx.conn.clone(),
            fx.db.clone(),
        );
        tokio::spawn(async move {
            mongo_exec::run_script(
                &client,
                &runs,
                &conn,
                "it-stop",
                Some(&db),
                &statements,
                options(0, 100, true),
            )
            .await
        })
    };
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let started = std::time::Instant::now();
    assert!(mongo_exec::cancel(&runs, "it-stop").await.unwrap());
    let result = tokio::time::timeout(Duration::from_secs(10), job)
        .await
        .expect("the statement stops")
        .unwrap()
        .unwrap();
    assert!(started.elapsed() < Duration::from_secs(8));
    assert!(result.cancelled);
    // The killed statement is cancelled, not an error, and the next one never starts.
    assert_eq!(result.outcomes.len(), 1);
    assert_eq!(result.outcomes[0].status, Status::Cancelled);
    assert!(result.outcomes[0].error.is_none());
    // Nothing runs under the id any more.
    assert!(!mongo_exec::cancel(&runs, "it-stop").await.unwrap());
    fx.finish().await;
}

/// Starts `statement` (one that scans for about a minute), stops it after a moment and returns
/// how the script ended.
async fn stopped(fx: &Fixture, request_id: &str, statement: &str) -> ScriptResult {
    let runs = Arc::new(Runs::default());
    let job = {
        let (client, runs, conn, db) = (
            fx.client.clone(),
            runs.clone(),
            fx.conn.clone(),
            fx.db.clone(),
        );
        let (id, statements) = (request_id.to_string(), vec![statement.to_string()]);
        tokio::spawn(async move {
            mongo_exec::run_script(
                &client,
                &runs,
                &conn,
                &id,
                Some(&db),
                &statements,
                options(0, 100, false),
            )
            .await
        })
    };
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(mongo_exec::cancel(&runs, request_id).await.unwrap());
    tokio::time::timeout(Duration::from_secs(10), job)
        .await
        .expect("the statement stops")
        .unwrap()
        .unwrap()
}

const SLOW_FILTER: &str = r#"{$expr: {$function: {body: "function() { sleep(100); return true; }", args: [], lang: "js"}}}"#;

#[tokio::test]
async fn stop_reaches_an_explain_and_a_command_with_a_comment_of_its_own() {
    if !enabled() {
        return;
    }
    let fx = fixture("stopexplain").await;
    let c = fx.client.database(&fx.db).collection::<Document>("slow");
    c.insert_many((0..500).map(|i| doc! { "_id": i }))
        .await
        .unwrap();
    for (id, statement) in [
        // `executionStats` runs the query, so it is as slow as the query.
        (
            "it-explain",
            format!(r#"db.slow.find({SLOW_FILTER}).explain("executionStats")"#),
        ),
        // The user's comment stays on the command, and the request id beside it.
        (
            "it-comment",
            format!(r#"db.slow.aggregate([{{$match: {SLOW_FILTER}}}], {{comment: "nightly"}})"#),
        ),
    ] {
        let started = std::time::Instant::now();
        let result = stopped(&fx, id, &statement).await;
        assert!(started.elapsed() < Duration::from_secs(8), "{statement}");
        assert!(result.cancelled, "{statement}");
        assert_eq!(result.outcomes.len(), 1, "{statement}");
        assert_eq!(result.outcomes[0].status, Status::Cancelled, "{statement}");
    }
    fx.finish().await;
}

#[tokio::test]
async fn views_and_time_series_page_in_the_servers_order_and_are_counted() {
    if !enabled() {
        return;
    }
    let fx = fixture("views").await;
    let db = fx.client.database(&fx.db);
    db.collection::<Document>("n")
        .insert_many((0..30).map(|i| doc! { "_id": i, "n": i }))
        .await
        .unwrap();
    db.run_command(doc! {
        "create": "by_n_desc", "viewOn": "n", "pipeline": [{ "$sort": { "n": -1 } }],
    })
    .await
    .unwrap();
    // The view's own order, not `_id` order, in `find` and in `aggregate` alike.
    for statement in [
        "db.by_n_desc.find()",
        "db.by_n_desc.aggregate([{$match: {}}])",
    ] {
        let first = fx.page(statement, 0, 10).await;
        assert_eq!(
            ids(&first),
            (20..30).rev().collect::<Vec<_>>(),
            "{statement}"
        );
        let second = fx.page(statement, 1, 10).await;
        assert_eq!(
            ids(&second),
            (10..20).rev().collect::<Vec<_>>(),
            "{statement}"
        );
    }
    // The unfiltered count of a view reads its documents, bounded: it still gives the total.
    let total = fx
        .page("db.by_n_desc.find()", 0, 10)
        .await
        .paging
        .unwrap()
        .total;
    assert_eq!(total, Some(30));

    // A time-series collection has no `_id` index: it pages without the default sort.
    db.run_command(doc! { "create": "readings", "timeseries": { "timeField": "t" } })
        .await
        .unwrap();
    let base = mongodb::bson::DateTime::now().timestamp_millis();
    db.collection::<Document>("readings")
        .insert_many((0..30).map(|i| {
            doc! { "t": mongodb::bson::DateTime::from_millis(base + i * 1000), "v": i }
        }))
        .await
        .unwrap();
    let first = fx.page("db.readings.find()", 0, 10).await;
    assert_eq!(first.row_count(), 10);
    let paging = first.paging.unwrap();
    assert!(paging.has_more);
    assert_eq!(paging.total, Some(30));
    let last = fx.page("db.readings.find()", 2, 10).await;
    assert_eq!(last.row_count(), 10);
    fx.finish().await;
}

#[tokio::test]
async fn a_read_only_connection_refuses_shell_writes() {
    if !enabled() {
        return;
    }
    let fx = fixture("readonly").await;
    fx.exec("db.c.insertOne({a: 1})").await;
    let read_only = Connection {
        read_only: true,
        ..fx.conn.clone()
    };
    let statements = [
        "db.c.find()",
        "db.c.deleteMany({})",
        "db.c.aggregate([{$out: 'copy'}])",
        r#"{"drop": "c"}"#,
        "use somewhere",
    ];
    let result = fx
        .script_as(&read_only, &statements, options(0, 100, true))
        .await;
    let statuses: Vec<Status> = result.outcomes.iter().map(|o| o.status).collect();
    assert_eq!(
        statuses,
        [
            Status::Ok,
            Status::Error,
            Status::Error,
            Status::Error,
            Status::Ok
        ]
    );
    for refused in &result.outcomes[1..4] {
        assert!(matches!(&refused.error, Some(AppError::Invalid(m)) if m.contains("read-only")));
    }
    assert_eq!(
        documents(&fx.exec("db.c.find()").await).len(),
        1,
        "nothing was written"
    );
    fx.finish().await;
}

#[tokio::test]
async fn the_auth_database_is_where_the_user_was_created() {
    if !enabled() {
        return;
    }
    let fx = fixture("auth").await;
    let user = format!(
        "it_user_{}",
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    );
    let database = fx.client.database(&fx.db);
    database
        .run_command(doc! {
            "createUser": &user, "pwd": "pw-1234",
            "roles": [{ "role": "readWrite", "db": &fx.db }],
        })
        .await
        .unwrap();
    database
        .collection::<Document>("c")
        .insert_one(doc! { "a": 1 })
        .await
        .unwrap();

    let local = Connection {
        username: Some(user.clone()),
        database: Some(fx.db.clone()),
        auth_database: Some(fx.db.clone()),
        file: None,
        ..fx.conn.clone()
    };
    let session = Session::connect(&local, Some("pw-1234")).await.unwrap();
    let found = session.execute(&local, "db.c.find()", None).await.unwrap();
    assert_eq!(found.documents.unwrap().len(), 1);
    // Writing works too, and the same user is unknown to `admin`.
    session
        .execute(&local, "db.c.insertOne({a: 2})", None)
        .await
        .unwrap();
    for auth_database in [None, Some("admin".to_string()), Some("  ".to_string())] {
        let admin = Connection {
            auth_database,
            file: None,
            ..local.clone()
        };
        match Session::connect(&admin, Some("pw-1234")).await {
            Err(AppError::Connection(_)) => {}
            Err(other) => panic!("expected a connection error, got {other}"),
            Ok(_) => panic!("the user was created in {}, not in admin", fx.db),
        }
    }
    // A wrong password is refused with the right auth database too.
    assert!(Session::connect(&local, Some("nope")).await.is_err());

    database
        .run_command(doc! { "dropUser": &user })
        .await
        .unwrap();
    fx.finish().await;
}
