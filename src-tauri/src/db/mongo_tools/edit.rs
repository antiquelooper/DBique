//! Applies the pending edits of a MongoDB result: `$set` of changed fields, whole
//! document replacement and deletion, each addressed by `_id`.
//!
//! A standalone server has no multi-document transaction, so the edits run one by one. Every
//! `_id` is checked to exist first (one query), which catches a stale result before anything
//! changes; after that a failing edit stops the run and says how far it got.

use mongodb::bson::{Bson, Document, doc};
use mongodb::{Client, Collection};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as Json};

use super::parse_object;
use crate::db::mongo::{bson_to_json, canonical};
use crate::error::{AppError, Result};

/// `_id` values an error names before it says "and N more".
const NAMED_IDS: usize = 5;

/// What to do to the document with one `_id`: exactly one of `set`, `replace` and `delete`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentEdit {
    /// The document's `_id` as canonical Extended JSON.
    pub id: Json,
    /// Dotted field path (`a.b.0`) → new value as canonical Extended JSON, applied with `$set`.
    #[serde(default)]
    pub set: Map<String, Json>,
    /// The whole document to store in its place. It keeps the `_id`.
    #[serde(default)]
    pub replace: Option<Json>,
    #[serde(default)]
    pub delete: bool,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditReport {
    /// Documents changed with `$set`.
    pub updated: u64,
    pub replaced: u64,
    pub deleted: u64,
}

enum Change {
    Set(Document),
    Replace(Document),
    Delete,
}

struct Step {
    id: Bson,
    change: Change,
}

/// Extended JSON text, relaxed or canonical, as one document in canonical form. The editor
/// shows relaxed JSON; canonical keeps every BSON type for the edit that follows.
pub fn parse_document(text: &str) -> Result<Json> {
    Ok(canonical(&parse_object(text, "The document")?))
}

/// A dotted field path. A segment starting with `$` is an operator or the positional `$`,
/// `$[]`; none of them names a field the result shows.
fn validate_path(path: &str) -> Result<()> {
    if path.split('.').any(|s| s.is_empty() || s.starts_with('$')) {
        return Err(AppError::Invalid(format!(
            "\"{path}\" is not an editable field path"
        )));
    }
    Ok(())
}

fn to_bson(value: Json, what: &str) -> Result<Bson> {
    Bson::try_from(value)
        .map_err(|e| AppError::Invalid(format!("{what} is not valid Extended JSON: {e}")))
}

fn id_text(id: &Bson) -> String {
    bson_to_json(id.clone()).to_string()
}

/// Checks and converts every edit before the first write, so bad input changes nothing.
fn plan(edits: Vec<DocumentEdit>) -> Result<Vec<Step>> {
    let mut steps: Vec<Step> = Vec::with_capacity(edits.len());
    for edit in edits {
        let id = to_bson(edit.id, "_id")?;
        let named = id_text(&id);
        if steps.iter().any(|s| s.id == id) {
            return Err(AppError::Invalid(format!("_id {named} is edited twice")));
        }
        let change = match (edit.delete, edit.replace, edit.set.is_empty()) {
            (true, None, true) => Change::Delete,
            (false, Some(replacement), true) => {
                let Bson::Document(replacement) = to_bson(replacement, "The document")? else {
                    return Err(AppError::Invalid("A replacement must be a document".into()));
                };
                if replacement.get("_id").is_some_and(|new| *new != id) {
                    return Err(AppError::Invalid(format!(
                        "The _id of a document cannot change ({named})"
                    )));
                }
                Change::Replace(replacement)
            }
            (false, None, false) => {
                let mut set = Document::new();
                for (path, value) in edit.set {
                    validate_path(&path)?;
                    set.insert(path, to_bson(value, "A new value")?);
                }
                Change::Set(set)
            }
            _ => {
                return Err(AppError::Invalid(format!(
                    "The edit of _id {named} must set fields, replace the document or delete it"
                )));
            }
        };
        steps.push(Step { id, change });
    }
    Ok(steps)
}

/// Fails, naming the missing `_id` values, unless every one of them is in the collection.
/// `_id` is unique, so present means exactly one document.
async fn ensure_present(collection: &Collection<Document>, steps: &[Step]) -> Result<()> {
    let ids: Vec<Bson> = steps.iter().map(|s| s.id.clone()).collect();
    let mut cursor = collection
        .find(doc! { "_id": { "$in": ids } })
        .projection(doc! { "_id": 1 })
        .await
        .map_err(AppError::mongo)?;
    let mut found: Vec<Bson> = Vec::with_capacity(steps.len());
    while cursor.advance().await.map_err(AppError::mongo)? {
        let mut hit = cursor.deserialize_current().map_err(AppError::mongo)?;
        found.extend(hit.remove("_id"));
    }
    let missing: Vec<String> = steps
        .iter()
        .filter(|s| !found.contains(&s.id))
        .map(|s| id_text(&s.id))
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    let more = missing.len().saturating_sub(NAMED_IDS);
    let named = missing[..missing.len() - more].join(", ");
    let more = if more > 0 {
        format!(" and {more} more")
    } else {
        String::new()
    };
    Err(AppError::NotFound(format!(
        "Nothing was changed: no document has _id {named}{more}. The result is out of date; \
         run the query again."
    )))
}

/// Runs the edits in order and stops at the first one that fails.
pub async fn apply_edits(
    client: &Client,
    db: &str,
    collection: &str,
    edits: Vec<DocumentEdit>,
) -> Result<EditReport> {
    let steps = plan(edits)?;
    let collection = client.database(db).collection::<Document>(collection);
    ensure_present(&collection, &steps).await?;

    let total = steps.len();
    let mut report = EditReport::default();
    for (done, Step { id, change }) in steps.into_iter().enumerate() {
        let stopped = |why: String| {
            let progress = if done == 0 {
                "Nothing was changed".to_string()
            } else {
                format!("{done} of {total} edits were applied, the rest were not run")
            };
            AppError::Query(format!(
                "Stopped at _id {}: {why}. {progress}; run the query again to see the current documents.",
                id_text(&id)
            ))
        };
        let matched = |n: u64| {
            if n == 1 {
                Ok(())
            } else {
                Err(stopped(format!(
                    "{n} documents matched, expected exactly one"
                )))
            }
        };
        let filter = doc! { "_id": id.clone() };
        match change {
            Change::Set(set) => {
                let result = collection
                    .update_one(filter, doc! { "$set": set })
                    .await
                    .map_err(|e| stopped(e.to_string()))?;
                matched(result.matched_count)?;
                report.updated += 1;
            }
            Change::Replace(replacement) => {
                let result = collection
                    .replace_one(filter, replacement)
                    .await
                    .map_err(|e| stopped(e.to_string()))?;
                matched(result.matched_count)?;
                report.replaced += 1;
            }
            Change::Delete => {
                let result = collection
                    .delete_one(filter)
                    .await
                    .map_err(|e| stopped(e.to_string()))?;
                matched(result.deleted_count)?;
                report.deleted += 1;
            }
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn edit(value: Json) -> DocumentEdit {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn paths_name_fields_not_operators() {
        for ok in ["a", "a.b", "tags.0", "a.b.12.c", "price$usd", "é"] {
            assert!(validate_path(ok).is_ok(), "{ok:?}");
        }
        for bad in [
            "", ".", "a.", ".a", "a..b", "$set", "a.$", "a.$[]", "a.$[x].b", "$a.b",
        ] {
            assert!(validate_path(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn values_keep_their_bson_types() {
        let steps = plan(vec![edit(json!({
            "id": { "$oid": "65f0000000000000000000a1" },
            "set": {
                "i": { "$numberInt": "-5" },
                "l": { "$numberLong": "9223372036854775807" },
                "d": { "$numberDouble": "11.0" },
                "dec": { "$numberDecimal": "1.50" },
                "when": { "$date": { "$numberLong": "1704067200000" } },
                "ref": { "$oid": "65f0000000000000000000a2" },
                "s": "007",
                "b": false,
                "nested.arr.1": 7,
            },
        }))])
        .unwrap();
        let Change::Set(set) = &steps[0].change else {
            panic!("expected $set");
        };
        assert!(matches!(set.get("i"), Some(Bson::Int32(-5))));
        assert!(matches!(set.get("l"), Some(Bson::Int64(i64::MAX))));
        assert!(matches!(set.get("d"), Some(Bson::Double(d)) if *d == 11.0));
        assert!(matches!(set.get("dec"), Some(Bson::Decimal128(d)) if d.to_string() == "1.50"));
        assert!(
            matches!(set.get("when"), Some(Bson::DateTime(t)) if t.timestamp_millis() == 1_704_067_200_000)
        );
        assert!(matches!(set.get("ref"), Some(Bson::ObjectId(_))));
        assert_eq!(set.get_str("s"), Ok("007"));
        assert_eq!(set.get_bool("b"), Ok(false));
        assert!(matches!(set.get("nested.arr.1"), Some(Bson::Int32(7))));
    }

    #[test]
    fn an_edit_is_one_thing() {
        let id = json!({ "$numberInt": "1" });
        for bad in [
            json!({ "id": id }),
            json!({ "id": id, "delete": true, "set": { "a": 1 } }),
            json!({ "id": id, "delete": true, "replace": { "a": 1 } }),
            json!({ "id": id, "replace": { "a": 1 }, "set": { "a": 1 } }),
            json!({ "id": id, "replace": 5 }),
            json!({ "id": id, "set": { "a..b": 1 } }),
            json!({ "id": id, "set": { "a": { "$numberInt": "x" } } }),
            // The _id of a replacement is the one it replaces.
            json!({ "id": id, "replace": { "_id": { "$numberInt": "2" } } }),
        ] {
            assert!(
                matches!(plan(vec![edit(bad.clone())]), Err(AppError::Invalid(_))),
                "{bad}"
            );
        }
        // The same id twice is refused before anything runs.
        let twice = vec![
            edit(json!({ "id": id, "delete": true })),
            edit(json!({ "id": id, "set": { "a": 1 } })),
        ];
        assert!(matches!(plan(twice), Err(AppError::Invalid(_))));

        let ok = plan(vec![
            edit(json!({ "id": id, "delete": true })),
            edit(json!({ "id": "two", "replace": { "_id": "two", "a": 1 } })),
            edit(json!({ "id": { "$oid": "65f0000000000000000000a1" }, "replace": { "a": 1 } })),
        ])
        .unwrap();
        assert!(matches!(ok[0].change, Change::Delete));
        assert!(matches!(ok[1].change, Change::Replace(_)));
        assert!(matches!(ok[2].change, Change::Replace(_)));
    }

    #[test]
    fn documents_parse_relaxed_or_canonical_into_canonical() {
        let relaxed = parse_document(
            r#"{"_id": {"$oid": "65f0000000000000000000a1"}, "n": 5, "x": 1.5, "when": {"$date": "2024-01-01T00:00:00Z"}, "big": {"$numberLong": "9007199254740993"}}"#,
        )
        .unwrap();
        assert_eq!(
            relaxed,
            json!({
                "_id": { "$oid": "65f0000000000000000000a1" },
                "n": { "$numberInt": "5" },
                "x": { "$numberDouble": "1.5" },
                "when": { "$date": { "$numberLong": "1704067200000" } },
                "big": { "$numberLong": "9007199254740993" },
            })
        );
        // Canonical input is a fixed point.
        assert_eq!(parse_document(&relaxed.to_string()).unwrap(), relaxed);

        for bad in ["", "[1]", "5", "{", r#"{"a": {"$oid": "nope"}}"#] {
            assert!(
                matches!(parse_document(bad), Err(AppError::Invalid(_))),
                "{bad:?}"
            );
        }
    }

    /// The canonical values `src/components/editing/mongo.ts` produces from edited text are what
    /// the server-side canonical form prints, so they parse to the BSON type they name.
    #[test]
    fn values_the_editor_produces_round_trip() {
        let produced = [
            json!({ "$numberInt": "-2147483648" }),
            json!({ "$numberInt": "2147483647" }),
            json!({ "$numberLong": "-9223372036854775808" }),
            json!({ "$numberLong": "9223372036854775807" }),
            json!({ "$numberDouble": "11.0" }),
            json!({ "$numberDouble": "-0.5" }),
            json!({ "$numberDouble": "Infinity" }),
            json!({ "$numberDecimal": "1.50" }),
            json!({ "$numberDecimal": "-1.5E+3" }),
            json!({ "$date": { "$numberLong": "0" } }),
            json!({ "$date": { "$numberLong": "1717243200123" } }),
            json!({ "$oid": "65f0000000000000000000a1" }),
        ];
        for value in produced {
            let parsed = parse_document(&json!({ "v": value }).to_string()).unwrap();
            assert_eq!(parsed["v"], value);
        }
    }
}
