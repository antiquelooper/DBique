//! CSV for table export and import (RFC 4180 plus the usual leniency).
//!
//! A field is `None` when it is empty and unquoted, `Some("")` when it was written `""`. The
//! writer and the parser agree on that, so NULL and the empty string survive a round trip. A row
//! of one NULL column is a blank line, which the parser reads back only when told the file has
//! one column.

use std::path::Path;

use tokio::fs::File;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};

use crate::error::{AppError, Result};

/// Longest physical line read at once; a file without line breaks cannot fill the memory.
const MAX_LINE: u64 = 16 << 20;
/// Largest record (a quoted field may span lines); a never-closed quote ends up here.
const MAX_RECORD: usize = 16 << 20;

/// Appends one record and its line break. A value is quoted when it holds the delimiter, a
/// quote or a line break, and an empty string always is (to tell it from NULL).
pub fn write_record<'a>(
    out: &mut Vec<u8>,
    fields: impl IntoIterator<Item = Option<&'a str>>,
    delimiter: char,
) {
    for (i, field) in fields.into_iter().enumerate() {
        if i > 0 {
            let mut buf = [0; 4];
            out.extend_from_slice(delimiter.encode_utf8(&mut buf).as_bytes());
        }
        let Some(text) = field else { continue };
        if text.is_empty() || text.contains([delimiter, '"', '\n', '\r']) {
            out.push(b'"');
            out.extend_from_slice(text.replace('"', "\"\"").as_bytes());
            out.push(b'"');
        } else {
            out.extend_from_slice(text.as_bytes());
        }
    }
    out.push(b'\n');
}

/// The delimiter a header line uses: the most frequent of `, ; tab |` outside quotes, comma on a
/// tie or when there are none.
pub fn detect_delimiter(line: &str) -> char {
    let mut counts = [(',', 0usize), (';', 0), ('\t', 0), ('|', 0)];
    let mut quoted = false;
    for ch in line.chars() {
        if ch == '"' {
            quoted = !quoted;
        } else if !quoted && let Some(entry) = counts.iter_mut().find(|(c, _)| *c == ch) {
            entry.1 += 1;
        }
    }
    // `max_by_key` keeps the last maximum; the comma is first, so reverse to let it win ties.
    counts
        .iter()
        .rev()
        .max_by_key(|(_, n)| *n)
        .map_or(',', |(c, _)| *c)
}

/// One parsed record: a field per column.
pub type Record = Vec<Option<String>>;

/// Cuts text into records. Fed one physical line at a time (with its line break), because the
/// state that outlives a line is an open quoted field, which may hold line breaks itself.
/// Blank lines between records are skipped (in a one-column file each is a row of NULL); a lone
/// `\r` is not a line break.
pub struct RecordParser {
    delimiter: char,
    /// A blank line is a record of one empty field.
    single_column: bool,
    fields: Record,
    field: String,
    /// The current field started with a quote.
    quoted: bool,
    in_quotes: bool,
    /// Inside quotes, the previous char was a `"`: the second half of `""`, or the closing quote.
    quote_seen: bool,
}

impl RecordParser {
    pub fn new(delimiter: char) -> Self {
        Self {
            delimiter,
            single_column: false,
            fields: Vec::new(),
            field: String::new(),
            quoted: false,
            in_quotes: false,
            quote_seen: false,
        }
    }

    /// For a file whose records have exactly one field.
    pub fn single_column(mut self, single: bool) -> Self {
        self.single_column = single;
        self
    }

    /// True while a quoted field is open, i.e. the next line continues the same record.
    pub fn in_record(&self) -> bool {
        self.in_quotes
    }

    /// Bytes held for the record in progress.
    pub fn pending_len(&self) -> usize {
        self.field.len()
            + self
                .fields
                .iter()
                .map(|f| f.as_ref().map_or(0, String::len))
                .sum::<usize>()
    }

    fn end_field(&mut self) {
        let text = std::mem::take(&mut self.field);
        self.fields
            .push((!text.is_empty() || self.quoted).then_some(text));
        self.quoted = false;
    }

    /// The record this line completes, if any.
    pub fn push_line(&mut self, line: &str) -> Option<Record> {
        for ch in line.chars() {
            if self.in_quotes {
                if ch == '"' {
                    if self.quote_seen {
                        self.field.push('"');
                    }
                    self.quote_seen = !self.quote_seen;
                    continue;
                }
                if !self.quote_seen {
                    self.field.push(ch);
                    continue;
                }
                // The quote before `ch` closed the field; `ch` is what follows it.
                self.in_quotes = false;
                self.quote_seen = false;
            }
            match ch {
                '"' if self.field.is_empty() && !self.quoted => {
                    self.in_quotes = true;
                    self.quoted = true;
                }
                c if c == self.delimiter => self.end_field(),
                '\n' | '\r' => {}
                c => self.field.push(c),
            }
        }
        if self.quote_seen {
            // The line ended on the closing quote (no line break after it: end of file).
            self.in_quotes = false;
            self.quote_seen = false;
        }
        if self.in_quotes {
            return None;
        }
        if !self.single_column && self.fields.is_empty() && self.field.is_empty() && !self.quoted {
            return None;
        }
        self.end_field();
        Some(std::mem::take(&mut self.fields))
    }
}

/// A CSV file read record by record.
pub struct CsvFile {
    reader: BufReader<File>,
    parser: RecordParser,
    /// Physical lines read so far.
    line: u64,
    buf: Vec<u8>,
}

fn read_error(e: std::io::Error) -> AppError {
    AppError::Internal(format!("Cannot read the file: {e}"))
}

fn open_error(path: &Path, e: std::io::Error) -> AppError {
    AppError::Internal(format!("Cannot open {}: {e}", path.display()))
}

impl CsvFile {
    /// `single_column`: the records have one field, so a blank line is a row of NULL.
    pub async fn open(path: &Path, delimiter: char, single_column: bool) -> Result<Self> {
        let file = File::open(path).await.map_err(|e| open_error(path, e))?;
        Ok(Self {
            reader: BufReader::new(file),
            parser: RecordParser::new(delimiter).single_column(single_column),
            line: 0,
            buf: Vec::new(),
        })
    }

    /// The next record and the number of the line it starts on (1-based).
    pub async fn next_record(&mut self) -> Result<Option<(u64, Record)>> {
        let mut start = self.line + 1;
        loop {
            self.buf.clear();
            let n = (&mut self.reader)
                .take(MAX_LINE)
                .read_until(b'\n', &mut self.buf)
                .await
                .map_err(read_error)?;
            if n == 0 {
                return if self.parser.in_record() {
                    Err(AppError::Invalid(format!(
                        "Line {start}: a quoted field is never closed"
                    )))
                } else {
                    Ok(None)
                };
            }
            self.line += 1;
            if n as u64 == MAX_LINE && !self.buf.ends_with(b"\n") {
                return Err(AppError::Invalid(format!(
                    "Line {}: the line is too long",
                    self.line
                )));
            }
            let text = std::str::from_utf8(&self.buf)
                .map_err(|_| AppError::Invalid(format!("Line {}: not valid UTF-8", self.line)))?;
            let text = if self.line == 1 {
                text.strip_prefix('\u{feff}').unwrap_or(text)
            } else {
                text
            };
            if !self.parser.in_record() {
                start = self.line;
            }
            if let Some(record) = self.parser.push_line(text) {
                return Ok(Some((start, record)));
            }
            if self.parser.pending_len() > MAX_RECORD {
                return Err(AppError::Invalid(format!(
                    "Line {start}: a quoted field is never closed (the record is over {} MB)",
                    MAX_RECORD >> 20
                )));
            }
        }
    }
}

/// The delimiter of a file, from its first line.
pub async fn file_delimiter(path: &Path) -> Result<char> {
    let file = File::open(path).await.map_err(|e| open_error(path, e))?;
    let mut first = Vec::new();
    BufReader::new(file)
        .take(MAX_LINE)
        .read_until(b'\n', &mut first)
        .await
        .map_err(read_error)?;
    let text = String::from_utf8_lossy(&first);
    Ok(detect_delimiter(text.trim_start_matches('\u{feff}')))
}

/// The delimiter option: exactly one character.
pub fn parse_delimiter(text: &str) -> Result<char> {
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c != '"' && c != '\n' && c != '\r' => Ok(c),
        _ => Err(AppError::Invalid(
            "The delimiter must be one character".into(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delimiter_is_one_plain_character() {
        assert_eq!(parse_delimiter(",").unwrap(), ',');
        assert_eq!(parse_delimiter("\t").unwrap(), '\t');
        for bad in ["", ",,", "\"", "\n"] {
            assert!(parse_delimiter(bad).is_err(), "{bad:?}");
        }
    }

    fn parse(text: &str, delimiter: char) -> Vec<Record> {
        let mut parser = RecordParser::new(delimiter);
        let mut records = Vec::new();
        for line in text.split_inclusive('\n') {
            records.extend(parser.push_line(line));
        }
        assert!(!parser.in_record(), "quote left open");
        records
    }

    fn some(s: &str) -> Option<String> {
        Some(s.to_string())
    }

    #[test]
    fn writes_quotes_only_where_needed() {
        let mut out = Vec::new();
        write_record(
            &mut out,
            [
                Some("plain"),
                None,
                Some(""),
                Some("a,b"),
                Some("say \"hi\""),
                Some("l1\nl2"),
            ],
            ',',
        );
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "plain,,\"\",\"a,b\",\"say \"\"hi\"\"\",\"l1\nl2\"\n"
        );
        let mut out = Vec::new();
        write_record(&mut out, [Some("a;b"), Some("c,d")], ';');
        assert_eq!(String::from_utf8(out).unwrap(), "\"a;b\";c,d\n");
    }

    #[test]
    fn parses_what_the_writer_writes() {
        let records: Vec<Record> = vec![
            vec![some("id"), some("note")],
            vec![some("1"), None],
            vec![some("2"), some("")],
            vec![some("3"), some("multi\nline, with \"quotes\"")],
            vec![some("4"), some("김민준")],
            vec![None, None],
        ];
        let mut text = Vec::new();
        for r in &records {
            write_record(&mut text, r.iter().map(|f| f.as_deref()), ',');
        }
        assert_eq!(parse(&String::from_utf8(text).unwrap(), ','), records);
    }

    #[test]
    fn handles_crlf_blank_lines_and_a_missing_final_newline() {
        assert_eq!(
            parse("a,b\r\n\r\n1,\"x\"\r\n\n2,3", ','),
            vec![
                vec![some("a"), some("b")],
                vec![some("1"), some("x")],
                vec![some("2"), some("3")],
            ]
        );
        // A quoted field that ends the file without a line break.
        assert_eq!(parse("1,\"x\"", ','), vec![vec![some("1"), some("x")]]);
    }

    #[test]
    fn a_blank_line_is_a_null_row_only_in_a_one_column_file() {
        let mut text = Vec::new();
        for r in [Some("a"), None, Some(""), Some("b"), None] {
            write_record(&mut text, [r], ',');
        }
        let text = String::from_utf8(text).unwrap();
        assert_eq!(text, "a\n\n\"\"\nb\n\n");
        let mut parser = RecordParser::new(',').single_column(true);
        let rows: Vec<Record> = text
            .split_inclusive('\n')
            .filter_map(|line| parser.push_line(line))
            .collect();
        assert_eq!(
            rows,
            [
                vec![some("a")],
                vec![None],
                vec![some("")],
                vec![some("b")],
                vec![None]
            ]
        );
        // Anywhere else a blank line is only spacing.
        assert_eq!(parse(&text, ',').len(), 3);
    }

    #[test]
    fn keeps_line_breaks_inside_quotes_and_reports_the_open_record() {
        let mut parser = RecordParser::new(',');
        assert!(parser.push_line("1,\"a\r\n").is_none());
        assert!(parser.in_record());
        assert!(parser.push_line("b\"\"c\n").is_none());
        assert_eq!(
            parser.push_line("d\",2\n"),
            Some(vec![some("1"), some("a\r\nb\"c\nd"), some("2")])
        );
        assert!(!parser.in_record());
    }

    #[test]
    fn a_stray_quote_inside_a_plain_field_is_literal() {
        assert_eq!(
            parse("5\" pipe,x\"y\n", ','),
            vec![vec![some("5\" pipe"), some("x\"y")]]
        );
    }

    #[test]
    fn an_unclosed_quote_is_an_error_at_the_end() {
        let mut parser = RecordParser::new(',');
        assert!(parser.push_line("1,\"never closed\n").is_none());
        assert!(parser.pending_len() > 0);
        assert!(parser.in_record());
    }

    #[test]
    fn detects_the_delimiter() {
        assert_eq!(detect_delimiter("a,b,c\n"), ',');
        assert_eq!(detect_delimiter("a;b;c\n"), ';');
        assert_eq!(detect_delimiter("a\tb\tc\n"), '\t');
        assert_eq!(detect_delimiter("a|b|c\n"), '|');
        assert_eq!(detect_delimiter("\"a;b;c\",d\n"), ',');
        assert_eq!(detect_delimiter("single\n"), ',');
        assert_eq!(detect_delimiter("a,b;c\n"), ',');
    }

    #[test]
    fn works_with_other_delimiters() {
        assert_eq!(
            parse("a;\"b;c\";d\n", ';'),
            vec![vec![some("a"), some("b;c"), some("d")]]
        );
        assert_eq!(
            parse("a\t\tb\n", '\t'),
            vec![vec![some("a"), None, some("b")]]
        );
    }
}
