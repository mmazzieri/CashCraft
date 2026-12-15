//! Rows of an Excel 2007+ statement (`.xlsx`), as text, the same as those of an Excel 97 one. Banks give these files other
//! extensions too (BBVA writes `.excel`): they are known by their contents.

use crate::i18n::tr;
use crate::xls;
use anyhow::{Result, anyhow, bail};
use craft_xlsx::{CellValue, Limits, Package, SheetKind, Styles, Value, builtin_format};

/// A statement is a short table: far below what a spreadsheet application would accept.
const MAX_CELLS: usize = 500_000;
/// Columns past this one are not read.
const MAX_COLUMNS: usize = 64;
/// Rows past this one are not read.
const MAX_ROWS: usize = 1_000_000;

fn limits() -> Limits {
    Limits {
        package: craft_opc::Limits::new(2_000, 64 << 20, 128 << 20),
        xml: craft_xml::Limits { max_input: 64 << 20, ..craft_xml::Limits::DEFAULT },
        binary_records: 4_000_000,
        binary_cells: MAX_CELLS,
        binary_text: 32 << 20,
        binary_formula_text: 4 << 20,
    }
}

/// Whether the bytes are a ZIP package whose main part is a workbook.
pub fn is_xlsx(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04") && Package::open(bytes, &limits()).and_then(|mut p| p.workbook()).is_ok()
}

/// The first worksheet that has any cell.
pub fn rows(bytes: &[u8]) -> Result<Vec<Vec<String>>> {
    let mut package = Package::open(bytes, &limits()).map_err(|e| anyhow!(e))?;
    let book = package.workbook().map_err(|e| anyhow!(e))?;
    let strings = package.shared_strings().map_err(|e| anyhow!(e))?;
    // A binary workbook has no styles: its dates are numbers, as the cells hold them.
    let styles = package.styles().ok().flatten();
    for entry in book.sheets.iter().filter(|s| s.kind == SheetKind::Worksheet) {
        let mut rows: Vec<Vec<String>> = Vec::new();
        let mut cells = 0usize;
        package
            .sheet(entry, |row| {
                let r = row.index as usize;
                if r >= MAX_ROWS {
                    return Ok(());
                }
                for cell in &row.cells {
                    let c = cell.at.col as usize;
                    if c >= MAX_COLUMNS || cell.value == CellValue::Empty {
                        continue;
                    }
                    cells += 1;
                    if cells > MAX_CELLS {
                        return Err(craft_xlsx::Error::TooLarge(tr("the sheet has too many cells").to_string()));
                    }
                    let value = cell.value.resolve(&strings, book.date_1904);
                    let text = text(&value, styles.as_ref(), cell.style, book.date_1904);
                    if text.is_empty() {
                        continue;
                    }
                    if rows.len() <= r {
                        rows.resize(r + 1, Vec::new());
                    }
                    if let Some(line) = rows.get_mut(r) {
                        if line.len() <= c {
                            line.resize(c + 1, String::new());
                        }
                        if let Some(slot) = line.get_mut(c) {
                            *slot = text;
                        }
                    }
                }
                Ok(())
            })
            .map_err(|e| anyhow!(e))?;
        if !rows.is_empty() {
            return Ok(rows);
        }
    }
    bail!(tr("the workbook is empty"))
}

fn text(value: &Value, styles: Option<&Styles>, style: u32, from_1904: bool) -> String {
    match value {
        Value::Text(s) => s.trim().to_string(),
        Value::Number(n) if shows_day(styles, style) => xls::date(*n, from_1904).unwrap_or_default(),
        Value::Number(n) => xls::number(*n),
        _ => String::new(),
    }
}

/// Whether the cell's number format, the file's own or a built-in one, shows a day.
fn shows_day(styles: Option<&Styles>, style: u32) -> bool {
    let Some(styles) = styles else { return false };
    let Some(xf) = styles.cell_xfs.get(style as usize) else { return false };
    let id = xf.num_fmt_id;
    let custom = styles.num_fmts.iter().find(|(i, _)| *i == id).map(|(_, f)| f.as_str());
    custom.or_else(|| builtin_format(id)).is_some_and(xls::shows_day)
}
