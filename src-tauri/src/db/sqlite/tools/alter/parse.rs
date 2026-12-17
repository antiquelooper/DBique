//! The stored `CREATE TABLE` text cut into its columns and table constraints, each column into
//! its name, declared type and constraints, all as byte ranges of the text. A rebuild changes
//! only what the editor models (type, NOT NULL, DEFAULT, PRIMARY KEY) and copies the rest as
//! written: CHECK, REFERENCES, COLLATE, UNIQUE, GENERATED, AUTOINCREMENT, conflict clauses,
//! table constraints, `STRICT` and `WITHOUT ROWID`.

use std::ops::Range;

use crate::error::{AppError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A keyword, bare name or number: ASCII lowercased in `text`.
    Word,
    /// `"…"`, `` `…` `` or `[…]`: the name without its quotes in `text`.
    Name,
    /// `'…'`.
    Str,
    /// Any other character, on its own.
    Punct,
}

#[derive(Debug, Clone)]
pub(crate) struct Token {
    pub kind: Kind,
    pub span: Range<usize>,
    pub text: String,
}

impl Token {
    pub(crate) fn is(&self, word: &str) -> bool {
        self.kind == Kind::Word && self.text == word
    }

    pub(crate) fn punct(&self, c: char) -> bool {
        self.kind == Kind::Punct && self.text.starts_with(c)
    }
}

/// The tokens of `sql` as SQLite cuts them; comments are dropped.
pub(crate) fn tokens(sql: &str) -> Vec<Token> {
    let word = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '$') || !c.is_ascii();
    let mut out = Vec::new();
    let mut chars = sql.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        match c {
            '\'' | '"' | '`' | '[' => {
                let close = if c == '[' { ']' } else { c };
                let mut text = String::new();
                while let Some((_, d)) = chars.next() {
                    // A doubled quote is one quote of the text; `]` has no escape.
                    if d == close && (close == ']' || chars.next_if(|&(_, e)| e == close).is_none())
                    {
                        break;
                    }
                    text.push(d);
                }
                let kind = if c == '\'' { Kind::Str } else { Kind::Name };
                out.push(Token {
                    kind,
                    span: at..chars.peek().map_or(sql.len(), |&(i, _)| i),
                    text,
                });
            }
            '-' if chars.peek().is_some_and(|&(_, d)| d == '-') => {
                for (_, d) in chars.by_ref() {
                    if d == '\n' {
                        break;
                    }
                }
            }
            '/' if chars.peek().is_some_and(|&(_, d)| d == '*') => {
                chars.next();
                let mut prev = ' ';
                for (_, d) in chars.by_ref() {
                    if prev == '*' && d == '/' {
                        break;
                    }
                    prev = d;
                }
            }
            c if word(c) => {
                let mut text = String::from(c.to_ascii_lowercase());
                while let Some((_, d)) = chars.next_if(|&(_, d)| word(d)) {
                    text.push(d.to_ascii_lowercase());
                }
                out.push(Token {
                    kind: Kind::Word,
                    span: at..chars.peek().map_or(sql.len(), |&(i, _)| i),
                    text,
                });
            }
            c if c.is_whitespace() => {}
            c => out.push(Token {
                kind: Kind::Punct,
                span: at..at + c.len_utf8(),
                text: c.into(),
            }),
        }
    }
    out
}

/// What a column constraint is, as far as a rebuild cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PartKind {
    PrimaryKey,
    NotNull,
    /// A bare `NULL`, which SQLite accepts and ignores.
    Null,
    Default,
    Unique,
    References,
    Generated,
    /// CHECK, COLLATE: kept as written.
    Other,
}

#[derive(Debug, Clone)]
pub(crate) struct Part {
    pub kind: PartKind,
    /// From `CONSTRAINT name`, if it has one, to its last token.
    pub span: Range<usize>,
}

#[derive(Debug, Clone)]
pub(crate) struct ColumnText {
    /// Unquoted.
    pub name: String,
    pub name_span: Range<usize>,
    /// The declared type; None when there is none.
    pub type_span: Option<Range<usize>>,
    pub parts: Vec<Part>,
    /// The whole definition.
    pub span: Range<usize>,
    /// A generated column's expression, without its parentheses.
    pub generated: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct ConstraintText {
    pub primary_key: bool,
    pub span: Range<usize>,
}

#[derive(Debug, Clone)]
pub(crate) struct CreateTable {
    pub columns: Vec<ColumnText>,
    pub constraints: Vec<ConstraintText>,
    /// After the closing parenthesis: `WITHOUT ROWID`, `STRICT`.
    pub tail: Range<usize>,
}

impl CreateTable {
    pub fn column(&self, name: &str) -> Option<&ColumnText> {
        self.columns
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(name))
    }
}

/// Where the parenthesis opened at `open` closes.
fn closing(tokens: &[Token], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (i, t) in tokens.iter().enumerate().skip(open) {
        if t.punct('(') {
            depth += 1;
        } else if t.punct(')') {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
    }
    None
}

/// Splits `tokens` at commas outside parentheses.
fn items(tokens: &[Token]) -> Vec<&[Token]> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    for (i, t) in tokens.iter().enumerate() {
        if t.punct('(') {
            depth += 1;
        } else if t.punct(')') {
            depth = depth.saturating_sub(1);
        } else if depth == 0 && t.punct(',') {
            out.push(&tokens[start..i]);
            start = i + 1;
        }
    }
    out.push(&tokens[start..]);
    out
}

fn span(tokens: &[Token]) -> Range<usize> {
    match (tokens.first(), tokens.last()) {
        (Some(a), Some(b)) => a.span.start..b.span.end,
        _ => 0..0,
    }
}

/// Whether the column constraint at `i` starts a new constraint. `NULL` after `SET` (`ON DELETE
/// SET NULL`), `NOT` and `DEFAULT`, `DEFAULT` after `SET`, `NOT DEFERRABLE` and `AS` after
/// `ALWAYS` belong to the constraint before them.
fn starts(t: &[Token], i: usize) -> bool {
    let word = |j: usize| {
        t.get(j)
            .filter(|t| t.kind == Kind::Word)
            .map_or("", |t| t.text.as_str())
    };
    let prev = if i == 0 { "" } else { word(i - 1) };
    match word(i) {
        "constraint" | "primary" | "unique" | "check" | "collate" | "references" | "generated" => {
            true
        }
        "default" => prev != "set",
        "not" => word(i + 1) == "null",
        "null" => !matches!(prev, "set" | "not" | "default"),
        "as" => prev != "always",
        _ => false,
    }
}

fn part_kind(t: &[Token]) -> PartKind {
    // `CONSTRAINT name` names the constraint after it.
    let first = if t.first().is_some_and(|t| t.is("constraint")) {
        t.get(2)
    } else {
        t.first()
    };
    match first.map_or("", |t| t.text.as_str()) {
        "primary" => PartKind::PrimaryKey,
        "not" => PartKind::NotNull,
        "null" => PartKind::Null,
        "default" => PartKind::Default,
        "unique" => PartKind::Unique,
        "references" => PartKind::References,
        "generated" | "as" => PartKind::Generated,
        _ => PartKind::Other,
    }
}

fn column(sql: &str, t: &[Token]) -> Result<ColumnText> {
    let Some(first) = t.first() else {
        return Err(AppError::invalid(
            "The table definition has an empty column",
        ));
    };
    let name = match first.kind {
        Kind::Name | Kind::Str => first.text.clone(),
        _ => sql[first.span.clone()].to_string(),
    };
    // Constraint starts, outside parentheses.
    let mut cuts = Vec::new();
    let mut depth = 0usize;
    let mut named = 0usize;
    for i in 1..t.len() {
        if t[i].punct('(') {
            depth += 1;
        } else if t[i].punct(')') {
            depth = depth.saturating_sub(1);
        } else if depth == 0 && named == 0 && starts(t, i) {
            cuts.push(i);
            if t[i].is("constraint") {
                // Its name and the keyword after it are part of it.
                named = 2;
                continue;
            }
        }
        named = named.saturating_sub(1);
    }
    let type_end = cuts.first().copied().unwrap_or(t.len());
    let type_span = (type_end > 1).then(|| span(&t[1..type_end]));
    let mut parts = Vec::new();
    let mut generated = None;
    for (k, &at) in cuts.iter().enumerate() {
        let end = cuts.get(k + 1).copied().unwrap_or(t.len());
        let tokens = &t[at..end];
        let kind = part_kind(tokens);
        if kind == PartKind::Generated
            && let Some(open) = tokens.iter().position(|t| t.punct('('))
            && let Some(close) = closing(tokens, open)
            && close > open + 1
        {
            generated = Some(sql[span(&tokens[open + 1..close])].to_string());
        }
        parts.push(Part {
            kind,
            span: span(tokens),
        });
    }
    Ok(ColumnText {
        name,
        name_span: first.span.clone(),
        type_span,
        parts,
        span: span(t),
        generated,
    })
}

/// Cuts a stored `CREATE TABLE` text into its pieces.
pub(crate) fn create_table(sql: &str) -> Result<CreateTable> {
    let bad = || AppError::invalid("The table's CREATE TABLE text could not be read");
    let t = tokens(sql);
    let open = t.iter().position(|t| t.punct('(')).ok_or_else(bad)?;
    let close = closing(&t, open).ok_or_else(bad)?;
    let mut columns = Vec::new();
    let mut constraints = Vec::new();
    for item in items(&t[open + 1..close]) {
        let first = item.first().ok_or_else(bad)?;
        let constraint = ["constraint", "primary", "unique", "check", "foreign"]
            .iter()
            .any(|w| first.is(w));
        if constraint {
            let keyword = if first.is("constraint") {
                item.get(2)
            } else {
                Some(first)
            };
            constraints.push(ConstraintText {
                primary_key: keyword.is_some_and(|k| k.is("primary")),
                span: span(item),
            });
        } else if constraints.is_empty() {
            columns.push(column(sql, item)?);
        } else {
            return Err(bad());
        }
    }
    Ok(CreateTable {
        columns,
        constraints,
        tail: t[close].span.end..sql.len(),
    })
}

/// Where the name of the object a stored `CREATE TABLE`, `CREATE [UNIQUE] INDEX`, `CREATE VIEW`
/// or `CREATE TRIGGER` makes starts, after `IF NOT EXISTS`.
pub(crate) fn created_name(sql: &str) -> Option<usize> {
    let t = tokens(sql);
    let mut at = 1 + usize::from(t.get(1)?.is("unique"));
    if !["table", "index", "view", "trigger"]
        .iter()
        .any(|w| t.get(at).is_some_and(|k| k.is(w)))
    {
        return None;
    }
    at += 1;
    if t.get(at)?.is("if") && t.get(at + 1)?.is("not") && t.get(at + 2)?.is("exists") {
        at += 3;
    }
    Some(t.get(at)?.span.start)
}

/// The `WHERE` of a stored `CREATE INDEX` text, without the keyword: the partial index's
/// condition.
pub(crate) fn index_where(sql: &str) -> Option<String> {
    let t = tokens(sql);
    let open = t.iter().position(|t| t.punct('('))?;
    let close = closing(&t, open)?;
    let at = t[close..].iter().position(|t| t.is("where"))? + close;
    let rest = &t[at + 1..];
    (!rest.is_empty()).then(|| sql[span(rest)].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text<'a>(sql: &'a str, r: &Range<usize>) -> &'a str {
        &sql[r.clone()]
    }

    #[test]
    fn finds_the_name_a_stored_create_makes() {
        fn at(sql: &str) -> Option<&str> {
            created_name(sql).map(|i| &sql[i..])
        }
        assert_eq!(at("CREATE INDEX i ON t (x)"), Some("i ON t (x)"));
        assert_eq!(
            at("CREATE UNIQUE INDEX IF NOT EXISTS \"u i\" ON t (x)"),
            Some("\"u i\" ON t (x)")
        );
        // `if` alone is a name.
        assert_eq!(at("CREATE INDEX if ON t (x)"), Some("if ON t (x)"));
        assert_eq!(
            at("CREATE TRIGGER tr AFTER INSERT ON t BEGIN SELECT 1; END"),
            Some("tr AFTER INSERT ON t BEGIN SELECT 1; END")
        );
        assert_eq!(at("CREATE TABLE t (x)"), Some("t (x)"));
        assert_eq!(at("CREATE VIEW v(a) AS SELECT 1"), Some("v(a) AS SELECT 1"));
        assert_eq!(at("CREATE VIRTUAL TABLE t USING fts5(x)"), None);
    }

    #[test]
    fn cuts_columns_into_type_and_constraints() {
        let sql = "CREATE TABLE \"t x\" (\n  id INTEGER PRIMARY KEY AUTOINCREMENT,\n  \
                   [b c] varchar(10, 2) CONSTRAINT nn NOT NULL ON CONFLICT FAIL DEFAULT -1.5 \
                   COLLATE nocase CHECK (\"b c\" <> 'x, (y)'),\n  \
                   p INT REFERENCES p (id) ON DELETE SET NULL ON UPDATE SET DEFAULT NOT DEFERRABLE,\n  \
                   g TEXT GENERATED ALWAYS AS (upper(\"b c\")) STORED,\n  \
                   h AS (1 + 2),\n  \
                   n /* note */ NULL UNIQUE,\n  \
                   CONSTRAINT two UNIQUE (p, g),\n  CHECK (id > 0)\n) STRICT, WITHOUT ROWID";
        let c = create_table(sql).unwrap();
        let names: Vec<_> = c.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["id", "b c", "p", "g", "h", "n"]);

        let kinds = |i: usize| -> Vec<(PartKind, &str)> {
            c.columns[i]
                .parts
                .iter()
                .map(|p| (p.kind, text(sql, &p.span)))
                .collect()
        };
        assert_eq!(
            kinds(0),
            [(PartKind::PrimaryKey, "PRIMARY KEY AUTOINCREMENT")]
        );
        assert_eq!(
            text(sql, c.columns[1].type_span.as_ref().unwrap()),
            "varchar(10, 2)"
        );
        assert_eq!(
            kinds(1),
            [
                (PartKind::NotNull, "CONSTRAINT nn NOT NULL ON CONFLICT FAIL"),
                (PartKind::Default, "DEFAULT -1.5"),
                (PartKind::Other, "COLLATE nocase"),
                (PartKind::Other, "CHECK (\"b c\" <> 'x, (y)')"),
            ]
        );
        assert_eq!(
            kinds(2),
            [(
                PartKind::References,
                "REFERENCES p (id) ON DELETE SET NULL ON UPDATE SET DEFAULT NOT DEFERRABLE"
            )]
        );
        assert_eq!(c.columns[3].generated.as_deref(), Some("upper(\"b c\")"));
        assert_eq!(kinds(4), [(PartKind::Generated, "AS (1 + 2)")]);
        assert!(c.columns[4].type_span.is_none());
        assert_eq!(c.columns[4].generated.as_deref(), Some("1 + 2"));
        assert_eq!(
            kinds(5),
            [(PartKind::Null, "NULL"), (PartKind::Unique, "UNIQUE")]
        );
        let constraints: Vec<_> = c
            .constraints
            .iter()
            .map(|k| (k.primary_key, text(sql, &k.span)))
            .collect();
        assert_eq!(
            constraints,
            [
                (false, "CONSTRAINT two UNIQUE (p, g)"),
                (false, "CHECK (id > 0)")
            ]
        );
        assert_eq!(text(sql, &c.tail), " STRICT, WITHOUT ROWID");
        assert_eq!(c.column("B C").unwrap().name, "b c");
    }

    #[test]
    fn finds_the_table_primary_key_and_a_partial_index_condition() {
        let c = create_table("CREATE TABLE t(a, b, CONSTRAINT pk PRIMARY KEY (a, b))").unwrap();
        assert!(c.constraints[0].primary_key);
        assert!(create_table("CREATE TABLE t").is_err());
        assert!(create_table("CREATE TABLE t (a, CHECK (a), b)").is_err());
        assert_eq!(
            index_where("CREATE INDEX i ON t (a DESC, (b + 1)) WHERE a > 0 AND b IS NOT NULL")
                .as_deref(),
            Some("a > 0 AND b IS NOT NULL")
        );
        assert_eq!(index_where("CREATE INDEX i ON t (\"where\")"), None);
    }
}
