//! Cuts SQL text into statements for `restore`.

/// Cuts SQL text into statements the way the `mysql` client does, so dumps from `mysqldump`
/// load too. Fed one line at a time (lines keep their `\n`); the state that has to survive a
/// line break (open string, open block comment, delimiter) lives here.
///
/// Comments are dropped, except `/*! ... */`, MariaDB's `/*M! ... */` and `/*+ ... */`, which
/// the server acts on.
/// Backslash escapes always apply in `'` and `"` strings; `NO_BACKSLASH_ESCAPES` dumps are not
/// supported. A line that is not complete (huge single-line statement) is held whole in memory.
pub struct Splitter {
    delimiter: Vec<u8>,
    /// The statement so far. Empty exactly when nothing but whitespace and comments was seen,
    /// since whitespace is not stored at the start.
    statement: Vec<u8>,
    lex: Lex,
}

#[derive(Clone, Copy, PartialEq)]
enum Lex {
    Code,
    /// Inside a string or identifier quoted with this byte.
    Quoted(u8),
    /// Inside `/* */`; `keep` for the executable `/*! */` and `/*+ */` forms.
    Block {
        keep: bool,
    },
}

impl Default for Splitter {
    fn default() -> Self {
        Self {
            delimiter: b";".to_vec(),
            statement: Vec::new(),
            lex: Lex::Code,
        }
    }
}

impl Splitter {
    /// The statements that this line completes, without their delimiter.
    pub fn push_line(&mut self, line: &[u8]) -> Vec<Vec<u8>> {
        let mut done = Vec::new();
        if self.lex == Lex::Code
            && self.statement.is_empty()
            && let Some(delimiter) = delimiter_command(line)
        {
            self.delimiter = delimiter.to_vec();
            return done;
        }
        let mut i = 0;
        while i < line.len() {
            let rest = &line[i..];
            match self.lex {
                Lex::Quoted(quote) => {
                    self.statement.push(rest[0]);
                    if rest[0] == b'\\' && quote != b'`' && rest.len() > 1 {
                        self.statement.push(rest[1]);
                        i += 1;
                    } else if rest[0] == quote {
                        // A doubled quote closes and reopens, which reads the same.
                        self.lex = Lex::Code;
                    }
                    i += 1;
                }
                Lex::Block { keep } => {
                    if rest.starts_with(b"*/") {
                        if keep {
                            self.statement.extend_from_slice(b"*/");
                        }
                        self.lex = Lex::Code;
                        i += 2;
                    } else {
                        if keep {
                            self.statement.push(rest[0]);
                        }
                        i += 1;
                    }
                }
                Lex::Code if rest.starts_with(&self.delimiter) => {
                    done.extend(self.take());
                    i += self.delimiter.len();
                }
                Lex::Code => match rest[0] {
                    quote @ (b'\'' | b'"' | b'`') => {
                        self.statement.push(quote);
                        self.lex = Lex::Quoted(quote);
                        i += 1;
                    }
                    // Up to, not including, the newline, which stays as whitespace.
                    b'#' => i += line_length(rest),
                    b'-' if is_dash_comment(rest) => i += line_length(rest),
                    b'/' if rest.starts_with(b"/*") => {
                        // `/*M! … */` is MariaDB's executable comment; MySQL reads it as a
                        // comment, so keeping it for every server is right for both.
                        let keep = matches!(rest.get(2), Some(b'!' | b'+'))
                            || rest[2..].starts_with(b"M!");
                        if keep {
                            self.statement.extend_from_slice(b"/*");
                        } else {
                            self.put(b' ');
                        }
                        self.lex = Lex::Block { keep };
                        i += 2;
                    }
                    byte => {
                        self.put(byte);
                        i += 1;
                    }
                },
            }
        }
        done
    }

    /// The last statement when the input ends without a delimiter.
    pub fn finish(&mut self) -> Vec<Vec<u8>> {
        self.take().into_iter().collect()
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
        (!self.statement.is_empty()).then(|| std::mem::take(&mut self.statement))
    }
}

/// Bytes up to the line's `\n`, which is left in place.
fn line_length(rest: &[u8]) -> usize {
    rest.iter().position(|&b| b == b'\n').unwrap_or(rest.len())
}

/// `--` starts a comment only when whitespace (or the end) follows.
fn is_dash_comment(rest: &[u8]) -> bool {
    rest.starts_with(b"--")
        && rest
            .get(2)
            .is_none_or(|b| b.is_ascii_whitespace() || b.is_ascii_control())
}

/// The new delimiter of a `DELIMITER xx` line (case-insensitive, may be indented).
fn delimiter_command(line: &[u8]) -> Option<&[u8]> {
    let (word, rest) = line.trim_ascii_start().split_at_checked(9)?;
    if !word.eq_ignore_ascii_case(b"delimiter") || !rest.first()?.is_ascii_whitespace() {
        return None;
    }
    rest.split(u8::is_ascii_whitespace)
        .find(|token| !token.is_empty())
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
        assert!(split(";;\n ; -- c\n;\n# only; a comment\n/* x; */\n").is_empty());
        assert!(split("").is_empty());
        assert!(split("\n\n  \n").is_empty());
    }

    #[test]
    fn semicolons_in_quotes_do_not_end_statements() {
        assert_eq!(
            split("INSERT INTO t VALUES ('a;b', \"c;d\", `e;f`);"),
            ["INSERT INTO t VALUES ('a;b', \"c;d\", `e;f`)"]
        );
        assert_eq!(
            split("INSERT INTO t VALUES ('a;\nb');\nSELECT 2;"),
            ["INSERT INTO t VALUES ('a;\nb')", "SELECT 2"]
        );
        assert_eq!(split("SELECT '#x; -- y';"), ["SELECT '#x; -- y'"]);
    }

    #[test]
    fn handles_escaped_and_doubled_quotes() {
        assert_eq!(
            split(r"SELECT 'it\'s; fine'; SELECT 'it''s; fine';"),
            [r"SELECT 'it\'s; fine'", "SELECT 'it''s; fine'"]
        );
        assert_eq!(split(r#"SELECT "a\";b";"#), [r#"SELECT "a\";b""#]);
        // A backslash ending a line still escapes the newline.
        assert_eq!(split("SELECT 'a\\\n;b';"), ["SELECT 'a\\\n;b'"]);
        // Backticks have no backslash escape: this identifier ends at the second backtick.
        assert_eq!(
            split(r"SELECT `a\`; SELECT 2;"),
            [r"SELECT `a\`", "SELECT 2"]
        );
        assert_eq!(
            split("SELECT `a``;b`; SELECT 2;"),
            ["SELECT `a``;b`", "SELECT 2"]
        );
    }

    #[test]
    fn ignores_semicolons_in_comments_and_drops_them() {
        assert_eq!(
            split("-- a; b\nSELECT 1; -- tail; x\nSELECT 2;"),
            ["SELECT 1", "SELECT 2"]
        );
        assert_eq!(split("# x; y\nSELECT 1;"), ["SELECT 1"]);
        assert_eq!(split("SELECT 1 /* ; */ + 2;"), ["SELECT 1   + 2"]);
        assert_eq!(split("/* a;\n b; */ SELECT 1;"), ["SELECT 1"]);
        assert_eq!(split("SELECT 1;\n--"), ["SELECT 1"]);
        assert_eq!(split("SELECT 1 --\n;"), ["SELECT 1"]);
        assert_eq!(split("SELECT 1 --\tx;\n;"), ["SELECT 1"]);
    }

    #[test]
    fn double_dash_without_a_space_is_not_a_comment() {
        assert_eq!(split("SELECT 1--1;"), ["SELECT 1--1"]);
        assert_eq!(
            split("SELECT 1 --1; SELECT 2;"),
            ["SELECT 1 --1", "SELECT 2"]
        );
    }

    #[test]
    fn keeps_executable_comments_and_hints() {
        assert_eq!(
            split("/*!40101 SET NAMES utf8 */;\n"),
            ["/*!40101 SET NAMES utf8 */"]
        );
        assert_eq!(
            split("/*!40101 SET a=1; SET b=2 */;"),
            ["/*!40101 SET a=1; SET b=2 */"]
        );
        assert_eq!(
            split("SELECT /*+ NO_INDEX(t) */ 1;"),
            ["SELECT /*+ NO_INDEX(t) */ 1"]
        );
        // MariaDB's form is code there and a comment on MySQL, so it is kept for both.
        assert_eq!(
            split("/*M!100100 SET a=1; SET b=2 */; SELECT /*M! 1 */ 2;"),
            ["/*M!100100 SET a=1; SET b=2 */", "SELECT /*M! 1 */ 2"]
        );
        assert_eq!(split("/*Mx not code */ SELECT 1;"), ["SELECT 1"]);
    }

    #[test]
    fn follows_delimiter_lines() {
        let sql = "DELIMITER $$\nCREATE PROCEDURE p()\nBEGIN\n  SELECT 1;\n  SELECT 2;\nEND$$\nDELIMITER ;\nSELECT 3;\n";
        assert_eq!(
            split(sql),
            [
                "CREATE PROCEDURE p()\nBEGIN\n  SELECT 1;\n  SELECT 2;\nEND",
                "SELECT 3"
            ]
        );
        assert_eq!(
            split("delimiter //\r\nSELECT 1//\r\nSELECT 2//\r\n  DELIMITER ;\r\nSELECT 3;"),
            ["SELECT 1", "SELECT 2", "SELECT 3"]
        );
        // The new delimiter is not special inside strings, and `;` stops being one.
        assert_eq!(
            split("DELIMITER $$\nSELECT '$$' ; SELECT 1 $$\nSELECT 2;"),
            ["SELECT '$$' ; SELECT 1", "SELECT 2;"]
        );
        // DELIMITER inside a string or a statement is text.
        assert_eq!(
            split("SELECT 'a\nDELIMITER x\n';"),
            ["SELECT 'a\nDELIMITER x\n'"]
        );
        assert_eq!(split("SELECT 1\nDELIMITER x\n;"), ["SELECT 1\nDELIMITER x"]);
    }

    #[test]
    fn survives_crlf_line_ends() {
        assert_eq!(
            split("SELECT 1;\r\nSELECT\r\n 2;\r\n"),
            ["SELECT 1", "SELECT\r\n 2"]
        );
        assert_eq!(split("-- c\r\nSELECT 1; -- d\r\n"), ["SELECT 1"]);
    }

    #[test]
    fn splits_mysqldump_style_text() {
        let sql = "-- MySQL dump 10.13\n/*!40101 SET NAMES utf8mb4 */;\nDROP TABLE IF EXISTS `t`;\n\
                   CREATE TABLE `t` (\n  `a` varchar(10) DEFAULT 'x;y' COMMENT 'it''s',\n  PRIMARY KEY (`a`)\n) ENGINE=InnoDB;\n\
                   INSERT INTO `t` VALUES ('a\\n;b'),('c');\n";
        let statements = split(sql);
        assert_eq!(statements.len(), 4);
        assert_eq!(statements[3], "INSERT INTO `t` VALUES ('a\\n;b'),('c')");
        assert!(statements[2].ends_with(") ENGINE=InnoDB"));
    }
}
