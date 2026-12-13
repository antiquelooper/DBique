//! Cuts SQL text into statements for `restore`, the way psql's lexer does, so dumps from
//! `pg_dump` split too. Fed one line at a time (lines keep their `\n`); the state that has to
//! survive a line break (an open string, comment or dollar-quoted body) lives here.
//!
//! A `;` ends a statement unless it is inside a `'…'` string (`E'…'` strings read backslash
//! escapes, the others do not), a `"…"` name, a `$tag$…$tag$` body, a `/* … */` comment (these
//! nest) or parentheses, or inside the `BEGIN ATOMIC … END` body of a `CREATE FUNCTION`. Comments
//! are dropped. A line that starts with `\` is a psql command and comes out as a statement of its
//! own. A `COPY … FROM STDIN` comes out as a statement, and the lines after it are its rows,
//! which the reader takes itself (up to the line `\.`) instead of handing them to `push_line`;
//! what follows the statement on its own line is dropped.
//!
//! shortcut: strings are read as `standard_conforming_strings = on`; a file that turns it off
//! and writes backslashes in plain strings is not supported.

use crate::db::protect::{PgTokenKind, postgres_tokens};

pub struct Splitter {
    /// The statement so far. Empty exactly when nothing but whitespace and comments was seen,
    /// since whitespace is not stored at the start.
    statement: Vec<u8>,
    lex: Lex,
    /// Open `(` of the statement.
    parens: u32,
    /// Its first words in lower case, to tell a `CREATE FUNCTION` from the rest.
    words: Vec<String>,
    /// How deep inside `BEGIN`/`CASE` … `END` of a function body.
    block: u32,
    /// A `COPY … FROM STDIN` ended: the rest of its line is not SQL.
    stop_line: bool,
}

#[derive(PartialEq)]
enum Lex {
    Code,
    /// Inside a string or quoted name closed by `quote`; `escapes` for `E'…'`.
    Quoted {
        quote: u8,
        escapes: bool,
    },
    /// Inside `$tag$ … $tag$`, holding the opening `$tag$`.
    Dollar(Vec<u8>),
    /// Inside `/* */`, this deep.
    Block(u32),
}

impl Default for Splitter {
    fn default() -> Self {
        Self {
            statement: Vec::new(),
            lex: Lex::Code,
            parens: 0,
            words: Vec::new(),
            block: 0,
            stop_line: false,
        }
    }
}

impl Splitter {
    /// The statements that this line completes, without their `;`.
    pub fn push_line(&mut self, line: &[u8]) -> Vec<Vec<u8>> {
        let mut done = Vec::new();
        if self.lex == Lex::Code && self.statement.is_empty() {
            let command = line.trim_ascii();
            if command.starts_with(b"\\") {
                done.push(command.to_vec());
                return done;
            }
        }
        let mut i = 0;
        while i < line.len() {
            let rest = &line[i..];
            match &self.lex {
                Lex::Quoted { quote, escapes } => {
                    let (quote, escapes) = (*quote, *escapes);
                    self.statement.push(rest[0]);
                    if rest[0] == b'\\' && escapes && rest.len() > 1 {
                        self.statement.push(rest[1]);
                        i += 2;
                    } else if rest[0] == quote && rest.get(1) == Some(&quote) {
                        // A doubled quote is a quote of the string, which stays open (and an
                        // `E'…'` string keeps reading backslash escapes).
                        self.statement.push(quote);
                        i += 2;
                    } else {
                        if rest[0] == quote {
                            self.lex = Lex::Code;
                        }
                        i += 1;
                    }
                }
                Lex::Dollar(tag) => {
                    if rest.starts_with(tag) {
                        let n = tag.len();
                        self.statement.extend_from_slice(&rest[..n]);
                        self.lex = Lex::Code;
                        i += n;
                    } else {
                        self.statement.push(rest[0]);
                        i += 1;
                    }
                }
                Lex::Block(depth) => {
                    let depth = *depth;
                    if rest.starts_with(b"*/") {
                        self.lex = if depth == 1 {
                            Lex::Code
                        } else {
                            Lex::Block(depth - 1)
                        };
                        i += 2;
                    } else if rest.starts_with(b"/*") {
                        self.lex = Lex::Block(depth + 1);
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                Lex::Code => i += self.code(rest, &mut done),
            }
            if std::mem::take(&mut self.stop_line) {
                break;
            }
        }
        done
    }

    /// Reads one token of code at the start of `rest`; returns the bytes it used.
    fn code(&mut self, rest: &[u8], done: &mut Vec<Vec<u8>>) -> usize {
        let byte = rest[0];
        match byte {
            b';' if self.parens == 0 && self.block == 0 => {
                done.extend(self.take());
                1
            }
            b'\'' | b'"' => {
                self.statement.push(byte);
                self.lex = Lex::Quoted {
                    quote: byte,
                    escapes: false,
                };
                1
            }
            // Up to, not including, the newline, which stays as whitespace.
            b'-' if rest.starts_with(b"--") => {
                rest.iter().position(|&b| b == b'\n').unwrap_or(rest.len())
            }
            b'/' if rest.starts_with(b"/*") => {
                self.put(b' ');
                self.lex = Lex::Block(1);
                2
            }
            b'$' => {
                if let Some(n) = dollar_tag(rest) {
                    self.statement.extend_from_slice(&rest[..n]);
                    self.lex = Lex::Dollar(rest[..n].to_vec());
                    n
                } else {
                    // `$1`, a parameter.
                    let n = 1 + rest[1..].iter().take_while(|b| b.is_ascii_digit()).count();
                    self.statement.extend_from_slice(&rest[..n]);
                    n
                }
            }
            b'(' | b')' => {
                self.parens = if byte == b'(' {
                    self.parens + 1
                } else {
                    self.parens.saturating_sub(1)
                };
                self.put(byte);
                1
            }
            b if b.is_ascii_alphabetic() || b == b'_' || b >= 0x80 => {
                let n = rest
                    .iter()
                    .take_while(|&&b| {
                        b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80
                    })
                    .count();
                self.word(&rest[..n]);
                self.statement.extend_from_slice(&rest[..n]);
                // `E'…'` reads backslash escapes.
                if n == 1 && byte.eq_ignore_ascii_case(&b'e') && rest.get(1) == Some(&b'\'') {
                    self.statement.push(b'\'');
                    self.lex = Lex::Quoted {
                        quote: b'\'',
                        escapes: true,
                    };
                    return 2;
                }
                n
            }
            // A number, with its `.` and exponent.
            b if b.is_ascii_digit() => {
                let n = rest
                    .iter()
                    .take_while(|b| b.is_ascii_alphanumeric() || **b == b'_' || **b == b'.')
                    .count();
                self.statement.extend_from_slice(&rest[..n]);
                n
            }
            b => {
                self.put(b);
                1
            }
        }
    }

    /// The last statement when the input ends without a `;`.
    pub fn finish(&mut self) -> Vec<Vec<u8>> {
        self.lex = Lex::Code;
        let last = self.take().into_iter().collect();
        self.stop_line = false;
        last
    }

    /// Notes a word of the code: the head of the statement, and the nesting of a function body.
    fn word(&mut self, word: &[u8]) {
        let word = String::from_utf8_lossy(word).to_ascii_lowercase();
        if self.parens == 0 && self.is_routine() {
            match word.as_str() {
                "begin" => self.block += 1,
                "case" if self.block > 0 => self.block += 1,
                "end" if self.block > 0 => self.block -= 1,
                _ => {}
            }
        }
        if self.words.len() < 4 {
            self.words.push(word);
        }
    }

    /// `CREATE [OR REPLACE] FUNCTION` or `PROCEDURE`.
    fn is_routine(&self) -> bool {
        let words: Vec<&str> = self.words.iter().map(String::as_str).collect();
        matches!(
            words.as_slice(),
            ["create", "function" | "procedure", ..]
                | ["create", "or", "replace", "function" | "procedure", ..]
        )
    }

    fn put(&mut self, byte: u8) {
        if !(byte.is_ascii_whitespace() && self.statement.is_empty()) {
            self.statement.push(byte);
        }
    }

    /// The statement so far without trailing whitespace, or `None` if it is empty.
    fn take(&mut self) -> Option<Vec<u8>> {
        while self.statement.last().is_some_and(u8::is_ascii_whitespace) {
            self.statement.pop();
        }
        (self.parens, self.block) = (0, 0);
        self.words.clear();
        if self.statement.is_empty() {
            return None;
        }
        let statement = std::mem::take(&mut self.statement);
        self.stop_line = copies_stdin(&statement);
        Some(statement)
    }
}

/// The length of the `$tag$` that opens a dollar-quoted body at the start of `s`; `$1` is a
/// parameter, not one.
fn dollar_tag(s: &[u8]) -> Option<usize> {
    let end = 1 + s[1..].iter().position(|&b| b == b'$')?;
    let tag = &s[1..end];
    let ok = tag.iter().enumerate().all(|(i, &b)| {
        b.is_ascii_alphabetic() || b == b'_' || b >= 0x80 || (i > 0 && b.is_ascii_digit())
    });
    ok.then_some(end + 1)
}

/// `COPY … FROM STDIN`: the lines after it are its rows, not SQL. Read off the statement's head,
/// by the words outside strings and names.
pub(super) fn copies_stdin(statement: &[u8]) -> bool {
    // Every statement of a file is asked, so the cheap test comes first.
    if !statement
        .get(..4)
        .is_some_and(|word| word.eq_ignore_ascii_case(b"copy"))
    {
        return false;
    }
    let head = String::from_utf8_lossy(&statement[..statement.len().min(4096)]);
    let words: Vec<String> = postgres_tokens(&head, false)
        .iter()
        .filter(|t| t.kind == PgTokenKind::Word)
        .map(|t| head[t.start..t.end].to_ascii_lowercase())
        .collect();
    words.first().is_some_and(|w| w == "copy")
        && words
            .windows(2)
            .any(|pair| pair[0] == "from" && pair[1] == "stdin")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(text: &str) -> Vec<String> {
        let mut splitter = Splitter::default();
        let mut statements: Vec<Vec<u8>> = text
            .split_inclusive('\n')
            .flat_map(|line| splitter.push_line(line.as_bytes()))
            .collect();
        statements.extend(splitter.finish());
        statements
            .into_iter()
            .map(|s| String::from_utf8(s).unwrap())
            .collect()
    }

    #[test]
    fn splits_on_semicolons_and_keeps_an_unterminated_last_statement() {
        assert_eq!(
            split("SELECT 1; SELECT 2;\nSELECT 3"),
            ["SELECT 1", "SELECT 2", "SELECT 3"]
        );
        assert_eq!(split("SELECT\n  1\n;\n"), ["SELECT\n  1"]);
    }

    #[test]
    fn skips_empty_statements_and_comment_only_text() {
        assert!(split(";;\n ; -- c\n;\n/* x; */\n").is_empty());
        assert!(split("").is_empty());
        assert!(split("\n\n  \n").is_empty());
    }

    #[test]
    fn semicolons_in_strings_and_names_do_not_end_statements() {
        assert_eq!(
            split("INSERT INTO t VALUES ('a;b', 'it''s;', \"c;d\");"),
            ["INSERT INTO t VALUES ('a;b', 'it''s;', \"c;d\")"]
        );
        assert_eq!(
            split("INSERT INTO t VALUES ('a;\nb');\nSELECT 2;"),
            ["INSERT INTO t VALUES ('a;\nb')", "SELECT 2"]
        );
    }

    #[test]
    fn a_backslash_escapes_only_in_an_e_string() {
        // A plain string ends at the second quote; the E string goes on to its own.
        assert_eq!(
            split("SELECT 'a\\'; SELECT 2"),
            ["SELECT 'a\\'", "SELECT 2"]
        );
        assert_eq!(
            split("SELECT E'a\\'; b'; SELECT 2"),
            ["SELECT E'a\\'; b'", "SELECT 2"]
        );
        // `e` at the end of a word is a name, not a prefix.
        assert_eq!(
            split("SELECT name'x\\'; SELECT 2"),
            ["SELECT name'x\\'", "SELECT 2"]
        );
    }

    #[test]
    fn dollar_quoted_bodies_hold_semicolons_comments_and_quotes() {
        let function = "CREATE FUNCTION f() RETURNS int AS $$\nBEGIN\n  -- it's; here\n  RETURN 1;\nEND;\n$$ LANGUAGE plpgsql";
        assert_eq!(
            split(&format!("{function};\nSELECT 2;")),
            [function, "SELECT 2"]
        );
        // A tagged body ends at its own tag only.
        let tagged = "DO $fn$ BEGIN PERFORM $$x;$$; END $fn$";
        assert_eq!(split(&format!("{tagged}; SELECT 1")), [tagged, "SELECT 1"]);
    }

    #[test]
    fn a_parameter_and_a_name_with_a_dollar_are_not_dollar_quotes() {
        assert_eq!(split("SELECT $1; SELECT 2;"), ["SELECT $1", "SELECT 2"]);
        assert_eq!(
            split("SELECT a$b$c; SELECT 2;"),
            ["SELECT a$b$c", "SELECT 2"]
        );
    }

    #[test]
    fn block_comments_nest_and_line_comments_end_at_the_line() {
        assert_eq!(
            split("/* a /* b; */ c; */ SELECT 1; -- x; y\nSELECT 2;"),
            ["SELECT 1", "SELECT 2"]
        );
        assert_eq!(split("SELECT /* c */ 1 -- t\n;"), ["SELECT   1"]);
        // A comment marker inside a string is text.
        assert_eq!(
            split("SELECT '-- no', '/* no */'; SELECT 2"),
            ["SELECT '-- no', '/* no */'", "SELECT 2"]
        );
    }

    #[test]
    fn a_begin_atomic_body_is_one_statement_but_begin_is_not() {
        let function = "CREATE OR REPLACE FUNCTION f() RETURNS int LANGUAGE sql\nBEGIN ATOMIC\n  SELECT 1;\n  SELECT CASE WHEN true THEN 1 END;\nEND";
        assert_eq!(
            split(&format!("{function};\nSELECT 2;")),
            [function, "SELECT 2"]
        );
        assert_eq!(
            split("BEGIN; SELECT 1; COMMIT;"),
            ["BEGIN", "SELECT 1", "COMMIT"]
        );
    }

    #[test]
    fn parentheses_hold_a_semicolon() {
        assert_eq!(
            split("CREATE RULE r AS ON INSERT TO t DO ALSO (SELECT 1; SELECT 2); SELECT 3;"),
            [
                "CREATE RULE r AS ON INSERT TO t DO ALSO (SELECT 1; SELECT 2)",
                "SELECT 3"
            ]
        );
    }

    #[test]
    fn psql_commands_are_statements() {
        assert_eq!(
            split("\\connect shop\nSELECT 1;\n\\unrestrict abc\nSELECT 2;\n"),
            ["\\connect shop", "SELECT 1", "\\unrestrict abc", "SELECT 2"]
        );
    }

    #[test]
    fn a_doubled_quote_keeps_an_e_string_reading_escapes() {
        // `''` is a quote inside the string, so the `\'` after it is still an escape and the `;`
        // after that is still text.
        assert_eq!(
            split("SELECT E'it''s \\' ; x'; SELECT 2"),
            ["SELECT E'it''s \\' ; x'", "SELECT 2"]
        );
        assert_eq!(
            split("SELECT E'''\\'; ', 1; SELECT 2"),
            ["SELECT E'''\\'; ', 1", "SELECT 2"]
        );
        // A plain string has no escapes, with or without a doubled quote.
        assert_eq!(
            split("SELECT 'it''s \\'; SELECT 2"),
            ["SELECT 'it''s \\'", "SELECT 2"]
        );
        // Two empty strings and an empty name next to a quote.
        assert_eq!(
            split("SELECT '', '', \"\"; SELECT 2"),
            ["SELECT '', '', \"\"", "SELECT 2"]
        );
    }

    #[test]
    fn copy_from_stdin_is_found_by_its_words_outside_strings() {
        for yes in [
            "COPY t (a, b) FROM stdin",
            "copy public.t from   STDIN WITH (FORMAT csv)",
            "COPY \"from\" (a) FROM stdin",
        ] {
            assert!(copies_stdin(yes.as_bytes()), "{yes}");
        }
        for no in [
            "COPY t TO stdout",
            "COPY t FROM '/tmp/x'",
            "COPY t TO 'a from stdin b'",
            "COPYRIGHT from stdin",
            "SELECT * FROM stdin",
            "copy",
        ] {
            assert!(!copies_stdin(no.as_bytes()), "{no}");
        }
    }

    #[test]
    fn a_copy_statement_ends_its_line_and_its_rows_are_not_read_as_sql() {
        // The rows are the reader's: here they would be statements, which is the point. Only
        // the line the COPY ends on is cut.
        let mut splitter = Splitter::default();
        let first = splitter.push_line(b"SELECT 1; COPY t (a) FROM stdin; SELECT 'dropped';\n");
        assert_eq!(
            first,
            [b"SELECT 1".to_vec(), b"COPY t (a) FROM stdin".to_vec()]
        );
        assert_eq!(splitter.push_line(b"SELECT 2;\n"), [b"SELECT 2".to_vec()]);
    }
}
