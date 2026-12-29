//! Running a table change on the server: the review with the notes only the server can give,
//! the `ALTER` itself after reading the table again, and `CREATE TABLE`.

use mysql_async::prelude::*;
use mysql_async::{Conn, Pool, Row};
use serde::Serialize;

use super::load::load;
use super::{TableDef, create_statement, diff, invalid, refuse_system, script};
use crate::db::mysql::tools::sql::table_ref;
use crate::db::mysql::tools::{SCAN_LIMIT_MS, fresh_stats};
use crate::db::mysql::{
    exec_row, get_conn, is_legacy_mariadb, keeps_desc_indexes, query_row, quote_ident,
    timed_select, use_db,
};
use crate::error::{AppError, Result};

/// Estimated rows from which the preview warns that the `ALTER` may take a while.
const BIG_TABLE_ROWS: u64 = 1_000_000;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlterPreview {
    /// Warnings and statements, to show before applying. Empty when there is nothing to change.
    pub sql: String,
    /// Something is dropped or rewritten: ask for the table's name first.
    pub destructive: bool,
}

/// The review text for the change, with the notes that need the server: how big the table is and
/// whether the columns that become NOT NULL hold NULLs.
pub async fn preview(
    pool: &Pool,
    db: &str,
    table: &str,
    current: &TableDef,
    desired: &TableDef,
) -> Result<AlterPreview> {
    refuse_system(db)?;
    let plan = diff(current, desired)?;
    let statements = plan.statements(db, table);
    if statements.is_empty() {
        return Ok(AlterPreview {
            sql: String::new(),
            destructive: false,
        });
    }
    let mut warnings = plan.warnings.clone();
    let mut c = get_conn(pool).await?;
    refuse_desc(&mut c, desired).await?;
    fresh_stats(&mut c).await;
    let rows = exec_row::<Option<u64>, _, _>(
        &mut c,
        "SELECT TABLE_ROWS FROM information_schema.TABLES \
         WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?",
        (db, table),
    )
    .await?
    .flatten();
    if let Some(rows) = rows.filter(|r| *r >= BIG_TABLE_ROWS) {
        warnings.push(format!(
            "The table has about {rows} rows; the ALTER may take a long time and hold locks."
        ));
    }
    if !plan.not_null.is_empty() {
        let counts = plan
            .not_null
            .iter()
            .map(|n| {
                format!(
                    "CAST(COALESCE(SUM({} IS NULL), 0) AS UNSIGNED)",
                    quote_ident(n)
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        let legacy = is_legacy_mariadb(&mut c).await?;
        let counted = query_row::<Row>(
            &mut c,
            timed_select(
                &format!("{counts} FROM {}", table_ref(Some(db), table)),
                SCAN_LIMIT_MS,
                legacy,
            ),
        )
        .await;
        match counted {
            Ok(Some(row)) => {
                for (i, name) in plan.not_null.iter().enumerate() {
                    let nulls = row.get_opt::<u64, _>(i).and_then(|v| v.ok()).unwrap_or(0);
                    if nulls > 0 {
                        warnings.push(format!(
                            "Column {name} becomes NOT NULL but {nulls} rows hold NULL: the ALTER \
                             fails or turns them into the type's implicit default, depending on sql_mode."
                        ));
                    }
                }
            }
            Ok(None) => {}
            Err(e) => warnings.push(format!(
                "Could not check whether {} hold NULLs: {e}",
                plan.not_null.join(", ")
            )),
        }
    }
    Ok(AlterPreview {
        sql: script(&warnings, &statements),
        destructive: plan.destructive,
    })
}

/// Runs the change. The table is read again first, and a change by someone else since `current`
/// was read refuses it. DDL cannot be rolled back, so when a later statement fails the error says
/// which earlier ones went in.
pub async fn apply(
    pool: &Pool,
    db: &str,
    table: &str,
    current: &TableDef,
    desired: &TableDef,
) -> Result<()> {
    let plan = diff(current, desired)?;
    let statements = plan.statements(db, table);
    if statements.is_empty() {
        return Err(invalid("There are no changes to apply"));
    }
    let mut c = get_conn(pool).await?;
    // A default that takes its value from a sequence names it without the database.
    use_db(&mut c, Some(db)).await?;
    refuse_desc(&mut c, desired).await?;
    fresh_stats(&mut c).await;
    let live = load(&mut c, db, table).await?;
    if !live.same_structure(current) {
        return Err(invalid(
            "The table was changed by someone else after it was loaded. \
             Refresh the panel and make the changes again.",
        ));
    }
    let total = statements.len();
    for (i, statement) in statements.iter().enumerate() {
        c.query_drop(statement).await.map_err(|e| {
            if i == 0 {
                AppError::query(e)
            } else {
                AppError::query(format!(
                    "Statement {} of {total} failed; the {} before it already ran: {e}",
                    i + 1,
                    if i == 1 { "one" } else { "ones" }
                ))
            }
        })?;
    }
    Ok(())
}

/// Creates the table `create_statement` describes. An existing table of that name is the
/// server's error.
pub async fn create(pool: &Pool, db: &str, table: &str, def: &TableDef) -> Result<()> {
    refuse_system(db)?;
    let statement = create_statement(db, table, def)?;
    let mut c = get_conn(pool).await?;
    refuse_desc(&mut c, def).await?;
    c.query_drop(statement).await.map_err(AppError::query)
}

/// Refuses a `DESC` index part on a server that would store it ascending: the change would go in
/// and still show as pending every time the table is read.
async fn refuse_desc(c: &mut Conn, def: &TableDef) -> Result<()> {
    let Some(index) = def
        .indexes
        .iter()
        .find(|i| i.columns.iter().any(|p| p.desc))
    else {
        return Ok(());
    };
    if keeps_desc_indexes(c).await? {
        return Ok(());
    }
    Err(invalid(format!(
        "Index {} has a DESC column, but this server keeps index columns ascending only \
         (MySQL before 8.0, MariaDB before 10.8). Clear DESC.",
        index.name
    )))
}
