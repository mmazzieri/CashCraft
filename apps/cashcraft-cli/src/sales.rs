//! `invoices`: customers, items, quotes, invoices and credit notes, through the operations of `ops`.

use crate::cli::{args, cut, date, eur, field, head, id_width, o, st, v};
use cashcraft_engine::i18n::{tr, trf};
use cashcraft_engine::invoices::{DocKind, Status};
use clap::{Args, Subcommand};
use serde_json::{Value, json};

#[derive(Subcommand, Debug)]
pub enum SalesCmd {
    /// List quotes, invoices and credit notes, newest first
    List {
        /// quote, invoice or credit_note
        #[arg(long)]
        kind: Option<String>,
        #[arg(long)]
        customer: Option<String>,
        /// draft, sent, accepted, declined or issued
        #[arg(long)]
        status: Option<String>,
    },
    /// Show a document with its lines, taxes and totals
    Show { id: i64 },
    /// Write a new quote, numbered at once
    Quote(Box<DocArgs>),
    /// Write a new draft invoice: it gets its number when it is issued
    Invoice(Box<DocArgs>),
    /// Change a quote, or a draft invoice or credit note; --line replaces every line
    Edit {
        id: i64,
        #[command(flatten)]
        doc: Box<DocArgs>,
    },
    /// Delete a quote, or an invoice or credit note never issued
    Delete { id: i64 },
    /// Mark a quote as draft, sent, accepted or declined
    Status { id: i64, status: String },
    /// Make an invoice of a quote, with its lines
    Convert {
        id: i64,
        #[arg(long)]
        date: Option<String>,
        /// Issue the invoice at once
        #[arg(long)]
        issue: bool,
    },
    /// Copy a quote or an invoice into a new quote or draft invoice, dated today or on --date
    #[command(alias = "duplica")]
    Duplicate {
        id: i64,
        #[arg(long)]
        date: Option<String>,
    },
    /// Issue a draft invoice or credit note: it takes its number and its entry is posted
    Issue { id: i64 },
    /// Write into the books the invoices of an invoicing service's export: a FatturaPA .xml or a .zip of them
    #[command(alias = "importa")]
    Import {
        path: String,
        /// Income category of the lines
        #[arg(long)]
        category: String,
        /// Income category of the pension fund contribution (default: that of the lines)
        #[arg(long)]
        fund_category: Option<String>,
        /// Check and show what would be written, writing nothing
        #[arg(long)]
        dry_run: bool,
    },
    /// Write a draft credit note for an issued invoice
    Credit {
        id: i64,
        #[arg(long)]
        date: Option<String>,
    },
    /// List the customers
    Customers,
    /// Add a customer, or with --id change one
    Customer(Box<CustomerArgs>),
    /// Delete a customer without documents
    DeleteCustomer { customer: String },
    /// List the items and services that are sold
    Items,
    /// Add an item, or with --id change one
    Item(Box<ItemArgs>),
    /// Delete an item
    DeleteItem { item: String },
}

#[derive(Args, Debug)]
pub struct DocArgs {
    #[arg(long)]
    customer: Option<String>,
    #[arg(long)]
    date: Option<String>,
    /// Due date; empty for none
    #[arg(long)]
    due: Option<String>,
    /// Series of the numbers (each is numbered from 1 every year)
    #[arg(long)]
    series: Option<String>,
    #[arg(long)]
    notes: Option<String>,
    /// A line: "description|quantity|unit price|tax %|discount %|category", or "@item|quantity" for an item;
    /// once for each line
    #[arg(long = "line")]
    lines: Vec<String>,
}

#[derive(Args, Debug)]
pub struct CustomerArgs {
    #[arg(long)]
    id: Option<i64>,
    #[arg(long)]
    name: Option<String>,
    #[arg(long)]
    address: Option<String>,
    #[arg(long)]
    vat_number: Option<String>,
    #[arg(long)]
    tax_code: Option<String>,
    #[arg(long)]
    email: Option<String>,
    #[arg(long)]
    notes: Option<String>,
}

#[derive(Args, Debug)]
pub struct ItemArgs {
    #[arg(long)]
    id: Option<i64>,
    #[arg(long)]
    name: Option<String>,
    #[arg(long)]
    unit: Option<String>,
    /// Price of one unit before tax
    #[arg(long)]
    price: Option<String>,
    /// Tax rate in percent
    #[arg(long)]
    tax: Option<String>,
    #[arg(long)]
    category: Option<String>,
}

/// "description|quantity|price|tax|discount|category", or "@item|quantity|…" whose empty fields the item fills.
fn line(text: &str) -> Value {
    let mut parts = text.split('|').map(str::trim);
    let first = parts.next().unwrap_or_default();
    let mut l = serde_json::Map::new();
    match first.strip_prefix('@') {
        Some(item) => l.insert("item".into(), json!(item)),
        None => l.insert("description".into(), json!(first)),
    };
    for (key, part) in ["quantity", "unit_price", "tax_rate", "discount", "category"].into_iter().zip(parts) {
        if !part.is_empty() {
            l.insert(key.into(), json!(part));
        }
    }
    Value::Object(l)
}

fn doc_args(d: &DocArgs, mut pairs: Vec<(&str, Option<Value>)>) -> Value {
    pairs.extend([
        ("customer", o(&d.customer)),
        ("date", o(&d.date)),
        ("due_date", o(&d.due)),
        ("series", o(&d.series)),
        ("notes", o(&d.notes)),
        ("lines", (!d.lines.is_empty()).then(|| json!(d.lines.iter().map(|l| line(l)).collect::<Vec<_>>()))),
    ]);
    args(&pairs)
}

pub fn call_of(c: SalesCmd) -> (&'static str, Value) {
    match c {
        SalesCmd::List { kind, customer, status } => {
            ("list_documents", args(&[("kind", o(&kind)), ("customer", o(&customer)), ("status", o(&status))]))
        }
        SalesCmd::Show { id } => ("get_document", json!({"id": id})),
        SalesCmd::Quote(d) => ("create_document", doc_args(&d, vec![("kind", v("quote"))])),
        SalesCmd::Invoice(d) => ("create_document", doc_args(&d, vec![("kind", v("invoice"))])),
        SalesCmd::Edit { id, doc } => ("update_document", doc_args(&doc, vec![("id", v(id))])),
        SalesCmd::Delete { id } => ("delete_document", json!({"id": id})),
        SalesCmd::Status { id, status } => ("set_quote_status", json!({"id": id, "status": status})),
        SalesCmd::Convert { id, date, issue } => {
            ("invoice_quote", args(&[("id", v(id)), ("date", o(&date)), ("issue", v(issue))]))
        }
        SalesCmd::Duplicate { id, date } => ("duplicate_document", args(&[("id", v(id)), ("date", o(&date))])),
        SalesCmd::Issue { id } => ("issue_document", json!({"id": id})),
        SalesCmd::Import { path, category, fund_category, dry_run } => (
            "import_einvoices",
            args(&[
                ("path", v(path)),
                ("category", v(category)),
                ("fund_category", o(&fund_category)),
                ("dry_run", v(dry_run)),
            ]),
        ),
        SalesCmd::Credit { id, date } => ("credit_note", args(&[("id", v(id)), ("date", o(&date))])),
        SalesCmd::Customers => ("list_customers", json!({})),
        SalesCmd::Customer(c) => (
            "save_customer",
            args(&[
                ("id", c.id.map(|x| json!(x))),
                ("name", o(&c.name)),
                ("address", o(&c.address)),
                ("vat_number", o(&c.vat_number)),
                ("tax_code", o(&c.tax_code)),
                ("email", o(&c.email)),
                ("notes", o(&c.notes)),
            ]),
        ),
        SalesCmd::DeleteCustomer { customer } => ("delete_customer", json!({"customer": customer})),
        SalesCmd::Items => ("list_items", json!({})),
        SalesCmd::Item(i) => (
            "save_item",
            args(&[
                ("id", i.id.map(|x| json!(x))),
                ("name", o(&i.name)),
                ("unit", o(&i.unit)),
                ("unit_price", o(&i.price)),
                ("tax_rate", o(&i.tax)),
                ("category", o(&i.category)),
            ]),
        ),
        SalesCmd::DeleteItem { item } => ("delete_item", json!({"item": item})),
    }
}

fn kind(v: &Value) -> &'static str {
    DocKind::from_code(&st(v)).map(DocKind::label).unwrap_or("")
}

fn status(v: &Value) -> &'static str {
    Status::from_code(&st(v)).map(Status::label).unwrap_or("")
}

fn number(d: &Value) -> String {
    let label = st(field(d, "label"));
    if label.is_empty() { trf("draft {id}", &[("id", &st(field(d, "id")))]) } else { label }
}

fn print_document(d: &Value) {
    // The id is what show, edit, convert and credit take.
    println!(
        "{} {}  #{}  {}  {}  {}",
        kind(field(d, "kind")),
        number(d),
        st(field(d, "id")),
        date(field(d, "date")),
        st(field(d, "customer")),
        status(field(d, "status"))
    );
    if !field(d, "due_date").is_null() {
        println!("  {}", trf("Due on {date}", &[("date", &date(field(d, "due_date")))]));
    }
    for l in field(d, "lines").as_array().cloned().unwrap_or_default() {
        let discount = st(field(&l, "discount"));
        let discount = if discount == "0" { String::new() } else { format!("-{discount}%") };
        println!(
            "  {:<36} {:>9} {:>12} {:>6} {:>6}% {:>12}  {}",
            cut(&st(field(&l, "description")), 36),
            format!("{} {}", st(field(&l, "quantity")), st(field(&l, "unit"))).trim_end(),
            eur(field(&l, "unit_price")),
            discount,
            st(field(&l, "tax_rate")),
            eur(field(&l, "net")),
            st(field(&l, "category"))
        );
    }
    let t = field(d, "totals");
    println!("  {:>80}", trf("Before tax: {amount}", &[("amount", &eur(field(t, "net")))]));
    for x in field(t, "taxes")
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter(|x| eur(field(x, "tax")) != eur(&json!(0)))
    {
        let rate = st(field(x, "tax_rate"));
        println!("  {:>80}", trf("Tax {rate}%: {amount}", &[("rate", &rate), ("amount", &eur(field(x, "tax")))]));
    }
    println!("  {:>80}", trf("Total: {amount}", &[("amount", &eur(field(t, "total")))]));
    let notes = st(field(d, "notes"));
    if !notes.is_empty() {
        println!("  {notes}");
    }
}

/// Prints the answer of an operation of this module; false for the others.
pub fn print(tool: &str, r: &Value) -> bool {
    let arr = |k: &str| r.get(k).and_then(Value::as_array).cloned().unwrap_or_default();
    match tool {
        "list_documents" => {
            let all = arr("documents");
            let w = id_width(&all, "id", 4);
            println!(
                "{:>w$}  {:<14} {:<12} {:<10}  {:<30} {:>14}  {}",
                "ID",
                head(tr("Kind")),
                head(tr("Number")),
                head(tr("Date")),
                head(tr("Customer")),
                head(tr("Total")),
                head(tr("Status"))
            );
            for d in all {
                println!(
                    "{:>w$}  {:<14} {:<12} {:<10}  {:<30} {:>14}  {}",
                    st(field(&d, "id")),
                    kind(field(&d, "kind")),
                    number(&d),
                    date(field(&d, "date")),
                    cut(&st(field(&d, "customer")), 30),
                    eur(field(&d, "total")),
                    status(field(&d, "status"))
                );
            }
        }
        "list_customers" => {
            let all = arr("customers");
            let w = id_width(&all, "id", 4);
            for c in all {
                println!(
                    "{:>w$}  {:<36} {:<16} {}",
                    st(field(&c, "id")),
                    cut(&st(field(&c, "name")), 36),
                    st(field(&c, "vat_number")),
                    st(field(&c, "email"))
                );
            }
        }
        "list_items" => {
            let all = arr("items");
            let w = id_width(&all, "id", 4);
            for i in all {
                println!(
                    "{:>w$}  {:<32} {:>12} {:<6} {:>6}%  {}",
                    st(field(&i, "id")),
                    cut(&st(field(&i, "name")), 32),
                    eur(field(&i, "unit_price")),
                    st(field(&i, "unit")),
                    st(field(&i, "tax_rate")),
                    st(field(&i, "category"))
                );
            }
        }
        "import_einvoices" => {
            for i in arr("invoices") {
                println!(
                    "{:<14} {}  {:<32} {:>12}  {}",
                    st(field(&i, "number_text")),
                    date(field(&i, "date")),
                    cut(&st(field(&i, "customer")), 32),
                    eur(field(&i, "total")),
                    if st(field(&i, "outcome")) == "present" { tr("in the books already") } else { "" }
                );
            }
            println!("{}", st(field(r, "message")));
        }
        "get_document" | "create_document" | "update_document" | "set_quote_status" | "invoice_quote"
        | "duplicate_document" | "issue_document" | "credit_note" => {
            print_document(field(r, "document"));
            if let Some(m) = r.get("message").filter(|m| m.is_string()) {
                println!("{}", st(m));
            }
        }
        _ => return false,
    }
    true
}
