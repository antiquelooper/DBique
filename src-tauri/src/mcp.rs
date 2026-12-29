//! Read-only, metadata-only MCP server for one connection: `dbique mcp <config-dir> <connection-id>`.
//! A coding agent launches it over stdio and speaks newline-delimited JSON-RPC 2.0 to inspect
//! the schema itself. Tools return names, types and counts, never row, document or key values.
//! Nothing but JSON-RPC lines may be written to stdout.

use std::fmt::Write as _;
use std::io::{BufRead, Write as _};
use std::path::PathBuf;

use serde_json::{Value, json};

use crate::db::mongo::{self, CollectionDescription};
use crate::db::mysql::{self, TableDescription, TableInfo};
use crate::db::redis::{self, KeySample};
use crate::db::{Capped, FIELD_LIMIT, LIST_LIMIT, Session, target_db};
use crate::db::{postgres, sqlite};
use crate::error::{AppError, Result};
use crate::secrets::{self, Secrets};
use crate::ssh::Tunnel;
use crate::store::{Connection, Kind, Store};

/// Newest first; a client asking for something else gets the first.
const PROTOCOL_VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
const PARSE_ERROR: i64 = -32700;
const METHOD_NOT_FOUND: i64 = -32601;
const DATABASE_HINT: &str =
    "Database to inspect (Redis: the db index). Defaults to the connection's own database.";

struct Tool {
    name: &'static str,
    description: &'static str,
    /// The one required argument besides `database`: `(name, description)`.
    arg: Option<(&'static str, &'static str)>,
}

// No EXPLAIN tool: MySQL reads const tables while planning, so a plan's `Extra` leaks row values.
const MYSQL_TOOLS: [Tool; 3] = [
    Tool {
        name: "list_databases",
        description: "List the databases (schemas) on the server, without the system schemas.",
        arg: None,
    },
    Tool {
        name: "list_tables",
        description: "List a database's tables and views with an estimated row count.",
        arg: None,
    },
    Tool {
        name: "describe_table",
        description: "Show a table's columns (type, nullability, key, default, extra), indexes and foreign keys.",
        arg: Some(("table", "Table name.")),
    },
];

// EXPLAIN (COSTS OFF) without ANALYZE only plans: the plan holds the query's own literals, never
// row values, and COSTS OFF leaves out the planner's cost and row estimates, which come from the
// table's statistics.
const POSTGRES_TOOLS: [Tool; 4] = [
    Tool {
        name: "list_databases",
        description: "List the databases on the server one can connect to.",
        arg: None,
    },
    Tool {
        name: "list_tables",
        description: "List a database's tables and views as schema.table, with an estimated row count, without the system schemas.",
        arg: None,
    },
    Tool {
        name: "describe_table",
        description: "Show a table's or view's columns (type, nullability, primary key, default, identity or generated), indexes and foreign keys.",
        arg: Some(("table", "schema.table; a bare name is in public.")),
    },
    Tool {
        name: "explain",
        description: "Show how PostgreSQL would run a read statement (SELECT, WITH … SELECT, VALUES, TABLE), from EXPLAIN (COSTS OFF) without ANALYZE, without running it. The plan has no cost or row estimates.",
        arg: Some(("query", "One read statement.")),
    },
];

const MONGO_TOOLS: [Tool; 3] = [
    Tool {
        name: "list_databases",
        description: "List the databases on the server.",
        arg: None,
    },
    Tool {
        name: "list_collections",
        description: "List a database's collections.",
        arg: None,
    },
    Tool {
        name: "describe_collection",
        description: "Show a collection's field paths with BSON types and how many of up to 100 sampled \
                      documents have each (nested fields use dots, `[]` marks array elements), plus its \
                      indexes. Document values are never returned.",
        arg: Some(("collection", "Collection name.")),
    },
];

const REDIS_TOOLS: [Tool; 2] = [
    Tool {
        name: "list_databases",
        description: "List the databases that have keys, with their key counts.",
        arg: None,
    },
    Tool {
        name: "key_patterns",
        description: "Group up to 1000 sampled keys (SCAN) into `:`-separated patterns, with each \
                      pattern's key count and type. Only structure words stay: the first segment \
                      when it is a short word, a later word when it follows two or more different \
                      prefixes. Every other segment, the last one always, and every pattern only \
                      one key has are `*`. Key names and values are never returned.",
        arg: None,
    },
];

// EXPLAIN QUERY PLAN only plans: unlike MySQL's EXPLAIN it reads no rows and shows no values.
const SQLITE_TOOLS: [Tool; 4] = [
    Tool {
        name: "list_databases",
        description: "List the databases of the connection's file (always just main).",
        arg: None,
    },
    Tool {
        name: "list_tables",
        description: "List the tables and views.",
        arg: None,
    },
    Tool {
        name: "describe_table",
        description: "Show a table's or view's columns (declared type, NOT NULL, primary key, default), indexes and foreign keys.",
        arg: Some(("table", "Table or view name.")),
    },
    Tool {
        name: "explain",
        description: "Show how SQLite would run a read statement (SELECT, WITH … SELECT, VALUES), from EXPLAIN QUERY PLAN, without running it.",
        arg: Some(("query", "One read statement.")),
    },
];

fn tools(kind: Kind) -> &'static [Tool] {
    match kind {
        Kind::Mysql | Kind::Mariadb => &MYSQL_TOOLS,
        Kind::Postgres => &POSTGRES_TOOLS,
        Kind::Mongodb => &MONGO_TOOLS,
        Kind::Redis => &REDIS_TOOLS,
        Kind::Sqlite => &SQLITE_TOOLS,
    }
}

impl Tool {
    fn describe(&self) -> Value {
        let mut properties =
            json!({ "database": { "type": "string", "description": DATABASE_HINT } });
        let mut schema = json!({ "type": "object", "additionalProperties": false });
        if let Some((name, description)) = self.arg {
            properties[name] = json!({ "type": "string", "description": description });
            schema["required"] = json!([name]);
        }
        schema["properties"] = properties;
        json!({ "name": self.name, "description": self.description, "inputSchema": schema })
    }
}

/// Serves `conn_id` of the DBique store in `config_dir` on stdin/stdout until stdin closes.
/// The password comes from the keyring; it is never passed in arguments or the environment.
pub fn serve(config_dir: PathBuf, conn_id: &str) -> Result<()> {
    let conn = Store::load(config_dir)?.connection(conn_id)?.clone();
    let secrets = Secrets::new(secrets::SERVICE);
    let password = secrets.get(&Secrets::conn_account(conn_id))?;
    let ssh_secret = secrets.get(&Secrets::ssh_account(conn_id))?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(AppError::internal)?;

    // Blocking stdin is read on its own thread so the runtime keeps driving the database
    // drivers' background tasks (connection recycling, server monitoring) between messages.
    let (lines, mut inbox) = tokio::sync::mpsc::channel::<String>(16);
    std::thread::spawn(move || {
        for line in std::io::stdin()
            .lock()
            .lines()
            .map_while(std::result::Result::ok)
        {
            if lines.blocking_send(line).is_err() {
                break;
            }
        }
    });

    let mut server = Server::new(conn, password).with_ssh_secret(ssh_secret);
    runtime.block_on(async {
        let mut stdout = std::io::stdout();
        while let Some(line) = inbox.recv().await {
            if line.trim().is_empty() {
                continue;
            }
            let response = match serde_json::from_str::<Value>(&line) {
                Ok(request) => server.handle(&request).await,
                Err(e) => Some(error_response(
                    &Value::Null,
                    PARSE_ERROR,
                    &format!("Parse error: {e}"),
                )),
            };
            if let Some(response) = response {
                writeln!(stdout, "{response}")
                    .and_then(|()| stdout.flush())
                    .map_err(AppError::internal)?;
            }
        }
        Ok(())
    })
}

/// One MCP session over one connection. The database is reached on the first tool call that
/// needs it, so `initialize` and `tools/list` work even while the server is down.
pub struct Server {
    conn: Connection,
    password: Option<String>,
    ssh_secret: Option<String>,
    session: Option<Session>,
    /// Keeps the SSH tunnel of `session` open.
    tunnel: Option<Tunnel>,
}

impl Server {
    pub fn new(conn: Connection, password: Option<String>) -> Self {
        Self {
            conn,
            password,
            ssh_secret: None,
            session: None,
            tunnel: None,
        }
    }

    /// The SSH password or key passphrase of the connection's tunnel, if it has one.
    pub fn with_ssh_secret(mut self, secret: Option<String>) -> Self {
        self.ssh_secret = secret;
        self
    }

    /// The JSON-RPC response to `request`, or `None` for notifications.
    pub async fn handle(&mut self, request: &Value) -> Option<Value> {
        let method = request.get("method")?.as_str()?;
        if method.starts_with("notifications/") {
            return None;
        }
        // Without an id the sender expects no answer.
        let id = request.get("id")?;
        let params = request.get("params").unwrap_or(&Value::Null);
        let result = match method {
            "initialize" => self.initialize(params),
            "ping" => json!({}),
            "tools/list" => {
                json!({ "tools": tools(self.conn.kind).iter().map(Tool::describe).collect::<Vec<_>>() })
            }
            "tools/call" => self.call_tool(params).await,
            _ => {
                return Some(error_response(
                    id,
                    METHOD_NOT_FOUND,
                    &format!("Method not found: {method}"),
                ));
            }
        };
        Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
    }

    fn initialize(&self, params: &Value) -> Value {
        let version = params
            .get("protocolVersion")
            .and_then(Value::as_str)
            .filter(|v| PROTOCOL_VERSIONS.contains(v))
            .unwrap_or(PROTOCOL_VERSIONS[0]);
        let engine = match self.conn.kind {
            Kind::Mysql => "MySQL",
            Kind::Mariadb => "MariaDB",
            Kind::Postgres => "PostgreSQL",
            Kind::Mongodb => "MongoDB",
            Kind::Redis => "Redis",
            Kind::Sqlite => "SQLite",
        };
        json!({
            "protocolVersion": version,
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "dbique", "version": env!("CARGO_PKG_VERSION") },
            "instructions": format!("Read-only schema metadata tools for this {engine} connection; no row, document or key values are returned."),
        })
    }

    /// Tool failures are results with `isError`, so the agent sees them and can adapt.
    async fn call_tool(&mut self, params: &Value) -> Value {
        let (text, is_error) = match self.run_tool(params).await {
            Ok(text) => (text.trim_end().to_owned(), false),
            Err(e) => (e.to_string(), true),
        };
        json!({ "content": [{ "type": "text", "text": text }], "isError": is_error })
    }

    async fn run_tool(&mut self, params: &Value) -> Result<String> {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let tool = tools(self.conn.kind)
            .iter()
            .find(|t| t.name == name)
            .ok_or_else(|| AppError::Invalid(format!("Unknown tool {name:?}")))?;
        let args = params.get("arguments").unwrap_or(&Value::Null);
        let database = string_arg(args, "database")?;
        let subject = match tool.arg {
            Some((key, _)) => Some(
                string_arg(args, key)?
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| AppError::Invalid(format!("Missing required argument `{key}`")))?
                    .to_owned(),
            ),
            None => None,
        };

        let session = self.session().await?;
        let db = target_db(&self.conn, database);
        let need_db = || {
            db.ok_or_else(|| {
                AppError::Invalid("Pass `database`: the connection has no default database".into())
            })
        };
        let subject = subject.as_deref().unwrap_or_default();
        Ok(match (&session, name) {
            (Session::MySql(pool), "list_databases") => {
                list(mysql::list_databases(pool).await?, false)
            }
            (Session::MySql(pool), "list_tables") => {
                table_list(&mysql::list_tables(pool, need_db()?).await?)
            }
            (Session::MySql(pool), "describe_table") => {
                let db = need_db()?;
                table_description(
                    db,
                    subject,
                    &mysql::describe_table(pool, db, subject).await?,
                )
            }
            (Session::Postgres(pg), "list_databases") => {
                list(postgres::list_databases(pg).await?, false)
            }
            (Session::Postgres(pg), "list_tables") => {
                table_list(&postgres::list_tables(pg, db).await?)
            }
            (Session::Postgres(pg), "describe_table") => table_description(
                pg.database(db),
                subject,
                &postgres::describe_table(pg, db, subject).await?,
            ),
            (Session::Postgres(pg), "explain") => {
                let plan = postgres::explain_plan(pg, db, subject).await?;
                if plan.is_empty() {
                    "(no plan)".into()
                } else {
                    plan
                }
            }
            (Session::Mongo(client), "list_databases") => {
                list(mongo::list_databases(client).await?, false)
            }
            (Session::Mongo(client), "list_collections") => {
                let collections = mongo::list_collections(client, need_db()?).await?;
                list(collections.items, collections.truncated)
            }
            (Session::Mongo(client), "describe_collection") => {
                let db = need_db()?;
                collection_description(
                    db,
                    subject,
                    &mongo::describe_collection(client, db, subject).await?,
                )
            }
            (Session::Redis(manager), "list_databases") => list(
                redis::keyspace(manager)
                    .await?
                    .into_iter()
                    .map(|(index, keys)| format!("db{index}: {keys} keys"))
                    .collect(),
                false,
            ),
            (Session::Redis(manager), "key_patterns") => {
                key_sample(&redis::key_patterns(manager, db).await?)
            }
            (Session::Sqlite(_), "list_databases") => list(vec![sqlite::MAIN.into()], false),
            (Session::Sqlite(file), "list_tables") => table_list(&sqlite::list_tables(file).await?),
            (Session::Sqlite(file), "describe_table") => table_description(
                sqlite::MAIN,
                subject,
                &sqlite::describe_table(file, subject).await?,
            ),
            (Session::Sqlite(file), "explain") => {
                let plan = sqlite::explain_plan(file, subject).await?;
                if plan.is_empty() {
                    "(no plan)".into()
                } else {
                    plan
                }
            }
            _ => return Err(AppError::Internal(format!("Tool {name} has no handler"))),
        })
    }

    async fn session(&mut self) -> Result<Session> {
        // A tunnel whose SSH session died carries nothing any more; the agent's next call must
        // reconnect instead of failing until this process is restarted.
        if self.tunnel.as_ref().is_some_and(Tunnel::is_closed) {
            self.session = None;
            self.tunnel = None;
        }
        if let Some(session) = &self.session {
            return Ok(session.clone());
        }
        let (session, tunnel) = Session::connect_tunneled(
            &self.conn,
            self.password.as_deref(),
            self.ssh_secret.as_deref(),
        )
        .await?;
        self.tunnel = tunnel;
        Ok(self.session.insert(session).clone())
    }
}

fn error_response(id: &Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// `None` when absent or null; anything but a string is the caller's mistake.
fn string_arg<'a>(args: &'a Value, key: &str) -> Result<Option<&'a str>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(AppError::Invalid(format!("`{key}` must be a string"))),
    }
}

/// One line per item, `(none)` when empty, and a closing note when a cap cut the list.
fn list(mut lines: Vec<String>, truncated: bool) -> String {
    if lines.is_empty() {
        return "(none)".into();
    }
    if truncated {
        lines.push(format!(
            "(truncated: only the first {LIST_LIMIT} are shown)"
        ));
    }
    lines.join("\n")
}

/// `Title:` followed by indented lines, or `(none)`.
fn section(out: &mut String, title: &str, lines: impl IntoIterator<Item = String>) {
    let _ = writeln!(out, "{title}:");
    let start = out.len();
    for line in lines {
        let _ = writeln!(out, "  {line}");
    }
    if out.len() == start {
        out.push_str("  (none)\n");
    }
}

fn table_list(tables: &Capped<TableInfo>) -> String {
    let lines = tables
        .items
        .iter()
        .map(|t| match t.rows {
            Some(rows) => format!("{} ({}, ~{rows} rows)", t.name, t.kind),
            None => format!("{} ({})", t.name, t.kind),
        })
        .collect();
    list(lines, tables.truncated)
}

fn table_description(db: &str, table: &str, d: &TableDescription) -> String {
    let mut out = format!("{db}.{table}\n");
    section(
        &mut out,
        "Columns",
        d.columns.items.iter().map(|c| {
            let mut line = format!(
                "{} {} {}",
                c.name,
                c.column_type,
                if c.nullable { "NULL" } else { "NOT NULL" }
            );
            if !c.key.is_empty() {
                let _ = write!(line, " key={}", c.key);
            }
            if let Some(default) = &c.default {
                let _ = write!(line, " default={default}");
            }
            if !c.extra.is_empty() {
                let _ = write!(line, " {}", c.extra);
            }
            line
        }),
    );
    if d.columns.truncated {
        let _ = writeln!(
            out,
            "(truncated: only the first {FIELD_LIMIT} columns are shown)"
        );
    }
    section(
        &mut out,
        "Indexes",
        d.indexes.iter().map(|i| {
            let unique = if i.unique { " unique" } else { "" };
            format!("{} ({}){unique}", i.name, i.columns.join(", "))
        }),
    );
    section(
        &mut out,
        "Foreign keys",
        d.foreign_keys.iter().map(|f| {
            format!(
                "{} ({}) -> {} ({})",
                f.name,
                f.columns.join(", "),
                f.ref_table,
                f.ref_columns.join(", ")
            )
        }),
    );
    out
}

fn collection_description(db: &str, collection: &str, d: &CollectionDescription) -> String {
    let mut out = format!("{db}.{collection}: {} documents sampled\n", d.sampled);
    section(
        &mut out,
        "Fields (type: documents having it / sampled; `[]` = array element)",
        d.fields.items.iter().map(|f| {
            let types: Vec<_> = f
                .types
                .iter()
                .map(|(ty, n)| format!("{ty} {n}/{}", d.sampled))
                .collect();
            format!("{}: {}", f.path, types.join(", "))
        }),
    );
    if d.fields.truncated {
        let _ = writeln!(out, "(truncated: only {FIELD_LIMIT} fields are shown)");
    }
    section(
        &mut out,
        "Indexes",
        d.indexes.iter().map(|i| {
            let unique = if i.unique { " unique" } else { "" };
            format!("{}: {}{unique}", i.name, i.keys)
        }),
    );
    out
}

fn key_sample(s: &KeySample) -> String {
    let scope = if s.complete {
        "all keys"
    } else {
        "partial sample, so counts are not totals"
    };
    let mut out = format!("db{}: {} keys sampled ({scope})\n", s.db, s.sampled);
    section(
        &mut out,
        "Patterns (`*` = hidden segment)",
        s.patterns
            .iter()
            .map(|p| format!("{} ({}, {} keys)", p.pattern, p.types.join("/"), p.count)),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(kind: Kind) -> Server {
        // Port 1 refuses connections: tests that wrongly reach the network fail fast.
        Server::new(
            Connection {
                attached: Vec::new(),
                id: "c".into(),
                name: "t".into(),
                folder_id: None,
                kind,
                host: "127.0.0.1".into(),
                port: 1,
                username: None,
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
            },
            None,
        )
    }

    async fn rpc(server: &mut Server, method: &str, params: Value) -> Value {
        let request = json!({ "jsonrpc": "2.0", "id": 7, "method": method, "params": params });
        server.handle(&request).await.unwrap()
    }

    async fn call(kind: Kind, tool: &str, args: Value) -> (bool, String) {
        let reply = rpc(
            &mut server(kind),
            "tools/call",
            json!({ "name": tool, "arguments": args }),
        )
        .await;
        let result = &reply["result"];
        (
            result["isError"].as_bool().unwrap(),
            result["content"][0]["text"].as_str().unwrap().to_owned(),
        )
    }

    #[tokio::test]
    async fn initialize_negotiates_the_protocol_version() {
        let mut s = server(Kind::Redis);
        for (asked, answered) in [
            (json!("2024-11-05"), "2024-11-05"),
            (json!("2025-03-26"), "2025-03-26"),
            (json!("2025-06-18"), "2025-06-18"),
            (json!("2099-01-01"), "2025-06-18"),
            (json!(null), "2025-06-18"),
        ] {
            let reply = rpc(&mut s, "initialize", json!({ "protocolVersion": asked })).await;
            assert_eq!(reply["id"], 7);
            assert_eq!(reply["result"]["protocolVersion"], answered);
            assert_eq!(reply["result"]["serverInfo"]["name"], "dbique");
            assert_eq!(reply["result"]["capabilities"], json!({ "tools": {} }));
            assert!(
                reply["result"]["instructions"]
                    .as_str()
                    .unwrap()
                    .contains("Redis")
            );
        }
    }

    #[tokio::test]
    async fn lists_only_the_connections_engine_tools() {
        for (kind, names) in [
            (
                Kind::Mysql,
                vec!["list_databases", "list_tables", "describe_table"],
            ),
            (
                Kind::Postgres,
                vec!["list_databases", "list_tables", "describe_table", "explain"],
            ),
            (
                Kind::Mongodb,
                vec!["list_databases", "list_collections", "describe_collection"],
            ),
            (Kind::Redis, vec!["list_databases", "key_patterns"]),
            (
                Kind::Sqlite,
                vec!["list_databases", "list_tables", "describe_table", "explain"],
            ),
        ] {
            let reply = rpc(&mut server(kind), "tools/list", Value::Null).await;
            let listed = reply["result"]["tools"].as_array().unwrap();
            let got: Vec<_> = listed.iter().map(|t| t["name"].as_str().unwrap()).collect();
            assert_eq!(got, names);
            for tool in listed {
                assert!(!tool["description"].as_str().unwrap().is_empty());
                let schema = &tool["inputSchema"];
                assert_eq!(schema["type"], "object");
                assert_eq!(schema["properties"]["database"]["type"], "string");
            }
        }
        let reply = rpc(&mut server(Kind::Mysql), "tools/list", Value::Null).await;
        let describe = &reply["result"]["tools"][2];
        assert_eq!(describe["inputSchema"]["required"], json!(["table"]));
    }

    #[tokio::test]
    async fn answers_ping_and_ignores_notifications() {
        let mut s = server(Kind::Redis);
        assert_eq!(rpc(&mut s, "ping", Value::Null).await["result"], json!({}));
        let note = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        assert!(s.handle(&note).await.is_none());
        // Without an id even a known method is a notification.
        let silent = json!({ "jsonrpc": "2.0", "method": "ping" });
        assert!(s.handle(&silent).await.is_none());
    }

    #[tokio::test]
    async fn unknown_methods_are_json_rpc_errors() {
        let reply = rpc(&mut server(Kind::Mysql), "resources/list", Value::Null).await;
        assert_eq!(reply["id"], 7);
        assert_eq!(reply["error"]["code"], METHOD_NOT_FOUND);
        assert!(reply.get("result").is_none());
    }

    #[tokio::test]
    async fn bad_tool_calls_are_error_results_before_any_connection() {
        let (is_error, text) = call(Kind::Mysql, "drop_table", json!({})).await;
        assert!(is_error && text.contains("Unknown tool"), "{text}");
        // A tool of another engine is unknown here too.
        let (is_error, _) = call(Kind::Mysql, "key_patterns", json!({})).await;
        assert!(is_error);

        let (is_error, text) = call(Kind::Mysql, "describe_table", json!({})).await;
        assert!(is_error && text.contains("`table`"), "{text}");
        let (is_error, text) = call(Kind::Mysql, "describe_table", json!({ "table": "  " })).await;
        assert!(is_error && text.contains("`table`"), "{text}");
        let (is_error, text) = call(
            Kind::Mongodb,
            "describe_collection",
            json!({ "collection": 5 }),
        )
        .await;
        assert!(is_error && text.contains("must be a string"), "{text}");
        let (is_error, text) = call(Kind::Redis, "key_patterns", json!({ "database": 2 })).await;
        assert!(is_error && text.contains("`database`"), "{text}");
    }

    #[test]
    fn formats_a_redis_sample_without_key_names() {
        let sample = KeySample {
            db: 2,
            patterns: vec![redis::KeyPattern {
                pattern: "user:*".into(),
                count: 5,
                types: vec!["hash".into()],
            }],
            sampled: 5,
            complete: true,
        };
        assert_eq!(
            key_sample(&sample),
            "db2: 5 keys sampled (all keys)\nPatterns (`*` = hidden segment):\n  user:* (hash, 5 keys)\n"
        );
    }

    #[tokio::test]
    async fn sqlite_tools_read_the_schema_of_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shop.db");
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT NOT NULL UNIQUE);
                 INSERT INTO users (email) VALUES ('secret@example.com');",
            )
            .unwrap();
        let mut s = server(Kind::Sqlite);
        s.conn.file = Some(path.display().to_string());
        let mut call = async |tool: &str, args: Value| {
            let reply = rpc(
                &mut s,
                "tools/call",
                json!({ "name": tool, "arguments": args }),
            )
            .await;
            let text = reply["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .to_owned();
            (reply["result"]["isError"].as_bool().unwrap(), text)
        };
        assert_eq!(
            call("list_databases", json!({})).await,
            (false, "main".into())
        );
        assert_eq!(
            call("list_tables", json!({})).await,
            (false, "users (table)".into())
        );
        let (is_error, text) = call("describe_table", json!({ "table": "users" })).await;
        assert!(!is_error && text.contains("email TEXT NOT NULL"), "{text}");
        let (is_error, text) = call(
            "explain",
            json!({ "query": "SELECT id FROM users WHERE email = 'secret@example.com'" }),
        )
        .await;
        assert!(!is_error && text.contains("USING"), "{text}");
        assert!(!text.contains("secret"), "a plan carries no values: {text}");
        let (is_error, text) = call("explain", json!({ "query": "DELETE FROM users" })).await;
        assert!(is_error && text.contains("read statement"), "{text}");
    }
}
