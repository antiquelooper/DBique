//! PostgreSQL roles commands. Thin: validate, then call `db::postgres`.

use tauri::State;

use super::{pg, required};
use crate::AppState;
use crate::db::postgres::tools::roles::{self, Extensions, NewRole, RolePrivileges, Roles};
use crate::error::Result;

#[tauri::command]
pub async fn postgres_roles(state: State<'_, AppState>, id: String) -> Result<Roles> {
    roles::roles(&pg(&state, &id).await?).await
}

/// What `role` may do on the server's databases and in `database` (blank: the connection's).
#[tauri::command]
pub async fn postgres_role_privileges(
    state: State<'_, AppState>,
    id: String,
    role: String,
    database: Option<String>,
) -> Result<RolePrivileges> {
    required(&role, "Role")?;
    roles::privileges(&pg(&state, &id).await?, &role, database.as_deref()).await
}

/// The statement `postgres_create_role` runs, with the password masked. Needs no connection.
#[tauri::command]
pub fn postgres_create_role_preview(spec: NewRole) -> Result<String> {
    roles::preview(&spec)
}

/// Creates the role with its memberships in one statement. The frontend confirms the preview
/// first.
#[tauri::command]
pub async fn postgres_create_role(
    state: State<'_, AppState>,
    id: String,
    spec: NewRole,
) -> Result<()> {
    state.writable(&id)?;
    roles::create(&pg(&state, &id).await?, &spec).await
}

/// The frontend asks for the role's name first.
#[tauri::command]
pub async fn postgres_drop_role(
    state: State<'_, AppState>,
    id: String,
    name: String,
) -> Result<()> {
    state.writable(&id)?;
    required(&name, "Role")?;
    roles::drop_role(&pg(&state, &id).await?, &name).await
}

#[tauri::command]
pub async fn postgres_extensions(
    state: State<'_, AppState>,
    id: String,
    database: String,
) -> Result<Extensions> {
    required(&database, "Database")?;
    roles::extensions(&pg(&state, &id).await?, &database).await
}

/// `schema` blank: the extension's default. The frontend confirms on a production connection.
#[tauri::command]
pub async fn postgres_create_extension(
    state: State<'_, AppState>,
    id: String,
    database: String,
    name: String,
    schema: Option<String>,
) -> Result<()> {
    state.writable(&id)?;
    required(&database, "Database")?;
    required(&name, "Extension")?;
    roles::create_extension(&pg(&state, &id).await?, &database, &name, schema.as_deref()).await
}

/// The frontend asks for the extension's name first.
#[tauri::command]
pub async fn postgres_drop_extension(
    state: State<'_, AppState>,
    id: String,
    database: String,
    name: String,
) -> Result<()> {
    state.writable(&id)?;
    required(&database, "Database")?;
    required(&name, "Extension")?;
    roles::drop_extension(&pg(&state, &id).await?, &database, &name).await
}
