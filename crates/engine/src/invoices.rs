//! Quotes, invoices and credit notes, with their customers and the items they sell. A quote becomes an invoice with
//! its lines; an invoice gets its number only when it is issued, the next of its series in its year, so that drafts
//! deleted leave no gap; an issued invoice is never changed or deleted, a credit note corrects it. Issuing posts the
//! receivable: *Receivables* (asset) takes the total, the categories of the lines the amounts before tax, *VAT payable*
//! (liability) the tax. `docs/invoices.md` has the rules.

use crate::db::{Cents, Db, d2s, s2d};
use crate::i18n::{Lang, lang, tr, trf};
use crate::ledger::{Draft, Line, MAX_LINES, too_big};
use crate::money::MAX_AMOUNT;
use anyhow::{Result, anyhow, bail};
use chrono::{Datelike, NaiveDate};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use std::collections::BTreeMap;

/// Keys of the accounts of the chart that invoices post to.
pub const RECEIVABLES: &str = "receivables";
pub const VAT_PAYABLE: &str = "vat_payable";

/// The tables of format 14. The two accounts of the chart are added with the first invoice issued, so that a file
/// without invoices has none of them. An issued invoice or credit note, and its lines, cannot be deleted or changed, whatever
/// program writes to the file; only the category of a line goes when the category is deleted, as its posting moves to
/// *Uncategorized*.
pub(crate) const INVOICE_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS customers (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE COLLATE NOCASE,
    address TEXT NOT NULL DEFAULT '',
    vat_number TEXT NOT NULL DEFAULT '',
    tax_code TEXT NOT NULL DEFAULT '',
    email TEXT NOT NULL DEFAULT '',
    notes TEXT NOT NULL DEFAULT ''
);
CREATE TABLE IF NOT EXISTS sale_items (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE COLLATE NOCASE,
    unit TEXT NOT NULL DEFAULT '',
    unit_price INTEGER NOT NULL DEFAULT 0 CHECK (typeof(unit_price) = 'integer'),
    tax_rate INTEGER NOT NULL DEFAULT 0 CHECK (tax_rate BETWEEN 0 AND 10000),
    category_id INTEGER REFERENCES categories(id) ON DELETE SET NULL
);
CREATE TABLE IF NOT EXISTS sale_documents (
    id INTEGER PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN ('quote','invoice','credit_note')),
    status TEXT NOT NULL CHECK (status IN ('draft','sent','accepted','declined','issued')),
    customer_id INTEGER NOT NULL REFERENCES customers(id),
    customer_name TEXT,
    series TEXT NOT NULL DEFAULT '',
    year INTEGER,
    number INTEGER,
    date TEXT NOT NULL,
    due_date TEXT,
    notes TEXT NOT NULL DEFAULT '',
    quote_id INTEGER REFERENCES sale_documents(id),
    invoice_id INTEGER REFERENCES sale_documents(id),
    entry_id INTEGER UNIQUE REFERENCES entries(id)
);
CREATE UNIQUE INDEX IF NOT EXISTS sale_number ON sale_documents(kind, series, year, number) WHERE number IS NOT NULL;
CREATE INDEX IF NOT EXISTS sale_customer ON sale_documents(customer_id);
CREATE INDEX IF NOT EXISTS sale_quote ON sale_documents(quote_id);
CREATE INDEX IF NOT EXISTS sale_invoice ON sale_documents(invoice_id);
CREATE TABLE IF NOT EXISTS sale_lines (
    id INTEGER PRIMARY KEY,
    document_id INTEGER NOT NULL REFERENCES sale_documents(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    unit TEXT NOT NULL DEFAULT '',
    quantity INTEGER NOT NULL CHECK (typeof(quantity) = 'integer'),
    unit_price INTEGER NOT NULL CHECK (typeof(unit_price) = 'integer'),
    discount INTEGER NOT NULL DEFAULT 0 CHECK (discount BETWEEN 0 AND 10000),
    tax_rate INTEGER NOT NULL DEFAULT 0 CHECK (tax_rate BETWEEN 0 AND 10000),
    category_id INTEGER REFERENCES categories(id) ON DELETE SET NULL
);
CREATE INDEX IF NOT EXISTS sale_line_document ON sale_lines(document_id, position);
CREATE TRIGGER IF NOT EXISTS issued_sale_kept BEFORE DELETE ON sale_documents WHEN OLD.status = 'issued' BEGIN
    SELECT RAISE(ABORT, 'an issued invoice cannot be deleted: it is corrected with a credit note');
END;
CREATE TRIGGER IF NOT EXISTS issued_sale_unchanged BEFORE UPDATE ON sale_documents WHEN OLD.status = 'issued' BEGIN
    SELECT RAISE(ABORT, 'an issued invoice cannot be changed: it is corrected with a credit note');
END;
CREATE TRIGGER IF NOT EXISTS issued_lines_added BEFORE INSERT ON sale_lines
WHEN (SELECT status FROM sale_documents WHERE id = NEW.document_id) = 'issued' BEGIN
    SELECT RAISE(ABORT, 'an issued invoice cannot be changed: it is corrected with a credit note');
END;
CREATE TRIGGER IF NOT EXISTS issued_lines_changed BEFORE UPDATE ON sale_lines
WHEN EXISTS (SELECT 1 FROM sale_documents WHERE id IN (OLD.document_id, NEW.document_id) AND status = 'issued')
    AND (NEW.document_id IS NOT OLD.document_id OR NEW.position IS NOT OLD.position
         OR NEW.description IS NOT OLD.description OR NEW.unit IS NOT OLD.unit OR NEW.quantity IS NOT OLD.quantity
         OR NEW.unit_price IS NOT OLD.unit_price OR NEW.discount IS NOT OLD.discount OR NEW.tax_rate IS NOT OLD.tax_rate
         OR NEW.category_id IS NOT NULL AND NEW.category_id IS NOT OLD.category_id
         OR NEW.category_id IS NULL AND EXISTS (SELECT 1 FROM categories WHERE id = OLD.category_id))
BEGIN
    SELECT RAISE(ABORT, 'an issued invoice cannot be changed: it is corrected with a credit note');
END;
CREATE TRIGGER IF NOT EXISTS issued_lines_removed BEFORE DELETE ON sale_lines
WHEN (SELECT status FROM sale_documents WHERE id = OLD.document_id) = 'issued' BEGIN
    SELECT RAISE(ABORT, 'an issued invoice cannot be changed: it is corrected with a credit note');
END;
";

/// Longest name of a customer, an item or a series, in characters.
pub const MAX_NAME: usize = 200;
/// Longest other text: an address, notes, the description of a line.
pub const MAX_TEXT: usize = 4000;
/// Most lines of a document: each may become a posting of its entry.
pub const MAX_DOC_LINES: usize = MAX_LINES - 2;
/// Quantities are kept in thousandths, rates and discounts in hundredths of a percent.
pub const QUANTITY_PLACES: u32 = 3;
pub const RATE_PLACES: u32 = 2;
/// Largest quantity of a line, either sign: a million units.
pub const MAX_QUANTITY: i64 = 1_000_000_000;
/// 100%, in hundredths of a percent.
pub const FULL: i64 = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DocKind {
    Quote,
    Invoice,
    CreditNote,
}

impl DocKind {
    pub const ALL: [DocKind; 3] = [DocKind::Quote, DocKind::Invoice, DocKind::CreditNote];

    pub fn code(self) -> &'static str {
        match self {
            DocKind::Quote => "quote",
            DocKind::Invoice => "invoice",
            DocKind::CreditNote => "credit_note",
        }
    }

    pub fn from_code(s: &str) -> Option<Self> {
        Some(match s.trim().to_lowercase().as_str() {
            "quote" | "quotes" | "estimate" | "preventivo" | "preventivi" => DocKind::Quote,
            "invoice" | "invoices" | "fattura" | "fatture" => DocKind::Invoice,
            "credit_note" | "credit note" | "credit notes" | "credit" | "nota di credito" | "note di credito" => {
                DocKind::CreditNote
            }
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            DocKind::Quote => tr("Quote"),
            DocKind::Invoice => tr("Invoice"),
            DocKind::CreditNote => tr("Credit note"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Draft,
    /// Of a quote: sent to the customer.
    Sent,
    Accepted,
    Declined,
    /// Of an invoice or a credit note: it has its number and its entry.
    Issued,
}

impl Status {
    pub const QUOTE: [Status; 4] = [Status::Draft, Status::Sent, Status::Accepted, Status::Declined];

    pub fn code(self) -> &'static str {
        match self {
            Status::Draft => "draft",
            Status::Sent => "sent",
            Status::Accepted => "accepted",
            Status::Declined => "declined",
            Status::Issued => "issued",
        }
    }

    pub fn from_code(s: &str) -> Option<Self> {
        Some(match s.trim().to_lowercase().as_str() {
            "draft" | "bozza" => Status::Draft,
            "sent" | "inviato" => Status::Sent,
            "accepted" | "accettato" => Status::Accepted,
            "declined" | "rejected" | "rifiutato" => Status::Declined,
            "issued" | "emessa" | "emesso" => Status::Issued,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            Status::Draft => tr("Draft"),
            Status::Sent => tr("Sent"),
            Status::Accepted => tr("Accepted"),
            Status::Declined => tr("Declined"),
            Status::Issued => tr("Issued"),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Customer {
    pub id: i64,
    pub name: String,
    pub address: String,
    pub vat_number: String,
    pub tax_code: String,
    pub email: String,
    pub notes: String,
}

/// Something that is sold, to fill a line with.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Item {
    pub id: i64,
    pub name: String,
    pub unit: String,
    pub unit_price: Cents,
    /// Hundredths of a percent: 2200 is 22%.
    pub tax_rate: i64,
    pub category_id: Option<i64>,
    /// Its path, empty without one.
    pub category: String,
}

/// A line of a document, as it is written.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct DocLine {
    pub description: String,
    pub unit: String,
    /// Thousandths: 1500 is 1.5.
    pub quantity: i64,
    pub unit_price: Cents,
    /// Hundredths of a percent.
    pub discount: i64,
    pub tax_rate: i64,
    pub category_id: Option<i64>,
}

/// A line with its path of category and its amount before tax.
#[derive(Clone, Debug, Serialize)]
pub struct LineView {
    #[serde(flatten)]
    pub line: DocLine,
    pub category: String,
    pub net: Cents,
}

/// The tax of one rate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TaxLine {
    pub tax_rate: i64,
    pub net: Cents,
    pub tax: Cents,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Totals {
    pub net: Cents,
    pub taxes: Vec<TaxLine>,
    pub tax: Cents,
    pub total: Cents,
}

/// What an invoice still has to be credited: in all, and before tax and in tax by rate.
struct Left {
    total: Cents,
    by_rate: BTreeMap<i64, (Cents, Cents)>,
    /// Before tax, by category; `None` holds the lines whose category was deleted.
    by_category: BTreeMap<Option<i64>, Cents>,
}

/// What lines have before tax, by category.
fn net_by_category(lines: &[DocLine]) -> Result<BTreeMap<Option<i64>, Cents>> {
    let mut sums: BTreeMap<Option<i64>, i128> = BTreeMap::new();
    for l in lines {
        let slot = sums.entry(l.category_id).or_default();
        *slot = slot.checked_add(i128::from(line_net(l)?)).ok_or_else(too_big)?;
    }
    sums.into_iter().map(|(c, n)| Ok((c, as_cents(n)?))).collect()
}

/// Whether a credited amount lies between nothing and what is left, on the side of what is left: it neither takes back
/// more nor turns the sign.
fn within(amount: Cents, left: Cents) -> bool {
    if left >= 0 { (0..=left).contains(&amount) } else { (left..=0).contains(&amount) }
}

/// What a document says, to write it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocDraft {
    pub customer_id: i64,
    pub series: String,
    pub date: NaiveDate,
    pub due_date: Option<NaiveDate>,
    pub notes: String,
    pub lines: Vec<DocLine>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Document {
    pub id: i64,
    pub kind: DocKind,
    pub status: Status,
    pub customer_id: i64,
    pub customer: String,
    pub series: String,
    pub year: Option<i32>,
    pub number: Option<i64>,
    /// "3/2026", "3/A/2026"; empty for a draft invoice, which has no number yet.
    pub label: String,
    pub date: NaiveDate,
    pub due_date: Option<NaiveDate>,
    pub notes: String,
    /// Of an invoice: the quote it was made from.
    pub quote_id: Option<i64>,
    /// Of a credit note: the invoice it corrects.
    pub invoice_id: Option<i64>,
    /// Of a quote: the invoice made from it.
    pub made_invoice_id: Option<i64>,
    /// Of an issued invoice: its credit notes, issued or not.
    pub credit_note_ids: Vec<i64>,
    /// The entry of an issued invoice or credit note.
    pub entry_id: Option<i64>,
    pub lines: Vec<LineView>,
    pub totals: Totals,
}

/// A row of a list of documents.
#[derive(Clone, Debug, Serialize)]
pub struct DocSummary {
    pub id: i64,
    pub kind: DocKind,
    pub status: Status,
    pub customer_id: i64,
    pub customer: String,
    pub label: String,
    pub date: NaiveDate,
    pub due_date: Option<NaiveDate>,
    pub total: Cents,
    pub made_invoice_id: Option<i64>,
}

#[derive(Clone, Debug, Default)]
pub struct DocFilter {
    pub kind: Option<DocKind>,
    pub customer_id: Option<i64>,
    pub status: Option<Status>,
}

// ------------------------------------------------------------------ numbers

/// A decimal number with at most `places` decimals, as a whole number of units of the last place: "1,5" with 3 places
/// is 1500. A comma or a point is the decimal separator; a percent sign at the end is allowed.
pub fn parse_decimal(s: &str, places: u32) -> Option<i64> {
    let t = s.trim().trim_end_matches('%').trim();
    let (negative, digits) = match t.strip_prefix('-') {
        Some(rest) => (true, rest.trim_start()),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    if digits.is_empty() || digits.len() > 24 {
        return None;
    }
    let (whole, fraction) = match digits.find([',', '.']) {
        Some(i) => (digits.get(..i)?, digits.get(i + 1..)?),
        None => (digits, ""),
    };
    let only_digits = |x: &str| x.chars().all(|c| c.is_ascii_digit());
    if !only_digits(whole) || !only_digits(fraction) || (whole.is_empty() && fraction.is_empty()) {
        return None;
    }
    let fraction = fraction.trim_end_matches('0');
    if fraction.len() > places as usize {
        return None;
    }
    let mut v: i64 = 0;
    for c in whole.chars().chain(fraction.chars()) {
        v = v.checked_mul(10)?.checked_add(i64::from(c.to_digit(10)?))?;
    }
    v = v.checked_mul(10i64.checked_pow(places - fraction.len() as u32)?)?;
    Some(if negative { -v } else { v })
}

/// A whole number of units of the last of `places` decimals, written with as few decimals as it needs, in the style of
/// the language in use.
pub fn fmt_decimal(v: i64, places: u32) -> String {
    let unit = 10u64.pow(places);
    let a = v.unsigned_abs();
    let mut out = format!("{}{}", if v < 0 { "-" } else { "" }, a / unit);
    let fraction = format!("{:0width$}", a % unit, width = places as usize);
    let fraction = fraction.trim_end_matches('0');
    if !fraction.is_empty() {
        out.push(if lang() == Lang::It { ',' } else { '.' });
        out.push_str(fraction);
    }
    out
}

/// [`fmt_decimal`] with a point, whatever the language: for JSON.
pub fn fmt_decimal_machine(v: i64, places: u32) -> String {
    crate::i18n::with_lang(Lang::En, || fmt_decimal(v, places))
}

/// `n` times `rate` hundredths of a percent, rounded to the cent, halves away from zero.
fn share(n: i128, rate: i128) -> Option<i128> {
    rounded(n.checked_mul(rate)?, i128::from(FULL))
}

fn rounded(n: i128, d: i128) -> Option<i128> {
    let q = n.checked_div(d)?;
    let r = n.checked_rem(d)?;
    if r.checked_mul(2)?.abs() >= d { Some(q + n.signum()) } else { Some(q) }
}

fn as_cents(v: i128) -> Result<Cents> {
    Cents::try_from(v).ok().filter(|c| c.unsigned_abs() <= MAX_AMOUNT.unsigned_abs()).ok_or_else(too_big)
}

/// The amount of a line before tax: quantity times price, less the discount, rounded to the cent.
pub fn line_net(l: &DocLine) -> Result<Cents> {
    let gross = i128::from(l.quantity).checked_mul(i128::from(l.unit_price)).ok_or_else(too_big)?;
    let kept = gross.checked_mul(i128::from(FULL) - i128::from(l.discount)).ok_or_else(too_big)?;
    as_cents(rounded(kept, 1000 * i128::from(FULL)).ok_or_else(too_big)?)
}

/// What a document comes to. The tax of each rate is worked out on the sum of the lines at that rate.
pub fn totals(lines: &[DocLine]) -> Result<Totals> {
    let mut by_rate: BTreeMap<i64, i128> = BTreeMap::new();
    for l in lines {
        let slot = by_rate.entry(l.tax_rate).or_default();
        *slot = slot.checked_add(i128::from(line_net(l)?)).ok_or_else(too_big)?;
    }
    let mut t = Totals::default();
    let (mut net, mut tax) = (0i128, 0i128);
    for (rate, base) in by_rate {
        let of_rate = share(base, i128::from(rate)).ok_or_else(too_big)?;
        net = net.checked_add(base).ok_or_else(too_big)?;
        tax = tax.checked_add(of_rate).ok_or_else(too_big)?;
        t.taxes.push(TaxLine { tax_rate: rate, net: as_cents(base)?, tax: as_cents(of_rate)? });
    }
    t.net = as_cents(net)?;
    t.tax = as_cents(tax)?;
    t.total = as_cents(net.checked_add(tax).ok_or_else(too_big)?)?;
    Ok(t)
}

fn label_of(series: &str, year: Option<i32>, number: Option<i64>) -> String {
    match (number, year) {
        (Some(n), Some(y)) if series.is_empty() => format!("{n}/{y}"),
        (Some(n), Some(y)) => format!("{n}/{series}/{y}"),
        _ => String::new(),
    }
}

fn clean(text: &str, most: usize, what: &str) -> Result<String> {
    let t = text.trim();
    if t.chars().count() > most {
        bail!(trf("the {what} is too long: at most {n} characters", &[("what", &what), ("n", &most)]));
    }
    if t.chars().any(|c| c == '\0') {
        bail!(trf("the {what} is not valid text", &[("what", &what)]));
    }
    Ok(t.to_string())
}

fn check_rate(rate: i64, what: &str) -> Result<()> {
    if !(0..=FULL).contains(&rate) {
        bail!(trf("the {what} must be between 0 and 100%", &[("what", &what)]));
    }
    Ok(())
}

fn check_price(c: Cents) -> Result<()> {
    if c.unsigned_abs() > MAX_AMOUNT.unsigned_abs() {
        bail!(tr("the amount is too large"));
    }
    Ok(())
}

fn no_document(id: i64) -> anyhow::Error {
    anyhow!(trf("document {id} not found", &[("id", &id)]))
}

fn no_customer(key: &dyn std::fmt::Display) -> anyhow::Error {
    anyhow!(trf("customer \"{name}\" not found", &[("name", key)]))
}

fn no_item(key: &dyn std::fmt::Display) -> anyhow::Error {
    anyhow!(trf("item \"{name}\" not found", &[("name", key)]))
}

/// One row of `sale_documents`, as read.
struct Head {
    id: i64,
    kind: DocKind,
    status: Status,
    customer_id: i64,
    customer: String,
    series: String,
    year: Option<i32>,
    number: Option<i64>,
    date: NaiveDate,
    due_date: Option<NaiveDate>,
    notes: String,
    quote_id: Option<i64>,
    invoice_id: Option<i64>,
    entry_id: Option<i64>,
}

const HEAD: &str =
    "SELECT d.id, d.kind, d.status, d.customer_id, COALESCE(d.customer_name, c.name), d.series, d.year, d.number, d.date, d.due_date,
        d.notes, d.quote_id, d.invoice_id, d.entry_id
    FROM sale_documents d JOIN customers c ON c.id = d.customer_id";

fn head(r: &rusqlite::Row) -> rusqlite::Result<Head> {
    let kind: String = r.get(1)?;
    let status: String = r.get(2)?;
    Ok(Head {
        id: r.get(0)?,
        kind: DocKind::from_code(&kind).unwrap_or(DocKind::Quote),
        status: Status::from_code(&status).unwrap_or(Status::Draft),
        customer_id: r.get(3)?,
        customer: r.get(4)?,
        series: r.get(5)?,
        year: r.get(6)?,
        number: r.get(7)?,
        date: s2d(&r.get::<_, String>(8)?),
        due_date: r.get::<_, Option<String>>(9)?.map(|d| s2d(&d)),
        notes: r.get(10)?,
        quote_id: r.get(11)?,
        invoice_id: r.get(12)?,
        entry_id: r.get(13)?,
    })
}

impl Db {
    // ------------------------------------------------------------------ customers

    pub fn customers(&self) -> Result<Vec<Customer>> {
        let mut st = self.conn.prepare_cached(
            "SELECT id, name, address, vat_number, tax_code, email, notes FROM customers ORDER BY name COLLATE NOCASE, id",
        )?;
        let rows = st.query_map([], |r| {
            Ok(Customer {
                id: r.get(0)?,
                name: r.get(1)?,
                address: r.get(2)?,
                vat_number: r.get(3)?,
                tax_code: r.get(4)?,
                email: r.get(5)?,
                notes: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn customer(&self, id: i64) -> Result<Customer> {
        self.customers()?.into_iter().find(|c| c.id == id).ok_or_else(|| no_customer(&id))
    }

    /// A customer by id or by name, whatever the case.
    pub fn find_customer(&self, key: &str) -> Result<Customer> {
        let all = self.customers()?;
        let k = key.trim();
        if let Ok(id) = k.parse::<i64>()
            && let Some(c) = all.iter().find(|c| c.id == id)
        {
            return Ok(c.clone());
        }
        all.into_iter().find(|c| c.name.to_lowercase() == k.to_lowercase()).ok_or_else(|| no_customer(&k))
    }

    /// Adds a customer (`id` 0) or changes one. Returns its id.
    pub fn save_customer(&self, c: &Customer) -> Result<i64> {
        let name = clean(&c.name, MAX_NAME, tr("name"))?;
        if name.is_empty() {
            bail!(tr("the customer needs a name"));
        }
        let address = clean(&c.address, MAX_TEXT, tr("address"))?;
        let vat = clean(&c.vat_number, MAX_NAME, tr("VAT number"))?;
        let tax_code = clean(&c.tax_code, MAX_NAME, tr("tax code"))?;
        let email = clean(&c.email, MAX_NAME, tr("email"))?;
        let notes = clean(&c.notes, MAX_TEXT, tr("notes"))?;
        self.atomically(|| {
            // The same comparison as `find_customer`, so that a name finds one customer only.
            let key = name.to_lowercase();
            if self.customers()?.iter().any(|x| x.id != c.id && x.name.to_lowercase() == key) {
                bail!(trf("there is already a customer named \"{name}\"", &[("name", &name)]));
            }
            if c.id == 0 {
                self.conn.execute(
                    "INSERT INTO customers(id,name,address,vat_number,tax_code,email,notes) VALUES(?1,?2,?3,?4,?5,?6,?7)",
                    params![self.new_id("customers")?, name, address, vat, tax_code, email, notes],
                )?;
                return Ok(self.conn.last_insert_rowid());
            }
            let n = self.conn.execute(
                "UPDATE customers SET name=?2,address=?3,vat_number=?4,tax_code=?5,email=?6,notes=?7 WHERE id=?1",
                params![c.id, name, address, vat, tax_code, email, notes],
            )?;
            if n != 1 {
                return Err(no_customer(&c.id));
            }
            Ok(c.id)
        })
    }

    /// Deletes a customer that has no document.
    pub fn delete_customer(&self, id: i64) -> Result<()> {
        self.atomically(|| {
            let c = self.customer(id)?;
            let n: i64 =
                self.conn.query_row("SELECT COUNT(*) FROM sale_documents WHERE customer_id=?1", [id], |r| r.get(0))?;
            if n > 0 {
                bail!(trf(
                    "\"{name}\" has {n} documents: a customer with quotes or invoices is kept",
                    &[("name", &c.name), ("n", &n)]
                ));
            }
            self.conn.execute("DELETE FROM customers WHERE id=?1", [id])?;
            Ok(())
        })
    }

    // ------------------------------------------------------------------ items

    pub fn sale_items(&self) -> Result<Vec<Item>> {
        let paths: BTreeMap<i64, String> = self.categories()?.into_iter().map(|c| (c.id, c.path)).collect();
        let mut st = self.conn.prepare_cached(
            "SELECT id, name, unit, unit_price, tax_rate, category_id FROM sale_items ORDER BY name COLLATE NOCASE, id",
        )?;
        let rows = st.query_map([], |r| {
            Ok(Item {
                id: r.get(0)?,
                name: r.get(1)?,
                unit: r.get(2)?,
                unit_price: r.get(3)?,
                tax_rate: r.get(4)?,
                category_id: r.get(5)?,
                category: String::new(),
            })
        })?;
        let mut all: Vec<Item> = rows.collect::<std::result::Result<_, _>>()?;
        for i in &mut all {
            i.category = i.category_id.and_then(|c| paths.get(&c).cloned()).unwrap_or_default();
        }
        Ok(all)
    }

    pub fn find_sale_item(&self, key: &str) -> Result<Item> {
        let all = self.sale_items()?;
        let k = key.trim();
        if let Ok(id) = k.parse::<i64>()
            && let Some(i) = all.iter().find(|i| i.id == id)
        {
            return Ok(i.clone());
        }
        all.into_iter().find(|i| i.name.to_lowercase() == k.to_lowercase()).ok_or_else(|| no_item(&k))
    }

    /// Adds an item (`id` 0) or changes one. Returns its id.
    pub fn save_sale_item(&self, i: &Item) -> Result<i64> {
        let name = clean(&i.name, MAX_NAME, tr("name"))?;
        if name.is_empty() {
            bail!(tr("the item needs a name"));
        }
        let unit = clean(&i.unit, MAX_NAME, tr("unit"))?;
        check_price(i.unit_price)?;
        check_rate(i.tax_rate, tr("tax rate"))?;
        self.atomically(|| {
            if let Some(c) = i.category_id {
                self.category_ledger(Some(c))?;
            }
            // The same comparison as `find_sale_item`, so that a name finds one item only.
            let key = name.to_lowercase();
            if self.sale_items()?.iter().any(|x| x.id != i.id && x.name.to_lowercase() == key) {
                bail!(trf("there is already an item named \"{name}\"", &[("name", &name)]));
            }
            if i.id == 0 {
                self.conn.execute(
                    "INSERT INTO sale_items(id,name,unit,unit_price,tax_rate,category_id) VALUES(?1,?2,?3,?4,?5,?6)",
                    params![self.new_id("sale_items")?, name, unit, i.unit_price, i.tax_rate, i.category_id],
                )?;
                return Ok(self.conn.last_insert_rowid());
            }
            let n = self.conn.execute(
                "UPDATE sale_items SET name=?2,unit=?3,unit_price=?4,tax_rate=?5,category_id=?6 WHERE id=?1",
                params![i.id, name, unit, i.unit_price, i.tax_rate, i.category_id],
            )?;
            if n != 1 {
                return Err(no_item(&i.id));
            }
            Ok(i.id)
        })
    }

    pub fn delete_sale_item(&self, id: i64) -> Result<()> {
        if self.conn.execute("DELETE FROM sale_items WHERE id=?1", [id])? != 1 {
            return Err(no_item(&id));
        }
        Ok(())
    }

    // ------------------------------------------------------------------ documents

    fn head(&self, id: i64) -> Result<Head> {
        self.conn
            .prepare_cached(&format!("{HEAD} WHERE d.id=?1"))?
            .query_row([id], head)
            .optional()?
            .ok_or_else(|| no_document(id))
    }

    fn doc_lines(&self, id: i64) -> Result<Vec<DocLine>> {
        let mut st = self.conn.prepare_cached(
            "SELECT description, unit, quantity, unit_price, discount, tax_rate, category_id FROM sale_lines
             WHERE document_id=?1 ORDER BY position, id",
        )?;
        let rows = st.query_map([id], |r| {
            Ok(DocLine {
                description: r.get(0)?,
                unit: r.get(1)?,
                quantity: r.get(2)?,
                unit_price: r.get(3)?,
                discount: r.get(4)?,
                tax_rate: r.get(5)?,
                category_id: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    fn ids_where(&self, sql: &str, id: i64) -> Result<Vec<i64>> {
        let mut st = self.conn.prepare_cached(sql)?;
        Ok(st.query_map([id], |r| r.get(0))?.collect::<std::result::Result<_, _>>()?)
    }

    /// A document with its lines and totals.
    pub fn document(&self, id: i64) -> Result<Document> {
        let h = self.head(id)?;
        let lines = self.doc_lines(id)?;
        let totals = totals(&lines)?;
        let paths: BTreeMap<i64, String> = self.categories()?.into_iter().map(|c| (c.id, c.path)).collect();
        let lines = lines
            .into_iter()
            .map(|l| {
                Ok(LineView {
                    category: l.category_id.and_then(|c| paths.get(&c).cloned()).unwrap_or_default(),
                    net: line_net(&l)?,
                    line: l,
                })
            })
            .collect::<Result<_>>()?;
        let made_invoice_id =
            self.ids_where("SELECT id FROM sale_documents WHERE quote_id=?1 ORDER BY id", id)?.first().copied();
        let credit_note_ids = self.ids_where("SELECT id FROM sale_documents WHERE invoice_id=?1 ORDER BY id", id)?;
        Ok(Document {
            label: label_of(&h.series, h.year, h.number),
            id: h.id,
            kind: h.kind,
            status: h.status,
            customer_id: h.customer_id,
            customer: h.customer,
            series: h.series,
            year: h.year,
            number: h.number,
            date: h.date,
            due_date: h.due_date,
            notes: h.notes,
            quote_id: h.quote_id,
            invoice_id: h.invoice_id,
            made_invoice_id,
            credit_note_ids,
            entry_id: h.entry_id,
            lines,
            totals,
        })
    }

    /// The documents, newest first.
    pub fn documents(&self, f: &DocFilter) -> Result<Vec<DocSummary>> {
        let mut st = self.conn.prepare_cached(&format!(
            "{HEAD} WHERE (?1 IS NULL OR d.kind=?1) AND (?2 IS NULL OR d.customer_id=?2) AND (?3 IS NULL OR d.status=?3)
             ORDER BY d.date DESC, d.number DESC, d.id DESC"
        ))?;
        let heads: Vec<Head> = st
            .query_map(params![f.kind.map(DocKind::code), f.customer_id, f.status.map(Status::code)], head)?
            .collect::<std::result::Result<_, _>>()?;
        let mut out = Vec::with_capacity(heads.len());
        for h in heads {
            let total = totals(&self.doc_lines(h.id)?)?.total;
            let made_invoice_id = match h.kind {
                DocKind::Quote => self
                    .ids_where("SELECT id FROM sale_documents WHERE quote_id=?1 ORDER BY id", h.id)?
                    .first()
                    .copied(),
                _ => None,
            };
            out.push(DocSummary {
                label: label_of(&h.series, h.year, h.number),
                id: h.id,
                kind: h.kind,
                status: h.status,
                customer_id: h.customer_id,
                customer: h.customer,
                date: h.date,
                due_date: h.due_date,
                total,
                made_invoice_id,
            });
        }
        Ok(out)
    }

    fn check_doc(&self, d: &DocDraft) -> Result<(String, String)> {
        self.customer(d.customer_id)?;
        let series = clean(&d.series, MAX_NAME, tr("series"))?;
        if series.contains('/') {
            bail!(tr("the series cannot contain \"/\""));
        }
        let notes = clean(&d.notes, MAX_TEXT, tr("notes"))?;
        if d.lines.len() > MAX_DOC_LINES {
            bail!(trf("a document has at most {n} lines", &[("n", &MAX_DOC_LINES)]));
        }
        if d.due_date.is_some_and(|due| due < d.date) {
            bail!(tr("the due date comes before the date of the document"));
        }
        for l in &d.lines {
            clean(&l.description, MAX_TEXT, tr("description"))?;
            clean(&l.unit, MAX_NAME, tr("unit"))?;
            if l.quantity.unsigned_abs() > MAX_QUANTITY.unsigned_abs() {
                bail!(tr("the quantity is too large"));
            }
            check_price(l.unit_price)?;
            check_rate(l.discount, tr("discount"))?;
            check_rate(l.tax_rate, tr("tax rate"))?;
            if let Some(c) = l.category_id {
                self.category_ledger(Some(c))?;
            }
        }
        totals(&d.lines)?;
        Ok((series, notes))
    }

    fn write_lines(&self, id: i64, lines: &[DocLine]) -> Result<()> {
        self.conn.execute("DELETE FROM sale_lines WHERE document_id=?1", [id])?;
        for (i, l) in lines.iter().enumerate() {
            self.conn
                .prepare_cached(
                    "INSERT INTO sale_lines(id,document_id,position,description,unit,quantity,unit_price,discount,tax_rate,
                     category_id) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                )?
                .execute(params![
                    self.new_id("sale_lines")?,
                    id,
                    i as i64,
                    l.description.trim(),
                    l.unit.trim(),
                    l.quantity,
                    l.unit_price,
                    l.discount,
                    l.tax_rate,
                    l.category_id
                ])?;
        }
        Ok(())
    }

    /// The next number an invoice of a series takes in a year.
    pub(crate) fn next_invoice_number(&self, series: &str, year: i32) -> Result<i64> {
        self.next_number(DocKind::Invoice, series, year)
    }

    /// The id and total of the issued invoice with a number, if the books have it.
    pub(crate) fn issued_invoice(&self, series: &str, year: i32, number: i64) -> Result<Option<(i64, Cents)>> {
        let id: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM sale_documents WHERE kind='invoice' AND status='issued' AND series=?1 AND year=?2 AND number=?3",
                params![series, year, number],
                |r| r.get(0),
            )
            .optional()?;
        match id {
            Some(id) => Ok(Some((id, self.document(id)?.totals.total))),
            None => Ok(None),
        }
    }

    /// The next number of a series in a year.
    fn next_number(&self, kind: DocKind, series: &str, year: i32) -> Result<i64> {
        let last: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(number),0) FROM sale_documents WHERE kind=?1 AND series=?2 AND year=?3",
            params![kind.code(), series, year],
            |r| r.get(0),
        )?;
        last.checked_add(1).ok_or_else(too_big)
    }

    fn insert_document(&self, kind: DocKind, d: &DocDraft, quote: Option<i64>, invoice: Option<i64>) -> Result<i64> {
        let (series, notes) = self.check_doc(d)?;
        self.atomically(|| {
            // A quote has its number from the start: none of the law's rules is about quotes.
            let (year, number) = match kind {
                DocKind::Quote => {
                    self.require_issuer()?;
                    (Some(d.date.year()), Some(self.next_number(kind, &series, d.date.year())?))
                }
                _ => (None, None),
            };
            self.conn.execute(
                "INSERT INTO sale_documents(id,kind,status,customer_id,series,year,number,date,due_date,notes,quote_id,
                 invoice_id) VALUES(?1,?2,'draft',?3,?4,?5,?6,?7,?8,?9,?10,?11)",
                params![
                    self.new_id("sale_documents")?,
                    kind.code(),
                    d.customer_id,
                    series,
                    year,
                    number,
                    d2s(d.date),
                    d.due_date.map(d2s),
                    notes,
                    quote,
                    invoice
                ],
            )?;
            let id = self.conn.last_insert_rowid();
            self.write_lines(id, &d.lines)?;
            Ok(id)
        })
    }

    /// A new quote, numbered at once in its series and year.
    pub fn create_quote(&self, d: &DocDraft) -> Result<i64> {
        self.insert_document(DocKind::Quote, d, None, None)
    }

    /// A new draft invoice: it gets its number when it is issued.
    pub fn create_invoice(&self, d: &DocDraft) -> Result<i64> {
        self.insert_document(DocKind::Invoice, d, None, None)
    }

    /// Changes a document that is not issued: a quote not yet made into an invoice, a draft invoice or credit note.
    /// The series of a quote stays that of its number.
    pub fn update_document(&self, id: i64, d: &DocDraft) -> Result<()> {
        let (series, notes) = self.check_doc(d)?;
        self.atomically(|| {
            let h = self.head(id)?;
            if h.status == Status::Issued {
                bail!(tr("an issued invoice cannot be changed: it is corrected with a credit note"));
            }
            if h.kind == DocKind::Quote
                && let Some(inv) = self.ids_where("SELECT id FROM sale_documents WHERE quote_id=?1", id)?.first()
            {
                bail!(trf(
                    "the quote became invoice {id}: it is kept as it was accepted",
                    &[("id", &self.document_name(*inv)?)]
                ));
            }
            if h.kind == DocKind::CreditNote && d.customer_id != h.customer_id {
                bail!(tr("a credit note is for the customer of its invoice"));
            }
            let series = if h.kind == DocKind::Quote { h.series } else { series };
            self.conn.execute(
                "UPDATE sale_documents SET customer_id=?2,series=?3,date=?4,due_date=?5,notes=?6 WHERE id=?1",
                params![id, d.customer_id, series, d2s(d.date), d.due_date.map(d2s), notes],
            )?;
            self.write_lines(id, &d.lines)
        })
    }

    /// The number of a document, or its id when it has none yet.
    fn document_name(&self, id: i64) -> Result<String> {
        let h = self.head(id)?;
        let label = label_of(&h.series, h.year, h.number);
        Ok(if label.is_empty() { trf("draft {id}", &[("id", &id)]) } else { label })
    }

    /// Deletes a quote, or an invoice or credit note that was never issued. Issued ones stay: they are corrected
    /// with a credit note, so that their numbers have no gap.
    pub fn delete_document(&self, id: i64) -> Result<()> {
        self.atomically(|| {
            let h = self.head(id)?;
            if h.status == Status::Issued {
                bail!(tr("an issued invoice cannot be deleted: it is corrected with a credit note"));
            }
            if let Some(inv) = self.ids_where("SELECT id FROM sale_documents WHERE quote_id=?1", id)?.first() {
                bail!(trf(
                    "the quote became invoice {id}: it is kept as it was accepted",
                    &[("id", &self.document_name(*inv)?)]
                ));
            }
            self.conn.execute("DELETE FROM sale_documents WHERE id=?1", [id])?;
            Ok(())
        })
    }

    /// Marks a quote as a draft, sent, accepted or declined.
    pub fn set_quote_status(&self, id: i64, status: Status) -> Result<()> {
        if !Status::QUOTE.contains(&status) {
            bail!(tr("a quote is a draft, sent, accepted or declined"));
        }
        self.atomically(|| {
            let h = self.head(id)?;
            if h.kind != DocKind::Quote {
                bail!(tr("only a quote has this status: an invoice is a draft until it is issued"));
            }
            if status != Status::Accepted
                && let Some(inv) = self.ids_where("SELECT id FROM sale_documents WHERE quote_id=?1", id)?.first()
            {
                bail!(trf(
                    "the quote became invoice {id}: it is kept as it was accepted",
                    &[("id", &self.document_name(*inv)?)]
                ));
            }
            self.conn.execute("UPDATE sale_documents SET status=?2 WHERE id=?1", params![id, status.code()])?;
            Ok(())
        })
    }

    /// Makes an invoice of a quote, with its customer, notes and lines, dated `date`: a draft, or issued at once with
    /// `issue`. The quote becomes accepted and keeps the link. A quote makes one invoice; a declined one makes none.
    pub fn invoice_from_quote(&self, quote: i64, date: NaiveDate, issue: bool) -> Result<i64> {
        self.atomically(|| {
            let q = self.document(quote)?;
            if q.kind != DocKind::Quote {
                bail!(tr("only a quote can be made into an invoice"));
            }
            if let Some(inv) = q.made_invoice_id {
                bail!(trf("the quote is already invoice {id}", &[("id", &self.document_name(inv)?)]));
            }
            if q.status == Status::Declined {
                bail!(tr("the quote was declined: mark it accepted first"));
            }
            let d = DocDraft {
                customer_id: q.customer_id,
                series: String::new(),
                date,
                due_date: q.due_date.filter(|due| *due >= date),
                notes: q.notes.clone(),
                lines: q.lines.into_iter().map(|l| l.line).collect(),
            };
            let id = self.insert_document(DocKind::Invoice, &d, Some(quote), None)?;
            self.conn.execute("UPDATE sale_documents SET status='accepted' WHERE id=?1", [quote])?;
            if issue {
                self.issue_document(id)?;
            }
            Ok(id)
        })
    }

    /// A copy of a quote or an invoice, dated `date`, with its customer, series, notes and lines: a new quote (numbered
    /// at once, as a draft) or a draft invoice, linked to nothing. A due date keeps its distance from the date. A credit
    /// note is not copied: it belongs to its invoice.
    pub fn duplicate_document(&self, id: i64, date: NaiveDate) -> Result<i64> {
        self.atomically(|| {
            let src = self.document(id)?;
            if src.kind == DocKind::CreditNote {
                bail!(tr("a credit note is not copied: it belongs to its invoice"));
            }
            let due_date = match src.due_date {
                Some(due) => Some(date.checked_add_signed(due - src.date).ok_or_else(too_big)?),
                None => None,
            };
            let d = DocDraft {
                customer_id: src.customer_id,
                series: src.series.clone(),
                date,
                due_date,
                notes: src.notes.clone(),
                lines: src.lines.into_iter().map(|l| l.line).collect(),
            };
            self.insert_document(src.kind, &d, None, None)
        })
    }

    /// A draft credit note for an issued invoice, with the lines that are left to credit: the invoice's, less those of
    /// the credit notes already issued for it when they are the same. Change them to credit part of it.
    pub fn credit_note_for(&self, invoice: i64, date: NaiveDate) -> Result<i64> {
        self.atomically(|| {
            let inv = self.document(invoice)?;
            if inv.kind != DocKind::Invoice || inv.status != Status::Issued {
                bail!(tr("a credit note corrects an issued invoice"));
            }
            if date < inv.date {
                bail!(tr("a credit note cannot come before its invoice"));
            }
            if self.credit_left(&inv)?.total <= 0 {
                bail!(trf("invoice {id} is already wholly credited", &[("id", &inv.label)]));
            }
            // Each line of an issued credit note takes back one line of the invoice that is the same.
            let mut credited: Vec<DocLine> = Vec::new();
            for id in &inv.credit_note_ids {
                if self.head(*id)?.status == Status::Issued {
                    credited.extend(self.doc_lines(*id)?);
                }
            }
            let all: Vec<DocLine> = inv.lines.into_iter().map(|l| l.line).collect();
            let mut left = Vec::new();
            for l in &all {
                match credited.iter().position(|c| c == l) {
                    Some(i) => {
                        credited.swap_remove(i);
                    }
                    None => left.push(l.clone()),
                }
            }
            // Credited by amounts rather than by lines: the user writes what is left.
            let lines = if left.is_empty() { all } else { left };
            let d = DocDraft {
                customer_id: inv.customer_id,
                series: inv.series.clone(),
                date,
                due_date: None,
                notes: trf(
                    "Corrects invoice {id} of {date}",
                    &[("id", &inv.label), ("date", &crate::money::fmt_date(inv.date))],
                ),
                lines,
            };
            self.insert_document(DocKind::CreditNote, &d, None, Some(invoice))
        })
    }

    fn require_issuer(&self) -> Result<()> {
        if self.conn.prepare("SELECT 1 FROM repository_state WHERE issuer=0")?.exists([])? {
            bail!(tr("only the original book can number quotes, invoices and credit notes"));
        }
        Ok(())
    }

    /// Validate the cumulative credit after restoring independent records.
    pub fn check_repository_credit(&self) -> Result<()> {
        let mut invoices = self
            .conn
            .prepare("SELECT DISTINCT invoice_id FROM sale_documents WHERE status='issued' AND kind='credit_note'")?;
        for id in invoices.query_map([], |r| r.get(0))? {
            let invoice = self.document(id?)?;
            let left = self.credit_left(&invoice)?;
            if invoice.kind != DocKind::Invoice
                || invoice.status != Status::Issued
                || left.total < 0
                || left.by_rate.iter().any(|(rate, (net, tax))| {
                    let (n, t) =
                        invoice.totals.taxes.iter().find(|r| r.tax_rate == *rate).map_or((0, 0), |r| (r.net, r.tax));
                    !within(*net, n) || !within(*tax, t)
                })
            {
                bail!(tr("invalid credit notes in the synchronized book"));
            }
        }
        Ok(())
    }

    /// What an invoice still has that credit notes can take back: in all, and before tax and in tax at each rate.
    fn credit_left(&self, inv: &Document) -> Result<Left> {
        let all: Vec<DocLine> = inv.lines.iter().map(|l| l.line.clone()).collect();
        let mut left = Left { total: inv.totals.total, by_rate: BTreeMap::new(), by_category: net_by_category(&all)? };
        for t in &inv.totals.taxes {
            left.by_rate.insert(t.tax_rate, (t.net, t.tax));
        }
        for id in &inv.credit_note_ids {
            if self.head(*id)?.status == Status::Issued {
                let lines = self.doc_lines(*id)?;
                for (c, n) in net_by_category(&lines)? {
                    let slot = left.by_category.entry(c).or_default();
                    *slot = slot.checked_sub(n).ok_or_else(too_big)?;
                }
                let t = totals(&lines)?;
                left.total = left.total.checked_sub(t.total).ok_or_else(too_big)?;
                for x in &t.taxes {
                    let slot = left.by_rate.entry(x.tax_rate).or_default();
                    slot.0 = slot.0.checked_sub(x.net).ok_or_else(too_big)?;
                    slot.1 = slot.1.checked_sub(x.tax).ok_or_else(too_big)?;
                }
            }
        }
        Ok(left)
    }

    /// Issues an invoice or a credit note: it takes the next number of its series in the year of its date and its
    /// entry is posted. Its date cannot come before that of the last one issued in the series, so that numbers and
    /// dates go in the same order.
    pub fn issue_document(&self, id: i64) -> Result<Document> {
        self.atomically(|| {
            self.require_issuer()?;
            let h = self.head(id)?;
            if h.kind == DocKind::Quote {
                bail!(tr("a quote is not issued: make an invoice of it"));
            }
            if h.status == Status::Issued {
                bail!(trf(
                    "{kind} {id} is already issued",
                    &[("kind", &h.kind.label()), ("id", &self.document_name(id)?)]
                ));
            }
            let lines = self.doc_lines(id)?;
            if lines.is_empty() {
                bail!(tr("a document needs at least one line"));
            }
            let t = totals(&lines)?;
            if t.total <= 0 {
                bail!(tr("the total must be above zero"));
            }
            // A line without a category is allowed only to take back, up to its amount, what an invoice had in a
            // category that was deleted, whose posting is now on *Uncategorized*.
            let mut uncategorized_left: Cents = 0;
            if h.kind == DocKind::CreditNote {
                let inv_id = h.invoice_id.ok_or_else(|| anyhow!(tr("a credit note corrects an issued invoice")))?;
                let inv = self.document(inv_id)?;
                if inv.status != Status::Issued {
                    bail!(tr("a credit note corrects an issued invoice"));
                }
                if h.date < inv.date {
                    bail!(tr("a credit note cannot come before its invoice"));
                }
                let left = self.credit_left(&inv)?;
                uncategorized_left = left.by_category.get(&None).copied().unwrap_or_default();
                if t.total > left.total {
                    bail!(trf(
                        "the credit note is {total}, but only {left} of invoice {id} is left to credit",
                        &[
                            ("total", &crate::money::fmt_eur(t.total)),
                            ("left", &crate::money::fmt_eur(left.total)),
                            ("id", &inv.label)
                        ]
                    ));
                }
                for x in &t.taxes {
                    let (net, tax) = left.by_rate.get(&x.tax_rate).copied().unwrap_or_default();
                    if !within(x.net, net) || !within(x.tax, tax) {
                        bail!(trf(
                            "at {rate}% the credit note takes back more than is left of invoice {id}: {net} before tax and {tax} of tax",
                            &[
                                ("rate", &fmt_decimal(x.tax_rate, RATE_PLACES)),
                                ("id", &inv.label),
                                ("net", &crate::money::fmt_eur(net)),
                                ("tax", &crate::money::fmt_eur(tax))
                            ]
                        ));
                    }
                }
                // Each category takes back no more than the invoice still has in it, so that a credit note cannot
                // move income from one category to another.
                for (c, net) in net_by_category(&lines)? {
                    let have = left.by_category.get(&c).copied().unwrap_or_default();
                    if c.is_some() && !within(net, have) {
                        let category = self.document(id)?.lines.into_iter().find(|l| l.line.category_id == c);
                        bail!(trf(
                            "in {category} the credit note takes back more than is left of invoice {id}: {net} before tax",
                            &[
                                ("category", &category.map(|l| l.category).unwrap_or_default()),
                                ("id", &inv.label),
                                ("net", &crate::money::fmt_eur(have))
                            ]
                        ));
                    }
                    if c.is_none() && uncategorized_left != 0 && !within(net, uncategorized_left) {
                        bail!(tr("every line needs a category before it is issued: it says where the income goes"));
                    }
                }
                // The last credit note takes back all that is left, in every category and at every rate, also those
                // it has no line for: after it nothing more can be credited.
                if t.total == left.total {
                    let credited = net_by_category(&lines)?;
                    let by_category = left.by_category.iter().all(|(c, n)| credited.get(c).copied().unwrap_or_default() == *n);
                    let by_rate = left.by_rate.iter().all(|(rate, (net, tax))| {
                        t.taxes.iter().find(|x| x.tax_rate == *rate).map_or((0, 0), |x| (x.net, x.tax)) == (*net, *tax)
                    });
                    if !by_category || !by_rate {
                        bail!(trf(
                            "the credit note takes back all that is left of invoice {id}: it must take back each category and each rate as they were invoiced",
                            &[("id", &inv.label)]
                        ));
                    }
                }
            }
            if lines.iter().any(|l| l.category_id.is_none()) && uncategorized_left == 0 {
                bail!(tr("every line needs a category before it is issued: it says where the income goes"));
            }
            for l in &lines {
                match l.category_id {
                    None if uncategorized_left != 0 => {}
                    None => bail!(tr("every line needs a category before it is issued: it says where the income goes")),
                    Some(c) => {
                        let class: String = self.conn.query_row(
                            "SELECT class FROM ledger_accounts WHERE id=?1",
                            [self.category_ledger(Some(c))?],
                            |r| r.get(0),
                        )?;
                        if class != "income" {
                            bail!(tr("the category of every line must be one of income"));
                        }
                    }
                }
            }
            let year = h.date.year();
            let last: Option<String> = self
                .conn
                .query_row(
                    "SELECT MAX(date) FROM sale_documents WHERE kind=?1 AND series=?2 AND year=?3 AND status='issued'",
                    params![h.kind.code(), h.series, year],
                    |r| r.get(0),
                )
                .optional()?
                .flatten();
            if let Some(last) = last.map(|d| s2d(&d))
                && last > h.date
            {
                bail!(trf(
                    "the last one of the series was issued on {date}: give this one that date or a later one",
                    &[("date", &crate::money::fmt_date(last))]
                ));
            }
            let number = self.next_number(h.kind, &h.series, year)?;
            let label = label_of(&h.series, Some(year), Some(number));
            // Debit positive: an invoice debits what the customer owes, a credit note takes it back.
            let sign: Cents = if h.kind == DocKind::Invoice { 1 } else { -1 };
            let mut by_category: BTreeMap<Option<i64>, i128> = BTreeMap::new();
            for l in &lines {
                let slot = by_category.entry(l.category_id).or_default();
                *slot = slot.checked_add(i128::from(line_net(l)?)).ok_or_else(too_big)?;
            }
            let mut postings = vec![Line {
                account: self.sales_ledger(RECEIVABLES, "asset", "Receivables")?,
                amount: sign * t.total,
                currency: "EUR".into(),
                ..Default::default()
            }];
            for (category, net) in by_category {
                let net = as_cents(net)?;
                if net != 0 {
                    postings.push(Line {
                        account: self.category_ledger(category)?,
                        amount: -sign * net,
                        currency: "EUR".into(),
                        ..Default::default()
                    });
                }
            }
            if t.tax != 0 {
                postings.push(Line {
                    account: self.sales_ledger(VAT_PAYABLE, "liability", "VAT payable")?,
                    amount: -sign * t.tax,
                    currency: "EUR".into(),
                    ..Default::default()
                });
            }
            let memo = trf("{kind} {id}", &[("kind", &h.kind.label()), ("id", &label)]);
            let draft =
                Draft { id: None, date: d2s(h.date), payee: h.customer.clone(), memo, opening: None, lines: postings };
            let (entry, _) = self.save_entry(&draft)?;
            self.conn.execute(
                "UPDATE sale_documents SET status='issued', year=?2, number=?3, entry_id=?4, customer_name=?5 WHERE id=?1",
                params![id, year, number, entry, h.customer],
            )?;
            self.document(id)
        })
    }

    /// An account of the chart that invoices post to, added the first time.
    fn sales_ledger(&self, key: &str, class: &str, name: &str) -> Result<i64> {
        if let Ok(id) = self.system_ledger(key) {
            return Ok(id);
        }
        self.conn.execute(
            "INSERT INTO ledger_accounts(id, class, name, system) VALUES (?1, ?2, ?3, ?4)",
            params![self.new_id("ledger_accounts")?, class, name, key],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// The document whose entry this is, if any.
    pub(crate) fn document_of_entry(&self, entry: i64) -> Result<Option<String>> {
        let id: Option<i64> =
            self.conn.query_row("SELECT id FROM sale_documents WHERE entry_id=?1", [entry], |r| r.get(0)).optional()?;
        id.map(|id| {
            let h = self.head(id)?;
            Ok(format!("{} {}", h.kind.label(), label_of(&h.series, h.year, h.number)))
        })
        .transpose()
    }
}

#[cfg(test)]
mod tests;
