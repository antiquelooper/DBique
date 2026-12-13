//! Reading a schema into a `SchemaModel`: a handful of catalog queries in one repeatable-read
//! transaction, so the model is one moment of the schema. The queries run with the schema first
//! on `search_path` (see the module docs), which is what makes the server write same-schema names
//! unqualified.

use std::collections::{BTreeMap, HashMap};

use tokio_postgres::types::FromSql;
use tokio_postgres::{Client, Row};

use super::{
    Column, ColumnUse, Constraint, ConstraintKind, Identity, Index, Note, NoteKind, OwnedBy,
    SchemaModel, Sequence, Table, View, ViewColumn, set_path,
};
use crate::db::postgres::{Db, pg_error};
use crate::error::{AppError, Result};

const RELATIONS: &str = "
    SELECT c.relname::text, c.relkind::text, c.relispartition, c.relispopulated,
           CASE WHEN c.relkind IN ('v', 'm') THEN pg_get_viewdef(c.oid, true) END,
           CASE WHEN c.relkind = 'v' THEN c.reloptions END
    FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
    WHERE n.nspname = $1 AND c.relkind IN ('r', 'p', 'v', 'm', 'f')
    ORDER BY c.relname COLLATE \"C\"";

const COLUMNS: &str = "
    SELECT c.relname::text, a.attname::text, format_type(a.atttypid, a.atttypmod), a.attnotnull,
           pg_get_expr(d.adbin, d.adrelid), a.attidentity::text, a.attgenerated::text,
           CASE WHEN a.attcollation <> t.typcollation THEN
                (SELECT quote_ident(cn.nspname) || '.' || quote_ident(co.collname)
                   FROM pg_collation co JOIN pg_namespace cn ON cn.oid = co.collnamespace
                  WHERE co.oid = a.attcollation)
           END
    FROM pg_class c
    JOIN pg_namespace n ON n.oid = c.relnamespace
    JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped
    JOIN pg_type t ON t.oid = a.atttypid
    LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum
    WHERE n.nspname = $1 AND c.relkind IN ('r', 'v', 'm') AND NOT c.relispartition
    ORDER BY c.relname COLLATE \"C\", a.attnum";

const CONSTRAINTS: &str = "
    SELECT c.relname::text, k.conname::text, k.contype::text, pg_get_constraintdef(k.oid, true),
           ref.relname::text
    FROM pg_constraint k
    JOIN pg_class c ON c.oid = k.conrelid
    JOIN pg_namespace n ON n.oid = c.relnamespace
    LEFT JOIN pg_class ref ON ref.oid = k.confrelid AND ref.relnamespace = n.oid
    WHERE n.nspname = $1 AND c.relkind = 'r' AND NOT c.relispartition
      AND k.contype IN ('p', 'u', 'f', 'c', 'x')
    ORDER BY c.relname COLLATE \"C\", k.conname COLLATE \"C\"";

/// The part of `pg_get_indexdef` after `ON table `; NULL when the text does not start the way
/// it is expected to (the index is then left out, with a note).
const INDEXES: &str = "
    SELECT t.relname::text, t.relkind::text, i.relname::text, x.indisunique,
           CASE WHEN left(d.def, length(d.head)) = d.head THEN substr(d.def, length(d.head) + 1) END
    FROM pg_index x
    JOIN pg_class i ON i.oid = x.indexrelid
    JOIN pg_class t ON t.oid = x.indrelid
    JOIN pg_namespace n ON n.oid = t.relnamespace
    CROSS JOIN LATERAL (
        SELECT pg_get_indexdef(i.oid) AS def,
               'CREATE ' || CASE WHEN x.indisunique THEN 'UNIQUE ' ELSE '' END || 'INDEX '
               || quote_ident(i.relname) || ' ON ' || quote_ident(n.nspname) || '.'
               || quote_ident(t.relname) || ' ' AS head) d
    WHERE n.nspname = $1 AND t.relkind IN ('r', 'm') AND NOT t.relispartition
      AND NOT EXISTS (SELECT 1 FROM pg_constraint k
                       WHERE k.conindid = i.oid AND k.contype IN ('p', 'u', 'x'))
    ORDER BY t.relname COLLATE \"C\", i.relname COLLATE \"C\"";

const SEQUENCES: &str = "
    SELECT c.relname::text, format_type(s.seqtypid, NULL), s.seqstart::text,
           s.seqincrement::text, s.seqmin::text, s.seqmax::text, s.seqcache::text, s.seqcycle,
           o.relname::text, a.attname::text
    FROM pg_sequence s
    JOIN pg_class c ON c.oid = s.seqrelid
    JOIN pg_namespace n ON n.oid = c.relnamespace
    LEFT JOIN pg_depend d ON d.objid = c.oid AND d.classid = 'pg_class'::regclass
         AND d.refclassid = 'pg_class'::regclass AND d.deptype = 'a' AND d.refobjsubid > 0
    LEFT JOIN pg_class o ON o.oid = d.refobjid AND o.relnamespace = n.oid
    LEFT JOIN pg_attribute a ON a.attrelid = d.refobjid AND a.attnum = d.refobjsubid
    WHERE n.nspname = $1
      AND NOT EXISTS (SELECT 1 FROM pg_depend i WHERE i.objid = c.oid
                         AND i.classid = 'pg_class'::regclass AND i.deptype = 'i')
    ORDER BY c.relname COLLATE \"C\"";

/// What each view reads, down to the column; no column is the whole row.
const VIEW_DEPS: &str = "
    SELECT DISTINCT v.relname::text, r.relname::text, a.attname::text
    FROM pg_class v
    JOIN pg_namespace n ON n.oid = v.relnamespace
    JOIN pg_rewrite w ON w.ev_class = v.oid
    JOIN pg_depend d ON d.classid = 'pg_rewrite'::regclass AND d.objid = w.oid
         AND d.refclassid = 'pg_class'::regclass
    JOIN pg_class r ON r.oid = d.refobjid
    LEFT JOIN pg_attribute a ON a.attrelid = r.oid AND a.attnum = d.refobjsubid
    WHERE n.nspname = $1 AND v.relkind IN ('v', 'm') AND r.oid <> v.oid
      AND r.relnamespace = n.oid";

/// Reads `schema` of `database` as of one moment.
pub async fn schema_model(db: &Db, database: &str, schema: &str) -> Result<SchemaModel> {
    let c = db.get(Some(database)).await?;
    let out = read(&c, database, schema).await;
    // The reset rolls the read-only transaction back.
    c.release();
    out
}

async fn read(c: &Client, database: &str, schema: &str) -> Result<SchemaModel> {
    c.batch_execute("BEGIN READ ONLY ISOLATION LEVEL REPEATABLE READ")
        .await
        .map_err(pg_error)?;
    c.batch_execute(&set_path(schema)).await.map_err(pg_error)?;
    load_in(c, database, schema).await
}

fn get<'a, T: FromSql<'a>>(row: &'a Row, i: usize) -> Result<T> {
    row.try_get(i).map_err(AppError::internal)
}

async fn rows(c: &Client, sql: &str, schema: &str) -> Result<Vec<Row>> {
    c.query(sql, &[&schema]).await.map_err(pg_error)
}

/// Reads the schema inside the transaction the caller opened, with `search_path` set to it.
pub(super) async fn load_in(c: &Client, database: &str, schema: &str) -> Result<SchemaModel> {
    let found = c
        .query_opt("SELECT 1 FROM pg_namespace WHERE nspname = $1", &[&schema])
        .await
        .map_err(pg_error)?;
    if found.is_none() {
        return Err(AppError::NotFound(format!(
            "Schema {schema} was not found in {database}"
        )));
    }
    let mut notes = Vec::new();
    let mut tables: BTreeMap<String, Table> = BTreeMap::new();
    let mut views: BTreeMap<String, View> = BTreeMap::new();
    for row in rows(c, RELATIONS, schema).await? {
        let (name, kind): (String, String) = (get(&row, 0)?, get(&row, 1)?);
        match (kind.as_str(), get::<bool>(&row, 2)?) {
            (_, true) => notes.push(Note::new(NoteKind::Partition).with("name", name)),
            ("p", _) => notes.push(Note::new(NoteKind::Partitioned).with("name", name)),
            ("f", _) => notes.push(Note::new(NoteKind::ForeignTable).with("name", name)),
            ("r", _) => {
                tables.insert(
                    name.clone(),
                    Table {
                        name,
                        columns: Vec::new(),
                        constraints: Vec::new(),
                        indexes: Vec::new(),
                    },
                );
            }
            (_, _) => {
                views.insert(
                    name.clone(),
                    View {
                        name,
                        materialized: kind == "m",
                        populated: get(&row, 3)?,
                        definition: get::<Option<String>>(&row, 4)?.unwrap_or_default(),
                        options: {
                            let mut options: Vec<String> =
                                get::<Option<Vec<String>>>(&row, 5)?.unwrap_or_default();
                            options.sort();
                            options
                        },
                        columns: Vec::new(),
                        deps: Vec::new(),
                        uses: Vec::new(),
                        indexes: Vec::new(),
                    },
                );
            }
        }
    }
    for row in rows(c, COLUMNS, schema).await? {
        let relation: String = get(&row, 0)?;
        let (name, data_type) = (get(&row, 1)?, get(&row, 2)?);
        if let Some(v) = views.get_mut(&relation) {
            v.columns.push(ViewColumn { name, data_type });
            continue;
        }
        let Some(t) = tables.get_mut(&relation) else {
            continue;
        };
        let expr: Option<String> = get(&row, 4)?;
        let generated = match get::<String>(&row, 6)?.as_str() {
            "s" => expr
                .as_ref()
                .map(|e| format!("GENERATED ALWAYS AS ({e}) STORED")),
            "v" => expr
                .as_ref()
                .map(|e| format!("GENERATED ALWAYS AS ({e}) VIRTUAL")),
            _ => None,
        };
        t.columns.push(Column {
            name,
            data_type,
            not_null: get(&row, 3)?,
            default: if generated.is_some() { None } else { expr },
            identity: match get::<String>(&row, 5)?.as_str() {
                "a" => Some(Identity::Always),
                "d" => Some(Identity::ByDefault),
                _ => None,
            },
            generated,
            collation: get(&row, 7)?,
        });
    }
    for row in rows(c, CONSTRAINTS, schema).await? {
        let kind = match get::<String>(&row, 2)?.as_str() {
            "p" => ConstraintKind::Primary,
            "u" => ConstraintKind::Unique,
            "f" => ConstraintKind::Foreign,
            "c" => ConstraintKind::Check,
            "x" => ConstraintKind::Exclusion,
            _ => continue,
        };
        if let Some(t) = tables.get_mut(&get::<String>(&row, 0)?) {
            t.constraints.push(Constraint {
                name: get(&row, 1)?,
                kind,
                def: get(&row, 3)?,
                ref_table: get(&row, 4)?,
            });
        }
    }
    for row in rows(c, INDEXES, schema).await? {
        let (relation, name): (String, String) = (get(&row, 0)?, get(&row, 2)?);
        let Some(tail) = get::<Option<String>>(&row, 4)? else {
            notes.push(Note::new(NoteKind::IndexUnreadable).with("name", name));
            continue;
        };
        let index = Index {
            name,
            unique: get(&row, 3)?,
            tail,
        };
        if get::<String>(&row, 1)? == "m" {
            if let Some(v) = views.get_mut(&relation) {
                v.indexes.push(index);
            }
        } else if let Some(t) = tables.get_mut(&relation) {
            t.indexes.push(index);
        }
    }
    let mut sequences = Vec::new();
    for row in rows(c, SEQUENCES, schema).await? {
        let (owner, column): (Option<String>, Option<String>) = (get(&row, 8)?, get(&row, 9)?);
        sequences.push(Sequence {
            name: get(&row, 0)?,
            data_type: get(&row, 1)?,
            start: get(&row, 2)?,
            increment: get(&row, 3)?,
            min: get(&row, 4)?,
            max: get(&row, 5)?,
            cache: get(&row, 6)?,
            cycle: get(&row, 7)?,
            owned_by: owner
                .zip(column)
                .map(|(table, column)| OwnedBy { table, column }),
        });
    }
    for row in rows(c, VIEW_DEPS, schema).await? {
        let (view, dep): (String, String) = (get(&row, 0)?, get(&row, 1)?);
        let column: Option<String> = get(&row, 2)?;
        let is_table = tables.contains_key(&dep);
        if (is_table || views.contains_key(&dep))
            && let Some(v) = views.get_mut(&view)
        {
            if is_table {
                v.uses.push(ColumnUse {
                    table: dep.clone(),
                    column: column.unwrap_or_default(),
                });
            }
            v.deps.push(dep);
        }
    }
    for v in views.values_mut() {
        v.deps.sort();
        v.deps.dedup();
        v.uses
            .sort_by(|x, y| (&x.table, &x.column).cmp(&(&y.table, &y.column)));
        v.uses.dedup();
    }
    Ok(SchemaModel {
        database: database.to_string(),
        schema: schema.to_string(),
        tables: tables.into_values().collect(),
        views: dependency_order(views.into_values().collect()),
        sequences,
        notes,
    })
}

/// `views` (in name order) with each view after the views it reads.
fn dependency_order(views: Vec<View>) -> Vec<View> {
    fn visit(
        i: usize,
        views: &[View],
        at: &HashMap<&str, usize>,
        seen: &mut [bool],
        out: &mut Vec<usize>,
    ) {
        if std::mem::replace(&mut seen[i], true) {
            return;
        }
        for dep in &views[i].deps {
            if let Some(&j) = at.get(dep.as_str()) {
                visit(j, views, at, seen, out);
            }
        }
        out.push(i);
    }
    let at: HashMap<&str, usize> = views
        .iter()
        .enumerate()
        .map(|(i, v)| (v.name.as_str(), i))
        .collect();
    let mut seen = vec![false; views.len()];
    let mut order = Vec::with_capacity(views.len());
    for i in 0..views.len() {
        visit(i, &views, &at, &mut seen, &mut order);
    }
    let mut slots: Vec<Option<View>> = views.into_iter().map(Some).collect();
    order.into_iter().filter_map(|i| slots[i].take()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(name: &str, deps: &[&str]) -> View {
        View {
            name: name.into(),
            materialized: false,
            populated: true,
            definition: String::new(),
            options: Vec::new(),
            columns: Vec::new(),
            uses: Vec::new(),
            deps: deps.iter().map(ToString::to_string).collect(),
            indexes: Vec::new(),
        }
    }

    #[test]
    fn a_view_comes_after_the_views_it_reads() {
        let order = dependency_order(vec![
            view("a", &["c"]),
            view("b", &[]),
            view("c", &["b", "t"]),
        ]);
        let names: Vec<&str> = order.iter().map(|v| v.name.as_str()).collect();
        assert_eq!(names, ["b", "c", "a"]);
    }
}
