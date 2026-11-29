//! Invoices sent through an electronic invoicing service, read back from their FatturaPA files (the XML of the
//! Italian exchange system, format FPR12 and FPA12) and written into the books as issued invoices: their dates,
//! numbers, customers, lines, pension fund contribution and totals.
//!
//! The service remains where invoices are made and sent: nothing here writes or sends a FatturaPA file. A file is
//! read within limits, alone or from a ZIP archive of several, and an invoice is issued in its series and year
//! with the number it already has, so that the numbering stays the one the exchange system knows. An invoice
//! already in the books with that number is passed over, unless its total differs.

use crate::db::{Cents, Db};
use crate::i18n::{tr, trf};
use crate::invoices::{Customer, DocDraft, DocLine, QUANTITY_PLACES, parse_decimal, totals};
use crate::money::fmt_eur;
use anyhow::{Result, anyhow, bail};
use chrono::{Datelike, NaiveDate};
use craft_xml::{El, Local};
use serde::Serialize;
use std::collections::BTreeMap;

/// Largest file read: the exchange system takes files of up to 5 MB.
const MAX_FILE: usize = 5 * 1024 * 1024;
/// Most invoices read in one go, and most bytes a ZIP of them may expand to.
const MAX_FILES: usize = 2000;
const MAX_ZIP_TOTAL: u64 = 256 * 1024 * 1024;
/// Most lines of one invoice that are kept.
const MAX_LINES: usize = 500;

/// What an invoice file says, as far as the books need it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EInvoice {
    /// The name of the file it came from.
    pub file: String,
    /// The type of document: TD01 invoice, TD06 fee note.
    pub document_type: String,
    /// The number as written, "FPR 1/26".
    pub number_text: String,
    /// The series and the number in it read from that text: "FPR" and 1.
    pub series: String,
    pub number: i64,
    pub date: NaiveDate,
    pub due_date: Option<NaiveDate>,
    pub customer: Customer,
    pub lines: Vec<DocLine>,
    /// The pension fund contribution charged, as its own lines at the end of `lines`: its fund code ("TC04" is the
    /// fund of engineers and architects) and amount.
    pub fund: Option<(String, Cents)>,
    /// How many lines at the end of `lines` are the contribution.
    pub fund_lines: usize,
    /// The total the file states.
    pub total: Cents,
}

/// What became of one invoice of an import.
#[derive(Clone, Debug, Serialize)]
pub struct ImportedInvoice {
    pub file: String,
    pub number_text: String,
    pub date: NaiveDate,
    pub customer: String,
    pub total: Cents,
    /// "new" when it is written (or would be, in a preview), "present" when the books have it already.
    pub outcome: &'static str,
    /// The id of the invoice in the books, when it is there.
    pub id: Option<i64>,
}

/// The bytes of a file to import, refused when it is larger than an archive of invoices may be.
pub fn read_file(path: &std::path::Path) -> Result<Vec<u8>> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|e| {
        anyhow!(trf("the file \"{path}\" cannot be read: {error}", &[("path", &path.display()), ("error", &e)]))
    })?;
    let mut bytes = Vec::new();
    file.take(MAX_ZIP_TOTAL + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_ZIP_TOTAL {
        bail!(trf("the file \"{path}\" is too large", &[("path", &path.display())]));
    }
    Ok(bytes)
}

/// The invoices of a file: an XML file of one, or a ZIP archive of several. `name` is the file's name, for messages.
pub fn read_bytes(name: &str, bytes: &[u8]) -> Result<Vec<EInvoice>> {
    if bytes.starts_with(b"PK") {
        let mut zip = craft_zip::Archive::open(
            bytes,
            craft_zip::Limits { max_entries: MAX_FILES as u64, max_total_bytes: MAX_ZIP_TOTAL },
        )
        .map_err(|e| {
            anyhow!(trf("\"{file}\" cannot be read as a ZIP archive: {error}", &[("file", &name), ("error", &e)]))
        })?;
        let mut out = Vec::new();
        for i in 0..zip.len() {
            let Some(entry) = zip.entry_name(i).map_err(|e| anyhow!("{name}: {e}"))? else { continue };
            if zip.entry_is_dir(i).map_err(|e| anyhow!("{name}: {e}"))? == Some(true) {
                continue;
            }
            let lower = entry.to_lowercase();
            if lower.ends_with(".p7m") {
                bail!(trf(
                    "{file} is signed (.p7m): export the invoices as XML from the invoicing service",
                    &[("file", &entry)]
                ));
            }
            if !lower.ends_with(".xml") {
                continue;
            }
            let data = zip
                .read_index(i, MAX_FILE as u64)
                .map_err(|e| anyhow!("{entry}: {e}"))?
                .ok_or_else(|| anyhow!(trf("{file} is missing from the archive", &[("file", &entry)])))?;
            out.push(parse(&entry, &data)?);
        }
        if out.is_empty() {
            bail!(trf("\"{file}\" holds no invoice in XML", &[("file", &name)]));
        }
        return Ok(out);
    }
    Ok(vec![parse(name, bytes)?])
}

/// Reads one FatturaPA file.
pub fn parse(file: &str, bytes: &[u8]) -> Result<EInvoice> {
    if bytes.len() > MAX_FILE {
        bail!(trf("{file} is larger than the 5 MB an electronic invoice can be", &[("file", &file)]));
    }
    let bad = |element: &str| {
        anyhow!(trf(
            "{file} is not an electronic invoice that can be read: {element} is missing or not valid",
            &[("file", &file), ("element", &element)]
        ))
    };
    let root = craft_xml::Options::local().parse(bytes).map_err(|e| {
        anyhow!(trf("{file} is not an electronic invoice that can be read: {what}", &[("file", &file), ("what", &e)]))
    })?;
    if root.local() != "FatturaElettronica" {
        bail!(trf(
            "{file} is not an electronic invoice that can be read: {what}",
            &[("file", &file), ("what", &tr("it is not a FatturaPA file"))]
        ));
    }
    let header = root.child(Local("FatturaElettronicaHeader")).ok_or_else(|| bad("FatturaElettronicaHeader"))?;
    let mut bodies = root.children(Local("FatturaElettronicaBody"));
    let body = bodies.next().ok_or_else(|| bad("FatturaElettronicaBody"))?;
    if bodies.next().is_some() {
        bail!(trf("{file} holds several invoices in one file: this is not read yet", &[("file", &file)]));
    }
    let general = path(body, &["DatiGenerali", "DatiGeneraliDocumento"]).ok_or_else(|| bad("DatiGeneraliDocumento"))?;
    let text = |el: &El, name: &str| el.child_text(Local(name)).map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
    let document_type = text(general, "TipoDocumento").ok_or_else(|| bad("TipoDocumento"))?;
    match document_type.as_str() {
        "TD01" | "TD06" => {}
        "TD04" => bail!(trf("{file} is a credit note: credit notes are not imported yet", &[("file", &file)])),
        other => bail!(trf(
            "{file} is a document of type {kind}: only invoices (TD01) and fee notes (TD06) are imported",
            &[("file", &file), ("kind", &other)]
        )),
    }
    if let Some(currency) = text(general, "Divisa").filter(|c| c != "EUR") {
        bail!(trf(
            "{file} is in {currency}: only invoices in euros are imported",
            &[("file", &file), ("currency", &currency)]
        ));
    }
    if general.child(Local("DatiRitenuta")).is_some() {
        bail!(trf("{file} has a withholding tax: invoices with one are not imported yet", &[("file", &file)]));
    }
    let date = text(general, "Data")
        .and_then(|d| NaiveDate::parse_from_str(&d, "%Y-%m-%d").ok())
        .ok_or_else(|| bad("Data"))?;
    let number_text = text(general, "Numero").ok_or_else(|| bad("Numero"))?;
    let (series, number) = split_number(&number_text, date.year()).ok_or_else(|| {
        anyhow!(trf(
            "{file}: the number \"{number}\" has no number in it",
            &[("file", &file), ("number", &number_text)]
        ))
    })?;
    let amount = |el: &El, name: &str| -> Result<Cents> {
        let t = text(el, name).ok_or_else(|| bad(name))?;
        parse_decimal(&t, 2).ok_or_else(|| bad(&format!("{name} \"{t}\"")))
    };
    let rate = |el: &El| -> Result<i64> {
        let t = text(el, "AliquotaIVA").ok_or_else(|| bad("AliquotaIVA"))?;
        parse_decimal(&t, 2).filter(|r| (0..=10000).contains(r)).ok_or_else(|| bad(&format!("AliquotaIVA \"{t}\"")))
    };
    let total = amount(general, "ImportoTotaleDocumento")?;

    let goods = body.child(Local("DatiBeniServizi")).ok_or_else(|| bad("DatiBeniServizi"))?;
    let mut lines = Vec::new();
    for l in goods.children(Local("DettaglioLinee")) {
        if lines.len() >= MAX_LINES {
            bail!(trf("{file} has more than {n} lines", &[("file", &file), ("n", &MAX_LINES)]));
        }
        let line_total = amount(l, "PrezzoTotale")?;
        let description = text(l, "Descrizione").unwrap_or_default();
        // Quantity and price as written when they give the line's total exactly; else one of the total.
        let quantity = text(l, "Quantita").and_then(|q| parse_decimal(&q, QUANTITY_PLACES));
        let price = text(l, "PrezzoUnitario").and_then(|p| parse_decimal(&p, 2));
        let exact = |q: i64, p: i64| i128::from(q) * i128::from(p) == i128::from(line_total) * 1000;
        let (quantity, unit_price) = match (quantity, price) {
            (Some(q), Some(p)) if q != 0 && exact(q, p) => (q, p),
            _ => (1000, line_total),
        };
        lines.push(DocLine {
            description: description.chars().take(1000).collect(),
            unit: text(l, "UnitaMisura").unwrap_or_default().chars().take(40).collect(),
            quantity,
            unit_price,
            discount: 0,
            tax_rate: rate(l)?,
            category_id: None,
        });
    }
    if lines.is_empty() {
        return Err(bad("DettaglioLinee"));
    }
    let mut fund = None;
    let mut fund_lines = 0;
    for c in general.children(Local("DatiCassaPrevidenziale")) {
        let kind = text(c, "TipoCassa").unwrap_or_default();
        let contribution = amount(c, "ImportoContributoCassa")?;
        let percent = text(c, "AlCassa").unwrap_or_default();
        lines.push(DocLine {
            description: trf("Pension fund contribution {kind} {percent}%", &[("kind", &kind), ("percent", &percent)]),
            unit: String::new(),
            quantity: 1000,
            unit_price: contribution,
            discount: 0,
            tax_rate: rate(c)?,
            category_id: None,
        });
        fund_lines += 1;
        fund = match fund {
            None => Some((kind, contribution)),
            Some((k, a)) => Some((k, a.checked_add(contribution).ok_or_else(|| bad("ImportoContributoCassa"))?)),
        };
    }

    let due_date = body
        .children(Local("DatiPagamento"))
        .flat_map(|p| p.children(Local("DettaglioPagamento")))
        .find_map(|d| text(d, "DataScadenzaPagamento"))
        .and_then(|d| NaiveDate::parse_from_str(&d, "%Y-%m-%d").ok())
        .filter(|d| *d >= date);

    let buyer = header.child(Local("CessionarioCommittente")).ok_or_else(|| bad("CessionarioCommittente"))?;
    let customer = customer_of(buyer).ok_or_else(|| bad("CessionarioCommittente/Anagrafica"))?;

    Ok(EInvoice {
        file: file.to_string(),
        document_type,
        number_text,
        series,
        number,
        date,
        due_date,
        customer,
        lines,
        fund,
        fund_lines,
        total,
    })
}

fn path<'a>(el: &'a El, names: &[&str]) -> Option<&'a El> {
    let mut at = el;
    for n in names {
        at = at.child(Local(n))?;
    }
    Some(at)
}

fn customer_of(buyer: &El) -> Option<Customer> {
    let data = buyer.child(Local("DatiAnagrafici"))?;
    let text = |el: &El, name: &str| el.child_text(Local(name)).map(|t| t.trim().to_string()).unwrap_or_default();
    let who = data.child(Local("Anagrafica"))?;
    let mut name = text(who, "Denominazione");
    if name.is_empty() {
        name = [text(who, "Titolo"), text(who, "Nome"), text(who, "Cognome")]
            .into_iter()
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
    }
    if name.is_empty() {
        return None;
    }
    let vat_number = data
        .child(Local("IdFiscaleIVA"))
        .map(|v| {
            let country = text(v, "IdPaese");
            let code = text(v, "IdCodice");
            if country == "IT" || country.is_empty() { code } else { format!("{country}{code}") }
        })
        .unwrap_or_default();
    let address = buyer
        .child(Local("Sede"))
        .map(|s| {
            let street = [text(s, "Indirizzo"), text(s, "NumeroCivico")]
                .into_iter()
                .filter(|p| !p.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            let town =
                [text(s, "CAP"), text(s, "Comune")].into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ");
            let province = text(s, "Provincia");
            let town = if province.is_empty() { town } else { format!("{town} ({province})") };
            [street, town].into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join("\n")
        })
        .unwrap_or_default();
    Some(Customer {
        id: 0,
        name: name.chars().take(200).collect(),
        address: address.chars().take(1000).collect(),
        vat_number: vat_number.chars().take(40).collect(),
        tax_code: text(data, "CodiceFiscale").chars().take(40).collect(),
        email: String::new(),
        notes: String::new(),
    })
}

/// The series and the number in a document number as written: "FPR 1/26" is series "FPR", number 1, where "/26" is
/// the year; "2026-15" is series "2026", number 15; "15" has no series. `None` when it ends in no digits.
pub fn split_number(text: &str, year: i32) -> Option<(String, i64)> {
    let mut t = text.trim();
    // A year written after the number: "/26", "/2026", "-2026".
    for sep in ['/', '-'] {
        if let Some((before, after)) = t.rsplit_once(sep) {
            let short = (year % 100).to_string();
            let short2 = format!("{:02}", year % 100);
            if (after == year.to_string() || after == short || after == short2)
                && before.chars().any(|c| c.is_ascii_digit())
            {
                t = before.trim_end();
                break;
            }
        }
    }
    let digits_from = t.char_indices().rev().take_while(|(_, c)| c.is_ascii_digit()).last().map(|(i, _)| i)?;
    let number: i64 = t.get(digits_from..)?.parse().ok().filter(|n| *n > 0)?;
    let series = t.get(..digits_from)?.trim_end_matches(|c: char| c.is_whitespace() || "/-_.#".contains(c)).trim();
    Some((series.to_string(), number))
}

impl Db {
    /// Writes into the books the invoices read from electronic invoice files, as issued invoices in their series
    /// and year with the numbers they have. Every line goes to `category`, the pension fund contribution to
    /// `fund_category` when one is given. All or nothing: an invoice that cannot be written stops the import and
    /// nothing is written. With `dry_run` nothing is written and the result says what would be.
    pub fn import_einvoices(
        &self,
        invoices: Vec<EInvoice>,
        category: i64,
        fund_category: Option<i64>,
        dry_run: bool,
    ) -> Result<Vec<ImportedInvoice>> {
        let mut invoices = invoices;
        invoices.sort_by(|a, b| (a.date.year(), &a.series, a.number).cmp(&(b.date.year(), &b.series, b.number)));
        let run = || -> Result<Vec<ImportedInvoice>> {
            let mut out = Vec::new();
            // The next number of each series and year, as the import goes on.
            let mut next: BTreeMap<(String, i32), i64> = BTreeMap::new();
            for inv in &invoices {
                let year = inv.date.year();
                let key = (inv.series.clone(), year);
                let report = |outcome, id| ImportedInvoice {
                    file: inv.file.clone(),
                    number_text: inv.number_text.clone(),
                    date: inv.date,
                    customer: inv.customer.name.clone(),
                    total: inv.total,
                    outcome,
                    id,
                };
                if let Some((id, total)) = self.issued_invoice(&inv.series, year, inv.number)? {
                    if total != inv.total {
                        bail!(trf(
                            "{file}: invoice {number} is already in the books with a total of {there}, not {total}",
                            &[
                                ("file", &inv.file),
                                ("number", &inv.number_text),
                                ("there", &fmt_eur(total)),
                                ("total", &fmt_eur(inv.total))
                            ]
                        ));
                    }
                    out.push(report("present", Some(id)));
                    continue;
                }
                let expected = match next.get(&key) {
                    Some(n) => *n,
                    None => self.next_invoice_number(&inv.series, year)?,
                };
                if inv.number != expected {
                    bail!(trf(
                        "{file}: invoice {number} is number {n} of its series in {year}, but the next one in the books is {expected}: import the invoices before it first",
                        &[
                            ("file", &inv.file),
                            ("number", &inv.number_text),
                            ("n", &inv.number),
                            ("year", &year),
                            ("expected", &expected)
                        ]
                    ));
                }
                next.insert(key, expected + 1);
                let lines = Self::lines_in(inv, category, fund_category);
                let t = totals(&lines)?;
                if t.total != inv.total {
                    bail!(trf(
                        "{file}: the lines of invoice {number} come to {sum}, but its total is {total}",
                        &[
                            ("file", &inv.file),
                            ("number", &inv.number_text),
                            ("sum", &fmt_eur(t.total)),
                            ("total", &fmt_eur(inv.total))
                        ]
                    ));
                }
                let customer = self.customer_for(&inv.customer)?;
                let id = self.create_invoice(&DocDraft {
                    customer_id: customer,
                    series: inv.series.clone(),
                    date: inv.date,
                    due_date: inv.due_date,
                    notes: trf(
                        "Electronic invoice {number}, file {file}",
                        &[("number", &inv.number_text), ("file", &inv.file)],
                    ),
                    lines,
                })?;
                let issued = self.issue_document(id)?;
                if issued.number != Some(inv.number) {
                    bail!(trf(
                        "{file}: invoice {number} was not given its number",
                        &[("file", &inv.file), ("number", &inv.number_text)]
                    ));
                }
                out.push(report("new", Some(id)));
            }
            Ok(out)
        };
        if !dry_run {
            return self.atomically(run);
        }
        // A preview runs the whole import, with every check of the books, and then takes it back.
        let mut preview = None;
        let undone = self.atomically(|| -> Result<()> {
            preview = Some(run()?);
            bail!("preview")
        });
        match preview {
            Some(mut out) => {
                // The invoices written by the preview are gone, and so is any report of a copy of one of them.
                let made: Vec<i64> = out.iter().filter(|r| r.outcome == "new").filter_map(|r| r.id).collect();
                for r in out.iter_mut().filter(|r| r.id.is_some_and(|id| made.contains(&id))) {
                    r.id = None;
                }
                Ok(out)
            }
            None => undone.map(|_| Vec::new()),
        }
    }

    fn lines_in(inv: &EInvoice, category: i64, fund_category: Option<i64>) -> Vec<DocLine> {
        let goods = inv.lines.len().saturating_sub(inv.fund_lines);
        inv.lines
            .iter()
            .enumerate()
            .map(|(i, l)| DocLine {
                category_id: Some(if i >= goods { fund_category.unwrap_or(category) } else { category }),
                ..l.clone()
            })
            .collect()
    }

    /// The customer of an imported invoice: one with its VAT number or tax code, else one with its name, else a
    /// new one.
    fn customer_for(&self, c: &Customer) -> Result<i64> {
        let all = self.customers()?;
        let same = |a: &str, b: &str| !a.is_empty() && a.eq_ignore_ascii_case(b);
        if let Some(x) = all.iter().find(|x| same(&c.vat_number, &x.vat_number)) {
            return Ok(x.id);
        }
        if let Some(x) = all.iter().find(|x| same(&c.tax_code, &x.tax_code)) {
            return Ok(x.id);
        }
        if let Some(x) = all.iter().find(|x| x.name.to_lowercase() == c.name.to_lowercase()) {
            return Ok(x.id);
        }
        self.save_customer(c)
    }
}

#[cfg(test)]
#[path = "einvoice/tests.rs"]
mod tests;
