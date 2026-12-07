//! Creating a MongoDB user with its roles. `create_user_command` writes the
//! `createUser` command once: the review dialog shows it with the password masked, `create_user`
//! runs it with the real one. The driver's command errors never quote the command, so no error
//! text carries the password.

use mongodb::Client;
use mongodb::bson::{Bson, Document, doc};
use serde::Deserialize;

use super::{RoleRef, json_doc, run, validate_database_name};
use crate::error::{AppError, Result};

/// What the review shows in place of the password.
const MASK: &str = "***";

// No Debug: the password must not reach a log by accident.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewUser {
    /// Authentication database: the user is created here, and clients must name it as
    /// `authSource` to log in.
    pub db: String,
    pub user: String,
    pub password: String,
    /// Built-in and custom roles; the same role twice counts once.
    #[serde(default)]
    pub roles: Vec<RoleRef>,
}

/// The `createUser` command; with `mask` the password is `***`. The server decides whether a
/// role exists and may be granted to a user of this database.
pub fn create_user_command(spec: &NewUser, mask: bool) -> Result<Document> {
    validate_database_name(&spec.db)?;
    if spec.user.trim().is_empty() {
        return Err(AppError::invalid("User is required"));
    }
    if spec.password.is_empty() {
        return Err(AppError::invalid("A password is required"));
    }
    let mut roles: Vec<Document> = Vec::new();
    for role in &spec.roles {
        validate_database_name(&role.db)?;
        let name = role.role.trim();
        if name.is_empty() {
            return Err(AppError::invalid("A role needs a name"));
        }
        let entry = doc! { "role": name, "db": role.db.as_str() };
        if !roles.contains(&entry) {
            roles.push(entry);
        }
    }
    let password = if mask { MASK } else { &spec.password };
    Ok(doc! {
        "createUser": spec.user.as_str(),
        "pwd": password,
        "roles": roles.into_iter().map(Bson::Document).collect::<Vec<_>>(),
    })
}

/// The command as the review dialog shows it, password masked. Needs no connection.
pub fn create_user_preview(spec: &NewUser) -> Result<String> {
    let command = create_user_command(spec, true)?;
    serde_json::to_string_pretty(&json_doc(&command)).map_err(AppError::internal)
}

/// Creates the user in `spec.db`. A user that exists is left alone and reported, however the
/// server words it.
pub async fn create_user(client: &Client, spec: &NewUser) -> Result<()> {
    let command = create_user_command(spec, false)?;
    let database = client.database(&spec.db);
    let taken = run(
        &database,
        doc! { "usersInfo": { "user": spec.user.as_str(), "db": spec.db.as_str() } },
    )
    .await?;
    if taken
        .get_array("users")
        .is_ok_and(|users| !users.is_empty())
    {
        return Err(AppError::invalid(format!(
            "User {}@{} already exists",
            spec.user, spec.db
        )));
    }
    run(&database, command).await?;
    Ok(())
}

/// Names of the custom roles defined in `db` (`rolesInfo`); built-in roles are not included.
pub async fn custom_roles(client: &Client, db: &str) -> Result<Vec<String>> {
    let reply = run(&client.database(db), doc! { "rolesInfo": 1 }).await?;
    Ok(reply
        .get_array("roles")
        .map(|roles| {
            roles
                .iter()
                .filter_map(Bson::as_document)
                .filter_map(|r| r.get_str("role").ok())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn role(role: &str, db: &str) -> RoleRef {
        RoleRef {
            role: role.into(),
            db: db.into(),
        }
    }

    fn spec(roles: Vec<RoleRef>) -> NewUser {
        NewUser {
            db: "shop".into(),
            user: "app".into(),
            password: "s3cret-pw".into(),
            roles,
        }
    }

    #[test]
    fn the_command_keeps_its_name_first_and_the_real_password() {
        let command = create_user_command(&spec(vec![role("readWrite", "shop")]), false).unwrap();
        assert_eq!(command.keys().next().unwrap(), "createUser");
        assert_eq!(
            command,
            doc! {
                "createUser": "app", "pwd": "s3cret-pw",
                "roles": [{ "role": "readWrite", "db": "shop" }],
            }
        );
    }

    #[test]
    fn the_preview_masks_the_password_everywhere() {
        let new = spec(vec![role("read", "shop"), role("clusterMonitor", "admin")]);
        let preview = create_user_preview(&new).unwrap();
        assert!(!preview.contains("s3cret-pw"), "{preview}");
        assert!(preview.contains(r#""pwd": "***""#), "{preview}");
        assert!(preview.contains(r#""role": "clusterMonitor""#), "{preview}");
        // It is the command text the user pastes elsewhere: the name stays first.
        assert!(
            preview
                .trim_start_matches("{\n  ")
                .starts_with(r#""createUser": "app""#)
        );
        // Masking never changes what runs.
        let run = create_user_command(&new, false).unwrap();
        assert_eq!(run.get_str("pwd"), Ok("s3cret-pw"));
        assert_eq!(run.get_array("roles").unwrap().len(), 2);
    }

    #[test]
    fn duplicate_roles_count_once_and_blank_ones_are_refused() {
        let new = spec(vec![
            role("read", "shop"),
            role(" read ", "shop"),
            role("read", "other"),
        ]);
        let roles = create_user_command(&new, true).unwrap();
        assert_eq!(roles.get_array("roles").unwrap().len(), 2);
        assert!(create_user_command(&spec(vec![role(" ", "shop")]), true).is_err());
        assert!(create_user_command(&spec(vec![role("read", "bad.db")]), true).is_err());
    }

    #[test]
    fn user_password_and_databases_are_checked_before_the_server_is_asked() {
        let mut new = spec(Vec::new());
        assert!(create_user_command(&new, true).is_ok());
        new.user = "  ".into();
        assert!(create_user_command(&new, true).is_err());
        let mut new = spec(Vec::new());
        new.password.clear();
        let err = create_user_command(&new, true).unwrap_err().to_string();
        assert!(err.contains("password"), "{err}");
        let mut new = spec(Vec::new());
        // `$external` users have no password of their own; this form does not make them.
        new.db = "$external".into();
        assert!(create_user_command(&new, true).is_err());
    }
}
