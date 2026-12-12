//! The MongoDB shell's syntax, read into command documents.
//!
//! `db.users.find({age: {$gt: 30}}).sort({name: 1}).limit(10)` becomes the document
//! `{find: "users", filter: …, sort: …, limit: 10}` that `runCommand` takes, so everything
//! after parsing (paging, results, editing, export) deals with one kind of query. Nothing is
//! evaluated: only literals (objects, arrays, strings, numbers, regular expressions and the
//! shell's type constructors) and the call chain of the supported methods are read. A variable,
//! a function or arithmetic is an error that says where it is.
//!
//! Values are built as MongoDB Extended JSON and converted by `Bson::try_from`, the conversion
//! JSON command documents go through, so `{"find": …}` and `db.x.find(…)` give the same types:
//! integers are Int32, Int64 or double by size, and `{"$oid": …}` wrappers work in both.

use mongodb::bson::oid::ObjectId;
use mongodb::bson::{Bson, DateTime, Decimal128, Document};
use serde_json::{Map, Number, Value as Json};

use crate::error::{AppError, Result};

/// One thing the editor can run.
#[derive(Debug, Clone, PartialEq)]
pub enum Statement {
    /// A document for `runCommand`; its first key names the command.
    Command(Document),
    /// `show dbs`.
    ShowDatabases,
    /// `use <db>`: the tab continues in that database.
    Use(String),
    /// `db.getName()`.
    DbName,
}

/// The one statement `text` holds (a trailing `;` is fine).
pub fn parse(text: &str) -> Result<Statement> {
    let mut p = Parser::new(text);
    p.skip_ws()?;
    if p.at_end() {
        return Err(AppError::Invalid("There is nothing to run".into()));
    }
    let statement = p.statement()?;
    p.skip_ws()?;
    while p.peek() == Some(';') {
        p.i += 1;
        p.skip_ws()?;
    }
    match p.peek() {
        None => Ok(statement),
        Some(c) => p.fail(
            p.i,
            format!(
                "unexpected `{c}` after the end of the statement; separate statements with `;` or a blank line"
            ),
        ),
    }
}

/// Every statement of `text`, which may hold several (separated by `;` or just following one
/// another), and the error that stopped the reading, if any. For classifying a whole script.
pub fn parse_all(text: &str) -> (Vec<Statement>, Option<AppError>) {
    let mut p = Parser::new(text);
    let mut statements = Vec::new();
    loop {
        if let Err(e) = p.skip_ws() {
            return (statements, Some(e));
        }
        while p.peek() == Some(';') {
            p.i += 1;
            if let Err(e) = p.skip_ws() {
                return (statements, Some(e));
            }
        }
        if p.at_end() {
            return (statements, None);
        }
        match p.statement() {
            Ok(s) => statements.push(s),
            Err(e) => return (statements, Some(e)),
        }
    }
}

/// An argument: its value and where it starts, for errors about it.
type Arg = (Json, usize);

/// What a collection method returns, which decides what may be chained after it.
#[derive(Clone, Copy)]
enum Kind {
    /// `find`: a cursor with its modifiers.
    Find,
    /// `aggregate`: a cursor with fewer modifiers.
    Aggregate,
    /// `countDocuments`, `distinct`: nothing to chain but `.explain()`.
    Explainable,
    /// Everything else: a result, nothing to chain.
    Plain,
}

const VERBOSITIES: [&str; 3] = ["queryPlanner", "executionStats", "allPlansExecution"];
const METHODS: &str = "find, findOne, aggregate, countDocuments, estimatedDocumentCount, distinct, \
insertOne, insertMany, updateOne, updateMany, replaceOne, deleteOne, deleteMany, createIndex, \
dropIndex, getIndexes";
/// Options of an update or delete that belong to the statement entry, not to the command.
const UPDATE_ENTRY: [&str; 4] = ["upsert", "arrayFilters", "collation", "hint"];
const DELETE_ENTRY: [&str; 2] = ["collation", "hint"];

/// Levels of objects, arrays and calls a value may nest. The reader recurses once per level, so
/// without a limit a pasted `[[[[…` overflows the stack and ends the app. The server refuses
/// documents nested deeper than 200 as well.
const MAX_DEPTH: usize = 200;

struct Parser<'a> {
    src: &'a str,
    /// Byte offset of the next unread character.
    i: usize,
    /// Levels of `value` being read.
    depth: usize,
}

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_' || c == '$'
}

fn is_ident_part(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

impl<'a> Parser<'a> {
    fn new(src: &'a str) -> Self {
        Self {
            src,
            i: 0,
            depth: 0,
        }
    }

    fn peek(&self) -> Option<char> {
        self.src[self.i..].chars().next()
    }

    fn at_end(&self) -> bool {
        self.i >= self.src.len()
    }

    /// An `Invalid` error at byte offset `at`, as `line L, column C: message` (1-based, in characters).
    fn fail<T>(&self, at: usize, message: impl std::fmt::Display) -> Result<T> {
        let before = &self.src[..at];
        let line = before.matches('\n').count() + 1;
        let column = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
        Err(AppError::Invalid(format!(
            "line {line}, column {column}: {message}"
        )))
    }

    /// The next character is not what the grammar allows here.
    fn unexpected<T>(&self, expected: &str) -> Result<T> {
        match self.peek() {
            None => self.fail(
                self.i,
                format!("the text ended where {expected} was expected"),
            ),
            Some(c) if "+-*/%<>=!&|?:".contains(c) => self.fail(
                self.i,
                format!(
                    "unexpected `{c}`: expressions and arithmetic are not supported (expected {expected})"
                ),
            ),
            Some(c) => self.fail(self.i, format!("unexpected `{c}`, expected {expected}")),
        }
    }

    /// Skips whitespace, `//` comments and `/* */` comments.
    fn skip_ws(&mut self) -> Result<()> {
        loop {
            let rest = &self.src[self.i..];
            let trimmed = rest.trim_start();
            self.i += rest.len() - trimmed.len();
            if trimmed.starts_with("//") {
                self.i += trimmed.find('\n').unwrap_or(trimmed.len());
            } else if let Some(inside) = trimmed.strip_prefix("/*") {
                match inside.find("*/") {
                    Some(n) => self.i += n + 4,
                    None => return self.fail(self.i, "unterminated comment"),
                }
            } else {
                return Ok(());
            }
        }
    }

    fn ident(&mut self) -> Option<&'a str> {
        let rest = &self.src[self.i..];
        let mut chars = rest.char_indices();
        if !chars.next().is_some_and(|(_, c)| is_ident_start(c)) {
            return None;
        }
        let end = chars
            .find(|&(_, c)| !is_ident_part(c))
            .map_or(rest.len(), |(n, _)| n);
        self.i += end;
        Some(&rest[..end])
    }

    // ---- Statements ----

    fn statement(&mut self) -> Result<Statement> {
        self.skip_ws()?;
        let at = self.i;
        if self.peek() == Some('{') {
            let map = self.object()?;
            return self.finish(map, at).map(Statement::Command);
        }
        match self.ident() {
            Some("db") => self.db_statement(),
            Some("show") => self.show(),
            Some("use") => self.use_db(),
            Some(other) => self.fail(
                at,
                format!(
                    "`{other}` is not supported: write db.<collection>.<method>(…), show dbs, \
                     show collections, use <db>, or a JSON command document"
                ),
            ),
            None => self.fail(
                at,
                format!(
                    "unexpected `{}`: write db.<collection>.<method>(…), show dbs, show collections, \
                     use <db>, or a JSON command document",
                    self.peek().unwrap_or(' ')
                ),
            ),
        }
    }

    fn show(&mut self) -> Result<Statement> {
        self.skip_ws()?;
        let at = self.i;
        match self.ident() {
            Some("dbs" | "databases") => Ok(Statement::ShowDatabases),
            Some("collections" | "tables") => Ok(Statement::Command(
                mongodb::bson::doc! { "listCollections": 1, "nameOnly": true },
            )),
            _ => self.fail(at, "only `show dbs` and `show collections` are supported"),
        }
    }

    fn use_db(&mut self) -> Result<Statement> {
        self.skip_ws()?;
        let at = self.i;
        let name = match self.peek() {
            Some('\'' | '"') => self.string()?,
            _ => {
                let rest = &self.src[self.i..];
                let end = rest
                    .find(|c: char| c.is_whitespace() || c == ';')
                    .unwrap_or(rest.len());
                self.i += end;
                rest[..end].to_string()
            }
        };
        if name.is_empty() {
            return self.fail(at, "`use` needs a database name, e.g. use shop");
        }
        Ok(Statement::Use(name))
    }

    /// After `db`: `.getName()`, `.runCommand(…)`, `.getCollection(…)`, or `.<collection>.<method>(…)`.
    fn db_statement(&mut self) -> Result<Statement> {
        // Collection name parts: `db.a.b.find()` reads collection `a.b`.
        let mut name: Vec<String> = Vec::new();
        loop {
            self.skip_ws()?;
            match self.peek() {
                Some('.') => {
                    self.i += 1;
                    self.skip_ws()?;
                    let at = self.i;
                    let Some(word) = self.ident() else {
                        return self.fail(at, "expected a collection or method name after `.`");
                    };
                    self.skip_ws()?;
                    if self.peek() != Some('(') {
                        name.push(word.to_string());
                        continue;
                    }
                    let args = self.call_args()?;
                    if !name.is_empty() {
                        return self.collection_call(&name.join("."), word, args, at);
                    }
                    match word {
                        "getCollection" => {
                            name.push(self.name_arg(&args, "db.getCollection", at)?)
                        }
                        "getName" if args.is_empty() => return Ok(Statement::DbName),
                        "getName" => {
                            return self.fail(args[0].1, "db.getName() takes no arguments");
                        }
                        "runCommand" => return self.run_command(&args, at),
                        other => {
                            return self.fail(
                                at,
                                format!(
                                    "`db.{other}()` is not supported: use db.getName(), \
                                     db.runCommand({{…}}), db.getCollection(\"name\") or db.<collection>.<method>()"
                                ),
                            );
                        }
                    }
                }
                Some('[') if name.is_empty() => {
                    self.i += 1;
                    self.skip_ws()?;
                    if !matches!(self.peek(), Some('\'' | '"')) {
                        return self.unexpected("a collection name in quotes");
                    }
                    name.push(self.string()?);
                    self.skip_ws()?;
                    if self.peek() != Some(']') {
                        return self.unexpected("`]`");
                    }
                    self.i += 1;
                }
                _ if name.is_empty() => {
                    return self.unexpected("`.` after `db`, as in db.users.find()");
                }
                _ => {
                    let full = name.join(".");
                    return self.fail(
                        self.i,
                        if name.len() > 1 {
                            format!("`db.{full}` is not a statement: add the call parentheses, as in db.{full}()")
                        } else {
                            format!("`db.{full}` is a collection, not a statement: call a method on it, e.g. db.{full}.find()")
                        },
                    );
                }
            }
        }
    }

    fn name_arg(&self, args: &[Arg], method: &str, at: usize) -> Result<String> {
        match args {
            [(Json::String(s), _)] if !s.is_empty() => Ok(s.clone()),
            _ => self.fail(
                at,
                format!("{method}() takes the collection name as a string"),
            ),
        }
    }

    fn run_command(&self, args: &[Arg], at: usize) -> Result<Statement> {
        match args {
            [(Json::Object(map), pos)] => self.finish(map.clone(), *pos).map(Statement::Command),
            [(Json::String(name), _)] => {
                let mut map = Map::new();
                map.insert(name.clone(), Json::from(1));
                self.finish(map, at).map(Statement::Command)
            }
            _ => self.fail(
                at,
                "db.runCommand() takes a command document, e.g. db.runCommand({ping: 1})",
            ),
        }
    }

    /// `db.<collection>.<method>(args)` and what chains after it.
    fn collection_call(
        &mut self,
        collection: &str,
        method: &str,
        args: Vec<Arg>,
        at: usize,
    ) -> Result<Statement> {
        let (map, kind) = self.build(collection, method, &args, at)?;
        let map = self.chain(map, kind, method)?;
        self.finish(map, at).map(Statement::Command)
    }

    fn arity(&self, args: &[Arg], min: usize, max: usize, usage: &str, at: usize) -> Result<()> {
        if args.len() < min {
            return self.fail(at, format!("{usage} is missing an argument"));
        }
        match args.get(max) {
            Some((_, extra)) => self.fail(*extra, format!("{usage} takes at most {max} arguments")),
            None => Ok(()),
        }
    }

    /// Argument `i` as an object; `None` when it is not given.
    fn object_arg<'x>(
        &self,
        args: &'x [Arg],
        i: usize,
        usage: &str,
        what: &str,
    ) -> Result<Option<&'x Map<String, Json>>> {
        match args.get(i) {
            None => Ok(None),
            Some((Json::Object(map), _)) => Ok(Some(map)),
            Some((_, at)) => self.fail(*at, format!("{usage}: the {what} must be an object")),
        }
    }

    /// Argument `i` as an object, which `arity` has made sure is there.
    fn object_req<'x>(
        &self,
        args: &'x [Arg],
        i: usize,
        usage: &str,
        what: &str,
        at: usize,
    ) -> Result<&'x Map<String, Json>> {
        match self.object_arg(args, i, usage, what)? {
            Some(map) => Ok(map),
            None => self.fail(at, format!("{usage} is missing the {what}")),
        }
    }

    /// The command of `method` and what may chain after it.
    fn build(
        &self,
        collection: &str,
        method: &str,
        args: &[Arg],
        at: usize,
    ) -> Result<(Map<String, Json>, Kind)> {
        let mut cmd = Map::new();
        let mut set = |key: &str, value: Json| cmd.insert(key.to_string(), value);
        let kind = match method {
            "find" | "findOne" => {
                let usage = format!("{method}(filter?, projection?)");
                self.arity(args, 0, 2, &usage, at)?;
                set("find", collection.into());
                let filter = self.object_arg(args, 0, &usage, "filter")?;
                set(
                    "filter",
                    filter
                        .cloned()
                        .map_or_else(|| Json::Object(Map::new()), Json::Object),
                );
                if let Some(projection) = self.object_arg(args, 1, &usage, "projection")? {
                    set("projection", Json::Object(projection.clone()));
                }
                if method == "findOne" {
                    set("limit", 1.into());
                    Kind::Plain
                } else {
                    Kind::Find
                }
            }
            "aggregate" => {
                let usage = "aggregate(pipeline, options?)";
                self.arity(args, 1, 2, usage, at)?;
                let Some((Json::Array(stages), pos)) = args.first() else {
                    return self.fail(
                        args[0].1,
                        format!("{usage}: the pipeline must be an array of stages"),
                    );
                };
                if let Some(bad) = stages.iter().position(|s| !s.is_object()) {
                    return self.fail(*pos, format!("{usage}: stage {} is not an object", bad + 1));
                }
                set("aggregate", collection.into());
                set("pipeline", Json::Array(stages.clone()));
                set("cursor", Json::Object(Map::new()));
                for (key, value) in self
                    .object_arg(args, 1, usage, "options")?
                    .into_iter()
                    .flatten()
                {
                    set(key, value.clone());
                }
                Kind::Aggregate
            }
            "countDocuments" => {
                let usage = "countDocuments(filter?, options?)";
                self.arity(args, 0, 2, usage, at)?;
                set("count", collection.into());
                if let Some(filter) = self.object_arg(args, 0, usage, "filter")? {
                    set("query", Json::Object(filter.clone()));
                }
                for (key, value) in self
                    .object_arg(args, 1, usage, "options")?
                    .into_iter()
                    .flatten()
                {
                    set(key, value.clone());
                }
                Kind::Explainable
            }
            "estimatedDocumentCount" => {
                let usage = "estimatedDocumentCount(options?)";
                self.arity(args, 0, 1, usage, at)?;
                set("count", collection.into());
                for (key, value) in self
                    .object_arg(args, 0, usage, "options")?
                    .into_iter()
                    .flatten()
                {
                    set(key, value.clone());
                }
                Kind::Explainable
            }
            "distinct" => {
                let usage = "distinct(field, filter?, options?)";
                self.arity(args, 1, 3, usage, at)?;
                let Some((Json::String(field), _)) = args.first() else {
                    return self.fail(args[0].1, format!("{usage}: the field must be a string"));
                };
                set("distinct", collection.into());
                set("key", field.clone().into());
                if let Some(filter) = self.object_arg(args, 1, usage, "filter")? {
                    set("query", Json::Object(filter.clone()));
                }
                for (key, value) in self
                    .object_arg(args, 2, usage, "options")?
                    .into_iter()
                    .flatten()
                {
                    set(key, value.clone());
                }
                Kind::Explainable
            }
            "insertOne" => {
                let usage = "insertOne(document, options?)";
                self.arity(args, 1, 2, usage, at)?;
                let document = self.object_req(args, 0, usage, "document", at)?;
                set("insert", collection.into());
                set(
                    "documents",
                    Json::Array(vec![Json::Object(document.clone())]),
                );
                for (key, value) in self
                    .object_arg(args, 1, usage, "options")?
                    .into_iter()
                    .flatten()
                {
                    set(key, value.clone());
                }
                Kind::Plain
            }
            "insertMany" => {
                let usage = "insertMany(documents, options?)";
                self.arity(args, 1, 2, usage, at)?;
                let Some((Json::Array(documents), pos)) = args.first() else {
                    return self.fail(
                        args[0].1,
                        format!("{usage}: the documents must be an array"),
                    );
                };
                if documents.iter().any(|d| !d.is_object()) {
                    return self.fail(*pos, format!("{usage}: every document must be an object"));
                }
                set("insert", collection.into());
                set("documents", Json::Array(documents.clone()));
                for (key, value) in self
                    .object_arg(args, 1, usage, "options")?
                    .into_iter()
                    .flatten()
                {
                    set(key, value.clone());
                }
                Kind::Plain
            }
            "updateOne" | "updateMany" | "replaceOne" => {
                let usage = format!(
                    "{method}(filter, {}, options?)",
                    if method == "replaceOne" {
                        "replacement"
                    } else {
                        "update"
                    }
                );
                self.arity(args, 2, 3, &usage, at)?;
                let filter = self.object_req(args, 0, &usage, "filter", at)?;
                let (change, pos) = &args[1];
                match (method, change) {
                    ("replaceOne", Json::Object(m)) if m.keys().any(|k| k.starts_with('$')) => {
                        return self.fail(*pos, "replaceOne(): the replacement must not contain update operators such as $set; use updateOne()");
                    }
                    ("replaceOne", Json::Object(_)) => {}
                    ("replaceOne", _) => {
                        return self
                            .fail(*pos, format!("{usage}: the replacement must be an object"));
                    }
                    (_, Json::Array(_)) => {}
                    (_, Json::Object(m))
                        if !m.is_empty() && m.keys().all(|k| k.starts_with('$')) => {}
                    _ => {
                        return self.fail(*pos, format!("{method}(): the update must use operators such as $set (or be a pipeline array); to replace a whole document use replaceOne()"));
                    }
                }
                let mut entry = Map::new();
                entry.insert("q".into(), Json::Object(filter.clone()));
                entry.insert("u".into(), change.clone());
                entry.insert("multi".into(), (method == "updateMany").into());
                set("update", collection.into());
                let mut top = Map::new();
                for (key, value) in self
                    .object_arg(args, 2, &usage, "options")?
                    .into_iter()
                    .flatten()
                {
                    if UPDATE_ENTRY.contains(&key.as_str()) {
                        entry.insert(key.clone(), value.clone());
                    } else {
                        top.insert(key.clone(), value.clone());
                    }
                }
                set("updates", Json::Array(vec![Json::Object(entry)]));
                for (key, value) in top {
                    set(&key, value);
                }
                Kind::Plain
            }
            "deleteOne" | "deleteMany" => {
                let usage = format!("{method}(filter, options?)");
                self.arity(args, 1, 2, &usage, at)?;
                let filter = self.object_req(args, 0, &usage, "filter", at)?;
                let mut entry = Map::new();
                entry.insert("q".into(), Json::Object(filter.clone()));
                entry.insert("limit".into(), i32::from(method == "deleteOne").into());
                set("delete", collection.into());
                let mut top = Map::new();
                for (key, value) in self
                    .object_arg(args, 1, &usage, "options")?
                    .into_iter()
                    .flatten()
                {
                    if DELETE_ENTRY.contains(&key.as_str()) {
                        entry.insert(key.clone(), value.clone());
                    } else {
                        top.insert(key.clone(), value.clone());
                    }
                }
                set("deletes", Json::Array(vec![Json::Object(entry)]));
                for (key, value) in top {
                    set(&key, value);
                }
                Kind::Plain
            }
            "createIndex" => {
                let usage = "createIndex(keys, options?)";
                self.arity(args, 1, 2, usage, at)?;
                let keys = self.object_req(args, 0, usage, "keys", at)?;
                if keys.is_empty() {
                    return self.fail(args[0].1, format!("{usage}: the keys must not be empty"));
                }
                let mut index = Map::new();
                index.insert("key".into(), Json::Object(keys.clone()));
                index.insert("name".into(), index_name(keys).into());
                for (key, value) in self
                    .object_arg(args, 1, usage, "options")?
                    .into_iter()
                    .flatten()
                {
                    index.insert(key.clone(), value.clone());
                }
                set("createIndexes", collection.into());
                set("indexes", Json::Array(vec![Json::Object(index)]));
                Kind::Plain
            }
            "dropIndex" => {
                let usage = "dropIndex(name or keys)";
                self.arity(args, 1, 1, usage, at)?;
                if !matches!(args[0].0, Json::String(_) | Json::Object(_)) {
                    return self.fail(
                        args[0].1,
                        format!("{usage}: give the index name or its keys"),
                    );
                }
                set("dropIndexes", collection.into());
                set("index", args[0].0.clone());
                Kind::Plain
            }
            "getIndexes" => {
                self.arity(args, 0, 0, "getIndexes()", at)?;
                set("listIndexes", collection.into());
                Kind::Plain
            }
            other => {
                return self.fail(
                    at,
                    format!("`{other}()` is not supported; the supported methods are {METHODS}"),
                );
            }
        };
        Ok((cmd, kind))
    }

    /// Cursor methods after `find(…)` / `aggregate(…)` fold into the command; `.explain()`
    /// wraps it and ends the chain.
    fn chain(
        &mut self,
        mut cmd: Map<String, Json>,
        kind: Kind,
        base: &str,
    ) -> Result<Map<String, Json>> {
        let mut explained = false;
        loop {
            self.skip_ws()?;
            if self.peek() != Some('.') {
                return Ok(cmd);
            }
            self.i += 1;
            self.skip_ws()?;
            let at = self.i;
            let Some(name) = self.ident() else {
                return self.fail(at, "expected a method name after `.`");
            };
            self.skip_ws()?;
            if self.peek() != Some('(') {
                return self.unexpected("`(` after the method name");
            }
            let args = self.call_args()?;
            if explained {
                return self.fail(at, ".explain() must be the last call of the statement");
            }
            let one = |what: &str| -> Result<&Arg> {
                match args.as_slice() {
                    [arg] => Ok(arg),
                    _ => self.fail(at, format!(".{name}() takes {what}")),
                }
            };
            let object = |arg: &Arg| match arg.0 {
                Json::Object(_) => Ok(arg.0.clone()),
                _ => self.fail(arg.1, format!(".{name}() takes an object")),
            };
            let count = |arg: &Arg| match arg.0.as_i64() {
                Some(n) if n >= 0 => Ok(arg.0.clone()),
                _ => self.fail(arg.1, format!(".{name}() takes a whole number, 0 or more")),
            };
            let cursor = matches!(kind, Kind::Find | Kind::Aggregate);
            match (name, kind) {
                ("toArray" | "pretty", _) if cursor => {
                    if let Some((_, extra)) = args.first() {
                        return self.fail(*extra, format!(".{name}() takes no arguments"));
                    }
                }
                ("explain", Kind::Find | Kind::Aggregate | Kind::Explainable) => {
                    let verbosity = match args.as_slice() {
                        [] | [(Json::Bool(false), _)] => VERBOSITIES[0].to_string(),
                        [(Json::Bool(true), _)] => VERBOSITIES[2].to_string(),
                        [(Json::String(v), _)] if VERBOSITIES.contains(&v.as_str()) => v.clone(),
                        _ => {
                            return self.fail(
                                at,
                                format!(".explain() takes one of {}", VERBOSITIES.join(", ")),
                            );
                        }
                    };
                    let mut wrapped = Map::new();
                    wrapped.insert("explain".into(), Json::Object(std::mem::take(&mut cmd)));
                    wrapped.insert("verbosity".into(), verbosity.into());
                    cmd = wrapped;
                    explained = true;
                }
                ("sort", Kind::Find) => {
                    cmd.insert("sort".into(), object(one("one object")?)?);
                }
                ("project", Kind::Find) => {
                    cmd.insert("projection".into(), object(one("one object")?)?);
                }
                ("min" | "max", Kind::Find) => {
                    cmd.insert(name.into(), object(one("one object")?)?);
                }
                ("limit" | "skip", Kind::Find) => {
                    cmd.insert(name.into(), count(one("one number")?)?);
                }
                ("hint", Kind::Find | Kind::Aggregate) => {
                    let arg = one("an index name or its keys")?;
                    if !matches!(arg.0, Json::String(_) | Json::Object(_)) {
                        return self.fail(arg.1, ".hint() takes an index name or its keys");
                    }
                    cmd.insert("hint".into(), arg.0.clone());
                }
                ("collation", Kind::Find | Kind::Aggregate) => {
                    cmd.insert("collation".into(), object(one("one object")?)?);
                }
                ("maxTimeMS", Kind::Find | Kind::Aggregate) => {
                    cmd.insert("maxTimeMS".into(), count(one("one number")?)?);
                }
                ("batchSize", Kind::Find) => {
                    cmd.insert("batchSize".into(), count(one("one number")?)?);
                }
                ("batchSize", Kind::Aggregate) => {
                    let size = count(one("one number")?)?;
                    if let Some(Json::Object(c)) = cmd.get_mut("cursor") {
                        c.insert("batchSize".into(), size);
                    }
                }
                ("allowDiskUse", Kind::Aggregate) => {
                    let on = match args.as_slice() {
                        [] => true,
                        [(Json::Bool(b), _)] => *b,
                        _ => return self.fail(at, ".allowDiskUse() takes true or false"),
                    };
                    cmd.insert("allowDiskUse".into(), on.into());
                }
                _ => {
                    let allowed = match kind {
                        Kind::Find => {
                            "sort, limit, skip, project, hint, collation, maxTimeMS, batchSize, min, max, explain, toArray"
                        }
                        Kind::Aggregate => {
                            "hint, collation, maxTimeMS, batchSize, allowDiskUse, explain, toArray"
                        }
                        Kind::Explainable => "explain",
                        Kind::Plain => "",
                    };
                    return self.fail(
                        at,
                        if allowed.is_empty() {
                            format!("`.{name}()` cannot follow {base}(): it returns a result, not a cursor")
                        } else {
                            format!("`.{name}()` is not supported after {base}(); the supported calls are {allowed}")
                        },
                    );
                }
            }
        }
    }

    /// The statement's command document, checked and converted from Extended JSON.
    fn finish(&self, mut map: Map<String, Json>, at: usize) -> Result<Document> {
        if map.is_empty() {
            return self.fail(at, "a command needs a name, e.g. {find: \"users\"}");
        }
        // `explain` of an aggregate wants the cursor option the shell leaves out.
        if let Some(Json::Object(inner)) = map.get_mut("explain")
            && inner.contains_key("aggregate")
            && !inner.contains_key("cursor")
        {
            inner.insert("cursor".into(), Json::Object(Map::new()));
        }
        match Bson::try_from(Json::Object(map)) {
            Ok(Bson::Document(document)) => Ok(document),
            Ok(_) => self.fail(at, "a command must be an object, not a single value"),
            Err(e) => self.fail(at, format!("invalid value: {e}")),
        }
    }

    // ---- Values ----

    /// `( value, … )`; the next non-blank character must be the `(`.
    fn call_args(&mut self) -> Result<Vec<Arg>> {
        self.skip_ws()?;
        if self.peek() != Some('(') {
            return self.unexpected("`(`");
        }
        self.i += 1;
        let mut args = Vec::new();
        loop {
            self.skip_ws()?;
            if self.peek() == Some(')') {
                self.i += 1;
                return Ok(args);
            }
            let at = self.i;
            args.push((self.value()?, at));
            self.skip_ws()?;
            match self.peek() {
                Some(',') => self.i += 1,
                Some(')') => {}
                _ => return self.unexpected("`,` or `)`"),
            }
        }
    }

    fn value(&mut self) -> Result<Json> {
        self.skip_ws()?;
        if self.depth >= MAX_DEPTH {
            return self.fail(
                self.i,
                format!("values are nested more than {MAX_DEPTH} levels deep"),
            );
        }
        self.depth += 1;
        let value = self.nested_value();
        self.depth -= 1;
        value
    }

    /// One value; every recursion into another goes through `value`, which counts the levels.
    fn nested_value(&mut self) -> Result<Json> {
        let at = self.i;
        match self.peek() {
            None => self.fail(at, "the text ended where a value was expected"),
            Some('{') => self.object().map(Json::Object),
            Some('[') => self.array(),
            Some('\'' | '"') => self.string().map(Json::String),
            Some('/') => self.regex(),
            Some('`') => self.fail(at, "template strings are not supported; use quotes"),
            Some(c) if c.is_ascii_digit() || matches!(c, '.' | '-' | '+') => self.number(),
            Some(c) if is_ident_start(c) => self.word(),
            Some(c) => self.fail(at, format!("unexpected `{c}` where a value was expected")),
        }
    }

    fn array(&mut self) -> Result<Json> {
        self.i += 1;
        let mut items = Vec::new();
        loop {
            self.skip_ws()?;
            if self.peek() == Some(']') {
                self.i += 1;
                return Ok(Json::Array(items));
            }
            items.push(self.value()?);
            self.skip_ws()?;
            match self.peek() {
                Some(',') => self.i += 1,
                Some(']') => {}
                _ => return self.unexpected("`,` or `]`"),
            }
        }
    }

    fn object(&mut self) -> Result<Map<String, Json>> {
        self.i += 1;
        let mut map = Map::new();
        loop {
            self.skip_ws()?;
            if self.peek() == Some('}') {
                self.i += 1;
                return Ok(map);
            }
            let key_at = self.i;
            let key = match self.peek() {
                Some('\'' | '"') => self.string()?,
                Some(c) if c.is_ascii_digit() => {
                    let rest = &self.src[self.i..];
                    let end = rest
                        .find(|c: char| !c.is_ascii_digit())
                        .unwrap_or(rest.len());
                    self.i += end;
                    rest[..end].to_string()
                }
                _ => match self.ident() {
                    Some(word) => word.to_string(),
                    None => return self.unexpected("a field name or `}`"),
                },
            };
            self.skip_ws()?;
            if self.peek() != Some(':') {
                return match self.peek() {
                    Some(',' | '}') => self.fail(
                        key_at,
                        format!("`{key}` has no value: write {key}: <value> (variables are not supported)"),
                    ),
                    _ => self.unexpected("`:`"),
                };
            }
            self.i += 1;
            let value = self.value()?;
            map.insert(key, value);
            self.skip_ws()?;
            match self.peek() {
                Some(',') => self.i += 1,
                Some('}') => {}
                _ => return self.unexpected("`,` or `}`"),
            }
        }
    }

    /// A quoted string with JavaScript escapes; the cursor is on the opening quote.
    fn string(&mut self) -> Result<String> {
        let start = self.i;
        let quote = self.peek().unwrap_or('"');
        self.i += 1;
        let mut out = String::new();
        loop {
            let Some(c) = self.peek() else {
                return self.fail(start, "unterminated string");
            };
            self.i += c.len_utf8();
            match c {
                c if c == quote => return Ok(out),
                '\n' | '\r' => {
                    return self.fail(start, "unterminated string: a string cannot span lines");
                }
                '\\' => {
                    if let Some(c) = self.escape(start)? {
                        out.push(c);
                    }
                }
                c => out.push(c),
            }
        }
    }

    /// The character after a backslash; `None` for a line continuation.
    fn escape(&mut self, start: usize) -> Result<Option<char>> {
        let Some(c) = self.peek() else {
            return self.fail(start, "unterminated string");
        };
        self.i += c.len_utf8();
        Ok(Some(match c {
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'b' => '\u{8}',
            'f' => '\u{c}',
            'v' => '\u{b}',
            '0' => '\0',
            '\n' => return Ok(None),
            'x' => self.hex_char(2)?,
            'u' => {
                if self.peek() == Some('{') {
                    // 1 to 6 hex digits, `}`, and a code point; anything else is a typo, and
                    // reading on to some later `}` would swallow the text after it.
                    let rest = &self.src[self.i + 1..];
                    let digits = rest.bytes().take_while(u8::is_ascii_hexdigit).count();
                    let code = u32::from_str_radix(&rest[..digits], 16).ok();
                    match code.and_then(char::from_u32) {
                        Some(c) if (1..=6).contains(&digits) && rest[digits..].starts_with('}') => {
                            self.i += digits + 2;
                            c
                        }
                        _ => {
                            return self.fail(
                                self.i,
                                "invalid \\u{…} escape: expected 1 to 6 hexadecimal digits and }",
                            );
                        }
                    }
                } else {
                    let high = self.hex_code(4)?;
                    if (0xd800..0xdc00).contains(&high) && self.src[self.i..].starts_with("\\u") {
                        let save = self.i;
                        self.i += 2;
                        let low = self.hex_code(4)?;
                        if (0xdc00..0xe000).contains(&low) {
                            let code = 0x10000 + ((high - 0xd800) << 10) + (low - 0xdc00);
                            return Ok(Some(char::from_u32(code).unwrap_or('\u{fffd}')));
                        }
                        self.i = save;
                    }
                    char::from_u32(high).unwrap_or('\u{fffd}')
                }
            }
            other => other,
        }))
    }

    fn hex_code(&mut self, digits: usize) -> Result<u32> {
        let rest = &self.src[self.i..];
        let text = rest
            .get(..digits)
            .filter(|t| t.chars().all(|c| c.is_ascii_hexdigit()));
        match text.and_then(|t| u32::from_str_radix(t, 16).ok()) {
            Some(code) => {
                self.i += digits;
                Ok(code)
            }
            None => self.fail(
                self.i,
                format!("expected {digits} hexadecimal digits in the escape"),
            ),
        }
    }

    fn hex_char(&mut self, digits: usize) -> Result<char> {
        Ok(char::from_u32(self.hex_code(digits)?).unwrap_or('\u{fffd}'))
    }

    fn number(&mut self) -> Result<Json> {
        let start = self.i;
        let mut negative = false;
        if let Some(sign @ ('-' | '+')) = self.peek() {
            negative = sign == '-';
            self.i += 1;
            self.skip_ws()?;
        }
        if self.src[self.i..].starts_with("Infinity") {
            self.i += "Infinity".len();
            return Ok(double_text(if negative { "-Infinity" } else { "Infinity" }));
        }
        let from = self.i;
        let digits =
            |p: &Self, at: usize| p.src[at..].bytes().take_while(u8::is_ascii_digit).count();
        let whole = digits(self, self.i);
        self.i += whole;
        let mut integer = self.i > from;
        if self.peek() == Some('.') {
            integer = false;
            self.i += 1;
            let fraction = digits(self, self.i);
            self.i += fraction;
        }
        if self.i == from || &self.src[from..self.i] == "." {
            return self.fail(start, "expected a number");
        }
        if matches!(self.peek(), Some('e' | 'E')) {
            let mut at = self.i + 1;
            if matches!(self.src[at..].chars().next(), Some('+' | '-')) {
                at += 1;
            }
            let exp = digits(self, at);
            if exp == 0 {
                return self.fail(start, "the exponent of the number has no digits");
            }
            integer = false;
            self.i = at + exp;
        }
        if self.peek().is_some_and(is_ident_part) {
            return self.fail(
                start,
                "invalid number: hexadecimal and other number forms are not supported",
            );
        }
        let text = format!(
            "{}{}",
            if negative { "-" } else { "" },
            &self.src[from..self.i]
        );
        if integer && let Ok(n) = text.parse::<i64>() {
            return Ok(Json::from(n));
        }
        match text.parse::<f64>().ok().and_then(Number::from_f64) {
            Some(n) => Ok(Json::Number(n)),
            None => self.fail(start, "the number is out of range"),
        }
    }

    /// A regular expression literal `/pattern/flags`, as BSON's regular expression type.
    fn regex(&mut self) -> Result<Json> {
        let start = self.i;
        self.i += 1;
        let mut pattern = String::new();
        let mut class = false;
        loop {
            let Some(c) = self.peek() else {
                return self.fail(start, "unterminated regular expression");
            };
            self.i += c.len_utf8();
            match c {
                '\n' | '\r' => return self.fail(start, "unterminated regular expression"),
                '\\' => {
                    let Some(next) = self.peek() else {
                        return self.fail(start, "unterminated regular expression");
                    };
                    self.i += next.len_utf8();
                    pattern.push('\\');
                    pattern.push(next);
                }
                '[' => {
                    class = true;
                    pattern.push(c);
                }
                ']' => {
                    class = false;
                    pattern.push(c);
                }
                '/' if !class => break,
                c => pattern.push(c),
            }
        }
        let rest = &self.src[self.i..];
        let end = rest
            .find(|c: char| !c.is_ascii_alphabetic())
            .unwrap_or(rest.len());
        let mut flags: Vec<char> = rest[..end].chars().collect();
        self.i += end;
        if let Some(bad) = flags.iter().find(|f| !"imsxlu".contains(**f)) {
            return self.fail(
                start,
                format!("the regular expression flag `{bad}` is not supported by MongoDB; use i, m, s, x or u"),
            );
        }
        // BSON wants the options in alphabetical order.
        flags.sort_unstable();
        flags.dedup();
        Ok(serde_json::json!({
            "$regularExpression": { "pattern": pattern, "options": flags.into_iter().collect::<String>() }
        }))
    }

    /// `true`, `null`, `ObjectId(…)`, `new Date(…)` and the like; any other name is a variable.
    fn word(&mut self) -> Result<Json> {
        let at = self.i;
        let Some(name) = self.ident() else {
            return self.fail(at, "expected a value");
        };
        match name {
            "true" => return Ok(Json::Bool(true)),
            "false" => return Ok(Json::Bool(false)),
            "null" | "undefined" => return Ok(Json::Null),
            "NaN" => return Ok(double_text("NaN")),
            "Infinity" => return Ok(double_text("Infinity")),
            "new" => {
                self.skip_ws()?;
                let type_at = self.i;
                let Some(ctor) = self.ident() else {
                    return self.fail(type_at, "expected a type name after `new`");
                };
                let save = self.i;
                self.skip_ws()?;
                let args = if self.peek() == Some('(') {
                    self.call_args()?
                } else {
                    self.i = save;
                    Vec::new()
                };
                return self.constructor(ctor, args, type_at);
            }
            _ => {}
        }
        let save = self.i;
        self.skip_ws()?;
        if self.peek() == Some('(') {
            let args = self.call_args()?;
            return self.constructor(name, args, at);
        }
        self.i = save;
        self.fail(
            at,
            format!(
                "`{name}` is not a value: variables, functions and expressions are not supported; write the value itself"
            ),
        )
    }

    /// The shell's type constructors, as Extended JSON.
    fn constructor(&self, name: &str, args: Vec<Arg>, at: usize) -> Result<Json> {
        let bad = |what: &str| -> Result<Json> { self.fail(at, format!("{name}() {what}")) };
        match (name, args.as_slice()) {
            ("ObjectId", []) => Ok(serde_json::json!({ "$oid": ObjectId::new().to_hex() })),
            ("ObjectId", [(Json::String(s), pos)]) => match ObjectId::parse_str(s) {
                Ok(id) => Ok(serde_json::json!({ "$oid": id.to_hex() })),
                Err(_) => self.fail(*pos, "ObjectId() takes 24 hexadecimal characters"),
            },
            ("ObjectId", _) => bad("takes one argument: a 24-character hex string"),
            ("ISODate" | "Date", []) => Ok(date_json(DateTime::now().timestamp_millis())),
            ("ISODate" | "Date", [(Json::String(s), pos)]) => match iso_millis(s) {
                Some(ms) => Ok(date_json(ms)),
                None => self.fail(*pos, format!("`{s}` is not an ISO 8601 date such as 2024-01-31 or 2024-01-31T10:00:00Z")),
            },
            ("ISODate" | "Date", [(Json::Number(n), pos)]) => match n.as_i64() {
                Some(ms) => Ok(date_json(ms)),
                None => self.fail(*pos, format!("{name}() takes milliseconds as a whole number")),
            },
            ("ISODate" | "Date", _) => bad("takes an ISO 8601 string or milliseconds"),
            ("NumberLong" | "Long", [arg]) => {
                let n = self.whole(arg, name)?;
                Ok(serde_json::json!({ "$numberLong": n.to_string() }))
            }
            ("NumberInt" | "Int32", [arg]) => {
                let n = self.whole(arg, name)?;
                if i32::try_from(n).is_err() {
                    return self.fail(arg.1, format!("{name}() takes a number within the 32-bit range"));
                }
                Ok(serde_json::json!({ "$numberInt": n.to_string() }))
            }
            ("NumberLong" | "Long" | "NumberInt" | "Int32", _) => bad("takes one argument"),
            ("Double", [(Json::Number(n), _)]) => {
                Ok(double_text(&n.as_f64().unwrap_or_default().to_string()))
            }
            ("Double", _) => bad("takes one number"),
            ("NumberDecimal" | "Decimal128", [(value, pos)]) => {
                let text = match value {
                    Json::String(s) => s.clone(),
                    Json::Number(n) => n.to_string(),
                    _ => return self.fail(*pos, format!("{name}() takes a string such as \"1.25\"")),
                };
                if text.parse::<Decimal128>().is_err() {
                    return self.fail(*pos, format!("`{text}` is not a valid decimal number"));
                }
                Ok(serde_json::json!({ "$numberDecimal": text }))
            }
            ("NumberDecimal" | "Decimal128", _) => bad("takes one argument"),
            ("UUID", []) => Ok(serde_json::json!({ "$uuid": uuid::Uuid::new_v4().to_string() })),
            ("UUID", [(Json::String(s), pos)]) => match uuid::Uuid::parse_str(s) {
                Ok(id) => Ok(serde_json::json!({ "$uuid": id.to_string() })),
                Err(_) => self.fail(*pos, "UUID() takes a UUID such as \"123e4567-e89b-12d3-a456-426614174000\""),
            },
            ("UUID", _) => bad("takes one argument: a UUID string"),
            ("Timestamp", [t, i]) => {
                let (t_value, i_value) = (self.whole(t, name)?, self.whole(i, name)?);
                match (u32::try_from(t_value), u32::try_from(i_value)) {
                    (Ok(t), Ok(i)) => Ok(serde_json::json!({ "$timestamp": { "t": t, "i": i } })),
                    _ => self.fail(at, "Timestamp() takes two numbers between 0 and 4294967295"),
                }
            }
            ("Timestamp", _) => bad("takes two arguments: seconds and an increment"),
            ("BinData", [sub, (Json::String(data), _)]) => {
                match u8::try_from(self.whole(sub, name)?) {
                    Ok(sub) => Ok(serde_json::json!({ "$binary": { "base64": data, "subType": format!("{sub:02x}") } })),
                    Err(_) => self.fail(sub.1, "BinData() takes a subtype between 0 and 255"),
                }
            }
            ("BinData", _) => bad("takes a subtype number and a base64 string"),
            ("MinKey", []) => Ok(serde_json::json!({ "$minKey": 1 })),
            ("MaxKey", []) => Ok(serde_json::json!({ "$maxKey": 1 })),
            ("MinKey" | "MaxKey", _) => bad("takes no arguments"),
            _ => self.fail(
                at,
                format!(
                    "`{name}(…)` is not supported: only literal values and ObjectId, ISODate, Date, \
                     NumberLong, NumberInt, NumberDecimal, UUID, Timestamp, BinData, MinKey and MaxKey are"
                ),
            ),
        }
    }

    /// A whole number given as a number or as a string of digits.
    fn whole(&self, (value, at): &Arg, name: &str) -> Result<i64> {
        let n = match value {
            Json::Number(n) => n.as_i64(),
            Json::String(s) => s.trim().parse().ok(),
            _ => None,
        };
        match n {
            Some(n) => Ok(n),
            None => self.fail(
                *at,
                format!("{name}() takes a whole number or a string of digits"),
            ),
        }
    }
}

fn double_text(text: &str) -> Json {
    serde_json::json!({ "$numberDouble": text })
}

fn date_json(millis: i64) -> Json {
    serde_json::json!({ "$date": { "$numberLong": millis.to_string() } })
}

/// `a_1_b_-1`, the name the shell gives an index without one.
fn index_name(keys: &Map<String, Json>) -> String {
    keys.iter()
        .map(|(field, direction)| match direction {
            Json::String(s) => format!("{field}_{s}"),
            other => format!("{field}_{other}"),
        })
        .collect::<Vec<_>>()
        .join("_")
}

/// Milliseconds since the epoch of an ISO 8601 date or date-time. Without a time zone the time
/// is UTC, like the shell's `ISODate()`. `2024-01-31`, `2024-01-31T10:00`, `2024-01-31 10:00:00.5+09:00`.
fn iso_millis(text: &str) -> Option<i64> {
    let text = text.trim();
    let (date, time) = match text.split_once(['T', ' ']) {
        Some((date, time)) => (date, Some(time)),
        None => (text, None),
    };
    let date_ok = date.len() == 10
        && date.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 4 | 7) {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        });
    if !date_ok {
        return None;
    }
    let mut full = format!("{date}T");
    match time {
        None => full.push_str("00:00:00Z"),
        Some(time) => {
            // Split the zone (`Z`, `+09:00`, `+0900`) from the clock.
            let (clock, zone) = match time.find(['Z', '+', '-']) {
                Some(n) => (&time[..n], &time[n..]),
                None => (time, "Z"),
            };
            let parts = clock.split(':').count();
            full.push_str(clock);
            if parts == 2 {
                full.push_str(":00");
            }
            // `is_ascii`: the slice below cuts inside a character otherwise.
            if zone.len() == 5 && zone.is_ascii() && !zone.contains(':') && zone != "Z" {
                full.push_str(&format!("{}:{}", &zone[..3], &zone[3..]));
            } else {
                full.push_str(zone);
            }
        }
    }
    DateTime::parse_rfc3339_str(full)
        .ok()
        .map(DateTime::timestamp_millis)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mongodb::bson::{doc, oid::ObjectId};

    fn command(text: &str) -> Document {
        match parse(text) {
            Ok(Statement::Command(d)) => d,
            other => panic!("{text}: {other:?}"),
        }
    }

    fn error(text: &str) -> String {
        match parse(text) {
            Err(AppError::Invalid(m)) => m,
            other => panic!("{text}: expected an error, got {other:?}"),
        }
    }

    #[test]
    fn find_with_filter_projection_and_chain() {
        assert_eq!(
            command(
                "db.users.find({age: {$gt: 30}}, {name: 1, _id: 0}).sort({name: 1}).limit(10).skip(5)"
            ),
            doc! {
                "find": "users",
                "filter": { "age": { "$gt": 30 } },
                "projection": { "name": 1, "_id": 0 },
                "sort": { "name": 1 },
                "limit": 10,
                "skip": 5,
            }
        );
        assert_eq!(
            command("db.users.find()"),
            doc! { "find": "users", "filter": {} }
        );
        // `.project()` and the other cursor calls, across lines and with a trailing `;`.
        assert_eq!(
            command(
                "db.users.find({a: 1})\n  .project({a: 1})\n  .hint({a: 1})\n  .maxTimeMS(500)\n  .collation({locale: 'en'}).toArray();"
            ),
            doc! {
                "find": "users",
                "filter": { "a": 1 },
                "projection": { "a": 1 },
                "hint": { "a": 1 },
                "maxTimeMS": 500,
                "collation": { "locale": "en" },
            }
        );
    }

    #[test]
    fn find_one_is_a_find_with_limit_one() {
        assert_eq!(
            command("db.users.findOne({name: 'a'}, {name: 1})"),
            doc! { "find": "users", "filter": { "name": "a" }, "projection": { "name": 1 }, "limit": 1 }
        );
    }

    #[test]
    fn aggregate_takes_a_pipeline_and_options() {
        assert_eq!(
            command(
                "db.orders.aggregate([{$match: {a: 1}}, {$group: {_id: '$b', n: {$sum: 1}}}], {allowDiskUse: true})"
            ),
            doc! {
                "aggregate": "orders",
                "pipeline": [{ "$match": { "a": 1 } }, { "$group": { "_id": "$b", "n": { "$sum": 1 } } }],
                "cursor": {},
                "allowDiskUse": true,
            }
        );
        assert_eq!(
            command("db.orders.aggregate([]).batchSize(5).allowDiskUse().maxTimeMS(9)"),
            doc! {
                "aggregate": "orders",
                "pipeline": [],
                "cursor": { "batchSize": 5 },
                "allowDiskUse": true,
                "maxTimeMS": 9,
            }
        );
    }

    #[test]
    fn counts_and_distinct() {
        assert_eq!(command("db.c.countDocuments()"), doc! { "count": "c" });
        assert_eq!(
            command("db.c.countDocuments({a: 1}, {limit: 5})"),
            doc! { "count": "c", "query": { "a": 1 }, "limit": 5 }
        );
        assert_eq!(
            command("db.c.estimatedDocumentCount()"),
            doc! { "count": "c" }
        );
        assert_eq!(
            command("db.c.distinct('city', {age: {$gte: 18}})"),
            doc! { "distinct": "c", "key": "city", "query": { "age": { "$gte": 18 } } }
        );
        assert_eq!(
            command("db.c.distinct('city')"),
            doc! { "distinct": "c", "key": "city" }
        );
    }

    #[test]
    fn inserts() {
        assert_eq!(
            command("db.c.insertOne({a: 1})"),
            doc! { "insert": "c", "documents": [{ "a": 1 }] }
        );
        assert_eq!(
            command("db.c.insertMany([{a: 1}, {a: 2}], {ordered: false})"),
            doc! { "insert": "c", "documents": [{ "a": 1 }, { "a": 2 }], "ordered": false }
        );
        assert!(error("db.c.insertMany({a: 1})").contains("must be an array"));
        assert!(error("db.c.insertMany([1])").contains("every document must be an object"));
    }

    #[test]
    fn updates_replace_and_deletes() {
        assert_eq!(
            command("db.c.updateOne({a: 1}, {$set: {b: 2}})"),
            doc! { "update": "c", "updates": [{ "q": { "a": 1 }, "u": { "$set": { "b": 2 } }, "multi": false }] }
        );
        assert_eq!(
            command(
                "db.c.updateMany({a: 1}, {$inc: {n: 1}}, {upsert: true, writeConcern: {w: 1}})"
            ),
            doc! {
                "update": "c",
                "updates": [{ "q": { "a": 1 }, "u": { "$inc": { "n": 1 } }, "multi": true, "upsert": true }],
                "writeConcern": { "w": 1 },
            }
        );
        // A pipeline update.
        assert_eq!(
            command("db.c.updateOne({}, [{$set: {a: 1}}])"),
            doc! { "update": "c", "updates": [{ "q": {}, "u": [{ "$set": { "a": 1 } }], "multi": false }] }
        );
        assert_eq!(
            command("db.c.replaceOne({a: 1}, {b: 2}, {upsert: true})"),
            doc! { "update": "c", "updates": [{ "q": { "a": 1 }, "u": { "b": 2 }, "multi": false, "upsert": true }] }
        );
        assert_eq!(
            command("db.c.deleteOne({a: 1})"),
            doc! { "delete": "c", "deletes": [{ "q": { "a": 1 }, "limit": 1 }] }
        );
        assert_eq!(
            command("db.c.deleteMany({}, {collation: {locale: 'en'}})"),
            doc! { "delete": "c", "deletes": [{ "q": {}, "limit": 0, "collation": { "locale": "en" } }] }
        );
    }

    #[test]
    fn an_update_without_operators_is_refused_like_the_shell_does() {
        // Sent as a command it would replace the whole document.
        assert!(error("db.c.updateOne({a: 1}, {b: 2})").contains("replaceOne()"));
        assert!(error("db.c.updateMany({a: 1}, {})").contains("operators"));
        assert!(
            error("db.c.replaceOne({a: 1}, {$set: {b: 2}})")
                .contains("must not contain update operators")
        );
        assert!(error("db.c.deleteMany()").contains("missing an argument"));
    }

    #[test]
    fn indexes() {
        assert_eq!(
            command("db.c.createIndex({a: 1, b: -1}, {unique: true})"),
            doc! { "createIndexes": "c", "indexes": [{ "key": { "a": 1, "b": -1 }, "name": "a_1_b_-1", "unique": true }] }
        );
        assert_eq!(
            command("db.c.createIndex({t: 'text'}, {name: 'search'})"),
            doc! { "createIndexes": "c", "indexes": [{ "key": { "t": "text" }, "name": "search" }] }
        );
        assert_eq!(
            command("db.c.dropIndex('a_1')"),
            doc! { "dropIndexes": "c", "index": "a_1" }
        );
        assert_eq!(
            command("db.c.dropIndex({a: 1})"),
            doc! { "dropIndexes": "c", "index": { "a": 1 } }
        );
        assert_eq!(command("db.c.getIndexes()"), doc! { "listIndexes": "c" });
    }

    #[test]
    fn collections_by_name_and_database_commands() {
        let expected = doc! { "find": "my-coll", "filter": {} };
        assert_eq!(command("db.getCollection('my-coll').find()"), expected);
        assert_eq!(command("db['my-coll'].find()"), expected);
        // Dotted names, written either way.
        let dotted = doc! { "find": "system.users", "filter": {} };
        assert_eq!(command("db.system.users.find()"), dotted);
        assert_eq!(command("db.getCollection(\"system.users\").find()"), dotted);
        assert_eq!(
            command("db.getCollection('a').b.find()"),
            doc! { "find": "a.b", "filter": {} }
        );
        assert_eq!(command("db.runCommand({ping: 1})"), doc! { "ping": 1 });
        assert_eq!(command("db.runCommand('ping')"), doc! { "ping": 1 });
        assert_eq!(parse("db.getName()").unwrap(), Statement::DbName);
        assert!(error("db.runCommand({})").contains("needs a name"));
    }

    #[test]
    fn show_and_use() {
        assert_eq!(parse("show dbs").unwrap(), Statement::ShowDatabases);
        assert_eq!(parse("show databases;").unwrap(), Statement::ShowDatabases);
        assert_eq!(
            command("show collections"),
            doc! { "listCollections": 1, "nameOnly": true }
        );
        assert_eq!(parse("use shop").unwrap(), Statement::Use("shop".into()));
        assert_eq!(parse("use my-db;").unwrap(), Statement::Use("my-db".into()));
        assert_eq!(
            parse("use 'odd name'").unwrap(),
            Statement::Use("odd name".into())
        );
        assert!(error("show users").contains("only `show dbs`"));
        assert!(error("use").contains("database name"));
    }

    #[test]
    fn json_command_documents_pass_through_with_the_same_types() {
        let json = r#"{"find": "users", "filter": {"_id": {"$oid": "65a1b2c3d4e5f60718293a4b"}}, "limit": 50}"#;
        assert_eq!(
            command(json),
            doc! {
                "find": "users",
                "filter": { "_id": ObjectId::parse_str("65a1b2c3d4e5f60718293a4b").unwrap() },
                "limit": 50,
            }
        );
        // The shell form gives the very same document.
        assert_eq!(
            command("db.users.find({_id: ObjectId('65a1b2c3d4e5f60718293a4b')}).limit(50)"),
            command(json)
        );
        // Relaxed objects work as commands too.
        assert_eq!(command("{find: 'users'}"), doc! { "find": "users" });
        // Extended JSON wrappers inside shell arguments.
        assert_eq!(
            command(r#"db.c.find({n: {"$numberLong": "5"}})"#),
            doc! { "find": "c", "filter": { "n": 5_i64 } }
        );
        assert!(error("{}").contains("needs a name"));
        assert!(error("[1]").contains("unexpected `[`"));
    }

    #[test]
    fn explain_wraps_the_command() {
        assert_eq!(
            command("db.c.find({a: 1}).explain('executionStats')"),
            doc! { "explain": { "find": "c", "filter": { "a": 1 } }, "verbosity": "executionStats" }
        );
        assert_eq!(
            command("db.c.aggregate([{$match: {}}]).explain()"),
            doc! {
                "explain": { "aggregate": "c", "pipeline": [{ "$match": {} }], "cursor": {} },
                "verbosity": "queryPlanner",
            }
        );
        assert_eq!(
            command("db.c.countDocuments({a: 1}).explain(true)"),
            doc! { "explain": { "count": "c", "query": { "a": 1 } }, "verbosity": "allPlansExecution" }
        );
        // A JSON explain of an aggregate gets the cursor option the server wants.
        assert_eq!(
            command(
                r#"{"explain": {"aggregate": "c", "pipeline": []}, "verbosity": "queryPlanner"}"#
            ),
            doc! { "explain": { "aggregate": "c", "pipeline": [], "cursor": {} }, "verbosity": "queryPlanner" }
        );
        assert!(error("db.c.find().explain().limit(1)").contains("last call"));
        assert!(error("db.c.find().explain('loud')").contains("queryPlanner"));
    }

    fn only(literal: &str) -> Bson {
        command(&format!("db.c.find({{v: {literal}}})"))
            .get_document("filter")
            .unwrap()
            .get("v")
            .unwrap()
            .clone()
    }

    #[test]
    fn numbers_are_int32_int64_or_double_by_size() {
        assert_eq!(only("5"), Bson::Int32(5));
        assert_eq!(only("-5"), Bson::Int32(-5));
        assert_eq!(only("+7"), Bson::Int32(7));
        assert_eq!(only("2147483647"), Bson::Int32(i32::MAX));
        assert_eq!(only("2147483648"), Bson::Int64(2_147_483_648));
        assert_eq!(only("-2147483649"), Bson::Int64(-2_147_483_649));
        assert_eq!(only("9223372036854775807"), Bson::Int64(i64::MAX));
        // Beyond Int64, and anything with a fraction or exponent, is a double.
        assert_eq!(
            only("9223372036854775808"),
            Bson::Double(9_223_372_036_854_775_808.0)
        );
        assert_eq!(only("1.5"), Bson::Double(1.5));
        assert_eq!(only(".5"), Bson::Double(0.5));
        assert_eq!(only("1.0"), Bson::Double(1.0));
        assert_eq!(only("1e3"), Bson::Double(1000.0));
        assert_eq!(only("-2.5E-2"), Bson::Double(-0.025));
        assert!(matches!(only("NaN"), Bson::Double(d) if d.is_nan()));
        assert_eq!(only("Infinity"), Bson::Double(f64::INFINITY));
        assert_eq!(only("-Infinity"), Bson::Double(f64::NEG_INFINITY));
        assert!(error("db.c.find({v: 12abc})").contains("invalid number"));
        assert!(error("db.c.find({v: 0x1F})").contains("invalid number"));
        assert!(error("db.c.find({v: 1e})").contains("exponent"));
    }

    #[test]
    fn scalars_and_strings() {
        assert_eq!(only("true"), Bson::Boolean(true));
        assert_eq!(only("false"), Bson::Boolean(false));
        assert_eq!(only("null"), Bson::Null);
        assert_eq!(only("undefined"), Bson::Null);
        assert_eq!(only("'it\\'s'"), Bson::String("it's".into()));
        assert_eq!(
            only(r#""a\"b\n\t\\ \u00e9 \x41 \u{1F600} \ud83d\ude00""#),
            Bson::String("a\"b\n\t\\ é A 😀 😀".into())
        );
        assert_eq!(only("'日本語'"), Bson::String("日本語".into()));
        assert!(error("db.c.find({v: 'open})").contains("unterminated string"));
        assert!(error("db.c.find({v: 'a\nb'})").contains("cannot span lines"));
        assert_eq!(only(r#""\u{41}\u{0}""#), Bson::String("A\0".into()));
        // A `\u{…}` that is not 1 to 6 hex digits and `}` naming a code point is an error, never
        // a read up to some later `}`.
        for bad in [
            r#""\u{zz}""#,
            r#""\u{1F600", b: "}""#,
            r#""\u{}""#,
            r#""\u{0000041}""#,
            r#""\u{D800}""#,
            r#""\u{110000}""#,
        ] {
            let message = error(&format!("db.c.find({{a: {bad}}})"));
            assert!(message.contains(r"\u{…}"), "{bad}: {message}");
        }
    }

    #[test]
    fn keys_may_be_bare_quoted_or_numbers() {
        assert_eq!(
            command("db.c.find({a: 1, 'b c': 2, \"d\": 3, $e: 4, _f$: 5, 6: 7,})")
                .get_document("filter")
                .unwrap()
                .keys()
                .collect::<Vec<_>>(),
            ["a", "b c", "d", "$e", "_f$", "6"]
        );
    }

    #[test]
    fn regular_expressions() {
        assert_eq!(
            only("/^ab+c/i"),
            Bson::RegularExpression(mongodb::bson::Regex {
                pattern: "^ab+c".into(),
                options: "i".into()
            })
        );
        // A slash inside a class or escaped does not end it; flags come out sorted.
        assert_eq!(
            only(r"/a[/]b\/c/smi"),
            Bson::RegularExpression(mongodb::bson::Regex {
                pattern: r"a[/]b\/c".into(),
                options: "ims".into()
            })
        );
        assert!(error("db.c.find({v: /abc/g})").contains("flag `g`"));
        assert!(error("db.c.find({v: /abc})").contains("unterminated regular expression"));
    }

    #[test]
    fn type_constructors() {
        let id = "65a1b2c3d4e5f60718293a4b";
        assert_eq!(
            only(&format!("ObjectId('{id}')")),
            Bson::ObjectId(ObjectId::parse_str(id).unwrap())
        );
        assert_eq!(
            only(&format!("new ObjectId('{id}')")),
            only(&format!("ObjectId(\"{id}\")"))
        );
        assert!(matches!(only("ObjectId()"), Bson::ObjectId(_)));
        assert!(error("db.c.find({v: ObjectId('zz')})").contains("24 hexadecimal"));
        assert_eq!(
            only("NumberLong('9007199254740993')"),
            Bson::Int64(9_007_199_254_740_993)
        );
        assert_eq!(only("NumberLong(5)"), Bson::Int64(5));
        assert_eq!(only("Long(\"-5\")"), Bson::Int64(-5));
        assert_eq!(only("NumberInt('7')"), Bson::Int32(7));
        assert_eq!(only("Int32(7)"), Bson::Int32(7));
        assert!(error("db.c.find({v: NumberInt(3000000000)})").contains("32-bit"));
        assert_eq!(only("Double(5)"), Bson::Double(5.0));
        assert_eq!(
            only("NumberDecimal('1.25')"),
            Bson::Decimal128("1.25".parse().unwrap())
        );
        assert!(error("db.c.find({v: NumberDecimal('abc')})").contains("not a valid decimal"));
        assert_eq!(
            only("UUID('123e4567-e89b-12d3-a456-426614174000')"),
            Bson::Binary(mongodb::bson::Binary {
                subtype: mongodb::bson::spec::BinarySubtype::Uuid,
                bytes: vec![
                    0x12, 0x3e, 0x45, 0x67, 0xe8, 0x9b, 0x12, 0xd3, 0xa4, 0x56, 0x42, 0x66, 0x14,
                    0x17, 0x40, 0x00
                ],
            })
        );
        assert!(matches!(only("UUID()"), Bson::Binary(_)));
        assert_eq!(
            only("Timestamp(1700000000, 3)"),
            Bson::Timestamp(mongodb::bson::Timestamp {
                time: 1_700_000_000,
                increment: 3
            })
        );
        assert_eq!(
            only("BinData(0, 'AQID')"),
            Bson::Binary(mongodb::bson::Binary {
                subtype: mongodb::bson::spec::BinarySubtype::Generic,
                bytes: vec![1, 2, 3],
            })
        );
        assert_eq!(only("MinKey()"), Bson::MinKey);
        assert_eq!(only("MaxKey()"), Bson::MaxKey);
    }

    #[test]
    fn dates_in_every_spelling() {
        let at = |ms: i64| Bson::DateTime(DateTime::from_millis(ms));
        let new_year = 1_704_067_200_000;
        assert_eq!(only("ISODate('2024-01-01')"), at(new_year));
        assert_eq!(only("ISODate('2024-01-01T00:00:00Z')"), at(new_year));
        assert_eq!(only("new Date('2024-01-01T00:00:00')"), at(new_year));
        assert_eq!(only("new Date('2024-01-01T00:00')"), at(new_year));
        assert_eq!(only("new Date('2024-01-01 09:00:00+09:00')"), at(new_year));
        assert_eq!(
            only("new Date('2024-01-01T09:00:00.500+0900')"),
            at(new_year + 500)
        );
        assert_eq!(only("new Date('2023-12-31T19:00:00-05:00')"), at(new_year));
        assert_eq!(only("new Date(1704067200000)"), at(new_year));
        assert_eq!(only("ISODate(0)"), at(0));
        assert!(matches!(only("new Date()"), Bson::DateTime(_)));
        assert!(matches!(only("ISODate()"), Bson::DateTime(_)));
        assert!(error("db.c.find({v: ISODate('yesterday')})").contains("not an ISO 8601 date"));
        assert!(error("db.c.find({v: ISODate('2024-13-45')})").contains("not an ISO 8601 date"));
        // A zone whose third byte falls inside a multi-byte character is an error, not a panic.
        for zone in ["+한0", "-0한", "+9한0"] {
            assert_eq!(
                iso_millis(&format!("2024-01-01T10:00{zone}")),
                None,
                "{zone}"
            );
        }
    }

    #[test]
    fn comments_whitespace_and_trailing_commas() {
        let text = "// the filter\ndb.users.find( /* all adults */ {\n  age: {$gte: 18,}, // years\n  tags: ['a', 'b',],\n},)\n  // newest first\n  .sort({_id: -1,}) ;\n";
        assert_eq!(
            command(text),
            doc! {
                "find": "users",
                "filter": { "age": { "$gte": 18 }, "tags": ["a", "b"] },
                "sort": { "_id": -1 },
            }
        );
        // A `//` inside a string is not a comment.
        assert_eq!(only("'http://x'"), Bson::String("http://x".into()));
        assert!(error("db.c.find() /* open").contains("unterminated comment"));
    }

    #[test]
    fn errors_say_line_and_column() {
        assert_eq!(
            error("db.c.find({a: x})"),
            "line 1, column 15: `x` is not a value: variables, functions and expressions are not supported; write the value itself"
        );
        // Lines count from 1, columns in characters.
        assert!(error("db.c.find({\n  a: 1,\n  b: 한x\n})").starts_with("line 3, column 6:"));
        assert!(error("db.c.find({a: 1 + 2})").starts_with("line 1, column 17:"));
        assert!(error("db.c.find({a: 1 + 2})").contains("arithmetic"));
        assert!(error("db.c.find({a})").contains("`a` has no value"));
        assert!(error("db.c.find({a: 1").contains("the text ended"));
        assert!(error("db.c.find(").contains("the text ended where a value was expected"));
        assert!(error("db.c.find({a: 1}, {}, {})").contains("takes at most 2"));
        assert!(error("db.c.find('a')").contains("the filter must be an object"));
        assert!(error("db.c.find()\ndb.c.find()").contains("separate statements"));
        assert!(error("   \n ").contains("nothing to run"));
    }

    #[test]
    fn programs_are_not_evaluated() {
        for (text, needle) in [
            ("var x = 1", "`var` is not supported"),
            ("for (;;) {}", "`for` is not supported"),
            ("let a = db.c.find()", "`let` is not supported"),
            ("x.find()", "`x` is not supported"),
            ("db.c.find({a: new Foo()})", "`Foo(…)` is not supported"),
            (
                "db.c.find({a: function() {}})",
                "`function(…)` is not supported",
            ),
            ("db.c.find({a: `x`})", "template strings"),
            ("db.c.find({a: (1)})", "unexpected `(`"),
            ("db.c.find({a: Math.max(1, 2)})", "`Math` is not a value"),
            (
                "db.c.find().forEach()",
                "`.forEach()` is not supported after find()",
            ),
            (
                "db.c.find().count()",
                "`.count()` is not supported after find()",
            ),
            (
                "db.c.count()",
                "`count()` is not supported; the supported methods are",
            ),
            ("db.c.drop()", "`drop()` is not supported"),
            ("db.dropDatabase()", "`db.dropDatabase()` is not supported"),
            ("db.c", "is a collection, not a statement"),
            ("db", "`.` after `db`"),
            ("db.c.insertOne({a: 1}).foo()", "cannot follow insertOne()"),
            ("db.c.find().length", "`(` after the method name"),
            ("db.getName(1)", "takes no arguments"),
        ] {
            let message = error(text);
            assert!(message.contains(needle), "{text}: {message}");
            assert!(message.starts_with("line "), "{text}: {message}");
        }
    }

    #[test]
    fn nesting_is_limited_so_a_pasted_pile_of_brackets_cannot_overflow_the_stack() {
        let nested = |open: &str, close: &str, n: usize| {
            format!("db.c.find({{a: {}1{}}})", open.repeat(n), close.repeat(n))
        };
        // The filter, 198 arrays and the number make 200 levels.
        assert!(parse(&nested("[", "]", 198)).is_ok());
        for text in [
            nested("[", "]", 199),
            nested("{a: ", "}", 199),
            nested("Long(", ")", 199),
            // Far deeper than any stack holds: stops at the limit, never reads this far.
            nested("[", "]", 1_000_000),
            nested("{a: ", "}", 1_000_000),
            nested("new Date(", ")", 1_000_000),
        ] {
            let message = error(&text);
            assert!(message.contains("nested more than 200 levels"), "{message}");
            // The statement is classified the same way, without running it.
            let (statements, failure) = parse_all(&text);
            assert!(statements.is_empty() && failure.is_some());
        }
    }

    #[test]
    fn parse_all_reads_a_script_and_reports_where_it_stopped() {
        let (statements, error) = parse_all(
            "use shop;\ndb.a.find()\ndb.b.deleteMany({}); {\"ping\": 1}\n// done\nshow dbs",
        );
        assert!(error.is_none());
        assert_eq!(statements.len(), 5);
        assert_eq!(statements[0], Statement::Use("shop".into()));
        assert_eq!(
            statements[2],
            Statement::Command(command("db.b.deleteMany({})"))
        );
        assert_eq!(statements[4], Statement::ShowDatabases);
        let (statements, error) = parse_all("db.a.find(); db.b.oops(); db.c.find()");
        assert_eq!(statements.len(), 1);
        assert!(error.is_some());
        assert!(parse_all("  ;; ").0.is_empty());
    }
}
