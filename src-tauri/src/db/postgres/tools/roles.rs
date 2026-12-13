//! PostgreSQL: roles, what a role may do, and extensions. `statement` writes CREATE ROLE once: the
//! review dialog shows it with the password masked, `create` runs it with the real one. The
//! plain password never leaves the app: like psql's `\password`, the statement carries its
//! SCRAM-SHA-256 verifier, so the server (and its log) never sees the password itself.

use postgres_protocol::password::scram_sha_256;
use serde::{Deserialize, Serialize};
use tokio_postgres::error::SqlState;

use crate::db::postgres::{
    Db, RELATIONS, SCHEMA_ORDER, USER_SCHEMAS, error_text, get, pg_error, quote_ident,
};
use crate::db::{Capped, ROW_LIMIT};
use crate::error::{AppError, Result};

/// What the review shows (and an error never reveals) in place of the password.
const MASK: &str = "'***'";
/// What a role can hold on a column.
const COLUMN_PRIVILEGES: &[&str] = &["SELECT", "INSERT", "UPDATE", "REFERENCES"];
/// What a role can hold on a table or view; `MAINTAIN` is left out, older servers reject it.
const TABLE_PRIVILEGES: &[&str] = &[
    "SELECT",
    "INSERT",
    "UPDATE",
    "DELETE",
    "TRUNCATE",
    "REFERENCES",
    "TRIGGER",
];

// --- Roles ---

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Role {
    pub name: String,
    pub can_login: bool,
    pub superuser: bool,
    pub create_db: bool,
    pub create_role: bool,
    pub replication: bool,
    /// -1: no limit.
    pub connection_limit: i32,
    /// The server's text, e.g. `2030-01-01 00:00:00+00`; absent: never.
    pub valid_until: Option<String>,
    pub member_of: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct Roles {
    pub items: Vec<Role>,
    pub truncated: bool,
}

/// Every role of the server, the user's before the `pg_…` ones the server ships. `pg_roles`
/// hides password hashes, so any login may read it.
pub async fn roles(db: &Db) -> Result<Roles> {
    let sql = format!(
        "SELECT r.rolname::text, r.rolcanlogin, r.rolsuper, r.rolcreatedb, r.rolcreaterole, \
                r.rolreplication, r.rolconnlimit, r.rolvaliduntil::text, \
                ARRAY(SELECT g.rolname::text FROM pg_auth_members m \
                      JOIN pg_roles g ON g.oid = m.roleid WHERE m.member = r.oid ORDER BY 1) \
         FROM pg_roles r ORDER BY left(r.rolname, 3) = 'pg_', r.rolname LIMIT {}",
        ROW_LIMIT + 1
    );
    let rows = db
        .with(None, async |c| {
            c.query(sql.as_str(), &[]).await.map_err(pg_error)
        })
        .await?;
    let items = rows
        .iter()
        .map(|r| {
            Ok(Role {
                name: get(r, 0)?,
                can_login: get(r, 1)?,
                superuser: get(r, 2)?,
                create_db: get(r, 3)?,
                create_role: get(r, 4)?,
                replication: get(r, 5)?,
                connection_limit: get(r, 6)?,
                valid_until: get(r, 7)?,
                member_of: get(r, 8)?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let Capped { items, truncated } = Capped::new(items, ROW_LIMIT);
    Ok(Roles { items, truncated })
}

// --- What a role may do ---

#[derive(Debug, Serialize)]
pub struct DatabasePrivileges {
    pub name: String,
    pub connect: bool,
    pub create: bool,
    pub temp: bool,
}

#[derive(Debug, Serialize)]
pub struct SchemaPrivileges {
    pub name: String,
    pub usage: bool,
    pub create: bool,
}

#[derive(Debug, Serialize)]
pub struct TablePrivileges {
    pub schema: String,
    pub name: String,
    /// `table`, `view`, `matview` or `foreign`.
    pub kind: &'static str,
    pub privileges: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct RolePrivileges {
    /// The database the schemas and tables are read from.
    pub database: String,
    pub databases: Vec<DatabasePrivileges>,
    pub schemas: Vec<SchemaPrivileges>,
    /// Only tables and views the role holds a privilege on.
    pub tables: Vec<TablePrivileges>,
    /// A list was cut at the row limit.
    pub truncated: bool,
}

/// What `role` may do, the way the server decides it: its own grants, those of the roles it is
/// a member of (it inherits) and `PUBLIC`'s; a superuser may do everything. Databases are the
/// server's, schemas and tables those of `database` (`None`: the connection's own).
pub async fn privileges(db: &Db, role: &str, database: Option<&str>) -> Result<RolePrivileges> {
    let limit = ROW_LIMIT + 1;
    let databases = format!(
        "SELECT d.datname::text, has_database_privilege($1::name, d.oid, 'CONNECT'), \
                has_database_privilege($1::name, d.oid, 'CREATE'), \
                has_database_privilege($1::name, d.oid, 'TEMPORARY') \
         FROM pg_database d WHERE NOT d.datistemplate ORDER BY d.datname LIMIT {limit}"
    );
    let schemas = format!(
        "SELECT n.nspname::text, has_schema_privilege($1::name, n.oid, 'USAGE'), \
                has_schema_privilege($1::name, n.oid, 'CREATE') \
         FROM pg_namespace n WHERE {USER_SCHEMAS} ORDER BY n.nspname <> 'public', n.nspname \
         LIMIT {limit}"
    );
    // A column grant shows as `SELECT (id, name)`, only for columns the table-level privilege
    // does not already cover. `attacl` is where column grants live, so other columns are not
    // asked.
    let held = TABLE_PRIVILEGES
        .iter()
        .map(|p| format!("CASE WHEN has_table_privilege($1::name, c.oid, '{p}') THEN '{p}' END"))
        .chain(COLUMN_PRIVILEGES.iter().map(|p| {
            format!(
                "(SELECT '{p} (' || string_agg(quote_ident(a.attname), ', ' ORDER BY a.attnum) \
                        || ')' \
                  FROM pg_attribute a \
                  WHERE a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped \
                    AND a.attacl IS NOT NULL \
                    AND NOT has_table_privilege($1::name, c.oid, '{p}') \
                    AND has_column_privilege($1::name, c.oid, a.attnum, '{p}'))"
            )
        }))
        .collect::<Vec<_>>()
        .join(", ");
    let tables = format!(
        "SELECT n.nspname::text, c.relname::text, c.relkind::text, p.held \
         FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
         CROSS JOIN LATERAL (SELECT array_remove(ARRAY[{held}]::text[], NULL) AS held) p \
         WHERE {RELATIONS} AND {USER_SCHEMAS} AND cardinality(p.held) > 0 \
         ORDER BY {SCHEMA_ORDER} LIMIT {limit}"
    );
    let (name, databases, schemas, tables) = db
        .with(database, async |c| {
            Ok((
                db.database(database).to_owned(),
                c.query(databases.as_str(), &[&role])
                    .await
                    .map_err(pg_error)?,
                c.query(schemas.as_str(), &[&role])
                    .await
                    .map_err(pg_error)?,
                c.query(tables.as_str(), &[&role]).await.map_err(pg_error)?,
            ))
        })
        .await?;
    let databases = databases
        .iter()
        .map(|r| {
            Ok(DatabasePrivileges {
                name: get(r, 0)?,
                connect: get(r, 1)?,
                create: get(r, 2)?,
                temp: get(r, 3)?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let schemas = schemas
        .iter()
        .map(|r| {
            Ok(SchemaPrivileges {
                name: get(r, 0)?,
                usage: get(r, 1)?,
                create: get(r, 2)?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let tables = tables
        .iter()
        .map(|r| {
            let relkind: String = get(r, 2)?;
            Ok(TablePrivileges {
                schema: get(r, 0)?,
                name: get(r, 1)?,
                kind: match relkind.as_str() {
                    "v" => "view",
                    "m" => "matview",
                    "f" => "foreign",
                    _ => "table",
                },
                privileges: get(r, 3)?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let (databases, cut_databases) = cap(databases);
    let (schemas, cut_schemas) = cap(schemas);
    let (tables, cut_tables) = cap(tables);
    Ok(RolePrivileges {
        database: name,
        databases,
        schemas,
        tables,
        truncated: cut_databases || cut_schemas || cut_tables,
    })
}

fn cap<T>(items: Vec<T>) -> (Vec<T>, bool) {
    let Capped { items, truncated } = Capped::new(items, ROW_LIMIT);
    (items, truncated)
}

// --- New role ---

// No Debug: the password must not reach a log by accident.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewRole {
    pub name: String,
    #[serde(default)]
    pub login: bool,
    /// Empty creates a role without a password.
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub superuser: bool,
    #[serde(default)]
    pub create_db: bool,
    #[serde(default)]
    pub create_role: bool,
    #[serde(default)]
    pub replication: bool,
    /// Absent: no limit.
    #[serde(default)]
    pub connection_limit: Option<i32>,
    /// A date or timestamp the server reads; empty: never.
    #[serde(default)]
    pub valid_until: String,
    /// Roles the new one becomes a member of.
    #[serde(default)]
    pub member_of: Vec<String>,
}

fn name_of(name: &str, what: &str) -> Result<String> {
    if name.trim().is_empty() {
        return Err(AppError::invalid(format!("{what} is required")));
    }
    if name.contains('\0') {
        return Err(AppError::invalid(format!(
            "{what} cannot contain a NUL character"
        )));
    }
    Ok(quote_ident(name))
}

/// `CREATE ROLE …` without the `;`: one statement, so the role and its memberships come
/// together or not at all. With `mask` the password is `'***'`.
pub fn statement(spec: &NewRole, mask: bool) -> Result<String> {
    let mut sql = format!("CREATE ROLE {}", name_of(&spec.name, "Role name")?);
    for (on, word) in [
        (spec.login, "LOGIN"),
        (spec.superuser, "SUPERUSER"),
        (spec.create_db, "CREATEDB"),
        (spec.create_role, "CREATEROLE"),
        (spec.replication, "REPLICATION"),
    ] {
        if on {
            sql.push(' ');
            sql.push_str(word);
        }
    }
    if !spec.password.is_empty() {
        // The verifier is base64, `$`, `:` and digits: it needs no quoting.
        let secret = if mask {
            MASK.into()
        } else {
            format!("'{}'", scram_sha_256(spec.password.as_bytes()))
        };
        sql.push_str(&format!(" PASSWORD {secret}"));
    }
    match spec.connection_limit {
        None | Some(-1) => {}
        Some(n) if n >= 0 => sql.push_str(&format!(" CONNECTION LIMIT {n}")),
        Some(_) => return Err(AppError::invalid("The connection limit cannot be negative")),
    }
    let until = spec.valid_until.trim();
    if until.contains(['\'', '\\']) {
        return Err(AppError::invalid("Valid until is not a date"));
    }
    if !until.is_empty() {
        sql.push_str(&format!(" VALID UNTIL '{until}'"));
    }
    if !spec.member_of.is_empty() {
        let roles = spec
            .member_of
            .iter()
            .map(|r| name_of(r, "Member of"))
            .collect::<Result<Vec<_>>>()?;
        sql.push_str(&format!(" IN ROLE {}", roles.join(", ")));
    }
    Ok(sql)
}

/// The statement as the review dialog shows it: password masked, with the `;`.
pub fn preview(spec: &NewRole) -> Result<String> {
    Ok(format!("{};", statement(spec, true)?))
}

/// A failed CREATE ROLE: a parse error quotes a piece of the statement (the password's
/// verifier among it), so it is not quoted at all.
fn create_error(message: &str, code: Option<&SqlState>) -> AppError {
    if code == Some(&SqlState::SYNTAX_ERROR) {
        return AppError::query("The server could not parse the CREATE ROLE statement");
    }
    AppError::query(message)
}

pub async fn create(db: &Db, spec: &NewRole) -> Result<()> {
    let sql = statement(spec, false)?;
    db.with(None, async |c| {
        // No `query_error`: it would print the statement.
        c.batch_execute(&sql)
            .await
            .map_err(|e| create_error(&error_text(&e, None), e.code()))
    })
    .await
}

pub async fn drop_role(db: &Db, name: &str) -> Result<()> {
    let sql = format!("DROP ROLE {}", name_of(name, "Role name")?);
    db.with(None, async |c| {
        c.batch_execute(&sql).await.map_err(pg_error)
    })
    .await
}

// --- Extensions ---

#[derive(Debug, Serialize)]
pub struct Extension {
    pub name: String,
    pub version: String,
    pub schema: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AvailableExtension {
    pub name: String,
    pub default_version: Option<String>,
    pub comment: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Extensions {
    pub installed: Vec<Extension>,
    /// Not installed in this database yet.
    pub available: Vec<AvailableExtension>,
    pub truncated: bool,
}

pub async fn extensions(db: &Db, database: &str) -> Result<Extensions> {
    let limit = ROW_LIMIT + 1;
    let installed = format!(
        "SELECT e.extname::text, e.extversion, n.nspname::text FROM pg_extension e \
         JOIN pg_namespace n ON n.oid = e.extnamespace ORDER BY e.extname LIMIT {limit}"
    );
    let available = format!(
        "SELECT name::text, default_version, comment FROM pg_available_extensions \
         WHERE installed_version IS NULL ORDER BY name LIMIT {limit}"
    );
    let (installed, available) = db
        .with(Some(database), async |c| {
            Ok((
                c.query(installed.as_str(), &[]).await.map_err(pg_error)?,
                c.query(available.as_str(), &[]).await.map_err(pg_error)?,
            ))
        })
        .await?;
    let installed = installed
        .iter()
        .map(|r| {
            Ok(Extension {
                name: get(r, 0)?,
                version: get(r, 1)?,
                schema: get(r, 2)?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let available = available
        .iter()
        .map(|r| {
            Ok(AvailableExtension {
                name: get(r, 0)?,
                default_version: get(r, 1)?,
                comment: get(r, 2)?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let (installed, cut_installed) = cap(installed);
    let (available, cut_available) = cap(available);
    Ok(Extensions {
        installed,
        available,
        truncated: cut_installed || cut_available,
    })
}

/// `CREATE EXTENSION`, into `schema` when given (blank: the extension's own default).
pub async fn create_extension(
    db: &Db,
    database: &str,
    name: &str,
    schema: Option<&str>,
) -> Result<()> {
    let mut sql = format!("CREATE EXTENSION {}", name_of(name, "Extension")?);
    if let Some(schema) = schema.filter(|s| !s.trim().is_empty()) {
        sql.push_str(&format!(" SCHEMA {}", name_of(schema, "Schema")?));
    }
    db.with(Some(database), async |c| {
        c.batch_execute(&sql).await.map_err(pg_error)
    })
    .await
}

/// `DROP EXTENSION` without `CASCADE`: objects that depend on it stop the drop, with the
/// server's list of them.
pub async fn drop_extension(db: &Db, database: &str, name: &str) -> Result<()> {
    let sql = format!("DROP EXTENSION {}", name_of(name, "Extension")?);
    db.with(Some(database), async |c| {
        c.batch_execute(&sql).await.map_err(pg_error)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(name: &str) -> NewRole {
        NewRole {
            name: name.into(),
            login: true,
            password: "s3cret".into(),
            superuser: false,
            create_db: false,
            create_role: false,
            replication: false,
            connection_limit: None,
            valid_until: String::new(),
            member_of: Vec::new(),
        }
    }

    #[test]
    fn preview_masks_the_password_and_run_does_not() {
        let mut s = spec("app");
        s.password = "a'b\\c".into();
        assert_eq!(
            preview(&s).unwrap(),
            "CREATE ROLE \"app\" LOGIN PASSWORD '***';"
        );
        // The server gets a SCRAM verifier, never the password: quote-free and salted.
        let run = |s: &NewRole| statement(s, false).unwrap();
        let sent = run(&s);
        assert!(
            sent.starts_with("CREATE ROLE \"app\" LOGIN PASSWORD 'SCRAM-SHA-256$4096:")
                && sent.ends_with('\''),
            "{sent}"
        );
        assert!(!sent.contains("a'b") && !sent.contains("\\c"), "{sent}");
        assert_eq!(sent.matches('\'').count(), 2);
        assert_ne!(sent, run(&s), "each verifier has its own salt");
        // No password: no PASSWORD clause, and nothing to mask.
        s.password.clear();
        assert_eq!(preview(&s).unwrap(), "CREATE ROLE \"app\" LOGIN;");
    }

    #[test]
    fn attributes_limit_expiry_and_membership_render_quoted() {
        let mut s = spec("we\"ird");
        s.login = false;
        s.password.clear();
        s.superuser = true;
        s.create_db = true;
        s.create_role = true;
        s.replication = true;
        s.connection_limit = Some(5);
        s.valid_until = " 2030-01-31 ".into();
        s.member_of = vec!["readers".into(), "Sales Team".into()];
        assert_eq!(
            statement(&s, false).unwrap(),
            "CREATE ROLE \"we\"\"ird\" SUPERUSER CREATEDB CREATEROLE REPLICATION \
             CONNECTION LIMIT 5 VALID UNTIL '2030-01-31' IN ROLE \"readers\", \"Sales Team\""
        );
        // -1 is the server's "no limit": nothing to say.
        s.connection_limit = Some(-1);
        assert!(!statement(&s, false).unwrap().contains("CONNECTION LIMIT"));
    }

    #[test]
    fn bad_input_is_rejected_before_any_sql() {
        let err = |s: NewRole| statement(&s, true).unwrap_err().to_string();
        assert!(err(spec(" ")).contains("Role name is required"));
        assert!(err(spec("a\0b")).contains("NUL"));
        let mut s = spec("a");
        s.valid_until = "2030-01-01'; DROP ROLE y; --".into();
        assert!(err(s).contains("not a date"));
        let mut s = spec("a");
        s.connection_limit = Some(-2);
        assert!(err(s).contains("negative"));
        let mut s = spec("a");
        s.member_of = vec!["".into()];
        assert!(err(s).contains("Member of is required"));
        // A hostile name is only ever an identifier.
        assert_eq!(
            statement(&spec("x\"; DROP ROLE y; --"), true).unwrap(),
            "CREATE ROLE \"x\"\"; DROP ROLE y; --\" LOGIN PASSWORD '***'"
        );
    }

    #[test]
    fn a_parse_error_is_not_quoted_but_other_errors_are_kept() {
        let parse = create_error(
            "ERROR 42601: syntax error at or near \"SCRAM-SHA-256$4096:x\"",
            Some(&SqlState::SYNTAX_ERROR),
        )
        .to_string();
        assert!(
            !parse.contains("near") && !parse.contains("SCRAM"),
            "{parse}"
        );
        let exists = create_error("ERROR 42710: role \"app\" already exists", None).to_string();
        assert_eq!(exists, "ERROR 42710: role \"app\" already exists");
    }
}
