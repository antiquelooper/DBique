//! Cuts SQLite text into statements for `restore`, where the sqlite3 shell cuts them (its
//! `sqlite3_complete`), by the same rules as the editor's `splitSqlite`: a `;` ends a statement
//! unless it is inside a `'…'` string, a `"…"`, `` `…` `` or `[…]` name, or a `--` or `/* */`
//! comment, or inside the body of a `CREATE [TEMP] TRIGGER`, which only an `END` right after one
//! of its `;` closes (so a `CASE … END` in the body does not). Fed one line at a time (lines keep
//! their `\n`); the state that has to survive a line break lives here. Comments before a statement
//! and after its last token are dropped; those inside it stay.

pub struct Splitter {
    /// The statement so far; empty until its first token.
    statement: Vec<u8>,
    /// The end of its last token: what follows (whitespace, comments) is cut when it ends.
    end: usize,
    lex: Lex,
    state: State,
}

#[derive(Clone, Copy, PartialEq)]
enum Lex {
    Code,
    /// Inside a string or quoted name that `close` ends.
    Quoted(u8),
    /// Inside a `--` comment, up to the newline.
    Line,
    /// Inside `/* */`; these do not nest.
    Block,
}

/// Where `sqlite3_complete`'s state machine is in a statement.
#[derive(Clone, Copy, PartialEq)]
enum State {
    Start,
    Normal,
    Explain,
    Create,
    /// In a trigger's body.
    Trigger,
    /// Right after a `;` of the body.
    Semi,
    /// After `; END`: the next `;` ends the trigger.
    End,
}

impl Default for Splitter {
    fn default() -> Self {
        Self {
            statement: Vec::new(),
            end: 0,
            lex: Lex::Code,
            state: State::Start,
        }
    }
}

impl Splitter {
    /// The statements that this line completes, without their `;`.
    pub fn push_line(&mut self, line: &[u8]) -> Vec<Vec<u8>> {
        let mut done = Vec::new();
        let mut i = 0;
        while i < line.len() {
            let rest = &line[i..];
            i += match self.lex {
                Lex::Quoted(close) => match rest.iter().position(|&b| b == close) {
                    None => {
                        self.statement.extend_from_slice(rest);
                        rest.len()
                    }
                    // A doubled quote is a quote of the string, which stays open; `[…]` has none.
                    Some(n) if close != b']' && rest.get(n + 1) == Some(&close) => {
                        self.statement.extend_from_slice(&rest[..n + 2]);
                        n + 2
                    }
                    Some(n) => {
                        self.statement.extend_from_slice(&rest[..n]);
                        self.lex = Lex::Code;
                        self.push(&rest[n..=n]);
                        n + 1
                    }
                },
                // Up to and with the newline, which stays as whitespace.
                Lex::Line => {
                    let n = match rest.iter().position(|&b| b == b'\n') {
                        Some(n) => {
                            self.lex = Lex::Code;
                            n + 1
                        }
                        None => rest.len(),
                    };
                    self.keep(&rest[..n]);
                    n
                }
                Lex::Block if rest.starts_with(b"*/") => {
                    self.lex = Lex::Code;
                    self.keep(b"*/");
                    2
                }
                Lex::Block => {
                    self.keep(&rest[..1]);
                    1
                }
                Lex::Code => self.code(rest, &mut done),
            };
        }
        done
    }

    /// Reads one token of code at the start of `rest`; returns the bytes it used.
    fn code(&mut self, rest: &[u8], done: &mut Vec<Vec<u8>>) -> usize {
        let byte = rest[0];
        match byte {
            b';' if matches!(self.state, State::Trigger | State::Semi) => {
                self.push(b";");
                self.state = State::Semi;
                1
            }
            b';' => {
                done.extend(self.take());
                1
            }
            b'-' if rest.starts_with(b"--") => {
                self.lex = Lex::Line;
                self.keep(b"--");
                2
            }
            b'/' if rest.starts_with(b"/*") => {
                self.lex = Lex::Block;
                self.keep(b"/*");
                2
            }
            b if b.is_ascii_whitespace() => {
                self.keep(&rest[..1]);
                1
            }
            b'\'' | b'"' | b'`' | b'[' => {
                self.push(&rest[..1]);
                self.advance(None);
                self.lex = Lex::Quoted(if byte == b'[' { b']' } else { byte });
                1
            }
            b if is_word(b) => {
                let n = rest.iter().take_while(|&&b| is_word(b)).count();
                let word = &rest[..n];
                self.push(word);
                self.advance(
                    KEYWORDS
                        .into_iter()
                        .find(|k| word.eq_ignore_ascii_case(k.as_bytes())),
                );
                n
            }
            _ => {
                self.push(&rest[..1]);
                self.advance(None);
                1
            }
        }
    }

    /// The last statement when the input ends without a `;`. An unclosed string runs to the end,
    /// so SQLite says what is wrong with it rather than running what came before it.
    pub fn finish(&mut self) -> Option<Vec<u8>> {
        if matches!(self.lex, Lex::Quoted(_)) {
            self.end = self.statement.len();
        }
        self.lex = Lex::Code;
        self.take()
    }

    /// Adds (the start of) a token.
    fn push(&mut self, text: &[u8]) {
        self.statement.extend_from_slice(text);
        self.end = self.statement.len();
    }

    /// Moves the state machine past a token that is not `;`: one of `KEYWORDS`, or `None` for
    /// any other.
    fn advance(&mut self, keyword: Option<&str>) {
        self.state = match (self.state, keyword) {
            (State::Start, Some("EXPLAIN")) => State::Explain,
            (State::Start | State::Explain, Some("CREATE")) => State::Create,
            // `EXPLAIN QUERY PLAN CREATE TRIGGER …` is still a trigger.
            (State::Explain, None) => State::Explain,
            (State::Create, Some("TEMP" | "TEMPORARY")) => State::Create,
            (State::Create, Some("TRIGGER")) => State::Trigger,
            (State::Semi, Some("END")) => State::End,
            (State::Semi | State::End | State::Trigger, _) => State::Trigger,
            _ => State::Normal,
        };
    }

    /// Whitespace or a comment: kept inside a statement, dropped before one.
    fn keep(&mut self, text: &[u8]) {
        if !self.statement.is_empty() {
            self.statement.extend_from_slice(text);
        }
    }

    /// The statement up to its last token, or `None` if it has none.
    fn take(&mut self) -> Option<Vec<u8>> {
        self.state = State::Start;
        let mut statement = std::mem::take(&mut self.statement);
        statement.truncate(std::mem::take(&mut self.end));
        (!statement.is_empty()).then_some(statement)
    }
}

/// The words `sqlite3_complete` tells apart; every other token is the same to it.
const KEYWORDS: [&str; 6] = ["EXPLAIN", "CREATE", "TEMP", "TEMPORARY", "TRIGGER", "END"];

/// A byte of a keyword, name or number; any byte of a multi-byte UTF-8 character counts.
pub(super) fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80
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
        assert_eq!(split(";;\n  ;"), Vec::<String>::new());
    }

    #[test]
    fn semicolons_in_strings_names_and_comments_do_not_split() {
        assert_eq!(
            split("INSERT INTO \"a;b\" VALUES('x;''y', [c;d], `e;``f`);"),
            ["INSERT INTO \"a;b\" VALUES('x;''y', [c;d], `e;``f`)"]
        );
        // A string spans lines, and `[…]` has no doubled quote.
        assert_eq!(
            split("SELECT 'a\n;b';\nSELECT [x]]; SELECT 2;"),
            ["SELECT 'a\n;b'", "SELECT [x]]", "SELECT 2"]
        );
        assert_eq!(
            split("-- a; b\nSELECT 1 /* c; d\n */ + 2; -- e;\n/* f; */"),
            ["SELECT 1 /* c; d\n */ + 2"]
        );
        // A comment after the last token is cut, one inside stays (its newline with it).
        assert_eq!(
            split("SELECT 1 -- one\n  + 2 -- two\n;"),
            ["SELECT 1 -- one\n  + 2"]
        );
    }

    #[test]
    fn a_trigger_body_ends_at_an_end_right_after_a_semicolon() {
        let trigger = "CREATE TRIGGER t AFTER INSERT ON a BEGIN\n  \
             UPDATE a SET x = CASE WHEN new.x > 0 THEN 1 ELSE 2 END;\n  \
             INSERT INTO log VALUES ('end;');\nEND";
        assert_eq!(
            split(&format!("{trigger};\nSELECT 1;")),
            [trigger, "SELECT 1"]
        );
        assert_eq!(
            split("create temp trigger t before delete on a begin select 1; end; select 2;"),
            [
                "create temp trigger t before delete on a begin select 1; end",
                "select 2"
            ]
        );
        assert_eq!(
            split("EXPLAIN QUERY PLAN CREATE TRIGGER t AFTER INSERT ON a BEGIN SELECT 1; END;"),
            ["EXPLAIN QUERY PLAN CREATE TRIGGER t AFTER INSERT ON a BEGIN SELECT 1; END"]
        );
        // `trigger` as a name is no trigger, and an `END` of a transaction is a statement.
        assert_eq!(
            split("CREATE TABLE trigger (x); BEGIN; END;"),
            ["CREATE TABLE trigger (x)", "BEGIN", "END"]
        );
    }

    #[test]
    fn an_unclosed_string_runs_to_the_end() {
        assert_eq!(
            split("SELECT 1; SELECT 'a;\nb"),
            ["SELECT 1", "SELECT 'a;\nb"]
        );
        assert_eq!(split("SELECT 1 /* open"), ["SELECT 1"]);
    }
}
