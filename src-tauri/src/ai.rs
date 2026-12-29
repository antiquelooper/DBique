pub mod acp;

use std::borrow::Cow;
use std::collections::HashMap;
use std::pin::pin;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use futures_util::future::{Either, select};
use reqwest::header::CONTENT_TYPE;
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::watch;

use crate::db::{QueryResult, mongo};
use crate::error::{AppError, Result};
use crate::store::{AiSettings, Kind};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// Silence allowed between the pieces of a streamed answer; the answer as a whole may take longer.
const STREAM_IDLE: Duration = REQUEST_TIMEOUT;
/// Messages kept per chat; older ones fall off so prompts stay bounded.
pub const HISTORY_LIMIT: usize = 40;
/// Caps on an approved query's result as told to the AI: rows are user data.
const RESULT_ROWS: usize = 50;
const RESULT_CELL_CHARS: usize = 200;
const RESULT_CHARS: usize = 8000;
/// Ends what the chat keeps of a stopped answer, so the model knows it was cut short.
const STOPPED_NOTE: &str = "(Stopped by the user.)";
/// How long a chat reuses the schema it read: long enough to spare a MongoDB query per
/// collection on every turn, short enough to see a table the user just created.
const SCHEMA_TTL: Duration = Duration::from_secs(120);

/// Engine-specific instructions plus schema metadata. Never contains row values.
pub fn system_prompt(kind: Kind, database: Option<&str>, schema: &str) -> String {
    let (engine, tag, format) = match kind {
        Kind::Mysql => ("MySQL 8", "sql", "Write MySQL 8 SQL."),
        Kind::Mariadb => (
            "MariaDB",
            "sql",
            "Write MariaDB SQL, which is not MySQL 8's everywhere: read JSON with JSON_VALUE() and \
             JSON_EXTRACT(), not -> or ->>. Sequences (NEXTVAL(name)), INSERT and DELETE with \
             RETURNING, and FOR SYSTEM_TIME on system-versioned tables are there to use.",
        ),
        Kind::Postgres => (
            "PostgreSQL",
            "sql",
            "Write PostgreSQL SQL. Quote identifiers with double quotes only when needed: unquoted \
             names fold to lower case, so a name with capitals must be quoted exactly (\"OrderItems\"). \
             Strings take single quotes. Cast with :: (e.g. '2026-01-01'::date), match \
             case-insensitively with ILIKE, page with LIMIT n OFFSET m, and read jsonb with ->, \
             ->> and @>. Name tables with their schema (analytics.daily_sales); public tables \
             also work by their bare name. A connection stays in its database (there is no USE): \
             to work in another one, add db=<name> to the run block.",
        ),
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
        Kind::Sqlite => (
            "SQLite 3",
            "sql",
            "Write SQLite SQL. Quote identifiers with double quotes and strings with single \
             quotes. Page with LIMIT n OFFSET m. Dates are stored as ISO 8601 text, Julian day \
             numbers or Unix times; work with them through date(), time(), datetime(), \
             julianday(), unixepoch() and strftime(). ALTER TABLE can only rename a table, \
             rename, add or drop a column; any other change means creating a new table, copying \
             the rows over, dropping the old table and renaming the new one. There is no \
             information_schema: read sqlite_schema and PRAGMA table_info(<table>). The \
             connection is one database file, main: never add db= to a run block.",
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

/// What `ai_chat` streams to the panel while an answer comes in.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Chunk {
    /// More of the answer.
    Text { text: String },
    /// Forget the text so far: it was a preamble before a tool call.
    Clear,
}

/// A finished turn: the cleaned-up answer, or what came before the user pressed Stop.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Reply {
    pub text: String,
    pub stopped: bool,
}

impl Reply {
    /// The answer as the chat history keeps it.
    pub fn history_text(&self) -> String {
        match (self.stopped, self.text.is_empty()) {
            (false, _) => self.text.clone(),
            (true, true) => STOPPED_NOTE.into(),
            (true, false) => format!("{}\n\n{STOPPED_NOTE}", self.text),
        }
    }
}

/// Answers in progress by request id, so Stop can reach them.
#[derive(Default)]
pub struct Turns(Mutex<HashMap<String, watch::Sender<bool>>>);

impl Turns {
    fn map(&self) -> MutexGuard<'_, HashMap<String, watch::Sender<bool>>> {
        // The map stays consistent whatever a panicking holder did, so poisoning is ignored.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Registers the answer `request_id` until the returned turn is dropped.
    pub fn start(&self, request_id: &str) -> Turn<'_> {
        let (sender, stop) = watch::channel(false);
        self.map().insert(request_id.to_string(), sender);
        Turn {
            turns: self,
            request_id: request_id.to_string(),
            stop,
        }
    }

    /// Stops the answer `request_id`; false when it already ended.
    pub fn stop(&self, request_id: &str) -> bool {
        self.map()
            .get(request_id)
            .is_some_and(|sender| sender.send(true).is_ok())
    }
}

pub struct Turn<'a> {
    turns: &'a Turns,
    request_id: String,
    /// Turns true when the user presses Stop.
    pub stop: watch::Receiver<bool>,
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.turns.map().remove(&self.request_id);
    }
}

/// Resolves once the user pressed Stop.
pub async fn stopped(stop: &mut watch::Receiver<bool>) {
    // A closed channel means nobody can press Stop any more.
    if stop.wait_for(|s| *s).await.is_err() {
        std::future::pending::<()>().await;
    }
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
    /// Schema summary, the database it was read for and when: reading it can take many round trips.
    schema: Option<(Option<String>, String, Instant)>,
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
        // The run may have changed the schema.
        self.schema = None;
    }

    /// The schema summary read earlier for `database`, if any and still fresh.
    pub fn schema(&self, database: Option<&str>) -> Option<&str> {
        self.schema_at(database, Instant::now())
    }

    fn schema_at(&self, database: Option<&str>, now: Instant) -> Option<&str> {
        self.schema
            .as_ref()
            .filter(|(db, _, read)| {
                db.as_deref() == database && now.saturating_duration_since(*read) < SCHEMA_TTL
            })
            .map(|(_, summary, _)| summary.as_str())
    }

    pub fn keep_schema(&mut self, database: Option<String>, summary: String) {
        self.schema = Some((database, summary, Instant::now()));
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

/// Why the values of an approved run stay out of the AI's note.
#[derive(Debug, Clone, Copy)]
pub enum Withheld {
    Production,
    /// The user turned sending results off in Settings > AI.
    Setting,
}

/// What the AI is told about a query the user approved and ran (`None`: the user stopped it).
/// Capped, because unlike everything else sent to the AI this carries row values; with
/// `withheld`, only the shape of the result.
pub fn result_note(
    query: &str,
    database: Option<&str>,
    result: &Result<Option<QueryResult>>,
    withheld: Option<Withheld>,
) -> String {
    let target = database.map_or(String::new(), |db| format!(" on database {db}"));
    let mut note =
        format!("[DBique] The user approved this query and it ran{target}:\n```\n{query}\n```\n");
    match result {
        Err(e) => note.push_str(&format!("It failed: {e}")),
        Ok(None) => note.push_str("The user stopped it before it finished."),
        Ok(Some(r)) if r.columns.is_empty() => {
            note.push_str("It succeeded");
            if let Some(n) = r.affected {
                note.push_str(&format!(": {n} rows affected"));
            }
            note.push('.');
        }
        Ok(Some(r)) if withheld.is_some() => {
            let more = if r.truncated { ", more exist" } else { "" };
            let why = match withheld {
                Some(Withheld::Production) => "this is a Production connection",
                _ => "the user turned off sending query results to the AI",
            };
            note.push_str(&format!(
                "It returned {} rows{more} with the columns: {}.\nThe values are not shared with you because {why}. The user sees them in DBique; do not guess them, ask the user if you need them.",
                r.row_count(),
                r.columns.join(", ")
            ));
        }
        Ok(Some(r)) => {
            let more = if r.truncated { ", more exist" } else { "" };
            let count = r.row_count();
            let shown = count.min(RESULT_ROWS);
            let rows = match &r.documents {
                Some(docs) => Cow::Owned(mongo::table_rows(&r.columns, &docs[..shown])),
                None => Cow::Borrowed(&r.rows[..shown]),
            };
            note.push_str(&format!("It returned {count} rows{more}:\n"));
            note.push_str(&r.columns.join("\t"));
            for row in rows.iter() {
                let cells: Vec<String> = row.iter().map(result_cell).collect();
                note.push('\n');
                note.push_str(&cells.join("\t"));
            }
            if count > RESULT_ROWS {
                note.push_str(&format!("\n… {} more rows not shown", count - RESULT_ROWS));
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

/// Calls `POST {baseUrl}/chat/completions` (OpenAI-compatible) with the chat so far, streaming
/// the answer to `on_chunk`. Stop drops the request; the reply is then the answer so far.
pub async fn chat(
    settings: &AiSettings,
    api_key: Option<&str>,
    system: &str,
    history: &[Message],
    text: &str,
    stop: &mut watch::Receiver<bool>,
    on_chunk: &mut (dyn FnMut(Chunk) + Send),
) -> Result<Reply> {
    let mut messages = vec![json!({ "role": "system", "content": system })];
    for m in history {
        let role = match m.role {
            Role::User => "user",
            Role::Assistant => "assistant",
        };
        messages.push(json!({ "role": role, "content": m.text }));
    }
    messages.push(json!({ "role": "user", "content": text }));
    let mut answer = String::new();
    let stopped = {
        let request = pin!(complete(
            settings,
            api_key,
            &messages,
            &mut answer,
            on_chunk,
            STREAM_IDLE
        ));
        match select(request, pin!(stopped(stop))).await {
            Either::Left((result, _)) => {
                result?;
                false
            }
            Either::Right(_) => true,
        }
    };
    let text = strip_think(&answer);
    if text.is_empty() && !stopped {
        return Err(AppError::Ai("AI returned an empty answer".into()));
    }
    Ok(Reply { text, stopped })
}

/// Streams the completion into `answer`, failing only when the server is silent for `idle`.
/// A server that does not stream answers at once: it either ignores `stream` and returns JSON,
/// or refuses it and gets the request again without it.
async fn complete(
    settings: &AiSettings,
    api_key: Option<&str>,
    messages: &[Value],
    answer: &mut String,
    on_chunk: &mut (dyn FnMut(Chunk) + Send),
    idle: Duration,
) -> Result<()> {
    let idle_error = |e: reqwest::Error| {
        if e.is_timeout() {
            AppError::Ai(format!(
                "AI request failed: the server sent nothing for {idle:?}"
            ))
        } else {
            request_error(e)
        }
    };
    let body = json!({ "model": settings.model, "messages": messages, "stream": true });
    let mut response = send(
        settings,
        api_key,
        "chat/completions",
        Some(&body),
        Some(idle),
    )
    .await
    .map_err(idle_error)?;
    let status = response.status();
    let sse = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("text/event-stream"));
    if !status.is_success() || !sse {
        let reply = match json_reply(response, api_key).await {
            Err(AppError::Ai(e)) if !status.is_success() && e.to_lowercase().contains("stream") => {
                let body = json!({ "model": settings.model, "messages": messages });
                call(settings, api_key, "chat/completions", Some(&body)).await?
            }
            reply => reply?,
        };
        let content = reply
            .pointer("/choices/0/message/content")
            .and_then(Value::as_str)
            .ok_or_else(|| AppError::Ai("AI response did not contain a message".into()))?;
        answer.push_str(content);
        return Ok(());
    }
    let mut events = Sse::default();
    while let Some(bytes) = response.chunk().await.map_err(idle_error)? {
        for data in events.feed(&bytes) {
            if on_event(&data, api_key, answer, on_chunk)? {
                return Ok(());
            }
        }
    }
    match events.finish() {
        Some(data) => on_event(&data, api_key, answer, on_chunk).map(drop),
        None => Ok(()),
    }
}

/// Adds one event of a streamed completion to `answer`; true once the stream says it is done.
fn on_event(
    data: &str,
    api_key: Option<&str>,
    answer: &mut String,
    on_chunk: &mut (dyn FnMut(Chunk) + Send),
) -> Result<bool> {
    if data.trim() == "[DONE]" {
        return Ok(true);
    }
    // Only completion chunks matter; anything else a server interleaves is skipped.
    let Ok(event) = serde_json::from_str::<Value>(data) else {
        return Ok(false);
    };
    if let Some(error) = event.get("error") {
        let detail = error["message"]
            .as_str()
            .map_or_else(|| error.to_string(), str::to_string);
        let detail = redact(detail, api_key);
        return Err(AppError::Ai(format!("AI request failed: {detail}")));
    }
    if let Some(text) = event
        .pointer("/choices/0/delta/content")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
    {
        answer.push_str(text);
        on_chunk(Chunk::Text { text: text.into() });
    }
    Ok(false)
}

/// Splits a `text/event-stream` body into event payloads (`data:` lines joined by newlines),
/// however its bytes were cut into reads.
#[derive(Default)]
struct Sse {
    /// The line still being received.
    line: Vec<u8>,
    /// The event being received.
    data: Option<String>,
}

impl Sse {
    fn feed(&mut self, mut bytes: &[u8]) -> Vec<String> {
        let mut events = Vec::new();
        while let Some(end) = bytes.iter().position(|&b| b == b'\n') {
            self.line.extend_from_slice(&bytes[..end]);
            bytes = &bytes[end + 1..];
            events.extend(sse_line(&mut self.data, &self.line));
            self.line.clear();
        }
        self.line.extend_from_slice(bytes);
        events
    }

    /// The last event, when the body ends without the blank line after it.
    fn finish(&mut self) -> Option<String> {
        let last = sse_line(&mut self.data, &self.line);
        self.line.clear();
        last.or_else(|| self.data.take())
    }
}

/// Adds one line to the event in `data`; a blank line ends the event and returns it.
fn sse_line(data: &mut Option<String>, line: &[u8]) -> Option<String> {
    let line = String::from_utf8_lossy(line.strip_suffix(b"\r").unwrap_or(line));
    if line.is_empty() {
        return data.take();
    }
    // Comments (`: keep-alive`) and the other fields (`event:`, `id:`, `retry:`) carry no text.
    if let Some(value) = line.strip_prefix("data:") {
        let value = value.strip_prefix(' ').unwrap_or(value);
        match data {
            Some(d) => {
                d.push('\n');
                d.push_str(value);
            }
            None => *data = Some(value.to_string()),
        }
    }
    None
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
    let response = send(settings, api_key, path, body, None)
        .await
        .map_err(request_error)?;
    json_reply(response, api_key).await
}

/// `idle`: bound only the connect and each wait for data; `None`: bound the whole request.
async fn send(
    settings: &AiSettings,
    api_key: Option<&str>,
    path: &str,
    body: Option<&Value>,
    idle: Option<Duration>,
) -> reqwest::Result<reqwest::Response> {
    let url = format!("{}/{path}", settings.base_url.trim_end_matches('/'));
    let client = match idle {
        Some(idle) => reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .read_timeout(idle),
        None => reqwest::Client::builder().timeout(REQUEST_TIMEOUT),
    };
    let client = client.build()?;
    let mut request = match body {
        Some(body) => client.post(&url).json(body),
        None => client.get(&url),
    };
    if let Some(key) = api_key.filter(|k| !k.is_empty()) {
        request = request.bearer_auth(key);
    }
    request.send().await
}

/// The reply's JSON, or the server's error message as an error.
async fn json_reply(response: reqwest::Response, api_key: Option<&str>) -> Result<Value> {
    let status = response.status();
    let text = response.text().await.map_err(request_error)?;
    let reply: Option<Value> = serde_json::from_str(&text).ok();
    if !status.is_success() {
        let detail = reply
            .as_ref()
            .and_then(|v| v.pointer("/error/message").and_then(Value::as_str))
            .map_or_else(|| text.chars().take(300).collect(), str::to_string);
        let detail = redact(detail, api_key);
        return Err(AppError::Ai(format!(
            "AI request failed ({status}): {detail}"
        )));
    }
    reply.ok_or_else(|| AppError::Ai("AI response is not JSON".into()))
}

/// The URL is dropped from errors in case the base URL embeds credentials.
fn request_error(e: reqwest::Error) -> AppError {
    AppError::Ai(format!("AI request failed: {}", e.without_url()))
}

/// Some servers echo the credential they rejected.
fn redact(detail: String, api_key: Option<&str>) -> String {
    match api_key.filter(|k| !k.is_empty()) {
        Some(key) => detail.replace(key, "***"),
        None => detail,
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;

    use super::*;

    #[test]
    fn prompt_carries_engine_database_and_schema() {
        let p = system_prompt(
            Kind::Mysql,
            Some("app"),
            "app.users(id bigint, name varchar(50))\n",
        );
        assert!(p.contains("MySQL 8"));
        assert!(system_prompt(Kind::Mariadb, None, "").contains("a MariaDB connection"));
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

        let p = system_prompt(Kind::Sqlite, None, "users(id INTEGER, name TEXT)\n");
        assert!(p.contains("SQLite 3") && p.contains("tagged sql"));
        assert!(p.contains("double quotes") && p.contains("LIMIT"));
        assert!(p.contains("Schema:\nusers(id INTEGER, name TEXT)\n"));

        let p = system_prompt(Kind::Postgres, Some("shop"), "public.users(id integer)\n");
        assert!(p.contains("PostgreSQL") && p.contains("tagged sql"));
        assert!(p.contains("ILIKE") && p.contains("::") && p.contains("jsonb"));
        assert!(p.contains("Schema:\npublic.users(id integer)\n"));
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
    fn schema_is_reused_on_the_same_database_until_a_run() {
        let mut chat = Chat::default();
        assert_eq!(chat.schema(Some("shop")), None);
        chat.keep_schema(Some("shop".into()), "users: id".into());
        assert_eq!(chat.schema(Some("shop")), Some("users: id"));
        assert_eq!(chat.schema(Some("app")), None);
        assert_eq!(chat.schema(None), None);
        chat.attach_result("R".into());
        assert_eq!(chat.schema(Some("shop")), None);
    }

    #[test]
    fn schema_expires_so_new_tables_become_visible() {
        let mut chat = Chat::default();
        chat.keep_schema(Some("shop".into()), "users: id".into());
        let read = Instant::now();
        let soon = read + SCHEMA_TTL / 2;
        assert_eq!(chat.schema_at(Some("shop"), soon), Some("users: id"));
        assert_eq!(chat.schema_at(Some("shop"), read + SCHEMA_TTL * 2), None);
    }

    #[test]
    fn result_notes_are_capped() {
        let rows = (0..60)
            .map(|i| vec![json!(i), json!("x".repeat(300)), Value::Null])
            .collect();
        let result = Ok(Some(QueryResult {
            columns: vec!["id".into(), "blob".into(), "note".into()],
            rows,
            ..Default::default()
        }));
        let note = result_note("SELECT *", Some("shop"), &result, None);
        assert!(note.starts_with("[DBique] The user approved this query and it ran on database shop:\n```\nSELECT *\n```\nIt returned 60 rows:\nid\tblob\tnote\n0\t"));
        // 200 characters per cell, then the 8000-character total cap.
        assert!(note.contains(&format!("{}…\tNULL", "x".repeat(200))));
        assert!(!note.contains(&"x".repeat(201)));
        assert!(note.ends_with("\n… (cut)"));
        assert_eq!(note.chars().count(), 8000 + "\n… (cut)".chars().count());

        let small = Ok(Some(QueryResult {
            columns: vec!["n".into()],
            rows: (0..55).map(|i| vec![json!(i)]).collect(),
            ..Default::default()
        }));
        let note = result_note("q", None, &small, None);
        assert!(note.contains("\n49\n… 5 more rows not shown"));
        assert!(!note.contains("\n50\n"));

        let done = Ok(Some(QueryResult {
            affected: Some(3),
            ..Default::default()
        }));
        assert!(result_note("q", None, &done, None).ends_with("It succeeded: 3 rows affected."));
        let failed = Err(AppError::Query("Unknown table 'x'".into()));
        assert!(result_note("q", None, &failed, None).ends_with("It failed: Unknown table 'x'"));
        assert!(
            result_note("q", None, &Ok(None), None)
                .ends_with("The user stopped it before it finished.")
        );
    }

    #[test]
    fn mongo_result_notes_show_the_table_of_the_documents() {
        let result = Ok(Some(QueryResult {
            columns: vec!["_id".into(), "big".into(), "name".into()],
            documents: Some(vec![
                json!({ "_id": { "$numberInt": "1" }, "big": { "$numberLong": "9007199254740993" } }),
                json!({ "_id": { "$numberInt": "2" }, "name": "b" }),
            ]),
            ..Default::default()
        }));
        let note = result_note("db.c.find()", None, &result, None);
        assert!(
            note.ends_with(
                "It returned 2 rows:\n_id\tbig\tname\n1\t9007199254740993\tNULL\n2\tNULL\tb"
            ),
            "{note}"
        );
    }

    #[test]
    fn withheld_results_keep_their_shape_but_not_their_values() {
        let result = Ok(Some(QueryResult {
            columns: vec!["email".into(), "plan".into()],
            rows: vec![vec![json!("a@b.c"), json!("tier-77")]],
            truncated: true,
            ..Default::default()
        }));
        for (why, reason) in [
            (Withheld::Production, "Production connection"),
            (Withheld::Setting, "turned off sending query results"),
        ] {
            let note = result_note("SELECT email, plan FROM users", None, &result, Some(why));
            assert!(note.contains("It returned 1 rows, more exist with the columns: email, plan."));
            assert!(note.contains(reason), "{note}");
            assert!(
                !note.contains("a@b.c") && !note.contains("tier-77"),
                "{note}"
            );
        }
        // Errors still go: the AI needs them to fix the query.
        let failed = Err(AppError::Query("Unknown table 'x'".into()));
        let note = result_note("q", None, &failed, Some(Withheld::Production));
        assert!(note.ends_with("It failed: Unknown table 'x'"));
    }

    #[test]
    fn stop_reaches_running_turns_only_and_marks_the_history() {
        let turns = Turns::default();
        let mut turn = turns.start("r1");
        assert!(!turns.stop("r2"));
        assert!(turns.stop("r1"));
        assert!(*turn.stop.borrow_and_update());
        drop(turn);
        // A Stop that arrives after the answer ended changes nothing.
        assert!(!turns.stop("r1"));

        let reply = |text: &str, stopped| Reply {
            text: text.into(),
            stopped,
        };
        assert_eq!(reply("SELECT 1;", false).history_text(), "SELECT 1;");
        assert_eq!(
            reply("Let me", true).history_text(),
            "Let me\n\n(Stopped by the user.)"
        );
        assert_eq!(reply("", true).history_text(), "(Stopped by the user.)");
    }

    #[test]
    fn sse_events_survive_any_split_into_reads() {
        let body = ": keep-alive\r\n\r\nevent: message\nid: 7\ndata: first\ndata:second\r\n\r\n\
                    data: {\"text\":\"한글\"}\n\n: ping\n\ndata: [DONE]\n\ndata: tail";
        let expected = ["first\nsecond", "{\"text\":\"한글\"}", "[DONE]", "tail"];
        let bytes = body.as_bytes();
        for cut in 0..=bytes.len() {
            let mut sse = Sse::default();
            let mut events = sse.feed(&bytes[..cut]);
            events.extend(sse.feed(&bytes[cut..]));
            events.extend(sse.finish());
            assert_eq!(events, expected, "cut at {cut}");
        }
        let mut sse = Sse::default();
        let mut events: Vec<String> = bytes
            .iter()
            .flat_map(|b| sse.feed(std::slice::from_ref(b)))
            .collect();
        events.extend(sse.finish());
        assert_eq!(events, expected);
    }

    #[test]
    fn stream_events_build_the_answer() {
        let mut answer = String::new();
        let mut chunks = Vec::new();
        let mut sink = |chunk: Chunk| chunks.push(chunk);
        for data in [
            r#"{"choices":[{"delta":{"role":"assistant"}}]}"#,
            r#"{"choices":[{"delta":{"content":"SELECT"}}]}"#,
            "not json",
            r#"{"choices":[{"delta":{"content":" 1;"},"finish_reason":null}]}"#,
        ] {
            assert!(!on_event(data, None, &mut answer, &mut sink).unwrap());
        }
        assert!(on_event(" [DONE]", None, &mut answer, &mut sink).unwrap());
        let error = on_event(
            r#"{"error":{"message":"bad key sk-1"}}"#,
            Some("sk-1"),
            &mut answer,
            &mut sink,
        );
        assert!(matches!(error, Err(AppError::Ai(m)) if m == "AI request failed: bad key ***"));
        assert_eq!(answer, "SELECT 1;");
        let text = |t: &str| Chunk::Text { text: t.into() };
        assert_eq!(chunks, [text("SELECT"), text(" 1;")]);
    }

    /// A local HTTP server that answers one connection per response, in order, and reports each
    /// request body. Each `\0` in a response is a 100 ms pause. After a `hold` response it waits
    /// for the client to hang up and reports "closed".
    fn fake_server(responses: Vec<(String, bool)>) -> (AiSettings, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let settings = AiSettings {
            base_url: format!("http://{}/v1", listener.local_addr().unwrap()),
            model: "m".into(),
            ..Default::default()
        };
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for (response, hold) in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let mut data = Vec::new();
                let mut buf = [0u8; 4096];
                let body = loop {
                    let n = stream.read(&mut buf).unwrap();
                    data.extend_from_slice(&buf[..n]);
                    let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") else {
                        continue;
                    };
                    let head = String::from_utf8_lossy(&data[..end]).to_lowercase();
                    let len: usize = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .map_or(0, |v| v.trim().parse().unwrap());
                    if data.len() >= end + 4 + len {
                        break String::from_utf8_lossy(&data[end + 4..end + 4 + len]).into_owned();
                    }
                };
                tx.send(body).unwrap();
                for (i, piece) in response.split('\0').enumerate() {
                    if i > 0 {
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    // A client that gave up has hung up.
                    let _ = stream.write_all(piece.as_bytes());
                }
                if hold {
                    while matches!(stream.read(&mut buf), Ok(1..)) {}
                    tx.send("closed".into()).unwrap();
                }
            }
        });
        (settings, rx)
    }

    fn json_response(status: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\
             connection: close\r\n\r\n{body}",
            body.len()
        )
    }

    async fn ask(
        settings: &AiSettings,
        stop: &mut watch::Receiver<bool>,
        on_chunk: &mut (dyn FnMut(Chunk) + Send),
    ) -> Result<Reply> {
        chat(settings, None, "SYSTEM", &[], "count", stop, on_chunk).await
    }

    #[tokio::test]
    async fn openai_streams_and_answers_at_once_when_the_server_does_not_stream() {
        let sse = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n\
                   data: {\"choices\":[{\"delta\":{\"content\":\"<think>hm</think>SELECT\"}}]}\n\n\
                   : keep-alive\n\n\
                   data: {\"choices\":[{\"delta\":{\"content\":\" 1;\"}}]}\n\n\
                   data: [DONE]\n\n";
        let refused = json_response(
            "400 Bad Request",
            r#"{"error":{"message":"Streaming is not supported"}}"#,
        );
        let json = json_response(
            "200 OK",
            r#"{"choices":[{"message":{"content":"SELECT 2;"}}]}"#,
        );
        let (settings, bodies) = fake_server(vec![
            (sse.into(), false),
            (refused, false),
            (json.clone(), false),
            (json, false),
        ]);
        let (_sender, mut stop) = watch::channel(false);
        let mut chunks = Vec::new();
        let mut sink = |chunk: Chunk| chunks.push(chunk);

        let streamed = ask(&settings, &mut stop, &mut sink).await.unwrap();
        // The final answer is cleaned up; the stream showed it as it came.
        assert_eq!(streamed.text, "SELECT 1;");
        assert!(!streamed.stopped);
        let body: Value = serde_json::from_str(&bodies.recv().unwrap()).unwrap();
        assert_eq!(body["stream"], true);
        assert_eq!(body["messages"][1]["content"], "count");

        // Refused: asked again without `stream`.
        let retried = ask(&settings, &mut stop, &mut sink).await.unwrap();
        assert_eq!(retried.text, "SELECT 2;");
        let body: Value = serde_json::from_str(&bodies.recv().unwrap()).unwrap();
        assert_eq!(body["stream"], true);
        let body: Value = serde_json::from_str(&bodies.recv().unwrap()).unwrap();
        assert!(body.get("stream").is_none());

        // Ignored: the JSON answer is taken as it is.
        let whole = ask(&settings, &mut stop, &mut sink).await.unwrap();
        assert_eq!(whole.text, "SELECT 2;");
        let text = |t: &str| Chunk::Text { text: t.into() };
        assert_eq!(chunks, [text("<think>hm</think>SELECT"), text(" 1;")]);
    }

    // The connection is closed by a task of the runtime, which this test's blocking waits leave
    // free only with worker threads.
    #[tokio::test(flavor = "multi_thread")]
    async fn openai_stop_drops_the_request_and_keeps_the_answer_so_far() {
        let partial = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n\
                       data: {\"choices\":[{\"delta\":{\"content\":\"SELECT\"}}]}\n\n";
        let (settings, events) = fake_server(vec![(partial.into(), true)]);
        let (sender, mut stop) = watch::channel(false);
        // The user presses Stop once the first words are in.
        let mut sink = |_: Chunk| {
            sender.send(true).unwrap();
        };
        let reply = ask(&settings, &mut stop, &mut sink).await.unwrap();
        assert_eq!(
            reply,
            Reply {
                text: "SELECT".into(),
                stopped: true
            }
        );
        events.recv().unwrap();
        let closed = events.recv_timeout(Duration::from_secs(5));
        assert_eq!(closed.as_deref(), Ok("closed"));
    }

    #[tokio::test]
    async fn openai_stream_is_bounded_by_silence_not_by_length() {
        let head =
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";
        let piece =
            |n: u32| format!("data: {{\"choices\":[{{\"delta\":{{\"content\":\"{n}\"}}}}]}}\n\n");
        // 8 pieces 100 ms apart take longer than the idle limit in all; a 1 s stall does not pass.
        let steady: Vec<String> = (1..=8).map(piece).collect();
        let steady = format!("{head}{}data: [DONE]\n\n", steady.join("\0"));
        let stalled = format!("{head}{}{}{}", piece(1), "\0".repeat(10), piece(2));
        let (settings, _bodies) = fake_server(vec![(steady, false), (stalled, false)]);
        let messages = [json!({ "role": "user", "content": "count" })];
        let idle = Duration::from_millis(500);

        let mut answer = String::new();
        complete(&settings, None, &messages, &mut answer, &mut |_| {}, idle)
            .await
            .unwrap();
        assert_eq!(answer, "12345678");

        let mut answer = String::new();
        let stalled = complete(&settings, None, &messages, &mut answer, &mut |_| {}, idle).await;
        assert!(
            matches!(&stalled, Err(AppError::Ai(m)) if m.contains("sent nothing for 500ms")),
            "{stalled:?}"
        );
        // What came before the stall stays.
        assert_eq!(answer, "1");
    }
}
