//! What the CLI's completion offers, read from the server's `COMMAND DOCS`: so the commands of its
//! version and its modules, without the prose the reply is mostly made of.

use redis::Value;
use redis::aio::ConnectionManager;
use serde::Serialize;

use super::{cli, pairs, redis_error, text};
use crate::error::Result;

/// A command or a subcommand. Names and options are upper-case.
#[derive(Debug, Default, PartialEq, Serialize)]
pub struct CommandDoc {
    pub name: String,
    /// The first argument (after the subcommand) is a key.
    pub key: bool,
    /// Every token of the argument tree, in the order the server documents them.
    pub options: Vec<String>,
    pub subcommands: Vec<CommandDoc>,
}

/// The commands the CLI runs, by name. Empty when the server refuses to tell: it is older than
/// 7.0, or the user may not run `COMMAND`.
pub async fn read(manager: &ConnectionManager) -> Result<Vec<CommandDoc>> {
    let reply = redis::cmd("COMMAND")
        .arg("DOCS")
        .query_async::<Value>(&mut manager.clone())
        .await;
    match reply {
        Ok(docs) => Ok(parse(docs)),
        Err(e) if e.clone().into_server_errors().is_some() => Ok(Vec::new()),
        Err(e) => Err(redis_error(e)),
    }
}

/// Reads a `COMMAND DOCS` reply, leaving out what the CLI refuses.
fn parse(reply: Value) -> Vec<CommandDoc> {
    let mut docs = commands(reply);
    if !docs.is_empty() {
        // The CLI's own command, which the server does not know.
        docs.push(CommandDoc {
            name: "CLEAR".into(),
            ..CommandDoc::default()
        });
        docs.sort_unstable_by(|a, b| a.name.cmp(&b.name));
    }
    docs
}

fn commands(docs: Value) -> Vec<CommandDoc> {
    let mut out: Vec<_> = entries(docs)
        .into_iter()
        .filter_map(|(name, doc)| command(name, doc))
        .collect();
    out.sort_unstable_by(|a, b| a.name.cmp(&b.name));
    out
}

/// `None` for a command the CLI refuses.
fn command(name: Value, doc: Value) -> Option<CommandDoc> {
    // A subcommand is named with its command: `config|get`.
    let mut line: Vec<Vec<u8>> = text(name)
        .0
        .to_ascii_uppercase()
        .split('|')
        .map(|word| word.as_bytes().to_vec())
        .collect();
    if cli::refuse(&line).is_err() {
        return None;
    }
    let mut out = CommandDoc {
        name: String::from_utf8_lossy(line.last()?).into_owned(),
        ..CommandDoc::default()
    };
    for (field, value) in entries(doc) {
        match text(field).0.as_str() {
            "arguments" => out.key = arguments(value, &mut out.options),
            "subcommands" => out.subcommands = commands(value),
            _ => {}
        }
    }
    // `XREAD` runs, `XREAD … BLOCK` does not.
    out.options.retain(|option| {
        line.push(option.as_bytes().to_vec());
        let runs = cli::refuse(&line).is_ok();
        line.pop();
        runs
    });
    Some(out)
}

/// Adds the tokens of an argument list to `options`; whether the list starts with a key.
fn arguments(list: Value, options: &mut Vec<String>) -> bool {
    let Value::Array(list) = list else {
        return false;
    };
    let mut starts_with_key = false;
    for (i, argument) in list.into_iter().enumerate() {
        let (mut key, mut token, mut nested) = (false, None, None);
        for (field, value) in entries(argument) {
            match text(field).0.as_str() {
                "type" => key = text(value).0 == "key",
                "token" => token = Some(text(value).0.to_ascii_uppercase()),
                "arguments" => nested = Some(value),
                _ => {}
            }
        }
        let plain = token.is_none();
        // MIGRATE documents an empty key as the token `""`.
        if let Some(token) = token.filter(|t| !t.is_empty() && !options.contains(t)) {
            options.push(token);
        }
        // `MSET` starts with a block of a key and a value.
        key |= nested.is_some_and(|nested| arguments(nested, options));
        if i == 0 {
            starts_with_key = plain && key;
        }
    }
    starts_with_key
}

/// The fields of a RESP3 map, or of the flat array RESP2 has instead.
fn entries(value: Value) -> Vec<(Value, Value)> {
    match value {
        Value::Map(fields) => fields,
        Value::Array(flat) => pairs(flat),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(text: &str) -> Value {
        Value::BulkString(text.as_bytes().to_vec())
    }

    /// The same documentation as RESP3 sends it, and flattened as RESP2 does.
    fn map(resp3: bool, fields: Vec<(&str, Value)>) -> Value {
        if resp3 {
            Value::Map(fields.into_iter().map(|(k, v)| (s(k), v)).collect())
        } else {
            Value::Array(fields.into_iter().flat_map(|(k, v)| [s(k), v]).collect())
        }
    }

    fn doc(name: &str, key: bool, options: &[&str], subcommands: Vec<CommandDoc>) -> CommandDoc {
        CommandDoc {
            name: name.into(),
            key,
            options: options.iter().map(|o| o.to_string()).collect(),
            subcommands,
        }
    }

    #[test]
    fn reads_options_keys_and_subcommands_of_both_protocols() {
        for resp3 in [true, false] {
            let arg = |kind: &str| map(resp3, vec![("name", s("a")), ("type", s(kind))]);
            let token =
                |kind: &str, token: &str| map(resp3, vec![("type", s(kind)), ("token", s(token))]);
            let group = |kind: &str, list: Vec<Value>| {
                map(
                    resp3,
                    vec![("type", s(kind)), ("arguments", Value::Array(list))],
                )
            };
            let with = |list: Vec<Value>| {
                map(
                    resp3,
                    vec![("summary", s("…")), ("arguments", Value::Array(list))],
                )
            };
            let reply = map(
                resp3,
                vec![
                    (
                        "set",
                        with(vec![
                            arg("key"),
                            arg("string"),
                            group(
                                "oneof",
                                vec![token("pure-token", "NX"), token("pure-token", "xx")],
                            ),
                            token("integer", "EX"),
                            token("pure-token", "NX"),
                            token("pure-token", ""),
                        ]),
                    ),
                    (
                        "mset",
                        with(vec![group("block", vec![arg("key"), arg("string")])]),
                    ),
                    // A key behind a word is not the first argument.
                    ("migrate", with(vec![token("key", "KEYS")])),
                    ("ping", map(resp3, vec![("summary", s("…"))])),
                    (
                        "object",
                        map(
                            resp3,
                            vec![(
                                "subcommands",
                                map(
                                    resp3,
                                    vec![
                                        ("object|help", map(resp3, vec![])),
                                        ("object|encoding", with(vec![arg("key")])),
                                    ],
                                ),
                            )],
                        ),
                    ),
                ],
            );
            assert_eq!(
                parse(reply),
                [
                    doc("CLEAR", false, &[], vec![]),
                    doc("MIGRATE", false, &["KEYS"], vec![]),
                    doc("MSET", true, &[], vec![]),
                    doc(
                        "OBJECT",
                        false,
                        &[],
                        vec![
                            doc("ENCODING", true, &[], vec![]),
                            doc("HELP", false, &[], vec![]),
                        ]
                    ),
                    doc("PING", false, &[], vec![]),
                    doc("SET", true, &["NX", "XX", "EX"], vec![]),
                ],
                "resp3: {resp3}"
            );
        }
    }

    #[test]
    fn leaves_out_what_the_cli_refuses() {
        let block = map(
            true,
            vec![(
                "arguments",
                Value::Array(vec![
                    map(true, vec![("token", s("COUNT"))]),
                    map(true, vec![("token", s("BLOCK"))]),
                ]),
            )],
        );
        let client = map(
            true,
            vec![(
                "subcommands",
                map(
                    true,
                    vec![
                        ("client|reply", map(true, vec![])),
                        ("client|list", map(true, vec![])),
                    ],
                ),
            )],
        );
        let docs = parse(map(
            true,
            vec![
                ("subscribe", map(true, vec![])),
                ("blpop", map(true, vec![])),
                ("client", client),
                ("xread", block),
            ],
        ));
        assert_eq!(
            docs,
            [
                doc("CLEAR", false, &[], vec![]),
                doc("CLIENT", false, &[], vec![doc("LIST", false, &[], vec![])]),
                doc("XREAD", false, &["COUNT"], vec![]),
            ]
        );
    }

    #[test]
    fn a_reply_that_is_no_documentation_reads_as_none() {
        assert_eq!(parse(Value::Array(vec![])), []);
        assert_eq!(parse(Value::Okay), []);
    }
}
