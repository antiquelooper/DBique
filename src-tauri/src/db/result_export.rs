//! Whole-result export shared by the MySQL and MongoDB engines.
//!
//! An engine runs the statement again and feeds its rows here one at a time, already encoded for
//! the format (each engine keeps its own CSV and JSON rules). The
//! writer only owns the file: it writes beside the target and renames over it when complete, so a
//! failed export leaves nothing half written and an existing file as it was.

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::time::Instant;

use rust_xlsxwriter::{Format, Workbook, XlsxError};
use serde::{Deserialize, Serialize};
use tokio::fs::File;
use tokio::io::{AsyncWriteExt, BufWriter};

use super::elapsed_ms;
use super::mysql::dump::file_safe;
use crate::error::{AppError, Result};

/// Rows an export writes at most; a longer result stops here and the report says so.
pub const ROW_CAP: u64 = 1_000_000;
/// Data rows one Excel sheet holds: 1,048,576 rows, one of them the header.
const XLSX_MAX_ROWS: u64 = 1_048_575;
/// UTF-16 units one Excel cell holds.
const XLSX_MAX_CELL: usize = 32_767;
/// Digits an Excel number keeps exactly (it is a double).
const XLSX_EXACT_DIGITS: usize = 15;
/// Write buffer of every file a table or result export (and a dump) streams to.
pub(super) const WRITE_BUFFER: usize = 256 << 10;

// The cap is what keeps an Excel export under the sheet limit; `xlsx_room` stays as the guard.
const _: () = assert!(ROW_CAP <= XLSX_MAX_ROWS);

/// Where an export is written before it is complete: beside `path`, renamed over it by
/// `settle_part`, so a failed export leaves an existing file at `path` as it was.
pub fn part_path(path: &Path) -> PathBuf {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".dbique-part");
    PathBuf::from(tmp)
}

/// Renames the finished part file over `path`, or removes it when the export failed. The
/// writer must be flushed and dropped before this runs (Windows cannot rename an open file).
pub async fn settle_part<T>(tmp: &Path, path: &Path, outcome: Result<T>) -> Result<T> {
    let outcome = match outcome {
        Ok(value) => tokio::fs::rename(tmp, path)
            .await
            .map(|()| value)
            .map_err(write_error),
        Err(e) => Err(e),
    };
    if outcome.is_err() {
        let _ = tokio::fs::remove_file(tmp).await;
    }
    outcome
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ResultFormat {
    Csv,
    Json,
    Xlsx,
}

impl ResultFormat {
    /// Name and extensions for the save dialog's filter.
    pub fn filter(self) -> (&'static str, &'static [&'static str]) {
        match self {
            Self::Csv => ("CSV", &["csv"]),
            Self::Json => ("JSON", &["json"]),
            Self::Xlsx => ("Excel", &["xlsx"]),
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Csv => "Export result as CSV",
            Self::Json => "Export result as JSON",
            Self::Xlsx => "Export result as Excel",
        }
    }

    /// `<stem>.<ext>` for the save dialog.
    pub fn file_name(self, stem: &str) -> String {
        format!("{}.{}", file_safe(stem), self.filter().1[0])
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResultExportReport {
    pub path: String,
    pub rows: u64,
    pub bytes: u64,
    pub elapsed_ms: u64,
    /// The result had more rows than the cap; the file holds the first `rows`.
    pub capped: bool,
    /// Excel only: cells whose text was cut to the 32,767 characters a cell holds.
    pub clipped_cells: u64,
}

/// One Excel cell. Text borrows from the row where it can.
pub enum Cell<'a> {
    Blank,
    Bool(bool),
    Num(f64),
    Text(Cow<'a, str>),
}

/// `text` as an Excel number, when a double keeps it exactly: floats always, integers and
/// DECIMALs up to 15 digits (more would lose digits, so they stay text).
pub fn number(text: &str, float: bool) -> Option<f64> {
    let n: f64 = text.parse().ok().filter(|n: &f64| n.is_finite())?;
    (float || text.bytes().filter(u8::is_ascii_digit).count() <= XLSX_EXACT_DIGITS).then_some(n)
}

/// `text` cut to what one Excel cell holds, and whether it was cut.
fn clip(text: &str) -> (&str, bool) {
    // UTF-16 units never outnumber bytes, so short text needs no count.
    if text.len() <= XLSX_MAX_CELL {
        return (text, false);
    }
    let mut units = 0;
    for (at, ch) in text.char_indices() {
        units += ch.len_utf16();
        if units > XLSX_MAX_CELL {
            return (&text[..at], true);
        }
    }
    (text, false)
}

/// Whether a sheet that already holds `rows` data rows has room for another.
fn xlsx_room(rows: u64) -> Result<()> {
    if rows >= XLSX_MAX_ROWS {
        return Err(AppError::Invalid(format!(
            "An Excel sheet holds at most {XLSX_MAX_ROWS} rows; export CSV instead"
        )));
    }
    Ok(())
}

fn xlsx_error(e: XlsxError) -> AppError {
    AppError::Invalid(format!("Cannot write the Excel file: {e}"))
}

fn write_error(e: std::io::Error) -> AppError {
    AppError::Internal(format!("Cannot write the export file: {e}"))
}

enum Sink {
    /// CSV and JSON.
    Text(BufWriter<File>),
    /// Rows go to a temp file as they come (constant-memory mode), so size does not matter.
    Xlsx(Box<Workbook>),
}

pub struct ResultWriter {
    format: ResultFormat,
    path: PathBuf,
    tmp: PathBuf,
    sink: Sink,
    /// Data rows written (the header is not one).
    rows: u64,
    clipped: u64,
}

/// An engine fed the writer a row of another format than it was created for.
fn wrong_format() -> AppError {
    AppError::Internal("The row does not match the export format".into())
}

impl ResultWriter {
    pub async fn create(path: &Path, format: ResultFormat) -> Result<Self> {
        let tmp = part_path(path);
        let sink = if format == ResultFormat::Xlsx {
            let mut book = Workbook::new();
            let sheet = book
                .add_worksheet_with_constant_memory()
                .map_err(xlsx_error)?;
            sheet.set_name("Result").map_err(xlsx_error)?;
            sheet.set_freeze_panes(1, 0).map_err(xlsx_error)?;
            Sink::Xlsx(Box::new(book))
        } else {
            let file = File::create(&tmp).await.map_err(|e| {
                AppError::Internal(format!("Cannot create {}: {e}", path.display()))
            })?;
            let mut w = BufWriter::with_capacity(WRITE_BUFFER, file);
            if format == ResultFormat::Json {
                w.write_all(b"[").await.map_err(write_error)?;
            }
            Sink::Text(w)
        };
        Ok(Self {
            format,
            path: path.to_path_buf(),
            tmp,
            sink,
            rows: 0,
            clipped: 0,
        })
    }

    pub fn format(&self) -> ResultFormat {
        self.format
    }

    /// Data rows written so far.
    pub fn rows(&self) -> u64 {
        self.rows
    }

    /// Raw bytes of a text format: the CSV header record.
    pub async fn put(&mut self, data: &[u8]) -> Result<()> {
        let Sink::Text(w) = &mut self.sink else {
            return Err(wrong_format());
        };
        w.write_all(data).await.map_err(write_error)
    }

    /// One CSV record with its line break.
    pub async fn csv_row(&mut self, record: &[u8]) -> Result<()> {
        self.put(record).await?;
        self.rows += 1;
        Ok(())
    }

    /// One JSON value, an element of the array.
    pub async fn json_row(&mut self, element: &[u8]) -> Result<()> {
        self.put(if self.rows == 0 { b"\n  " } else { b",\n  " })
            .await?;
        self.put(element).await?;
        self.rows += 1;
        Ok(())
    }

    pub fn xlsx_header(&mut self, names: &[String]) -> Result<()> {
        let Sink::Xlsx(book) = &mut self.sink else {
            return Err(wrong_format());
        };
        let bold = Format::new().set_bold();
        let sheet = book.worksheet_from_index(0).map_err(xlsx_error)?;
        for (col, name) in names.iter().enumerate() {
            let col = u16::try_from(col).map_err(|_| {
                AppError::Invalid("An Excel sheet holds at most 16,384 columns".into())
            })?;
            sheet
                .write_string_with_format(0, col, clip(name).0, &bold)
                .map_err(xlsx_error)?;
        }
        Ok(())
    }

    /// One data row; the header is row 0, so data starts at 1.
    pub fn xlsx_row<'a>(&mut self, cells: impl IntoIterator<Item = Cell<'a>>) -> Result<()> {
        xlsx_room(self.rows)?;
        let Sink::Xlsx(book) = &mut self.sink else {
            return Err(wrong_format());
        };
        let sheet = book.worksheet_from_index(0).map_err(xlsx_error)?;
        let row = u32::try_from(self.rows + 1).map_err(AppError::internal)?;
        for (col, cell) in cells.into_iter().enumerate() {
            let col = u16::try_from(col).map_err(AppError::internal)?;
            match cell {
                Cell::Blank => continue,
                Cell::Bool(b) => sheet.write_boolean(row, col, b),
                Cell::Num(n) => sheet.write_number(row, col, n),
                Cell::Text(text) => {
                    let (text, cut) = clip(&text);
                    self.clipped += u64::from(cut);
                    sheet.write_string(row, col, text)
                }
            }
            .map_err(xlsx_error)?;
        }
        self.rows += 1;
        Ok(())
    }

    /// Closes the file and moves it to its name. `capped`: the result had more rows than were written.
    pub async fn finish(self, capped: bool, started: Instant) -> Result<ResultExportReport> {
        let Self {
            format,
            path,
            tmp,
            sink,
            rows,
            clipped,
        } = self;
        let done = match sink {
            Sink::Text(mut w) => async {
                if format == ResultFormat::Json {
                    w.write_all(if rows == 0 { b"]\n" } else { b"\n]\n" })
                        .await?;
                }
                w.flush().await?;
                w.shutdown().await
            }
            .await
            .map_err(write_error),
            Sink::Xlsx(mut book) => {
                let target = tmp.clone();
                tokio::task::spawn_blocking(move || book.save(&target))
                    .await
                    .map_err(AppError::internal)
                    .and_then(|saved| saved.map_err(xlsx_error))
            }
        };
        let renamed = match done {
            Ok(()) => tokio::fs::rename(&tmp, &path).await.map_err(write_error),
            Err(e) => Err(e),
        };
        if let Err(e) = renamed {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(e);
        }
        Ok(ResultExportReport {
            path: path.display().to_string(),
            rows,
            bytes: tokio::fs::metadata(&path).await.map_or(0, |m| m.len()),
            elapsed_ms: elapsed_ms(started),
            capped,
            clipped_cells: clipped,
        })
    }

    /// Drops what was written; an existing file at the target is left as it was.
    pub async fn discard(self) {
        drop(self.sink);
        let _ = tokio::fs::remove_file(&self.tmp).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_stay_text_when_a_double_would_lose_digits() {
        assert_eq!(number("42", false), Some(42.0));
        assert_eq!(number("-12.50", false), Some(-12.5));
        assert_eq!(number("123456789012345", false), Some(123456789012345.0));
        // 16 digits: a DECIMAL or BIGINT this long stays exact as text.
        assert_eq!(number("1234567890123456", false), None);
        // A DOUBLE is inexact anyway.
        assert_eq!(number("1.234567890123456", true), Some(1.234567890123456));
        assert_eq!(number("not a number", true), None);
        assert_eq!(number("inf", true), None);
    }

    #[test]
    fn cells_are_cut_at_what_excel_holds() {
        let fits = "a".repeat(XLSX_MAX_CELL);
        assert_eq!(clip(&fits), (fits.as_str(), false));
        let long = "a".repeat(XLSX_MAX_CELL + 1);
        assert_eq!(clip(&long), (&long[..XLSX_MAX_CELL], true));
        // Emoji take two UTF-16 units: 16,383 of them fit, the next one does not.
        let emoji = "😀".repeat(16_384);
        let (cut, was_cut) = clip(&emoji);
        assert!(was_cut);
        assert_eq!(cut.chars().count(), 16_383);
    }

    #[test]
    fn a_sheet_refuses_the_row_past_its_limit() {
        assert!(xlsx_room(0).is_ok());
        assert!(xlsx_room(XLSX_MAX_ROWS - 1).is_ok());
        let e = xlsx_room(XLSX_MAX_ROWS).unwrap_err();
        assert!(e.to_string().contains("1048575"), "{e}");
    }

    #[test]
    fn file_names_carry_the_extension_and_stay_safe() {
        assert_eq!(ResultFormat::Csv.file_name("result"), "result.csv");
        assert_eq!(ResultFormat::Xlsx.file_name("a/b:c"), "a_b_c.xlsx");
    }

    #[tokio::test]
    async fn json_rows_make_one_array_and_no_rows_make_an_empty_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.json");
        let mut w = ResultWriter::create(&path, ResultFormat::Json)
            .await
            .unwrap();
        w.json_row(br#"{"a":1}"#).await.unwrap();
        w.json_row(br#"{"a":2}"#).await.unwrap();
        let report = w.finish(true, Instant::now()).await.unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text, "[\n  {\"a\":1},\n  {\"a\":2}\n]\n");
        assert_eq!(
            (report.rows, report.bytes, report.capped),
            (2, text.len() as u64, true)
        );

        let w = ResultWriter::create(&path, ResultFormat::Json)
            .await
            .unwrap();
        w.finish(false, Instant::now()).await.unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "[]\n");
    }

    #[tokio::test]
    async fn a_discarded_export_leaves_the_old_file_and_no_part_file() {
        let dir = tempfile::tempdir().unwrap();
        for format in [ResultFormat::Csv, ResultFormat::Json, ResultFormat::Xlsx] {
            let path = dir.path().join("out.bin");
            std::fs::write(&path, "keep me").unwrap();
            let mut w = ResultWriter::create(&path, format).await.unwrap();
            match format {
                ResultFormat::Csv => w.csv_row(b"a,b\n").await.unwrap(),
                ResultFormat::Json => w.json_row(b"{}").await.unwrap(),
                ResultFormat::Xlsx => w.xlsx_row([Cell::Num(1.0)]).unwrap(),
            }
            w.discard().await;
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "keep me");
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        }
    }

    #[tokio::test]
    async fn an_excel_export_is_a_zip_and_refuses_a_full_sheet() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.xlsx");
        let mut w = ResultWriter::create(&path, ResultFormat::Xlsx)
            .await
            .unwrap();
        w.xlsx_header(&["a".to_string(), "b".to_string()]).unwrap();
        w.xlsx_row([Cell::Num(1.0), Cell::Text("x".into())])
            .unwrap();
        w.xlsx_row([Cell::Blank, Cell::Bool(true)]).unwrap();
        w.rows = XLSX_MAX_ROWS;
        let e = w.xlsx_row([Cell::Blank]).unwrap_err();
        assert!(e.to_string().contains("Excel"), "{e}");
        w.rows = 2;
        let report = w.finish(false, Instant::now()).await.unwrap();
        assert_eq!(report.rows, 2);
        assert_eq!(&std::fs::read(&path).unwrap()[..2], b"PK");
    }
}
