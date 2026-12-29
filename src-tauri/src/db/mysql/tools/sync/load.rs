//! Reading what a database holds for the schema sync: its tables with their definitions and
//! foreign keys, its views in creation order, and the server's collations.

use std::collections::HashMap;

use mysql_async::Pool;

use super::{
    ForeignKeyDef, SchemaDefs, SequenceSchema, Skipped, TableSchema, ViewSchema, unqualify,
};
use crate::db::mysql::dump::{
    SCHEMA_OBJECT_LIMIT, order_views, show_create, strip_auto_increment, strip_definer,
    view_dependencies,
};
use crate::db::mysql::tools::alter;
use crate::db::mysql::tools::{FK_COLUMNS, FkRow};
use crate::db::mysql::{exec_rows, get_conn, is_mariadb, keeps_desc_indexes, use_db};
use crate::error::{AppError, Result};

/// (table, constraint, columns…) rows of every foreign key in the scope, grouped by table.
async fn foreign_keys(
    c: &mut mysql_async::Conn,
    db: &str,
    names: Option<&[String]>,
) -> Result<HashMap<String, Vec<ForeignKeyDef>>> {
    let mut out: HashMap<String, Vec<ForeignKeyDef>> = HashMap::new();
    if names.is_some_and(<[String]>::is_empty) {
        return Ok(out);
    }
    let (filter, params) = alter::load::scope("k.", db, names);
    let rows: Vec<FkRow> = exec_rows(
        c,
        format!(
            "{FK_COLUMNS}WHERE {filter} AND k.REFERENCED_TABLE_NAME IS NOT NULL \
             ORDER BY k.TABLE_NAME, k.CONSTRAINT_NAME, k.ORDINAL_POSITION"
        ),
        params,
    )
    .await?;
    for (name, _, table, column, ref_schema, ref_table, ref_column, on_update, on_delete) in rows {
        let keys = out.entry(table).or_default();
        match keys.last_mut() {
            Some(key) if key.name == name => {
                key.columns.push(column);
                key.ref_columns.push(ref_column);
            }
            _ => keys.push(ForeignKeyDef {
                name,
                columns: vec![column],
                ref_schema: (ref_schema != db).then_some(ref_schema),
                ref_table,
                ref_columns: vec![ref_column],
                on_update,
                on_delete,
            }),
        }
    }
    Ok(out)
}

/// What `db` holds, or only the tables and views in `only`. Unlike `schema_ddl` it refuses
/// databases over the object limit: a cut-off list would make the sync drop what it never saw.
pub async fn schema_defs(
    pool: &Pool,
    db: &str,
    only: Option<&[String]>,
    with_create: bool,
) -> Result<SchemaDefs> {
    alter::refuse_system(db)?;
    let mut c = get_conn(pool).await?;
    // `SHOW CREATE VIEW` leaves the qualifier off the tables of the current database; with
    // another one current the text would depend on which pooled connection answered.
    use_db(&mut c, Some(db)).await?;
    let listed: Vec<(String, String)> = exec_rows(
        &mut c,
        "SELECT TABLE_NAME, TABLE_TYPE FROM information_schema.TABLES \
         WHERE TABLE_SCHEMA = ? ORDER BY TABLE_NAME",
        (db,),
    )
    .await?;
    if let Some(only) = only {
        for name in only {
            if !listed.iter().any(|(n, _)| n == name) {
                return Err(AppError::NotFound(format!("{db}.{name} not found")));
            }
        }
    }
    let (sequences, listed): (Vec<_>, Vec<_>) =
        listed.into_iter().partition(|(_, kind)| kind == "SEQUENCE");
    let (views, tables): (Vec<_>, Vec<_>) = listed
        .into_iter()
        .filter(|(name, _)| only.is_none_or(|o| o.contains(name)))
        .partition(|(_, kind)| kind == "VIEW");
    if tables.len() + views.len() > SCHEMA_OBJECT_LIMIT {
        return Err(AppError::invalid(format!(
            "{db} has more than {SCHEMA_OBJECT_LIMIT} tables and views; compare single tables instead"
        )));
    }

    let table_names: Vec<String> = tables.into_iter().map(|(name, _)| name).collect();
    let scope = only.map(|_| table_names.as_slice());
    let (loaded, srids) = alter::load::load_many(&mut c, db, scope).await?;
    let mut keys = foreign_keys(&mut c, db, scope).await?;
    let mariadb = is_mariadb(&mut c).await?;
    let mut checks: HashMap<String, Vec<(String, String)>> = HashMap::new();
    if mariadb {
        for k in alter::load::checks(&mut c, db, scope).await? {
            if !k.of_column {
                checks
                    .entry(k.table)
                    .or_default()
                    .push((k.name, k.expression));
            }
        }
    }
    let mut tables = Vec::new();
    let mut skipped = Vec::new();
    for (name, def) in loaded {
        match def {
            Ok(def) => {
                let create_sql = if with_create {
                    let ddl = show_create(&mut c, "TABLE", db, &name).await?;
                    strip_auto_increment(&unqualify(&ddl, db))
                } else {
                    String::new()
                };
                tables.push(TableSchema {
                    foreign_keys: keys.remove(&name).unwrap_or_default(),
                    checks: checks.remove(&name).unwrap_or_default(),
                    name,
                    def,
                    create_sql,
                });
            }
            Err(e) => skipped.push(Skipped {
                name,
                reason: e.to_string(),
            }),
        }
    }

    let mut sequence_defs = Vec::new();
    for (name, _) in sequences {
        // A pair of tables only asks which sequences there are.
        let create_sql = if only.is_none() {
            show_create(&mut c, "SEQUENCE", db, &name).await?
        } else {
            String::new()
        };
        sequence_defs.push(SequenceSchema { name, create_sql });
    }

    let mut definitions = Vec::new();
    for (name, _) in views {
        let ddl = show_create(&mut c, "VIEW", db, &name).await?;
        definitions.push((name, strip_definer(&ddl)));
    }
    let uses = if definitions.len() > 1 {
        view_dependencies(&mut c, db, &definitions).await?
    } else {
        Vec::new()
    };
    let views = order_views(definitions, &uses)
        .into_iter()
        .map(|(name, create_sql)| ViewSchema { name, create_sql })
        .collect();
    // MariaDB 11.3+ lists its `uca1400` collations without a character set in COLLATIONS; the
    // applicability view has their full names. MySQL lacks that column and takes COLLATIONS.
    let collations: Vec<String> = match exec_rows(
        &mut c,
        "SELECT LOWER(FULL_COLLATION_NAME) \
         FROM information_schema.COLLATION_CHARACTER_SET_APPLICABILITY",
        (),
    )
    .await
    {
        Ok(names) => names,
        Err(_) => {
            exec_rows(
                &mut c,
                "SELECT LOWER(COLLATION_NAME) FROM information_schema.COLLATIONS",
                (),
            )
            .await?
        }
    };
    Ok(SchemaDefs {
        database: db.to_string(),
        tables,
        views,
        sequences: sequence_defs,
        skipped,
        collations,
        srids,
        desc_indexes: keeps_desc_indexes(&mut c).await?,
        mariadb,
    })
}
