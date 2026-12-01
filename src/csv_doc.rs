//! The CSV document model: parsing, serializing and structural edits.
//!
//! Kept free of any UI types so it can be unit tested on its own.

use anyhow::Result;

/// Delimiters offered in the format picker, in display order.
pub const DELIMITERS: &[(u8, &str)] = &[
    (b',', "Comma ( , )"),
    (b';', "Semicolon ( ; )"),
    (b'\t', "Tab"),
    (b'|', "Pipe ( | )"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CsvFormat {
    pub delimiter: u8,
    /// Whether the first record holds the column names.
    pub has_header: bool,
}

impl Default for CsvFormat {
    fn default() -> Self {
        Self {
            delimiter: b',',
            has_header: true,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CsvDoc {
    /// Column names. Always `columns` long; when the format has no header row
    /// these are display names only and are never written out.
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    /// Line terminator the source used, kept on save.
    pub crlf: bool,
}

/// Picks the delimiter from [`DELIMITERS`] that splits the first few lines
/// most consistently, falling back to a comma.
#[must_use]
pub fn sniff_delimiter(text: &str) -> u8 {
    let lines: Vec<&str> = text.lines().filter(|l| !l.is_empty()).take(10).collect();
    if lines.is_empty() {
        return b',';
    }
    DELIMITERS
        .iter()
        .map(|&(d, _)| {
            let counts: Vec<usize> = lines
                .iter()
                .map(|l| l.bytes().filter(|&b| b == d).count())
                .collect();
            let first = counts[0];
            let consistent = counts.iter().all(|&c| c == first);
            // Prefer a delimiter that appears on every line the same number of
            // times; among those, the one that splits into the most fields.
            let score = if first == 0 {
                0
            } else if consistent {
                first * 2 + 1
            } else {
                first
            };
            (score, d)
        })
        .max_by_key(|&(score, _)| score)
        .filter(|&(score, _)| score > 0)
        .map_or(b',', |(_, d)| d)
}

/// Parses `text` into plain records, padding ragged rows to the widest one.
///
/// # Errors
///
/// Fails when the text is not valid delimited data, e.g. a quoted field
/// that never closes.
pub fn parse_records(text: &str, delimiter: u8) -> Result<Vec<Vec<String>>> {
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .has_headers(false)
        .flexible(true)
        .from_reader(text.as_bytes());
    let mut records = Vec::new();
    for record in reader.records() {
        records.push(record?.iter().map(str::to_string).collect::<Vec<_>>());
    }
    let width = records.iter().map(Vec::len).max().unwrap_or(0);
    for record in &mut records {
        record.resize(width, String::new());
    }
    Ok(records)
}

/// Writes `records` as delimited text with the given line terminator.
///
/// # Errors
///
/// Fails when the CSV writer cannot write a record.
pub fn write_records<'a>(
    records: impl IntoIterator<Item = &'a Vec<String>>,
    delimiter: u8,
    crlf: bool,
) -> Result<String> {
    let mut writer = csv::WriterBuilder::new()
        .delimiter(delimiter)
        .flexible(true)
        .terminator(if crlf {
            csv::Terminator::CRLF
        } else {
            csv::Terminator::Any(b'\n')
        })
        .from_writer(Vec::new());
    for record in records {
        writer.write_record(record)?;
    }
    Ok(String::from_utf8(writer.into_inner()?)?)
}

#[must_use]
pub fn default_column_name(col_ix: usize) -> String {
    format!("Column {}", col_ix + 1)
}

impl CsvDoc {
    /// An empty document with a few blank columns and rows to type into.
    pub fn blank() -> Self {
        Self {
            headers: (0..3).map(default_column_name).collect(),
            rows: vec![vec![String::new(); 3]; 5],
            crlf: false,
        }
    }

    /// Parses `text`, taking the first record as the header row when the
    /// format has one.
    ///
    /// # Errors
    ///
    /// Fails when the text is not valid delimited data.
    pub fn parse(text: &str, format: CsvFormat) -> Result<Self> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut rows = parse_records(text, format.delimiter)?;
        let width = rows.first().map_or(0, Vec::len);
        let headers = if format.has_header && !rows.is_empty() {
            rows.remove(0)
        } else {
            (0..width).map(default_column_name).collect()
        };
        Ok(Self {
            headers,
            rows,
            crlf: text.contains("\r\n"),
        })
    }

    /// Writes the document as text in `format`.
    ///
    /// # Errors
    ///
    /// Fails when the CSV writer cannot write a record.
    pub fn serialize(&self, format: CsvFormat) -> Result<String> {
        let header = format.has_header.then_some(&self.headers);
        write_records(
            header.into_iter().chain(&self.rows),
            format.delimiter,
            self.crlf,
        )
    }

    #[must_use]
    pub fn columns(&self) -> usize {
        self.headers.len()
    }

    /// Turns the header row into the first data row, or the reverse.
    pub fn set_has_header(&mut self, has_header: bool) {
        if has_header {
            if !self.rows.is_empty() {
                self.headers = self.rows.remove(0);
            }
        } else {
            let names = (0..self.columns()).map(default_column_name).collect();
            let headers = std::mem::replace(&mut self.headers, names);
            self.rows.insert(0, headers);
        }
    }

    /// Inserts `rows` at `at`, sized to the current columns. Widens the
    /// document when a row is wider than it.
    pub fn insert_rows(&mut self, at: usize, rows: Vec<Vec<String>>) {
        let width = rows.iter().map(Vec::len).max().unwrap_or(0);
        while self.columns() < width {
            self.insert_column(self.columns(), None);
        }
        let at = at.min(self.rows.len());
        let columns = self.columns();
        self.rows.splice(
            at..at,
            rows.into_iter().map(|mut row| {
                row.resize(columns, String::new());
                row
            }),
        );
    }

    pub fn insert_blank_row(&mut self, at: usize) {
        self.insert_rows(at, vec![Vec::new()]);
    }

    /// Removes the rows at `indices` (any order, duplicates allowed).
    pub fn delete_rows(&mut self, indices: impl IntoIterator<Item = usize>) {
        let mut indices: Vec<usize> = indices.into_iter().collect();
        indices.sort_unstable();
        indices.dedup();
        for ix in indices.into_iter().rev() {
            if ix < self.rows.len() {
                self.rows.remove(ix);
            }
        }
    }

    pub fn insert_column(&mut self, at: usize, name: Option<String>) {
        let at = at.min(self.columns());
        let name = name.unwrap_or_else(|| self.unique_column_name());
        self.headers.insert(at, name);
        for row in &mut self.rows {
            row.insert(at, String::new());
        }
    }

    pub fn delete_column(&mut self, col_ix: usize) {
        if col_ix >= self.columns() {
            return;
        }
        self.headers.remove(col_ix);
        for row in &mut self.rows {
            row.remove(col_ix);
        }
    }

    pub fn cell(&self, row_ix: usize, col_ix: usize) -> &str {
        self.rows
            .get(row_ix)
            .and_then(|row| row.get(col_ix))
            .map_or("", String::as_str)
    }

    pub fn set_cell(&mut self, row_ix: usize, col_ix: usize, value: String) {
        if let Some(cell) = self.rows.get_mut(row_ix).and_then(|r| r.get_mut(col_ix)) {
            *cell = value;
        }
    }

    /// Writes `block` with its top-left corner at the given cell, growing the
    /// document to fit.
    pub fn paste_block(&mut self, row_ix: usize, col_ix: usize, block: Vec<Vec<String>>) {
        let width = block.iter().map(Vec::len).max().unwrap_or(0);
        while self.columns() < col_ix + width {
            self.insert_column(self.columns(), None);
        }
        while self.rows.len() < row_ix + block.len() {
            self.insert_blank_row(self.rows.len());
        }
        for (r, values) in block.into_iter().enumerate() {
            for (c, value) in values.into_iter().enumerate() {
                self.set_cell(row_ix + r, col_ix + c, value);
            }
        }
    }

    fn unique_column_name(&self) -> String {
        // At most `columns` names can be taken, so one of the next
        // `columns + 1` candidates is always free.
        (self.columns()..=self.columns() * 2)
            .map(default_column_name)
            .find(|name| !self.headers.contains(name))
            .expect("one of columns + 1 names is free")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(cells: &[&str]) -> Vec<String> {
        cells.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn parses_with_header_and_quotes() {
        let doc = CsvDoc::parse("a,b\n1,\"x,y\"\n2\n", CsvFormat::default()).unwrap();
        assert_eq!(doc.headers, row(&["a", "b"]));
        assert_eq!(doc.rows, vec![row(&["1", "x,y"]), row(&["2", ""])]);
    }

    #[test]
    fn parses_without_header() {
        let format = CsvFormat {
            delimiter: b';',
            has_header: false,
        };
        let doc = CsvDoc::parse("a;b\n1;2\n", format).unwrap();
        assert_eq!(doc.headers, row(&["Column 1", "Column 2"]));
        assert_eq!(doc.rows.len(), 2);
    }

    #[test]
    fn round_trips_crlf_and_quotes() {
        let text = "a,b\r\n1,\"x,y\"\r\n";
        let doc = CsvDoc::parse(text, CsvFormat::default()).unwrap();
        assert_eq!(doc.serialize(CsvFormat::default()).unwrap(), text);
    }

    #[test]
    fn strips_bom() {
        let doc = CsvDoc::parse("\u{feff}a,b\n1,2\n", CsvFormat::default()).unwrap();
        assert_eq!(doc.headers[0], "a");
    }

    #[test]
    fn sniffs_delimiters() {
        assert_eq!(sniff_delimiter("a;b;c\n1;2;3"), b';');
        assert_eq!(sniff_delimiter("a\tb\n1\t2"), b'\t');
        assert_eq!(sniff_delimiter("a,b\n1,2"), b',');
        assert_eq!(sniff_delimiter("single"), b',');
    }

    #[test]
    fn toggles_header_row() {
        let mut doc = CsvDoc::parse("a,b\n1,2\n", CsvFormat::default()).unwrap();
        doc.set_has_header(false);
        assert_eq!(doc.rows[0], row(&["a", "b"]));
        assert_eq!(doc.headers, row(&["Column 1", "Column 2"]));
        doc.set_has_header(true);
        assert_eq!(doc.headers, row(&["a", "b"]));
        assert_eq!(doc.rows, vec![row(&["1", "2"])]);
    }

    #[test]
    fn inserts_and_deletes_rows_and_columns() {
        let mut doc = CsvDoc::parse("a,b\n1,2\n3,4\n", CsvFormat::default()).unwrap();
        doc.insert_blank_row(1);
        assert_eq!(doc.rows[1], row(&["", ""]));
        doc.insert_column(1, None);
        assert_eq!(doc.headers, row(&["a", "Column 3", "b"]));
        assert_eq!(doc.rows[0], row(&["1", "", "2"]));
        doc.delete_column(1);
        doc.delete_rows([0, 1]);
        assert_eq!(doc.rows, vec![row(&["3", "4"])]);
    }

    #[test]
    fn inserting_wide_rows_adds_columns() {
        let mut doc = CsvDoc::parse("a\n1\n", CsvFormat::default()).unwrap();
        doc.insert_rows(0, vec![row(&["x", "y"])]);
        assert_eq!(doc.columns(), 2);
        assert_eq!(doc.rows, vec![row(&["x", "y"]), row(&["1", ""])]);
    }

    #[test]
    fn pastes_block_growing_document() {
        let mut doc = CsvDoc::parse("a,b\n1,2\n", CsvFormat::default()).unwrap();
        doc.paste_block(0, 1, vec![row(&["x", "y"]), row(&["z"])]);
        assert_eq!(doc.rows, vec![row(&["1", "x", "y"]), row(&["", "z", ""])]);
    }
}
