//! Creating an account with its first grants. `statements` writes the SQL once: the
//! review dialog shows it with the password masked, `create` runs it with the real one. Privilege
//! names come from fixed lists, so no caller text becomes a keyword.

use mysql_async::Pool;
use mysql_async::prelude::*;
use serde::Deserialize;

use super::sql::{account, quote_str, table_ref};
use crate::db::mysql::{get_conn, quote_ident};
use crate::error::{AppError, Result};

/// Valid on a table, a database and globally.
const TABLE_PRIVILEGES: &[&str] = &[
    "SELECT",
    "INSERT",
    "UPDATE",
    "DELETE",
    "CREATE",
    "DROP",
    "ALTER",
    "INDEX",
    "REFERENCES",
    "TRIGGER",
    "CREATE VIEW",
    "SHOW VIEW",
];
/// Valid on a database and globally, not on a table.
const DATABASE_PRIVILEGES: &[&str] = &[
    "CREATE TEMPORARY TABLES",
    "LOCK TABLES",
    "EXECUTE",
    "CREATE ROUTINE",
    "ALTER ROUTINE",
    "EVENT",
];
/// Valid globally only.
const GLOBAL_PRIVILEGES: &[&str] = &[
    "FILE",
    "PROCESS",
    "RELOAD",
    "REPLICATION CLIENT",
    "REPLICATION SLAVE",
    "SHOW DATABASES",
    "SHUTDOWN",
    "SUPER",
    "CREATE USER",
    "CREATE TABLESPACE",
];
const ALL: &str = "ALL PRIVILEGES";
/// What the review shows (and a syntax error never reveals) in place of the password.
const MASK: &str = "'***'";
/// MySQL error codes: parse error, and CREATE USER of an account that exists.
const PARSE_ERROR: u16 = 1064;
const USER_EXISTS: u16 = 1396;

/// Where the privileges apply.
#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Scope {
    Global,
    Database { database: String },
    Table { database: String, table: String },
}

// No Debug: the password must not reach a log by accident.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewUser {
    pub user: String,
    pub host: String,
    /// Empty creates an account without a password.
    #[serde(default)]
    pub password: String,
    pub scope: Scope,
    /// Empty creates the account without grants. `ALL PRIVILEGES` stands alone.
    #[serde(default)]
    pub privileges: Vec<String>,
    #[serde(default)]
    pub grant_option: bool,
    #[serde(default)]
    pub locked: bool,
}

fn required(value: &str, what: &str) -> Result<()> {
    if value.trim().is_empty() {
        return Err(AppError::invalid(format!("{what} is required")));
    }
    Ok(())
}

/// The object part of `GRANT … ON <this>`. A database level grant is a pattern, so `_` and `%`
/// are escaped: `my_db` must not also cover `myXdb`. Table level names are literal.
fn scope_ref(scope: &Scope) -> Result<String> {
    Ok(match scope {
        Scope::Global => "*.*".into(),
        Scope::Database { database } => {
            required(database, "Database")?;
            let literal = database.replace('_', "\\_").replace('%', "\\%");
            format!("{}.*", quote_ident(&literal))
        }
        Scope::Table { database, table } => {
            required(database, "Database")?;
            required(table, "Table")?;
            table_ref(Some(database), table)
        }
    })
}

/// The privileges as fixed keywords, in the order given, each once.
fn keywords(scope: &Scope, asked: &[String]) -> Result<Vec<&'static str>> {
    let global = matches!(scope, Scope::Global);
    let database = !matches!(scope, Scope::Table { .. });
    let mut out: Vec<&'static str> = Vec::new();
    for name in asked {
        let wanted = name.split_whitespace().collect::<Vec<_>>().join(" ");
        let found = std::iter::once(&ALL)
            .chain(TABLE_PRIVILEGES)
            .chain(DATABASE_PRIVILEGES.iter().filter(|_| database))
            .chain(GLOBAL_PRIVILEGES.iter().filter(|_| global))
            .find(|p| p.eq_ignore_ascii_case(&wanted))
            .ok_or_else(|| {
                let level = match scope {
                    Scope::Global => "global",
                    Scope::Database { .. } => "database",
                    Scope::Table { .. } => "table",
                };
                AppError::invalid(format!(
                    "{} is not a privilege that can be granted at {level} level",
                    wanted.chars().take(40).collect::<String>()
                ))
            })?;
        if !out.contains(found) {
            out.push(*found);
        }
    }
    if out.contains(&ALL) && out.len() > 1 {
        return Err(AppError::invalid(
            "ALL PRIVILEGES cannot be combined with other privileges",
        ));
    }
    Ok(out)
}

/// `CREATE USER …` and, when there is something to grant, `GRANT …`, without the `;`. With
/// `mask` the password is `'***'`.
pub fn statements(spec: &NewUser, mask: bool) -> Result<Vec<String>> {
    required(&spec.user, "User")?;
    required(&spec.host, "Host")?;
    let on = scope_ref(&spec.scope)?;
    let privileges = keywords(&spec.scope, &spec.privileges)?;
    if privileges.is_empty() && spec.grant_option {
        return Err(AppError::invalid(
            "WITH GRANT OPTION needs at least one privilege",
        ));
    }
    let who = account(&spec.user, &spec.host);
    let mut create = format!("CREATE USER {who}");
    if !spec.password.is_empty() {
        let secret = if mask {
            MASK.to_string()
        } else {
            quote_str(&spec.password)
        };
        create.push_str(&format!(" IDENTIFIED BY {secret}"));
    }
    if spec.locked {
        create.push_str(" ACCOUNT LOCK");
    }
    let mut out = vec![create];
    if !privileges.is_empty() {
        let option = if spec.grant_option {
            " WITH GRANT OPTION"
        } else {
            ""
        };
        out.push(format!(
            "GRANT {} ON {on} TO {who}{option}",
            privileges.join(", ")
        ));
    }
    Ok(out)
}

/// The statements as the review dialog shows them: password masked, `;` after each.
pub fn preview(spec: &NewUser) -> Result<String> {
    Ok(statements(spec, true)?
        .into_iter()
        .map(|s| format!("{s};"))
        .collect::<Vec<_>>()
        .join("\n"))
}

/// A server error without the password: the statement it may quote is shown masked, and a
/// parse error (which quotes a piece of the statement) is not quoted at all.
fn create_error(message: &str, code: Option<u16>, spec: &NewUser) -> AppError {
    match code {
        Some(USER_EXISTS) => AppError::query(format!(
            "Account {} already exists",
            account(&spec.user, &spec.host)
        )),
        Some(PARSE_ERROR) => {
            AppError::query("The server could not parse the CREATE USER statement")
        }
        _ if spec.password.is_empty() => AppError::query(message),
        _ => AppError::query(message.replace(&quote_str(&spec.password), MASK)),
    }
}

/// Creates the account, then grants. If the grant fails the account is dropped again (best
/// effort), so no half-made account stays.
pub async fn create(pool: &Pool, spec: &NewUser) -> Result<()> {
    let statements = statements(spec, false)?;
    let mut c = get_conn(pool).await?;
    if let Err(e) = c.query_drop(&statements[0]).await {
        let code = match &e {
            mysql_async::Error::Server(s) => Some(s.code),
            _ => None,
        };
        return Err(create_error(&e.to_string(), code, spec));
    }
    if let Some(grant) = statements.get(1)
        && let Err(e) = c.query_drop(grant).await
    {
        let undone = c
            .query_drop(format!("DROP USER {}", account(&spec.user, &spec.host)))
            .await;
        let note = match undone {
            Ok(()) => "The new account was removed again.",
            Err(_) => "The new account could not be removed again; drop it by hand.",
        };
        return Err(AppError::query(format!("{e}. {note}")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(scope: Scope, privileges: &[&str]) -> NewUser {
        NewUser {
            user: "app".into(),
            host: "%".into(),
            password: "s3cret".into(),
            scope,
            privileges: privileges.iter().map(|p| p.to_string()).collect(),
            grant_option: false,
            locked: false,
        }
    }

    fn db(name: &str) -> Scope {
        Scope::Database {
            database: name.into(),
        }
    }

    #[test]
    fn creates_and_grants_with_quoted_names() {
        let mut s = spec(db("shop"), &["select", "SHOW  VIEW"]);
        s.user = "o'brien".into();
        s.host = "10.0.0.%".into();
        s.grant_option = true;
        s.locked = true;
        assert_eq!(
            statements(&s, false).unwrap(),
            [
                "CREATE USER 'o\\'brien'@'10.0.0.%' IDENTIFIED BY 's3cret' ACCOUNT LOCK",
                "GRANT SELECT, SHOW VIEW ON `shop`.* TO 'o\\'brien'@'10.0.0.%' WITH GRANT OPTION",
            ]
        );
    }

    #[test]
    fn scopes_render_and_database_patterns_are_escaped() {
        let one = |scope| statements(&spec(scope, &["SELECT"]), true).unwrap()[1].clone();
        assert!(one(Scope::Global).contains(" ON *.* TO "));
        assert!(one(db("my_db%`x")).contains(" ON `my\\_db\\%``x`.* TO "));
        let table = Scope::Table {
            database: "my_db".into(),
            table: "t`1".into(),
        };
        assert!(one(table).contains(" ON `my_db`.`t``1` TO "));
    }

    #[test]
    fn preview_masks_the_password_and_run_does_not() {
        let mut s = spec(db("shop"), &["SELECT"]);
        s.password = "a'b\\c".into();
        assert_eq!(
            preview(&s).unwrap(),
            "CREATE USER 'app'@'%' IDENTIFIED BY '***';\nGRANT SELECT ON `shop`.* TO 'app'@'%';"
        );
        assert!(statements(&s, false).unwrap()[0].ends_with("IDENTIFIED BY 'a\\'b\\\\c'"));
        // No password: no IDENTIFIED clause, and no grants without privileges.
        s.password.clear();
        s.privileges.clear();
        assert_eq!(preview(&s).unwrap(), "CREATE USER 'app'@'%';");
    }

    #[test]
    fn privileges_outside_the_allow_list_or_scope_are_rejected() {
        let bad = |scope, privileges: &[&str]| {
            statements(&spec(scope, privileges), true)
                .unwrap_err()
                .to_string()
        };
        let table = || Scope::Table {
            database: "d".into(),
            table: "t".into(),
        };
        assert!(bad(db("d"), &["SELECT) TO x; DROP USER y; --"]).contains("not a privilege"));
        assert!(bad(db("d"), &["SUPER"]).contains("database level"));
        assert!(bad(table(), &["LOCK TABLES"]).contains("table level"));
        assert!(bad(table(), &["EXECUTE"]).contains("table level"));
        assert!(bad(Scope::Global, &["GRANT OPTION"]).contains("not a privilege"));
        assert!(bad(db("d"), &["ALL PRIVILEGES", "SELECT"]).contains("cannot be combined"));
        assert!(statements(&spec(Scope::Global, &["SUPER", "FILE"]), true).is_ok());
        assert!(statements(&spec(table(), &["INDEX", "TRIGGER"]), true).is_ok());
        assert_eq!(
            statements(&spec(db("d"), &["all privileges"]), true).unwrap()[1],
            "GRANT ALL PRIVILEGES ON `d`.* TO 'app'@'%'"
        );
    }

    #[test]
    fn required_fields_and_orphan_grant_option_are_rejected() {
        let mut s = spec(Scope::Global, &["SELECT"]);
        s.user = " ".into();
        assert!(
            statements(&s, true)
                .unwrap_err()
                .to_string()
                .contains("User")
        );
        s.user = "u".into();
        s.host.clear();
        assert!(
            statements(&s, true)
                .unwrap_err()
                .to_string()
                .contains("Host")
        );
        assert!(statements(&spec(db(""), &["SELECT"]), true).is_err());
        let mut s = spec(Scope::Global, &[]);
        s.grant_option = true;
        assert!(statements(&s, true).is_err());
    }

    #[test]
    fn errors_never_carry_the_password() {
        let mut s = spec(Scope::Global, &["SELECT"]);
        s.password = "p'w".into();
        let echoed = "Your password does not satisfy the policy: 'p\\'w'";
        let scrubbed = create_error(echoed, Some(1819), &s).to_string();
        assert!(
            !scrubbed.contains("p\\'w") && scrubbed.contains("'***'"),
            "{scrubbed}"
        );
        let parse = create_error("… near 'w' IDENTIFIED", Some(PARSE_ERROR), &s).to_string();
        assert!(!parse.contains("near") && !parse.contains("p'w"));
        let exists = create_error("Operation CREATE USER failed", Some(USER_EXISTS), &s);
        assert_eq!(exists.to_string(), "Account 'app'@'%' already exists");
    }
}
