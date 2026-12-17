//! What a dump writes, read from the catalogs: the objects of the chosen schemas, each kind in
//! an order its `CREATE`s can run in. Tables and views come from `ddl.rs`; types, sequences and
//! functions are built here.
//!
//! shortcut: only enum, domain and composite types, sequences, functions, procedures, tables and
//! views are dumped. Range and base types, aggregates, operators, casts, rules, policies,
//! publications, owners and privileges are not.

use std::collections::{BTreeSet, HashMap};

use tokio_postgres::{Client, Row};

use crate::db::postgres::tools::ddl::literal;
use crate::db::postgres::{USER_SCHEMAS, get, pg_error, qualified, quote_ident};
use crate::error::{AppError, Result};

/// One object's `CREATE` and the `DROP … IF EXISTS` that removes it.
pub(super) struct Object {
    pub create: String,
    pub drop: String,
}

pub(super) struct Table {
    pub schema: String,
    pub name: String,
    /// Has a `GENERATED ALWAYS` identity column: its values need `OVERRIDING SYSTEM VALUE`.
    pub overriding: bool,
    /// Holds no rows of its own: a partitioned table's rows are in its partitions.
    pub partitioned: bool,
}

pub(super) struct View {
    pub schema: String,
    pub name: String,
    pub materialized: bool,
    /// A materialized view holds rows (`WITH NO DATA` leaves it unscannable until a refresh);
    /// a plain view always counts as populated.
    pub populated: bool,
}

pub(super) struct Catalog {
    pub schemas: Vec<String>,
    /// `CREATE EXTENSION IF NOT EXISTS …` of the extensions installed in those schemas.
    pub extensions: Vec<String>,
    pub types: Vec<Object>,
    /// The domain CHECKs that call a function, as `ALTER DOMAIN … ADD CONSTRAINT`: the domains
    /// come before the functions (a function may take one), so these go after them. Their drop
    /// goes before the functions'.
    pub domain_checks: Vec<Object>,
    /// The sequences no column owns; the others come with their table.
    pub sequences: Vec<Object>,
    /// Every sequence as `"schema"."name"`, for `setval` after the rows.
    pub all_sequences: Vec<String>,
    /// Functions and procedures by what they need created first: nothing (written before the
    /// tables), a table (after them), a view (after the views).
    pub functions: [Vec<Object>; 3],
    pub tables: Vec<Table>,
    /// `ALTER TABLE … DROP CONSTRAINT IF EXISTS` of the foreign keys, so tables drop in any order.
    pub foreign_key_drops: Vec<String>,
    pub views: Vec<View>,
}

/// `items` (each with a key) with every one after the ones it needs, `edges` being (key, needs).
/// Otherwise they keep their order. Keys outside `items` are ignored; a cycle is cut at its
/// first item.
pub(super) fn order<T>(items: Vec<(u32, T)>, edges: &[(u32, u32)]) -> Vec<T> {
    let at: HashMap<u32, usize> = items
        .iter()
        .enumerate()
        .map(|(i, (key, _))| (*key, i))
        .collect();
    let mut unmet = vec![0usize; items.len()];
    let mut needed_by = vec![Vec::new(); items.len()];
    for (key, needs) in edges {
        if let (Some(&i), Some(&n)) = (at.get(key), at.get(needs))
            && i != n
        {
            unmet[i] += 1;
            needed_by[n].push(i);
        }
    }
    let mut ready: BTreeSet<usize> = (0..items.len()).filter(|&i| unmet[i] == 0).collect();
    let mut placed = vec![false; items.len()];
    let mut sequence = Vec::with_capacity(items.len());
    while sequence.len() < items.len() {
        let next = ready
            .pop_first()
            .or_else(|| placed.iter().position(|done| !done))
            .unwrap_or_default();
        placed[next] = true;
        sequence.push(next);
        for &user in &needed_by[next] {
            unmet[user] -= 1;
            if unmet[user] == 0 && !placed[user] {
                ready.insert(user);
            }
        }
    }
    let mut items: Vec<Option<T>> = items.into_iter().map(|(_, item)| Some(item)).collect();
    sequence
        .into_iter()
        .filter_map(|i| items[i].take())
        .collect()
}

/// Not a member of an extension: `CREATE EXTENSION` makes those.
fn own(class: &str, alias: &str) -> String {
    format!(
        "NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.classid = '{class}'::regclass \
         AND d.objid = {alias}.oid AND d.deptype = 'e')"
    )
}

fn pairs(rows: &[Row]) -> Result<Vec<(u32, u32)>> {
    rows.iter()
        .map(|row| Ok((get(row, 0)?, get(row, 1)?)))
        .collect()
}

pub(super) async fn read(c: &Client, wanted: Option<&[String]>) -> Result<Catalog> {
    let schemas = resolve(c, wanted).await?;
    let (sequences, all_sequences) = sequences(c, &schemas).await?;
    let (tables, foreign_key_drops) = tables(c, &schemas).await?;
    let (types, domain_checks) = types(c, &schemas).await?;
    Ok(Catalog {
        extensions: extensions(c, &schemas).await?,
        types,
        domain_checks,
        sequences,
        all_sequences,
        functions: functions(c, &schemas).await?,
        tables,
        foreign_key_drops,
        views: views(c, &schemas).await?,
        schemas,
    })
}

/// The chosen schemas that exist, `public` first; all the user's schemas when none are chosen.
async fn resolve(c: &Client, wanted: Option<&[String]>) -> Result<Vec<String>> {
    let rows = c
        .query(
            &format!(
                "SELECT n.nspname FROM pg_namespace n WHERE {USER_SCHEMAS} \
                 ORDER BY n.nspname <> 'public', n.nspname"
            ),
            &[],
        )
        .await
        .map_err(pg_error)?;
    let all = rows
        .iter()
        .map(|row| get::<String>(row, 0))
        .collect::<Result<Vec<_>>>()?;
    let Some(wanted) = wanted else {
        return Ok(all);
    };
    if let Some(missing) = wanted.iter().find(|name| !all.contains(name)) {
        return Err(AppError::NotFound(format!(
            "Schema {missing} does not exist; choose the schemas again"
        )));
    }
    Ok(all.into_iter().filter(|s| wanted.contains(s)).collect())
}

async fn extensions(c: &Client, schemas: &[String]) -> Result<Vec<String>> {
    let rows = c
        .query(
            "SELECT e.extname, n.nspname FROM pg_extension e \
             JOIN pg_namespace n ON n.oid = e.extnamespace \
             WHERE e.extname <> 'plpgsql' AND n.nspname = ANY($1) ORDER BY e.extname",
            &[&schemas],
        )
        .await
        .map_err(pg_error)?;
    rows.iter()
        .map(|row| {
            let (name, schema): (String, String) = (get(row, 0)?, get(row, 1)?);
            Ok(format!(
                "CREATE EXTENSION IF NOT EXISTS {} WITH SCHEMA {}",
                quote_ident(&name),
                quote_ident(&schema)
            ))
        })
        .collect()
}

/// Enum, domain and composite types, each after the types it is made of, and the domain CHECKs
/// that wait for the functions.
async fn types(c: &Client, schemas: &[String]) -> Result<(Vec<Object>, Vec<Object>)> {
    let rows = c
        .query(
            &format!(
                "SELECT t.oid, n.nspname, t.typname, t.typtype::text \
                 FROM pg_type t JOIN pg_namespace n ON n.oid = t.typnamespace \
                 LEFT JOIN pg_class r ON r.oid = t.typrelid \
                 WHERE n.nspname = ANY($1) AND {} \
                   AND (t.typtype IN ('e', 'd') OR (t.typtype = 'c' AND r.relkind = 'c')) \
                 ORDER BY n.nspname, t.typname",
                own("pg_type", "t")
            ),
            &[&schemas],
        )
        .await
        .map_err(pg_error)?;
    let mut found = Vec::with_capacity(rows.len());
    let mut late_checks = Vec::new();
    for row in &rows {
        let oid: u32 = get(row, 0)?;
        let (schema, name, kind): (String, String, String) =
            (get(row, 1)?, get(row, 2)?, get(row, 3)?);
        let target = qualified(&schema, &name);
        let (create, class) = match kind.as_str() {
            "e" => (enum_type(c, oid, &target).await?, "TYPE"),
            "d" => (domain(c, oid, &target, &mut late_checks).await?, "DOMAIN"),
            _ => (composite(c, oid, &target).await?, "TYPE"),
        };
        found.push((
            oid,
            Object {
                create,
                drop: format!("DROP {class} IF EXISTS {target}"),
            },
        ));
    }
    let oids: Vec<u32> = found.iter().map(|(oid, _)| *oid).collect();
    let edges = c
        .query(
            "SELECT t.oid, CASE WHEN b.typcategory = 'A' THEN b.typelem ELSE b.oid END \
             FROM pg_type t JOIN pg_type b ON b.oid = t.typbasetype WHERE t.oid = ANY($1) \
             UNION ALL \
             SELECT t.oid, CASE WHEN b.typcategory = 'A' THEN b.typelem ELSE b.oid END \
             FROM pg_type t \
             JOIN pg_attribute a ON a.attrelid = t.typrelid AND a.attnum > 0 AND NOT a.attisdropped \
             JOIN pg_type b ON b.oid = a.atttypid \
             WHERE t.typtype = 'c' AND t.oid = ANY($1)",
            &[&oids],
        )
        .await
        .map_err(pg_error)?;
    Ok((order(found, &pairs(&edges)?), late_checks))
}

async fn enum_type(c: &Client, oid: u32, target: &str) -> Result<String> {
    let labels = c
        .query(
            "SELECT enumlabel FROM pg_enum WHERE enumtypid = $1 ORDER BY enumsortorder",
            &[&oid],
        )
        .await
        .map_err(pg_error)?;
    let labels = labels
        .iter()
        .map(|row| Ok(literal(&get::<String>(row, 0)?)))
        .collect::<Result<Vec<_>>>()?;
    Ok(format!(
        "CREATE TYPE {target} AS ENUM ({})",
        labels.join(", ")
    ))
}

/// `CREATE DOMAIN`, with the CHECKs that call a function pushed to `late_checks` instead.
async fn domain(
    c: &Client,
    oid: u32,
    target: &str,
    late_checks: &mut Vec<Object>,
) -> Result<String> {
    let row = c
        .query_one(
            "SELECT format_type(t.typbasetype, t.typtypmod), pg_get_expr(t.typdefaultbin, 0), \
             t.typnotnull FROM pg_type t WHERE t.oid = $1",
            &[&oid],
        )
        .await
        .map_err(pg_error)?;
    let mut out = format!("CREATE DOMAIN {target} AS {}", get::<String>(&row, 0)?);
    if let Some(default) = get::<Option<String>>(&row, 1)? {
        out.push_str(&format!(" DEFAULT {default}"));
    }
    if get::<bool>(&row, 2)? {
        out.push_str(" NOT NULL");
    }
    let checks = c
        .query(
            "SELECT k.conname, pg_get_constraintdef(k.oid), \
                    EXISTS (SELECT 1 FROM pg_depend d \
                            WHERE d.classid = 'pg_constraint'::regclass AND d.objid = k.oid \
                              AND d.refclassid = 'pg_proc'::regclass) \
             FROM pg_constraint k WHERE k.contypid = $1 AND k.contype = 'c' ORDER BY k.conname",
            &[&oid],
        )
        .await
        .map_err(pg_error)?;
    for check in &checks {
        let name = quote_ident(&get::<String>(check, 0)?);
        let constraint = format!("CONSTRAINT {name} {}", get::<String>(check, 1)?);
        // Built-in functions are pinned and leave no `pg_depend` row, so this is a user's (or an
        // extension's) function, which may not exist yet.
        if get::<bool>(check, 2)? {
            late_checks.push(Object {
                create: format!("ALTER DOMAIN {target} ADD {constraint}"),
                // `ALTER DOMAIN` has no `IF EXISTS`, and a file restored into an empty database
                // has no domain yet.
                drop: format!(
                    "DO $dbique$BEGIN IF pg_catalog.to_regtype({}) IS NOT NULL THEN \
                     ALTER DOMAIN {target} DROP CONSTRAINT IF EXISTS {name}; END IF; END$dbique$",
                    literal(target)
                ),
            });
        } else {
            out.push(' ');
            out.push_str(&constraint);
        }
    }
    Ok(out)
}

async fn composite(c: &Client, oid: u32, target: &str) -> Result<String> {
    let attributes = c
        .query(
            "SELECT a.attname, format_type(a.atttypid, a.atttypmod) FROM pg_attribute a \
             JOIN pg_type t ON t.typrelid = a.attrelid \
             WHERE t.oid = $1 AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum",
            &[&oid],
        )
        .await
        .map_err(pg_error)?;
    let attributes = attributes
        .iter()
        .map(|a| {
            Ok(format!(
                "{} {}",
                quote_ident(&get::<String>(a, 0)?),
                get::<String>(a, 1)?
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(format!(
        "CREATE TYPE {target} AS ({})",
        attributes.join(", ")
    ))
}

/// The sequences no column owns (as objects), and every sequence's name. An owned one (a
/// `serial` column's, an identity column's) is created with its table.
async fn sequences(c: &Client, schemas: &[String]) -> Result<(Vec<Object>, Vec<String>)> {
    let rows = c
        .query(
            &format!(
                "SELECT n.nspname, c.relname, format_type(s.seqtypid, NULL), s.seqstart, \
                        s.seqincrement, s.seqmax, s.seqmin, s.seqcache, s.seqcycle, \
                        EXISTS (SELECT 1 FROM pg_depend d \
                                WHERE d.classid = 'pg_class'::regclass AND d.objid = c.oid \
                                  AND d.refclassid = 'pg_class'::regclass \
                                  AND d.deptype IN ('a', 'i')) \
                 FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                 JOIN pg_sequence s ON s.seqrelid = c.oid \
                 WHERE c.relkind = 'S' AND n.nspname = ANY($1) AND {} \
                 ORDER BY n.nspname, c.relname",
                own("pg_class", "c")
            ),
            &[&schemas],
        )
        .await
        .map_err(pg_error)?;
    let (mut standalone, mut all) = (Vec::new(), Vec::new());
    for row in &rows {
        let (schema, name, ty): (String, String, String) =
            (get(row, 0)?, get(row, 1)?, get(row, 2)?);
        let target = qualified(&schema, &name);
        all.push(target.clone());
        if get::<bool>(row, 9)? {
            continue;
        }
        let cycle = if get::<bool>(row, 8)? { " CYCLE" } else { "" };
        standalone.push(Object {
            create: format!(
                "CREATE SEQUENCE {target} AS {ty} START WITH {} INCREMENT BY {} MINVALUE {} \
                 MAXVALUE {} CACHE {}{cycle}",
                get::<i64>(row, 3)?,
                get::<i64>(row, 4)?,
                get::<i64>(row, 6)?,
                get::<i64>(row, 5)?,
                get::<i64>(row, 7)?,
            ),
            drop: format!("DROP SEQUENCE IF EXISTS {target}"),
        });
    }
    Ok((standalone, all))
}

/// Functions and procedures in three lists by what their signature and body need created first:
/// nothing, a table, a view. A table's default or CHECK may call the first kind, so those go
/// before the tables; the others name a table's row type and go after it.
async fn functions(c: &Client, schemas: &[String]) -> Result<[Vec<Object>; 3]> {
    let rows = c
        .query(
            &format!(
                "SELECT n.nspname, p.proname, p.prokind::text, pg_get_functiondef(p.oid), \
                        pg_get_function_identity_arguments(p.oid), \
                        COALESCE((SELECT max(CASE r.relkind WHEN 'v' THEN 2 WHEN 'm' THEN 2 \
                                                            WHEN 'c' THEN 0 ELSE 1 END) \
                                  FROM pg_depend d \
                                  LEFT JOIN pg_type t ON d.refclassid = 'pg_type'::regclass \
                                                     AND t.oid = d.refobjid \
                                  LEFT JOIN pg_type e ON t.typcategory = 'A' AND e.oid = t.typelem \
                                  JOIN pg_class r ON r.oid = CASE \
                                      WHEN d.refclassid = 'pg_class'::regclass THEN d.refobjid \
                                      ELSE COALESCE(e.typrelid, t.typrelid) END \
                                  WHERE d.classid = 'pg_proc'::regclass AND d.objid = p.oid), 0) \
                 FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
                 WHERE n.nspname = ANY($1) AND p.prokind IN ('f', 'p') AND {} \
                 ORDER BY n.nspname, p.proname, 5",
                own("pg_proc", "p")
            ),
            &[&schemas],
        )
        .await
        .map_err(pg_error)?;
    let mut lists: [Vec<Object>; 3] = Default::default();
    for row in &rows {
        let (schema, name, kind): (String, String, String) =
            (get(row, 0)?, get(row, 1)?, get(row, 2)?);
        let class = if kind == "p" { "PROCEDURE" } else { "FUNCTION" };
        let rank = usize::try_from(get::<i32>(row, 5)?).unwrap_or(0).min(2);
        lists[rank].push(Object {
            create: get::<String>(row, 3)?.trim_end().to_string(),
            drop: format!(
                "DROP {class} IF EXISTS {}({})",
                qualified(&schema, &name),
                get::<String>(row, 4)?
            ),
        });
    }
    Ok(lists)
}

/// Tables (partitions too), parents and referenced tables first, and the foreign keys' drops.
async fn tables(c: &Client, schemas: &[String]) -> Result<(Vec<Table>, Vec<String>)> {
    let rows = c
        .query(
            &format!(
                "SELECT c.oid, n.nspname, c.relname, c.relkind = 'p', \
                        EXISTS (SELECT 1 FROM pg_attribute a WHERE a.attrelid = c.oid \
                                AND a.attnum > 0 AND NOT a.attisdropped AND a.attidentity = 'a') \
                 FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE c.relkind IN ('r', 'p') AND n.nspname = ANY($1) AND {} \
                 ORDER BY n.nspname, c.relname",
                own("pg_class", "c")
            ),
            &[&schemas],
        )
        .await
        .map_err(pg_error)?;
    let mut found = Vec::with_capacity(rows.len());
    for row in &rows {
        found.push((
            get::<u32>(row, 0)?,
            Table {
                schema: get(row, 1)?,
                name: get(row, 2)?,
                partitioned: get(row, 3)?,
                overriding: get(row, 4)?,
            },
        ));
    }
    let oids: Vec<u32> = found.iter().map(|(oid, _)| *oid).collect();
    let edges = c
        .query(
            "SELECT inhrelid, inhparent FROM pg_inherits WHERE inhrelid = ANY($1) \
             UNION ALL \
             SELECT conrelid, confrelid FROM pg_constraint \
             WHERE contype = 'f' AND conrelid = ANY($1)",
            &[&oids],
        )
        .await
        .map_err(pg_error)?;
    let keys = c
        .query(
            "SELECT n.nspname, c.relname, k.conname FROM pg_constraint k \
             JOIN pg_class c ON c.oid = k.conrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE k.contype = 'f' AND k.conparentid = 0 AND k.conrelid = ANY($1) \
             ORDER BY 1, 2, 3",
            &[&oids],
        )
        .await
        .map_err(pg_error)?;
    let drops = keys
        .iter()
        .map(|row| {
            Ok(format!(
                "ALTER TABLE IF EXISTS ONLY {} DROP CONSTRAINT IF EXISTS {}",
                qualified(&get::<String>(row, 0)?, &get::<String>(row, 1)?),
                quote_ident(&get::<String>(row, 2)?)
            ))
        })
        .collect::<Result<_>>()?;
    Ok((order(found, &pairs(&edges)?), drops))
}

/// `CREATE TRIGGER` of the triggers on a view: the INSTEAD OF ones that make it writable, and
/// statement triggers. `ALTER TABLE … DISABLE TRIGGER` does not take a view, so none is off.
pub(super) async fn view_triggers(c: &Client, schema: &str, name: &str) -> Result<Vec<String>> {
    let rows = c
        .query(
            "SELECT pg_get_triggerdef(t.oid) FROM pg_trigger t \
             JOIN pg_class c ON c.oid = t.tgrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relname = $2 AND NOT t.tgisinternal AND t.tgparentid = 0 \
             ORDER BY t.tgname",
            &[&schema, &name],
        )
        .await
        .map_err(pg_error)?;
    rows.iter().map(|row| get(row, 0)).collect()
}

/// Views and materialized views, each after the views it selects from.
async fn views(c: &Client, schemas: &[String]) -> Result<Vec<View>> {
    let rows = c
        .query(
            &format!(
                "SELECT c.oid, n.nspname, c.relname, c.relkind = 'm', c.relispopulated \
                 FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE c.relkind IN ('v', 'm') AND n.nspname = ANY($1) AND {} \
                 ORDER BY n.nspname, c.relname",
                own("pg_class", "c")
            ),
            &[&schemas],
        )
        .await
        .map_err(pg_error)?;
    let mut found = Vec::with_capacity(rows.len());
    for row in &rows {
        found.push((
            get::<u32>(row, 0)?,
            View {
                schema: get(row, 1)?,
                name: get(row, 2)?,
                materialized: get(row, 3)?,
                populated: get(row, 4)?,
            },
        ));
    }
    let oids: Vec<u32> = found.iter().map(|(oid, _)| *oid).collect();
    let edges = c
        .query(
            "SELECT r.ev_class, d.refobjid FROM pg_rewrite r \
             JOIN pg_depend d ON d.classid = 'pg_rewrite'::regclass AND d.objid = r.oid \
                             AND d.refclassid = 'pg_class'::regclass AND d.refobjid <> r.ev_class \
             WHERE r.ev_class = ANY($1)",
            &[&oids],
        )
        .await
        .map_err(pg_error)?;
    Ok(order(found, &pairs(&edges)?))
}

#[cfg(test)]
mod tests {
    use super::order;

    fn sorted(items: &[(u32, &'static str)], edges: &[(u32, u32)]) -> Vec<&'static str> {
        order(items.to_vec(), edges)
    }

    #[test]
    fn a_dependent_comes_after_what_it_needs_and_the_rest_keeps_its_order() {
        let items = [(1, "a"), (2, "b"), (3, "c"), (4, "d")];
        // a needs c; b needs a.
        assert_eq!(sorted(&items, &[(1, 3), (2, 1)]), ["c", "a", "b", "d"]);
        assert_eq!(sorted(&items, &[]), ["a", "b", "c", "d"]);
    }

    #[test]
    fn keys_outside_the_items_and_self_references_are_ignored() {
        let items = [(1, "a"), (2, "b")];
        assert_eq!(sorted(&items, &[(1, 99), (7, 2), (2, 2)]), ["a", "b"]);
    }

    #[test]
    fn a_cycle_is_cut_and_nothing_is_lost() {
        let items = [(1, "a"), (2, "b"), (3, "c")];
        let got = sorted(&items, &[(1, 2), (2, 1), (3, 1)]);
        assert_eq!(got.len(), 3);
        assert_eq!(got[0], "a");
        assert!(got.contains(&"b") && got.contains(&"c"));
    }
}
