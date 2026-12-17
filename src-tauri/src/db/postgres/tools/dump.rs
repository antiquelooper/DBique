//! PostgreSQL dump: `pg_dump` is not bundled, so the dump is built from the catalogs. It is plain
//! SQL (rows as `INSERT`s, no `COPY … FROM STDIN`) that DBique's restore and `psql -f` both run.
//! Owners and privileges are not written, so the objects belong to whoever loads the file.
//!
//! Order: extensions, schemas, types, sequences, functions no table needs a row type of, tables,
//! rows, sequence values, indexes, foreign keys, comments, functions on table row types, views,
//! functions on view row types, materialized view contents, triggers. A trigger is created after
//! the rows so loading them does not fire it; foreign keys after them so tables load in any order.

mod catalog;
pub mod restore;
mod rows;
mod splitter;

use std::path::Path;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use tokio::fs::File;
use tokio::io::{AsyncWriteExt, BufWriter};
use tokio_postgres::Client;

use self::catalog::{Catalog, Object};
use self::rows::{put, write_error};
use super::ddl::{literal, table_ddl, view_ddl, view_extras};
use crate::db::elapsed_ms;
use crate::db::mysql::exec::Job;
use crate::db::postgres::{Db, USER_SCHEMAS, get, pg_error, qualified};
use crate::db::result_export::{WRITE_BUFFER, part_path, settle_part};
use crate::error::{AppError, Result};

pub use crate::db::mysql::dump::{DumpContent, dump_file_name};

/// What a cancelled dump leaves: the part file is removed and an earlier file is kept.
const NOT_WRITTEN: &str = "The file was not written.";

/// How the reading connection prints values, so the text reads back as the same values: ISO
/// dates, hex `bytea`, enough digits for floats, and no timeout on a long table. The empty
/// `search_path` makes the server print every name with its schema.
const SETUP: &str = "SET search_path = ''; SET DateStyle = ISO; SET IntervalStyle = postgres; \
     SET extra_float_digits = 3; SET bytea_output = 'hex'; SET statement_timeout = 0; \
     SET lock_timeout = 0; SET idle_in_transaction_session_timeout = 0";

/// What a loading connection is set to first, in the file and on the restore's connection: the
/// server's own limits would cut a long statement or a lock wait of a big file.
const TIMEOUTS_OFF: &str = "SET statement_timeout = 0;\nSET lock_timeout = 0;\n\
     SET idle_in_transaction_session_timeout = 0;\n";

/// The options of the Dump dialog. `Default` is what the dialog starts with.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DumpOptions {
    pub content: DumpContent,
    /// Only these schemas; `None` is every schema of the database.
    pub schemas: Option<Vec<String>>,
    /// `DROP … IF EXISTS` before the objects are created; rows alone have nothing to drop.
    pub drop_objects: bool,
    pub triggers: bool,
    /// Functions and procedures.
    pub routines: bool,
    /// For a file of rows alone: `SET session_replication_role = replica` at its top, so loading
    /// into tables that exist neither fires their triggers nor checks their foreign keys (a
    /// cycle of keys cannot be loaded in any order). The server lets only a superuser set it.
    pub replica: bool,
}

impl Default for DumpOptions {
    fn default() -> Self {
        Self {
            content: DumpContent::Both,
            schemas: None,
            drop_objects: true,
            triggers: true,
            routines: true,
            replica: true,
        }
    }
}

impl DumpOptions {
    fn structure(&self) -> bool {
        self.content != DumpContent::Data
    }

    fn data(&self) -> bool {
        self.content != DumpContent::Structure
    }

    /// Checked before the save dialog opens, so a hopeless request does not ask for a file.
    pub fn validate(&self) -> Result<()> {
        match &self.schemas {
            Some(schemas) if schemas.is_empty() => {
                Err(AppError::Invalid("Select at least one schema".into()))
            }
            _ => Ok(()),
        }
    }
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DumpReport {
    pub path: String,
    pub schemas: u64,
    pub tables: u64,
    pub views: u64,
    pub triggers: u64,
    /// Functions and procedures.
    pub routines: u64,
    pub rows: u64,
    pub bytes: u64,
    pub elapsed_ms: u64,
}

/// A schema in the dump dialog's list; `rows` and `bytes` are the server's estimates.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DumpSchema {
    pub name: String,
    pub tables: u64,
    pub views: u64,
    pub rows: u64,
    pub bytes: u64,
}

/// What a database holds, for the dump dialog.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DumpPlan {
    pub schemas: Vec<DumpSchema>,
}

/// The schemas of `database` with their sizes, for the dump dialog.
pub async fn dump_plan(db: &Db, database: &str) -> Result<DumpPlan> {
    let rows = db
        .with(Some(database), async |c| {
            c.query(
                &format!(
                    "SELECT n.nspname, \
                            count(c.oid) FILTER (WHERE c.relkind IN ('r', 'p')), \
                            count(c.oid) FILTER (WHERE c.relkind IN ('v', 'm')), \
                            COALESCE(sum(GREATEST(c.reltuples, 0)) \
                                     FILTER (WHERE c.relkind IN ('r', 'p')), 0)::bigint, \
                            COALESCE(sum(pg_total_relation_size(c.oid)) \
                                     FILTER (WHERE c.relkind IN ('r', 'm')), 0)::bigint \
                     FROM pg_namespace n \
                     LEFT JOIN pg_class c ON c.relnamespace = n.oid \
                                         AND c.relkind IN ('r', 'p', 'v', 'm') \
                     WHERE {USER_SCHEMAS} GROUP BY n.nspname \
                     ORDER BY n.nspname <> 'public', n.nspname"
                ),
                &[],
            )
            .await
            .map_err(pg_error)
        })
        .await?;
    let count = |row: &tokio_postgres::Row, i| -> Result<u64> {
        Ok(u64::try_from(get::<i64>(row, i)?).unwrap_or(0))
    };
    let schemas = rows
        .iter()
        .map(|row| {
            Ok(DumpSchema {
                name: get(row, 0)?,
                tables: count(row, 1)?,
                views: count(row, 2)?,
                rows: count(row, 3)?,
                bytes: count(row, 4)?,
            })
        })
        .collect::<Result<_>>()?;
    Ok(DumpPlan { schemas })
}

/// Writes `database` to `path` as SQL. A failure leaves any earlier file at `path` untouched.
/// Cancelling `job` stops it the same way.
pub async fn dump_with(
    db: &Db,
    database: &str,
    path: &Path,
    options: &DumpOptions,
    job: &Job,
) -> Result<DumpReport> {
    options.validate()?;
    let started = Instant::now();
    let c = db.get(Some(database)).await?;
    job.on_postgres(&c);
    let outcome = dump_to(&c, database, path, options, job).await;
    let outcome = job.finish(outcome, NOT_WRITTEN);
    // A failed dump may leave a table half read; closing the connection (dropping it) ends that at
    // once, where a reset would first wait for the rest of the rows. A good one is reset, which
    // ends its snapshot.
    if outcome.is_ok() {
        c.release();
    }
    let mut report = outcome?;
    report.path = path.display().to_string();
    report.bytes = tokio::fs::metadata(path).await.map_or(0, |m| m.len());
    report.elapsed_ms = elapsed_ms(started);
    Ok(report)
}

async fn dump_to(
    c: &Client,
    database: &str,
    path: &Path,
    options: &DumpOptions,
    job: &Job,
) -> Result<DumpReport> {
    // One consistent view of every table, without locking them against writers.
    c.batch_execute(SETUP).await.map_err(pg_error)?;
    c.batch_execute("BEGIN ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .await
        .map_err(pg_error)?;
    // Before the file exists: a wrong schema name must not truncate the user's file.
    let catalog = catalog::read(c, options.schemas.as_deref()).await?;
    job.check()?;
    let tmp = part_path(path);
    let file = File::create(&tmp)
        .await
        .map_err(|e| AppError::Internal(format!("Cannot create {}: {e}", path.display())))?;
    let w = BufWriter::with_capacity(WRITE_BUFFER, file);
    // Written beside the target and renamed when complete, so a failure keeps the previous backup.
    let outcome = write_dump(c, database, &catalog, options, w, job).await;
    settle_part(&tmp, path, outcome).await
}

/// `sql` as a statement of the file.
async fn statement(w: &mut BufWriter<File>, sql: &str) -> Result<()> {
    put(w, format!("{sql};\n\n")).await
}

/// The statements that remove what the dump creates, the last created first, so each object goes
/// before what it needs (a foreign key before the tables it joins).
fn drops(catalog: &Catalog, routines: bool) -> Vec<String> {
    let functions = |rank: usize| {
        catalog.functions[rank]
            .iter()
            .rev()
            .filter(move |_| routines)
            .map(|f| f.drop.clone())
    };
    let views = catalog.views.iter().rev().map(|v| {
        let kind = if v.materialized {
            "MATERIALIZED VIEW"
        } else {
            "VIEW"
        };
        format!("DROP {kind} IF EXISTS {}", qualified(&v.schema, &v.name))
    });
    let tables = catalog
        .tables
        .iter()
        .rev()
        .map(|t| format!("DROP TABLE IF EXISTS {}", qualified(&t.schema, &t.name)));
    let objects = |list: &'_ [Object]| {
        list.iter()
            .rev()
            .map(|o| o.drop.clone())
            .collect::<Vec<_>>()
    };
    functions(2)
        .chain(views)
        .chain(functions(1))
        .chain(catalog.foreign_key_drops.iter().cloned())
        .chain(tables)
        .chain(objects(&catalog.domain_checks))
        .chain(functions(0))
        .chain(objects(&catalog.sequences))
        .chain(objects(&catalog.types))
        .collect()
}

/// Takes the writer by value so the file is closed (and renamable) when this returns.
async fn write_dump(
    c: &Client,
    database: &str,
    catalog: &Catalog,
    options: &DumpOptions,
    mut w: BufWriter<File>,
    job: &Job,
) -> Result<DumpReport> {
    let (structure, data) = (options.structure(), options.data());
    let mut report = DumpReport {
        schemas: catalog.schemas.len() as u64,
        tables: catalog.tables.len() as u64,
        views: if structure {
            catalog.views.len() as u64
        } else {
            0
        },
        ..DumpReport::default()
    };
    put(
        &mut w,
        format!(
            "-- DBique dump of database {}\n\
             SET client_encoding = 'UTF8';\n\
             SET standard_conforming_strings = on;\n\
             SELECT pg_catalog.set_config('search_path', '', false);\n\
             SET check_function_bodies = false;\n\
             SET client_min_messages = warning;\n{TIMEOUTS_OFF}{}\n",
            database.replace(['\n', '\r'], " "),
            if !structure && options.replica {
                "SET session_replication_role = replica;\n"
            } else {
                ""
            }
        ),
    )
    .await?;
    if structure {
        if options.drop_objects {
            for sql in drops(catalog, options.routines) {
                statement(&mut w, &sql).await?;
            }
        }
        for schema in &catalog.schemas {
            let name = crate::db::postgres::quote_ident(schema);
            statement(&mut w, &format!("CREATE SCHEMA IF NOT EXISTS {name}")).await?;
        }
        for sql in &catalog.extensions {
            statement(&mut w, sql).await?;
        }
        for object in catalog.types.iter().chain(&catalog.sequences) {
            statement(&mut w, &object.create).await?;
        }
        if options.routines {
            write_functions(&mut w, &catalog.functions[0], &mut report).await?;
        }
        for check in &catalog.domain_checks {
            statement(&mut w, &check.create).await?;
        }
    }
    // What goes after the rows: indexes, foreign keys, comments, triggers.
    let (mut indexes, mut keys, mut comments, mut triggers) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    if structure {
        for table in &catalog.tables {
            job.check()?;
            let ddl = table_ddl(c, &table.schema, &table.name).await?;
            for sql in ddl
                .sequences
                .iter()
                .chain([&ddl.create])
                .chain(&ddl.owned_by)
            {
                statement(&mut w, sql).await?;
            }
            indexes.extend(ddl.indexes);
            keys.extend(ddl.foreign_keys);
            comments.extend(ddl.comments);
            triggers.extend(ddl.triggers);
        }
    }
    if data {
        for table in catalog.tables.iter().filter(|t| !t.partitioned) {
            job.check()?;
            // A file that makes the tables has their keys added after the rows; one that does
            // not loads into keys that exist, so a row goes after the one it refers to.
            report.rows += rows::dump_rows(
                c,
                &table.schema,
                &table.name,
                table.overriding,
                !structure,
                &mut w,
                job,
            )
            .await?;
        }
        for sequence in &catalog.all_sequences {
            job.check()?;
            let row = c
                .query_one(
                    &format!("SELECT last_value, is_called FROM {sequence}"),
                    &[],
                )
                .await
                .map_err(pg_error)?;
            let (last, called): (i64, bool) = (get(&row, 0)?, get(&row, 1)?);
            let sql = format!(
                "SELECT pg_catalog.setval({}, {last}, {called})",
                literal(sequence)
            );
            statement(&mut w, &sql).await?;
        }
    }
    if structure {
        for sql in indexes.iter().chain(&keys).chain(&comments) {
            statement(&mut w, sql).await?;
        }
        if options.routines {
            write_functions(&mut w, &catalog.functions[1], &mut report).await?;
        }
        for view in &catalog.views {
            job.check()?;
            statement(&mut w, &view_ddl(c, &view.schema, &view.name).await?).await?;
            for sql in view_extras(c, &view.schema, &view.name).await? {
                statement(&mut w, &sql).await?;
            }
            if options.triggers {
                // The INSTEAD OF triggers that make a view writable, written with the tables'.
                triggers.extend(catalog::view_triggers(c, &view.schema, &view.name).await?);
            }
        }
        if options.routines {
            write_functions(&mut w, &catalog.functions[2], &mut report).await?;
        }
        if data {
            // Created `WITH NO DATA`: filled now that the tables they select from have rows,
            // except the ones that were not filled in the source either.
            for view in catalog
                .views
                .iter()
                .filter(|v| v.materialized && v.populated)
            {
                let sql = format!(
                    "REFRESH MATERIALIZED VIEW {}",
                    qualified(&view.schema, &view.name)
                );
                statement(&mut w, &sql).await?;
            }
        }
        if options.triggers {
            for sql in &triggers {
                statement(&mut w, sql).await?;
                report.triggers += u64::from(sql.starts_with("CREATE"));
            }
        }
    }
    w.flush().await.map_err(write_error)?;
    Ok(report)
}

async fn write_functions(
    w: &mut BufWriter<File>,
    functions: &[Object],
    report: &mut DumpReport,
) -> Result<()> {
    for function in functions {
        statement(w, &function.create).await?;
        report.routines += 1;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::catalog::{Table, View};
    use super::*;

    fn object(name: &str) -> Object {
        Object {
            create: format!("CREATE {name}"),
            drop: format!("DROP {name}"),
        }
    }

    fn table(name: &str) -> Table {
        Table {
            schema: "s".into(),
            name: name.into(),
            overriding: false,
            partitioned: false,
        }
    }

    #[test]
    fn drops_run_in_the_reverse_of_the_creation_order() {
        let catalog = Catalog {
            schemas: vec!["s".into()],
            extensions: Vec::new(),
            types: vec![object("TYPE a"), object("TYPE b")],
            domain_checks: vec![object("CHECK c")],
            sequences: vec![object("SEQ q")],
            all_sequences: Vec::new(),
            functions: [
                vec![object("FN early")],
                vec![object("FN on_table")],
                vec![object("FN on_view")],
            ],
            tables: vec![table("parent"), table("child")],
            foreign_key_drops: vec!["DROP FK".into()],
            views: vec![
                View {
                    schema: "s".into(),
                    name: "base".into(),
                    materialized: false,
                    populated: true,
                },
                View {
                    schema: "s".into(),
                    name: "top".into(),
                    materialized: true,
                    populated: true,
                },
            ],
        };
        assert_eq!(
            drops(&catalog, true),
            [
                "DROP FN on_view",
                "DROP MATERIALIZED VIEW IF EXISTS \"s\".\"top\"",
                "DROP VIEW IF EXISTS \"s\".\"base\"",
                "DROP FN on_table",
                "DROP FK",
                "DROP TABLE IF EXISTS \"s\".\"child\"",
                "DROP TABLE IF EXISTS \"s\".\"parent\"",
                "DROP CHECK c",
                "DROP FN early",
                "DROP SEQ q",
                "DROP TYPE b",
                "DROP TYPE a",
            ]
        );
        // Without routines no function is dropped, since none is created.
        assert!(
            !drops(&catalog, false)
                .iter()
                .any(|s| s.starts_with("DROP FN"))
        );
    }

    #[test]
    fn no_schema_chosen_is_refused_before_a_file_is_asked_for() {
        let options = DumpOptions {
            schemas: Some(Vec::new()),
            ..DumpOptions::default()
        };
        assert!(options.validate().is_err());
        assert!(DumpOptions::default().validate().is_ok());
    }
}
