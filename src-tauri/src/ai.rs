pub mod acp;

use std::time::Duration;

use serde_json::{Value, json};

use crate::db::QueryResult;
use crate::error::{AppError, Result};
use crate::store::{AiSettings, Kind};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
/// Messages kept per chat; older ones fall off so prompts stay bounded.
pub const HISTORY_LIMIT: usize = 40;
/// Caps on an approved query's result as told to the AI: rows are user data.
const RESULT_ROWS: usize = 50;
const RESULT_CELL_CHARS: usize = 200;
const RESULT_CHARS: usize = 8000;

/// Engine-specific instructions plus schema metadata. Never contains row values.
pub fn system_prompt(kind: Kind, database: Option<&str>, schema: &str) -> String {
    let (engine, tag, format) = match kind {
        Kind::Mysql => ("MySQL 8", "sql", "Write MySQL 8 SQL."),
        Kind::Mongodb => (
            "MongoDB",
            "json",
            "Write each query as one database command in JSON for db.runCommand, for example \
             {\"find\": \"users\", \"filter\": {\"age\": {\"$gt\": 30}}, \"limit\": 50} or \
             {\"aggregate\": \"orders\", \"pipeline\": [], \"cursor\": {}}. The command name must \
             be the first key. Use Extended JSON for special types, e.g. {\"$oid\": \"...\"} or \
             {\"$date\": \"...\"}. Do not use mongo shell syntax.",
        ),
        Kind::Redis => (
            "Redis",
            "redis",
            "Write each query as one command on a single line as typed in redis-cli, for example \
             HGETALL \"user:1\". Quote arguments containing spaces with double quotes. Prefer SCAN \
             over KEYS.",
        ),
    };
    let mut prompt = format!(
        "You are the database assistant in DBique, a desktop database client, working with a \
         {engine} connection. Answer in the language the user writes in, and keep answers short.\n\
         {format}\n\
         Put every query you propose in its own fenced code block tagged {tag}, one statement \
         per block, ready to run. Such blocks are suggestions the user may insert into the \
         editor. When the message is not asking for a query, answer without a code block.\n\
         When a query must actually run, to make a change the user asked for or to look at \
         data before answering, end your answer with exactly one code block whose info string \
         is `{tag} run`, adding ` db=<name>` to target another database (it may not exist \
         yet), e.g. ```{tag} run db=sales. DBique shows it to the user, who approves or \
         declines it; when it runs, its result (possibly truncated) comes back in the next \
         message, and you continue from there. Propose one run at a time, and never say \
         something was done or describe results before you have seen them.\n"
    );
    if let Some(db) = database {
        prompt.push_str(&format!("Current database: {db}\n"));
    }
    if !schema.trim().is_empty() {
        prompt.push_str("Schema:\n");
        prompt.push_str(schema.trim_end());
        prompt.push('\n');
    }
    prompt
}

/// Reasoning models served by Ollama and similar prepend a <think> block; drop it.
pub fn strip_think(reply: &str) -> String {
    reply
        .rsplit_once("</think>")
        .map_or(reply, |(_, rest)| rest)
        .trim()
        .to_string()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub role: Role,
    pub text: String,
}

/// One connection's conversation, kept in memory so follow-up questions have context
/// whichever provider answers, and so a restarted agent can be caught up.
#[derive(Debug, Default)]
pub struct Chat {
    pub messages: Vec<Message>,
    /// Database of the last turn, to tell the model when the user switched.
    database: Option<String>,
    /// Results of approved runs since the last turn, sent ahead of the next message.
    pending: Option<String>,
}

impl Chat {
    /// The text to send for `message`: pending run results, a note when the database
    /// changed since the last turn, then the message itself (blank after a run).
    pub fn turn_text(&self, message: &str, database: Option<&str>) -> Result<String> {
        let mut parts = Vec::new();
        if let Some(pending) = &self.pending {
            parts.push(pending.clone());
        }
        if let Some(db) = database
            && !self.messages.is_empty()
            && self.database.as_deref() != Some(db)
        {
            parts.push(format!("(The current database is now {db}.)"));
        }
        if !message.trim().is_empty() {
            parts.push(message.to_string());
        } else if self.pending.is_none() {
            return Err(AppError::Invalid("Message is required".into()));
        }
        Ok(parts.join("\n\n"))
    }

    /// Queues an approved run's result for the next turn.
    pub fn attach_result(&mut self, note: String) {
        self.pending = Some(match self.pending.take() {
            Some(earlier) => format!("{earlier}\n\n{note}"),
            None => note,
        });
    }

    pub fn record(&mut self, text: String, reply: String, database: Option<String>) {
        self.messages.push(Message {
            role: Role::User,
            text,
        });
        self.messages.push(Message {
            role: Role::Assistant,
            text: reply,
        });
        let excess = self.messages.len().saturating_sub(HISTORY_LIMIT);
        self.messages.drain(..excess);
        self.database = database;
        self.pending = None;
    }
}

/// What the AI is told about a query the user approved and ran. Capped, because unlike
/// everything else sent to the AI this carries row values.
pub fn result_note(query: &str, database: Option<&str>, result: &Result<QueryResult>) -> String {
    let target = database.map_or(String::new(), |db| format!(" on database {db}"));
    let mut note =
        format!("[DBique] The user approved this query and it ran{target}:\n```\n{query}\n```\n");
    match result {
        Err(e) => note.push_str(&format!("It failed: {e}")),
        Ok(r) if r.columns.is_empty() => {
            note.push_str("It succeeded");
            if let Some(n) = r.affected {
                note.push_str(&format!(": {n} rows affected"));
            }
            note.push('.');
        }
        Ok(r) => {
            let more = if r.truncated { ", more exist" } else { "" };
            note.push_str(&format!("It returned {} rows{more}:\n", r.rows.len()));
            note.push_str(&r.columns.join("\t"));
            for row in r.rows.iter().take(RESULT_ROWS) {
                let cells: Vec<String> = row.iter().map(result_cell).collect();
                note.push('\n');
                note.push_str(&cells.join("\t"));
            }
            if r.rows.len() > RESULT_ROWS {
                note.push_str(&format!(
                    "\n… {} more rows not shown",
                    r.rows.len() - RESULT_ROWS
                ));
            }
        }
    }
    if note.chars().count() > RESULT_CHARS {
        note = note.chars().take(RESULT_CHARS).collect();
        note.push_str("\n… (cut)");
    }
    note
}

fn result_cell(value: &Value) -> String {
    let text = match value {
        Value::String(s) => s.clone(),
        Value::Null => "NULL".into(),
        v => v.to_string(),
    };
    if text.chars().count() <= RESULT_CELL_CHARS {
        return text;
    }
    let mut cut: String = text.chars().take(RESULT_CELL_CHARS).collect();
    cut.push('…');
    cut
}

/// Calls `POST {baseUrl}/chat/completions` (OpenAI-compatible) with the chat so far.
pub async fn chat(
    settings: &AiSettings,
    api_key: Option<&str>,
    system: &str,
    history: &[Message],
    text: &str,
) -> Result<String> {
    let mut messages = vec![json!({ "role": "system", "content": system })];
    for m in history {
        let role = match m.role {
            Role::User => "user",
            Role::Assistant => "assistant",
        };
        messages.push(json!({ "role": role, "content": m.text }));
    }
    messages.push(json!({ "role": "user", "content": text }));
    let body = json!({ "model": settings.model, "messages": messages });
    let reply = call(settings, api_key, "chat/completions", Some(&body)).await?;
    let content = reply
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .ok_or_else(|| AppError::Ai("AI response did not contain a message".into()))?;
    let answer = strip_think(content);
    if answer.is_empty() {
        return Err(AppError::Ai("AI returned an empty answer".into()));
    }
    Ok(answer)
}

/// Calls `GET {baseUrl}/models`: checks the URL and the key without spending tokens.
pub async fn test(settings: &AiSettings, api_key: Option<&str>) -> Result<String> {
    let reply = call(settings, api_key, "models", None).await?;
    let ids: Vec<&str> = reply["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m["id"].as_str())
        .collect();
    let model = &settings.model;
    Ok(match ids.len() {
        0 => "Connected".into(),
        _ if ids.contains(&model.as_str()) => format!("Connected; {model} is available"),
        n => format!("Connected, but {model} is not among the {n} models the server lists"),
    })
}

/// POSTs `body` (or GETs without one) to `{baseUrl}/{path}` and returns the JSON reply.
async fn call(
    settings: &AiSettings,
    api_key: Option<&str>,
    path: &str,
    body: Option<&Value>,
) -> Result<Value> {
    let url = format!("{}/{path}", settings.base_url.trim_end_matches('/'));
    let client = reqwest::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .build()
        .map_err(AppError::internal)?;
    let mut request = match body {
        Some(body) => client.post(&url).json(body),
        None => client.get(&url),
    };
    let api_key = api_key.filter(|k| !k.is_empty());
    if let Some(key) = api_key {
        request = request.bearer_auth(key);
    }
    // The URL is dropped from errors in case the base URL embeds credentials.
    let ai_err =
        |e: reqwest::Error| AppError::Ai(format!("AI request failed: {}", e.without_url()));
    let response = request.send().await.map_err(ai_err)?;
    let status = response.status();
    let text = response.text().await.map_err(ai_err)?;
    let reply: Option<Value> = serde_json::from_str(&text).ok();
    if !status.is_success() {
        let detail = reply
            .as_ref()
            .and_then(|v| v.pointer("/error/message").and_then(Value::as_str))
            .map_or_else(|| text.chars().take(300).collect(), str::to_string);
        // Some servers echo the credential they rejected.
        let detail = match api_key {
            Some(key) => detail.replace(key, "***"),
            None => detail,
        };
        return Err(AppError::Ai(format!(
            "AI request failed ({status}): {detail}"
        )));
    }
    reply.ok_or_else(|| AppError::Ai("AI response is not JSON".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_carries_engine_database_and_schema() {
        let p = system_prompt(
            Kind::Mysql,
            Some("app"),
            "app.users(id bigint, name varchar(50))\n",
        );
        assert!(p.contains("MySQL 8"));
        assert!(p.contains("tagged sql"));
        assert!(p.contains("Current database: app"));
        assert!(p.contains("Schema:\napp.users(id bigint, name varchar(50))\n"));

        let p = system_prompt(Kind::Mongodb, None, "users: _id, name\n");
        assert!(p.contains("runCommand"));
        assert!(p.contains("tagged json"));
        assert!(!p.contains("Current database"));

        let p = system_prompt(Kind::Redis, Some("0"), "");
        assert!(p.contains("redis-cli"));
        assert!(!p.contains("Schema:"));
    }

    #[test]
    fn strips_think_blocks() {
        assert_eq!(strip_think(" SELECT 1; "), "SELECT 1;");
        assert_eq!(
            strip_think("<think>hmm ```x```</think>\nUse:\n```sql\nSELECT 1;\n```"),
            "Use:\n```sql\nSELECT 1;\n```"
        );
    }

    #[test]
    fn chat_notes_database_switches_and_stays_bounded() {
        let mut chat = Chat::default();
        // The first turn's database is in the system prompt already.
        assert_eq!(chat.turn_text("hi", Some("shop")).unwrap(), "hi");
        assert!(matches!(
            chat.turn_text("  ", None),
            Err(AppError::Invalid(_))
        ));
        chat.record("hi".into(), "hello".into(), Some("shop".into()));
        assert_eq!(chat.turn_text("more", Some("shop")).unwrap(), "more");
        assert_eq!(
            chat.turn_text("more", Some("app")).unwrap(),
            "(The current database is now app.)\n\nmore"
        );

        for i in 0..HISTORY_LIMIT {
            chat.record(format!("q{i}"), format!("a{i}"), None);
        }
        assert_eq!(chat.messages.len(), HISTORY_LIMIT);
        let last = &chat.messages[HISTORY_LIMIT - 1];
        assert_eq!(last.text, format!("a{}", HISTORY_LIMIT - 1));
        assert_eq!(chat.messages[0].role, Role::User);
    }

    #[test]
    fn run_results_lead_the_next_turn_once() {
        let mut chat = Chat::default();
        chat.attach_result("R1".into());
        chat.attach_result("R2".into());
        // A blank message is fine once a result is waiting.
        assert_eq!(chat.turn_text("", None).unwrap(), "R1\n\nR2");
        assert_eq!(chat.turn_text("why?", None).unwrap(), "R1\n\nR2\n\nwhy?");
        chat.record("R1\n\nR2".into(), "ok".into(), None);
        assert_eq!(chat.turn_text("next", None).unwrap(), "next");
    }

    #[test]
    fn result_notes_are_capped() {
        let rows = (0..60)
            .map(|i| vec![json!(i), json!("x".repeat(300)), Value::Null])
            .collect();
        let result = Ok(QueryResult {
            columns: vec!["id".into(), "blob".into(), "note".into()],
            rows,
            ..Default::default()
        });
        let note = result_note("SELECT *", Some("shop"), &result);
        assert!(note.starts_with("[DBique] The user approved this query and it ran on database shop:\n```\nSELECT *\n```\nIt returned 60 rows:\nid\tblob\tnote\n0\t"));
        // 200 characters per cell, then the 8000-character total cap.
        assert!(note.contains(&format!("{}…\tNULL", "x".repeat(200))));
        assert!(!note.contains(&"x".repeat(201)));
        assert!(note.ends_with("\n… (cut)"));
        assert_eq!(note.chars().count(), 8000 + "\n… (cut)".chars().count());

        let small = Ok(QueryResult {
            columns: vec!["n".into()],
            rows: (0..55).map(|i| vec![json!(i)]).collect(),
            ..Default::default()
        });
        let note = result_note("q", None, &small);
        assert!(note.contains("\n49\n… 5 more rows not shown"));
        assert!(!note.contains("\n50\n"));

        let done = Ok(QueryResult {
            affected: Some(3),
            ..Default::default()
        });
        assert!(result_note("q", None, &done).ends_with("It succeeded: 3 rows affected."));
        let failed = Err(AppError::Query("Unknown table 'x'".into()));
        assert!(result_note("q", None, &failed).ends_with("It failed: Unknown table 'x'"));
    }
}
