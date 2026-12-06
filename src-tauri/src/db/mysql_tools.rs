//! MySQL tools behind the context menus: server, process and user
//! panels, database and table actions, table details and the helpers of the grid menu.
//! Statement text is built in `sql` (pure, unit tested), file transfer lives in `transfer`,
//! result edits in `edit`.

pub mod alter;
mod csv;
pub mod edit;
pub mod query_export;
pub mod sql;
pub mod sync;
pub mod transfer;
pub mod users;

use mysql_async::prelude::*;
use mysql_async::{Conn, Pool, Row};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use self::sql::{RowColumn, Statement, TableColumn, Template, table_ref};
use super::mysql::{
    SYSTEM_SCHEMAS, cell, exec_row, exec_rows, field, get_conn, is_mariadb, plain_default,
    query_row, query_rows, quote_ident,
};
use super::mysql_dump::show_create;
use super::{Capped, ROW_LIMIT};
use crate::error::{AppError, Result};

/// Name/value rows of SHOW STATUS and SHOW VARIABLES, each at most.
pub const PAIR_LIMIT: usize = 2000;
/// Characters of a process's statement kept.
const INFO_LIMIT: usize = 4000;
/// Accounts listed at most.
const USER_LIMIT: usize = 1000;
/// Columns a table's details list at most.
const COLUMN_LIMIT: usize = 1000;
/// Tables, views, triggers, routines or events a database's info lists, each, at most.
const OBJECT_LIMIT: usize = 1000;
/// Foreign keys listed per direction at most.
const FK_LIMIT: usize = 1000;
/// Longest min/max value of the column stats, in characters.
const STAT_VALUE_LIMIT: usize = 200;
/// Server-side time limit of the scans (row count, column stats), in milliseconds. A hint
/// MariaDB ignores.
const SCAN_LIMIT_MS: u32 = 60_000;

/// MySQL 8 caches table statistics for a day; the panels want the current ones. Servers without
/// the setting (5.7, MariaDB) do not need it, so its error is ignored.
async fn fresh_stats(c: &mut Conn) {
    let _ = c
        .query_drop("SET SESSION information_schema_stats_expiry = 0")
        .await;
}

// --- Server ---

#[derive(Debug, Serialize)]
pub struct Pair {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerInfo {
    pub version: String,
    pub version_comment: String,
    pub status: Vec<Pair>,
    pub variables: Vec<Pair>,
    /// Status or variables were cut at `PAIR_LIMIT`.
    pub truncated: bool,
}

async fn pairs(c: &mut Conn, statement: &str, limit: usize) -> Result<(Vec<Pair>, bool)> {
    let mut result = c.query_iter(statement).await.map_err(AppError::query)?;
    let mut items = Vec::new();
    while let Some(row) = result.next().await.map_err(AppError::query)? {
        if items.len() == limit {
            return Ok((items, true));
        }
        let (name, value): (String, Option<String>) =
            mysql_async::from_row_opt(row).map_err(AppError::query)?;
        items.push(Pair {
            name,
            value: value.unwrap_or_default(),
        });
    }
    Ok((items, false))
}

/// Version, global status and global variables, each list cut at `limit` (`PAIR_LIMIT`).
pub async fn server_info(pool: &Pool, limit: usize) -> Result<ServerInfo> {
    let mut c = get_conn(pool).await?;
    let (version, version_comment) =
        query_row::<(String, Option<String>)>(&mut c, "SELECT VERSION(), @@version_comment")
            .await?
            .unwrap_or_default();
    let (status, status_cut) = pairs(&mut c, "SHOW GLOBAL STATUS", limit).await?;
    let (variables, variables_cut) = pairs(&mut c, "SHOW GLOBAL VARIABLES", limit).await?;
    Ok(ServerInfo {
        version,
        version_comment: version_comment.unwrap_or_default(),
        status,
        variables,
        truncated: status_cut || variables_cut,
    })
}

// --- Processes ---

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Process {
    pub id: u64,
    pub user: String,
    pub host: String,
    pub db: Option<String>,
    pub command: String,
    /// Seconds in the current state.
    pub time: i64,
    pub state: Option<String>,
    /// The statement, cut at `INFO_LIMIT` characters.
    pub info: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessList {
    pub rows: Vec<Process>,
    pub truncated: bool,
    /// The connection that listed them, so the panel can tell its own row.
    pub own_id: u64,
}

pub async fn processlist(pool: &Pool) -> Result<ProcessList> {
    let mut c = get_conn(pool).await?;
    let own_id = u64::from(c.id());
    let mut result = c
        .query_iter("SHOW FULL PROCESSLIST")
        .await
        .map_err(AppError::query)?;
    let mut rows = Vec::new();
    let mut truncated = false;
    while let Some(row) = result.next().await.map_err(AppError::query)? {
        if rows.len() == ROW_LIMIT {
            truncated = true;
            break;
        }
        // By name, not position: MariaDB adds a Progress column after Info. Read as bytes: a
        // statement in another character set is not always valid UTF-8, and one such row must
        // not hide the whole list.
        let text = |name: &str| {
            field::<Option<Vec<u8>>>(&row, name)
                .map(|v| v.map(|bytes| String::from_utf8_lossy(&bytes).into_owned()))
        };
        let info = text("Info")?;
        rows.push(Process {
            id: field(&row, "Id")?,
            user: text("User")?.unwrap_or_default(),
            host: text("Host")?.unwrap_or_default(),
            db: text("db")?,
            command: text("Command")?.unwrap_or_default(),
            time: field::<Option<i64>>(&row, "Time")?.unwrap_or(0),
            state: text("State")?,
            info: info.map(|text| {
                if text.chars().nth(INFO_LIMIT).is_some() {
                    let mut cut: String = text.chars().take(INFO_LIMIT).collect();
                    cut.push('…');
                    cut
                } else {
                    text
                }
            }),
        });
    }
    Ok(ProcessList {
        rows,
        truncated,
        own_id,
    })
}

/// `KILL QUERY id` (stops the statement) or `KILL id` (closes the connection).
pub async fn kill(pool: &Pool, id: u64, connection: bool) -> Result<()> {
    let mut c = get_conn(pool).await?;
    let how = if connection { "CONNECTION" } else { "QUERY" };
    c.query_drop(format!("KILL {how} {id}"))
        .await
        .map_err(AppError::query)
}

// --- Users ---

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserAccount {
    pub user: String,
    pub host: String,
    /// `None` on servers without the column (MariaDB).
    pub locked: Option<bool>,
    pub expired: Option<bool>,
    pub plugin: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Users {
    pub items: Vec<UserAccount>,
    pub truncated: bool,
}

pub async fn users(pool: &Pool) -> Result<Users> {
    let mut c = get_conn(pool).await?;
    let limit = USER_LIMIT + 1;
    let full = query_rows::<(String, String, Option<i64>, Option<i64>, Option<String>)>(
        &mut c,
        format!(
            "SELECT User, Host, account_locked = 'Y', password_expired = 'Y', plugin \
             FROM mysql.user ORDER BY User, Host LIMIT {limit}"
        ),
    )
    .await;
    let items: Vec<UserAccount> = match full {
        Ok(rows) => rows
            .into_iter()
            .map(|(user, host, locked, expired, plugin)| UserAccount {
                user,
                host,
                locked: Some(locked.unwrap_or(0) != 0),
                expired: Some(expired.unwrap_or(0) != 0),
                plugin,
            })
            .collect(),
        // Servers without those columns (MariaDB) fail the query; whatever else went wrong
        // (no privilege on mysql.user) fails the plain list too and is reported from there.
        Err(_) => query_rows::<(String, String)>(
            &mut c,
            format!("SELECT User, Host FROM mysql.user ORDER BY User, Host LIMIT {limit}"),
        )
        .await?
        .into_iter()
        .map(|(user, host)| UserAccount {
            user,
            host,
            locked: None,
            expired: None,
            plugin: None,
        })
        .collect(),
    };
    let Capped { items, truncated } = Capped::new(items, USER_LIMIT);
    Ok(Users { items, truncated })
}

#[derive(Debug, Serialize)]
pub struct Grants {
    pub grants: Vec<String>,
    /// `CREATE USER` + the grants, as an editor template.
    pub script: String,
}

pub async fn grants(pool: &Pool, user: &str, host: &str) -> Result<Grants> {
    let mut c = get_conn(pool).await?;
    // MariaDB and MySQL 5.7 print the password hash into the `GRANT USAGE` line; the panel,
    // its copy button and the template have no use for it.
    let grants: Vec<String> = query_rows::<String>(
        &mut c,
        format!("SHOW GRANTS FOR {}", sql::account(user, host)),
    )
    .await?
    .iter()
    .map(|grant| sql::without_credentials(grant))
    .collect();
    Ok(Grants {
        script: sql::user_script(user, host, &grants),
        grants,
    })
}

// --- Databases ---

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Charset {
    pub name: String,
    pub default_collation: String,
    pub collations: Vec<String>,
}

/// Character sets with their collations, for the create-database prompt.
pub async fn charsets(pool: &Pool) -> Result<Vec<Charset>> {
    let mut c = get_conn(pool).await?;
    // MariaDB 11.3+ lists its `uca1400` collations in COLLATIONS without a character set; the
    // applicability view has one row per character set with the full name and the default.
    let mariadb_rows = if is_mariadb(&mut c).await? {
        query_rows::<(String, String, Option<String>)>(
            &mut c,
            "SELECT CHARACTER_SET_NAME, FULL_COLLATION_NAME, IS_DEFAULT \
             FROM information_schema.COLLATION_CHARACTER_SET_APPLICABILITY \
             WHERE CHARACTER_SET_NAME IS NOT NULL ORDER BY CHARACTER_SET_NAME, FULL_COLLATION_NAME",
        )
        .await
        .ok()
    } else {
        None
    };
    let rows = match mariadb_rows {
        Some(rows) => rows,
        None => {
            query_rows::<(String, String, Option<String>)>(
                &mut c,
                "SELECT CHARACTER_SET_NAME, COLLATION_NAME, IS_DEFAULT \
                 FROM information_schema.COLLATIONS WHERE CHARACTER_SET_NAME IS NOT NULL \
                 ORDER BY CHARACTER_SET_NAME, COLLATION_NAME",
            )
            .await?
        }
    };
    let mut sets: Vec<Charset> = Vec::new();
    for (charset, collation, default) in rows {
        if sets.last().is_none_or(|s| s.name != charset) {
            sets.push(Charset {
                name: charset,
                default_collation: collation.clone(),
                collations: Vec::new(),
            });
        }
        if let Some(set) = sets.last_mut() {
            if default
                .as_deref()
                .is_some_and(|d| d.eq_ignore_ascii_case("yes"))
            {
                set.default_collation.clone_from(&collation);
            }
            set.collations.push(collation);
        }
    }
    Ok(sets)
}

pub async fn create_database(
    pool: &Pool,
    name: &str,
    charset: Option<&str>,
    collation: Option<&str>,
) -> Result<()> {
    let statement = sql::create_database_sql(name, charset, collation)?;
    let mut c = get_conn(pool).await?;
    c.query_drop(statement).await.map_err(AppError::query)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DbTable {
    pub name: String,
    pub engine: Option<String>,
    /// The server's estimate.
    pub rows: Option<u64>,
    pub data_bytes: Option<u64>,
    pub index_bytes: Option<u64>,
    pub collation: Option<String>,
    pub updated: Option<String>,
    pub comment: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DbTrigger {
    pub name: String,
    pub table: String,
    /// `BEFORE` or `AFTER`.
    pub timing: String,
    /// `INSERT`, `UPDATE` or `DELETE`.
    pub event: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DbRoutine {
    pub name: String,
    /// `PROCEDURE` or `FUNCTION`.
    pub kind: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DbEvent {
    pub name: String,
    pub status: String,
    /// `every 1 DAY` or `at 2030-01-01 00:00:00`.
    pub schedule: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseInfo {
    pub name: String,
    pub charset: String,
    pub collation: String,
    pub tables: u64,
    pub views: u64,
    /// The server's estimate over all tables.
    pub rows: u64,
    pub data_bytes: u64,
    pub index_bytes: u64,
    /// The lists below hold at most `OBJECT_LIMIT` entries each.
    pub table_list: Vec<DbTable>,
    pub view_names: Vec<String>,
    pub triggers: Vec<DbTrigger>,
    pub routines: Vec<DbRoutine>,
    pub events: Vec<DbEvent>,
    /// One of the lists was cut at `OBJECT_LIMIT`.
    pub truncated: bool,
}

/// A list of `db`'s objects from information_schema, at most `OBJECT_LIMIT` of them; `query` takes
/// the schema name and carries its own `ORDER BY`.
async fn objects<T: FromRow + Send + 'static>(
    c: &mut Conn,
    query: &str,
    db: &str,
) -> Result<Capped<T>> {
    let rows =
        exec_rows::<T, _, _>(c, format!("{query} LIMIT {}", OBJECT_LIMIT + 1), (db,)).await?;
    Ok(Capped::new(rows, OBJECT_LIMIT))
}

/// Summary of one database and its objects, for the Database info panel.
pub async fn database_info(pool: &Pool, db: &str) -> Result<DatabaseInfo> {
    let mut c = get_conn(pool).await?;
    fresh_stats(&mut c).await;
    let (charset, collation) = exec_row::<(String, String), _, _>(
        &mut c,
        "SELECT DEFAULT_CHARACTER_SET_NAME, DEFAULT_COLLATION_NAME \
         FROM information_schema.SCHEMATA WHERE SCHEMA_NAME = ?",
        (db,),
    )
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Database {db} not found")))?;
    let (tables, views, rows, data_bytes, index_bytes) =
        exec_row::<(u64, u64, u64, u64, u64), _, _>(
            &mut c,
            "SELECT CAST(COALESCE(SUM(TABLE_TYPE = 'BASE TABLE'), 0) AS UNSIGNED), \
         CAST(COALESCE(SUM(TABLE_TYPE = 'VIEW'), 0) AS UNSIGNED), \
         CAST(COALESCE(SUM(TABLE_ROWS), 0) AS UNSIGNED), \
         CAST(COALESCE(SUM(DATA_LENGTH), 0) AS UNSIGNED), \
         CAST(COALESCE(SUM(INDEX_LENGTH), 0) AS UNSIGNED) \
         FROM information_schema.TABLES WHERE TABLE_SCHEMA = ?",
            (db,),
        )
        .await?
        .unwrap_or_default();
    let tables_found = objects::<(
        String,
        Option<String>,
        Option<u64>,
        Option<u64>,
        Option<u64>,
        Option<String>,
        Option<String>,
        String,
    )>(
        &mut c,
        "SELECT TABLE_NAME, ENGINE, TABLE_ROWS, DATA_LENGTH, INDEX_LENGTH, TABLE_COLLATION, \
         CAST(UPDATE_TIME AS CHAR), TABLE_COMMENT FROM information_schema.TABLES \
         WHERE TABLE_SCHEMA = ? AND TABLE_TYPE = 'BASE TABLE' ORDER BY TABLE_NAME",
        db,
    )
    .await?;
    let views_found = objects::<String>(
        &mut c,
        "SELECT TABLE_NAME FROM information_schema.TABLES \
         WHERE TABLE_SCHEMA = ? AND TABLE_TYPE = 'VIEW' ORDER BY TABLE_NAME",
        db,
    )
    .await?;
    let triggers_found = objects::<(String, String, String, String)>(
        &mut c,
        "SELECT TRIGGER_NAME, EVENT_OBJECT_TABLE, ACTION_TIMING, EVENT_MANIPULATION \
         FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA = ? ORDER BY TRIGGER_NAME",
        db,
    )
    .await?;
    let routines_found = objects::<(String, String)>(
        &mut c,
        "SELECT ROUTINE_NAME, ROUTINE_TYPE FROM information_schema.ROUTINES \
         WHERE ROUTINE_SCHEMA = ? ORDER BY ROUTINE_TYPE, ROUTINE_NAME",
        db,
    )
    .await?;
    let events_found = objects::<(
        String,
        String,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
    )>(
        &mut c,
        "SELECT EVENT_NAME, STATUS, EVENT_TYPE, CAST(EXECUTE_AT AS CHAR), INTERVAL_VALUE, \
         INTERVAL_FIELD FROM information_schema.EVENTS WHERE EVENT_SCHEMA = ? ORDER BY EVENT_NAME",
        db,
    )
    .await?;
    let truncated = tables_found.truncated
        || views_found.truncated
        || triggers_found.truncated
        || routines_found.truncated
        || events_found.truncated;
    Ok(DatabaseInfo {
        name: db.to_string(),
        charset,
        collation,
        tables,
        views,
        rows,
        data_bytes,
        index_bytes,
        table_list: tables_found
            .items
            .into_iter()
            .map(
                |(name, engine, rows, data_bytes, index_bytes, collation, updated, comment)| {
                    DbTable {
                        name,
                        engine,
                        rows,
                        data_bytes,
                        index_bytes,
                        collation,
                        updated,
                        comment,
                    }
                },
            )
            .collect(),
        view_names: views_found.items,
        triggers: triggers_found
            .items
            .into_iter()
            .map(|(name, table, timing, event)| DbTrigger {
                name,
                table,
                timing,
                event,
            })
            .collect(),
        routines: routines_found
            .items
            .into_iter()
            .map(|(name, kind)| DbRoutine { name, kind })
            .collect(),
        events: events_found
            .items
            .into_iter()
            .map(|(name, status, kind, at, value, field)| DbEvent {
                name,
                status,
                schedule: match (kind.as_str(), at, value, field) {
                    ("RECURRING", _, Some(value), Some(field)) => format!("every {value} {field}"),
                    (_, Some(at), _, _) => format!("at {at}"),
                    _ => kind,
                },
            })
            .collect(),
        truncated,
    })
}

/// `DROP DATABASE`. The server's own schemas are refused; the frontend asks for the name first.
pub async fn drop_database(pool: &Pool, db: &str) -> Result<()> {
    if SYSTEM_SCHEMAS
        .iter()
        .any(|s| s.eq_ignore_ascii_case(db.trim()))
    {
        return Err(AppError::Invalid(format!(
            "{db} is a system schema and cannot be dropped here"
        )));
    }
    let mut c = get_conn(pool).await?;
    c.query_drop(format!("DROP DATABASE {}", quote_ident(db)))
        .await
        .map_err(AppError::query)
}

// --- Tables ---

/// `TABLE` or `VIEW`, as `SHOW CREATE` and `DROP` spell it.
async fn table_kind(c: &mut Conn, db: &str, table: &str) -> Result<&'static str> {
    let kind = exec_row::<String, _, _>(
        c,
        "SELECT TABLE_TYPE FROM information_schema.TABLES \
         WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?",
        (db, table),
    )
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Table {db}.{table} not found")))?;
    Ok(if kind == "VIEW" { "VIEW" } else { "TABLE" })
}

async fn primary_key(c: &mut Conn, db: &str, table: &str) -> Result<Vec<String>> {
    exec_rows(
        c,
        "SELECT COLUMN_NAME FROM information_schema.STATISTICS \
         WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? AND INDEX_NAME = 'PRIMARY' \
         ORDER BY SEQ_IN_INDEX",
        (db, table),
    )
    .await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Generate {
    Select,
    Insert,
    Update,
    Delete,
    Create,
}

/// A statement for the table, to go in an editor: a template, or its `CREATE`.
pub async fn generate(pool: &Pool, db: &str, table: &str, what: Generate) -> Result<String> {
    let mut c = get_conn(pool).await?;
    let template = match what {
        Generate::Create => {
            let kind = table_kind(&mut c, db, table).await?;
            return Ok(format!(
                "{};\n",
                show_create(&mut c, kind, db, table).await?
            ));
        }
        Generate::Select => Template::Select,
        Generate::Insert => Template::Insert,
        Generate::Update => Template::Update,
        Generate::Delete => Template::Delete,
    };
    let columns = exec_rows::<(String, i64), _, _>(
        &mut c,
        "SELECT COLUMN_NAME, COALESCE(GENERATION_EXPRESSION, '') <> '' \
         FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? \
         ORDER BY ORDINAL_POSITION",
        (db, table),
    )
    .await?;
    if columns.is_empty() {
        return Err(AppError::NotFound(format!("Table {db}.{table} not found")));
    }
    let columns: Vec<TableColumn> = columns
        .into_iter()
        .map(|(name, generated)| TableColumn {
            name,
            generated: generated != 0,
        })
        .collect();
    let pk = primary_key(&mut c, db, table).await?;
    sql::template_sql(template, db, table, &columns, &pk)
}

/// INSERT, UPDATE or DELETE statements for result rows. `db` and `table` are the result's single
/// origin table; without it only INSERT works, against a placeholder table name. The primary
/// key is read here, so the frontend does not have to.
pub async fn row_sql(
    pool: &Pool,
    statement: Statement,
    db: Option<&str>,
    table: Option<&str>,
    columns: &[RowColumn],
    rows: &[Vec<Value>],
) -> Result<String> {
    if statement == Statement::Insert {
        return sql::row_sql(
            statement,
            db.filter(|_| table.is_some()),
            table.unwrap_or("table"),
            columns,
            rows,
            &[],
        );
    }
    let (Some(db), Some(table)) = (db, table) else {
        return Err(AppError::Invalid(
            "UPDATE and DELETE need a result that comes from one table".into(),
        ));
    };
    let mut c = get_conn(pool).await?;
    let pk = primary_key(&mut c, db, table).await?;
    sql::row_sql(statement, Some(db), table, columns, rows, &pk)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForeignKeyRef {
    pub name: String,
    pub columns: Vec<String>,
    pub ref_schema: String,
    pub ref_table: String,
    pub ref_columns: Vec<String>,
    pub on_update: String,
    pub on_delete: String,
}

/// A foreign key of another table that points at this one.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Referrer {
    pub name: String,
    pub schema: String,
    pub table: String,
    /// Columns of the referencing table…
    pub columns: Vec<String>,
    /// …and the columns of this table they point at.
    pub ref_columns: Vec<String>,
    pub on_update: String,
    pub on_delete: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TableKeys {
    pub primary_key: Vec<String>,
    pub foreign_keys: Vec<ForeignKeyRef>,
    pub referenced_by: Vec<Referrer>,
}

const FK_COLUMNS: &str = "SELECT k.CONSTRAINT_NAME, k.TABLE_SCHEMA, k.TABLE_NAME, k.COLUMN_NAME, \
     k.REFERENCED_TABLE_SCHEMA, k.REFERENCED_TABLE_NAME, k.REFERENCED_COLUMN_NAME, \
     r.UPDATE_RULE, r.DELETE_RULE \
     FROM information_schema.KEY_COLUMN_USAGE k \
     JOIN information_schema.REFERENTIAL_CONSTRAINTS r \
       ON r.CONSTRAINT_SCHEMA = k.CONSTRAINT_SCHEMA AND r.CONSTRAINT_NAME = k.CONSTRAINT_NAME \
      AND r.TABLE_NAME = k.TABLE_NAME ";

type FkRow = (
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    String,
);

/// Foreign keys of `db.table`, one entry per constraint.
async fn foreign_keys(c: &mut Conn, db: &str, table: &str) -> Result<Vec<ForeignKeyRef>> {
    let rows: Vec<FkRow> = exec_rows(
        c,
        format!(
            "{FK_COLUMNS}WHERE k.TABLE_SCHEMA = ? AND k.TABLE_NAME = ? \
             AND k.REFERENCED_TABLE_NAME IS NOT NULL \
             ORDER BY k.CONSTRAINT_NAME, k.ORDINAL_POSITION LIMIT {FK_LIMIT}"
        ),
        (db, table),
    )
    .await?;
    let mut keys: Vec<ForeignKeyRef> = Vec::new();
    for (name, _, _, column, ref_schema, ref_table, ref_column, on_update, on_delete) in rows {
        match keys.last_mut() {
            Some(key) if key.name == name => {
                key.columns.push(column);
                key.ref_columns.push(ref_column);
            }
            _ => keys.push(ForeignKeyRef {
                name,
                columns: vec![column],
                ref_schema,
                ref_table,
                ref_columns: vec![ref_column],
                on_update,
                on_delete,
            }),
        }
    }
    Ok(keys)
}

/// Foreign keys of other tables that reference `db.table`.
async fn referrers(c: &mut Conn, db: &str, table: &str) -> Result<Vec<Referrer>> {
    let rows: Vec<FkRow> = exec_rows(
        c,
        format!(
            "{FK_COLUMNS}WHERE k.REFERENCED_TABLE_SCHEMA = ? AND k.REFERENCED_TABLE_NAME = ? \
             ORDER BY k.TABLE_SCHEMA, k.TABLE_NAME, k.CONSTRAINT_NAME, k.ORDINAL_POSITION \
             LIMIT {FK_LIMIT}"
        ),
        (db, table),
    )
    .await?;
    let mut keys: Vec<Referrer> = Vec::new();
    for (name, schema, from_table, column, _, _, ref_column, on_update, on_delete) in rows {
        match keys.last_mut() {
            Some(key) if (&key.name, &key.schema, &key.table) == (&name, &schema, &from_table) => {
                key.columns.push(column);
                key.ref_columns.push(ref_column);
            }
            _ => keys.push(Referrer {
                name,
                schema,
                table: from_table,
                columns: vec![column],
                ref_columns: vec![ref_column],
                on_update,
                on_delete,
            }),
        }
    }
    Ok(keys)
}

/// What the grid menu needs to follow keys from a cell: the primary key and both directions of
/// foreign keys.
pub async fn table_keys(pool: &Pool, db: &str, table: &str) -> Result<TableKeys> {
    let mut c = get_conn(pool).await?;
    Ok(TableKeys {
        primary_key: primary_key(&mut c, db, table).await?,
        foreign_keys: foreign_keys(&mut c, db, table).await?,
        referenced_by: referrers(&mut c, db, table).await?,
    })
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnDetail {
    pub name: String,
    pub column_type: String,
    pub nullable: bool,
    pub default: Option<String>,
    /// `PRI`, `UNI`, `MUL` or empty.
    pub key: String,
    pub extra: String,
    pub comment: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexDetail {
    pub name: String,
    pub unique: bool,
    /// `BTREE`, `HASH`, `FULLTEXT`, `SPATIAL`.
    pub index_type: String,
    /// In index order; a prefix index shows its length: `title(20)`.
    pub columns: Vec<String>,
    pub comment: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TableDetails {
    pub schema: String,
    pub name: String,
    /// `BASE TABLE` or `VIEW`.
    pub kind: String,
    pub engine: Option<String>,
    pub collation: Option<String>,
    /// The server's estimate (exact only for MyISAM).
    pub rows_estimate: Option<u64>,
    pub data_bytes: Option<u64>,
    pub index_bytes: Option<u64>,
    pub auto_increment: Option<u64>,
    pub comment: String,
    pub created: Option<String>,
    pub updated: Option<String>,
    pub columns: Vec<ColumnDetail>,
    /// More than `COLUMN_LIMIT` columns exist.
    pub columns_truncated: bool,
    pub indexes: Vec<IndexDetail>,
    pub foreign_keys: Vec<ForeignKeyRef>,
    pub referenced_by: Vec<Referrer>,
    pub ddl: String,
}

type TableRow = (
    String,
    Option<String>,
    Option<String>,
    Option<u64>,
    Option<u64>,
    Option<u64>,
    Option<u64>,
    String,
    Option<String>,
    Option<String>,
);

pub async fn table_details(pool: &Pool, db: &str, table: &str) -> Result<TableDetails> {
    let mut c = get_conn(pool).await?;
    fresh_stats(&mut c).await;
    let (
        kind,
        engine,
        collation,
        rows_estimate,
        data_bytes,
        index_bytes,
        auto_increment,
        comment,
        created,
        updated,
    ) = exec_row::<TableRow, _, _>(
        &mut c,
        "SELECT TABLE_TYPE, ENGINE, TABLE_COLLATION, TABLE_ROWS, DATA_LENGTH, INDEX_LENGTH, \
             AUTO_INCREMENT, TABLE_COMMENT, CAST(CREATE_TIME AS CHAR), CAST(UPDATE_TIME AS CHAR) \
             FROM information_schema.TABLES WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?",
        (db, table),
    )
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Table {db}.{table} not found")))?;

    let mariadb = is_mariadb(&mut c).await?;
    let columns = exec_rows::<
        (
            String,
            String,
            String,
            String,
            Option<String>,
            String,
            String,
        ),
        _,
        _,
    >(
        &mut c,
        format!(
            "SELECT COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, COLUMN_KEY, COLUMN_DEFAULT, EXTRA, \
             COLUMN_COMMENT FROM information_schema.COLUMNS \
             WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? ORDER BY ORDINAL_POSITION LIMIT {}",
            COLUMN_LIMIT + 1
        ),
        (db, table),
    )
    .await?;
    let columns = Capped::new(
        columns
            .into_iter()
            .map(
                |(name, column_type, nullable, key, default, extra, comment)| ColumnDetail {
                    name,
                    column_type,
                    nullable: nullable == "YES",
                    default: plain_default(default, mariadb),
                    key,
                    extra,
                    comment,
                },
            )
            .collect(),
        COLUMN_LIMIT,
    );

    let index_rows = exec_rows::<(String, i64, Option<String>, String, Option<i64>, String), _, _>(
        &mut c,
        "SELECT INDEX_NAME, NON_UNIQUE, COLUMN_NAME, INDEX_TYPE, SUB_PART, INDEX_COMMENT \
         FROM information_schema.STATISTICS WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? \
         ORDER BY INDEX_NAME = 'PRIMARY' DESC, INDEX_NAME, SEQ_IN_INDEX",
        (db, table),
    )
    .await?;
    let mut indexes: Vec<IndexDetail> = Vec::new();
    for (name, non_unique, column, index_type, sub_part, comment) in index_rows {
        // A functional index part has no column name.
        let mut part = column.unwrap_or_else(|| "(expression)".into());
        if let Some(length) = sub_part {
            part = format!("{part}({length})");
        }
        match indexes.last_mut() {
            Some(index) if index.name == name => index.columns.push(part),
            _ => indexes.push(IndexDetail {
                name,
                unique: non_unique == 0,
                index_type,
                columns: vec![part],
                comment,
            }),
        }
    }

    let foreign_keys = foreign_keys(&mut c, db, table).await?;
    let referenced_by = referrers(&mut c, db, table).await?;
    let ddl = show_create(
        &mut c,
        if kind == "VIEW" { "VIEW" } else { "TABLE" },
        db,
        table,
    )
    .await?;
    Ok(TableDetails {
        schema: db.to_string(),
        name: table.to_string(),
        kind,
        engine,
        collation,
        rows_estimate,
        data_bytes,
        index_bytes,
        auto_increment,
        comment,
        created,
        updated,
        columns: columns.items,
        columns_truncated: columns.truncated,
        indexes,
        foreign_keys,
        referenced_by,
        ddl,
    })
}

/// Exact `COUNT(*)`; a full scan, so the server stops it after `SCAN_LIMIT_MS`.
pub async fn count_rows(pool: &Pool, db: &str, table: &str) -> Result<u64> {
    let mut c = get_conn(pool).await?;
    let row = query_row::<Row>(
        &mut c,
        format!(
            "SELECT /*+ MAX_EXECUTION_TIME({SCAN_LIMIT_MS}) */ COUNT(*) FROM {}",
            table_ref(Some(db), table)
        ),
    )
    .await?
    .ok_or_else(|| AppError::query("COUNT(*) returned no row"))?;
    Ok(count(&row_json(&row, 0)))
}

fn row_json(row: &Row, i: usize) -> Value {
    row.columns_ref()
        .get(i)
        .map_or(Value::Null, |col| cell(col, row.as_ref(i)))
}

/// A count from a cell: a number, or a string when it came from DECIMAL math (`SUM`).
fn count(value: &Value) -> u64 {
    match value {
        Value::Number(n) => n.as_u64().unwrap_or(0),
        Value::String(s) => s.parse().unwrap_or(0),
        _ => 0,
    }
}

pub async fn truncate_table(pool: &Pool, db: &str, table: &str) -> Result<()> {
    let mut c = get_conn(pool).await?;
    c.query_drop(format!("TRUNCATE TABLE {}", table_ref(Some(db), table)))
        .await
        .map_err(AppError::query)
}

/// `DROP TABLE` or `DROP VIEW`, whichever the object is.
pub async fn drop_table(pool: &Pool, db: &str, table: &str) -> Result<()> {
    let mut c = get_conn(pool).await?;
    let kind = table_kind(&mut c, db, table).await?;
    c.query_drop(format!("DROP {kind} {}", table_ref(Some(db), table)))
        .await
        .map_err(AppError::query)
}

pub async fn rename_table(pool: &Pool, db: &str, from: &str, to: &str) -> Result<()> {
    let to = to.trim();
    if to.is_empty() {
        return Err(AppError::Invalid("The new name is required".into()));
    }
    if to == from {
        return Err(AppError::Invalid(
            "The new name is the same as the old one".into(),
        ));
    }
    let mut c = get_conn(pool).await?;
    c.query_drop(format!(
        "RENAME TABLE {} TO {}",
        table_ref(Some(db), from),
        table_ref(Some(db), to)
    ))
    .await
    .map_err(AppError::query)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnStats {
    pub total: u64,
    pub distinct: u64,
    pub nulls: u64,
    pub min: Option<String>,
    pub max: Option<String>,
    /// Numeric columns only.
    pub avg: Option<String>,
}

fn is_numeric_type(data_type: &str) -> bool {
    matches!(
        data_type.to_ascii_lowercase().as_str(),
        "tinyint"
            | "smallint"
            | "mediumint"
            | "int"
            | "integer"
            | "bigint"
            | "decimal"
            | "numeric"
            | "float"
            | "double"
            | "real"
    )
}

fn stat_text(value: Value) -> Option<String> {
    let text = match value {
        Value::Null => return None,
        Value::String(s) => s,
        other => other.to_string(),
    };
    if text.chars().nth(STAT_VALUE_LIMIT).is_some() {
        let mut cut: String = text.chars().take(STAT_VALUE_LIMIT).collect();
        cut.push('…');
        return Some(cut);
    }
    Some(text)
}

/// Row, distinct and NULL counts, min/max and (numeric columns) the average, in one scan.
pub async fn column_stats(pool: &Pool, db: &str, table: &str, column: &str) -> Result<ColumnStats> {
    let mut c = get_conn(pool).await?;
    let data_type = exec_row::<String, _, _>(
        &mut c,
        "SELECT DATA_TYPE FROM information_schema.COLUMNS \
         WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? AND COLUMN_NAME = ?",
        (db, table, column),
    )
    .await?
    .ok_or_else(|| AppError::NotFound(format!("Column {db}.{table}.{column} not found")))?;
    let name = quote_ident(column);
    let avg = if is_numeric_type(&data_type) {
        format!("AVG({name})")
    } else {
        "NULL".into()
    };
    let row = query_row::<Row>(
        &mut c,
        format!(
            "SELECT /*+ MAX_EXECUTION_TIME({SCAN_LIMIT_MS}) */ COUNT(*), COUNT(DISTINCT {name}), \
             COALESCE(SUM({name} IS NULL), 0), MIN({name}), MAX({name}), {avg} FROM {}",
            table_ref(Some(db), table)
        ),
    )
    .await?
    .ok_or_else(|| AppError::query("The statistics query returned no row"))?;
    Ok(ColumnStats {
        total: count(&row_json(&row, 0)),
        distinct: count(&row_json(&row, 1)),
        nulls: count(&row_json(&row, 2)),
        min: stat_text(row_json(&row, 3)),
        max: stat_text(row_json(&row, 4)),
        avg: stat_text(row_json(&row, 5)),
    })
}
