use std::fmt::Display;

use serde::Serialize;

/// Every command error. Serializes as `{ "kind": "...", "message": "..." }`.
/// Messages must never contain passwords, API keys or connection URIs with credentials.
#[derive(Debug, thiserror::Error, Serialize)]
#[serde(tag = "kind", content = "message", rename_all = "camelCase")]
pub enum AppError {
    #[error("{0}")]
    Connection(String),
    #[error("{0}")]
    Query(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Ai(String),
    #[error("{0}")]
    Internal(String),
}

impl AppError {
    pub fn connection(e: impl Display) -> Self {
        Self::Connection(e.to_string())
    }

    pub fn query(e: impl Display) -> Self {
        Self::Query(e.to_string())
    }

    pub fn invalid(e: impl Display) -> Self {
        Self::Invalid(e.to_string())
    }

    pub fn internal(e: impl Display) -> Self {
        Self::Internal(e.to_string())
    }

    /// A MongoDB driver error in the server's words. The error's own `Display` adds its labels,
    /// source and the raw server reply as hex, which is noise to the user.
    pub fn mongo(e: mongodb::error::Error) -> Self {
        Self::Query(e.kind.to_string())
    }

    /// Like `mongo`, for failing to connect.
    pub fn mongo_connection(e: mongodb::error::Error) -> Self {
        Self::Connection(e.kind.to_string())
    }
}

pub type Result<T, E = AppError> = std::result::Result<T, E>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_as_kind_and_message() {
        let v = serde_json::to_value(AppError::NotFound("gone".into())).unwrap();
        assert_eq!(
            v,
            serde_json::json!({ "kind": "notFound", "message": "gone" })
        );
    }
}
