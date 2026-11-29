//! The operations of quotes, invoices and credit notes, with their customers and items ([`crate::invoices`]).

use super::{ToolDef, b, exact_amount, given_bool, k, missing, n, obj, opt_date, opt_str, req_i64, req_str, s};
use crate::db::{self, Db};
use crate::i18n::{tr, trf};
use crate::invoices::{
    Customer, DocDraft, DocFilter, DocKind, DocLine, Document, Item, QUANTITY_PLACES, RATE_PLACES, Status,
    fmt_decimal_machine, parse_decimal,
};
use crate::money::{fmt_date, fmt_eur};
use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

const CUSTOMER: &str = "Customer: numeric id or name.";
const DOCUMENT: &str = "Id of the quote, invoice or credit note, from list_documents.";
const RATE: &str = "Tax rate in percent: 22, \"22%\", \"10,5\"; at most two decimals.";
const SALES_CATEGORY: &str =
    "Category of the income: id, name or path \"Parent:Child\". Every line needs one before the invoice is issued.";

fn line_schema() -> Value {
    obj(
        json!({"description": s("What is sold."), "item": k("An item of list_items whose name, unit, price, tax rate and category fill what is not given: id or name."),
               "unit": s("Unit, as \"h\" or \"pcs\" (optional)."), "quantity": k("Quantity, up to three decimals (default 1); negative to take something off."),
               "unit_price": k("Price of one unit before tax, in euros; at most two decimals."), "discount": k("Discount in percent of the line, 0 to 100."),
               "tax_rate": k(RATE), "category": k(SALES_CATEGORY)}),
        &[],
    )
}

fn document_properties(extra: Value) -> Value {
    let mut p = json!({"customer": k(CUSTOMER), "date": s("Date: YYYY-MM-DD or DD/MM/YYYY (default: today)."),
        "due_date": s("Due date, if any: YYYY-MM-DD or DD/MM/YYYY; empty for none."),
        "series": s("Series of the numbers (optional, default none): each series is numbered from 1 every year."),
        "notes": s("Notes printed on the document."),
        "lines": {"type": "array", "description": "The lines, in order.", "items": line_schema()}});
    if let (Some(o), Value::Object(e)) = (p.as_object_mut(), extra) {
        o.extend(e);
    }
    p
}

pub(super) fn definitions() -> Vec<ToolDef> {
    vec![
        ToolDef {
            name: "list_customers",
            description: "Lists the customers of quotes and invoices.",
            schema: obj(json!({}), &[]),
        },
        ToolDef {
            name: "save_customer",
            description: "Adds a customer, or with id changes one: only the fields given change.",
            schema: obj(
                json!({"id": n("Id of the customer to change; none to add one."), "name": s("Name or company name."),
                       "address": s("Address, on several lines."), "vat_number": s("VAT number."), "tax_code": s("Tax code."),
                       "email": s("Email address."), "notes": s("Notes.")}),
                &[],
            ),
        },
        ToolDef {
            name: "delete_customer",
            description: "Deletes a customer that has no quote or invoice.",
            schema: obj(json!({"customer": k(CUSTOMER)}), &["customer"]),
        },
        ToolDef {
            name: "list_items",
            description: "Lists the items and services that are sold, with their price before tax, tax rate and category.",
            schema: obj(json!({}), &[]),
        },
        ToolDef {
            name: "save_item",
            description: "Adds an item or service that is sold, or with id changes one: only the fields given change.",
            schema: obj(
                json!({"id": n("Id of the item to change; none to add one."), "name": s("Name."), "unit": s("Unit, as \"h\" or \"pcs\"."),
                       "unit_price": k("Price of one unit before tax, in euros."), "tax_rate": k(RATE), "category": k(SALES_CATEGORY)}),
                &[],
            ),
        },
        ToolDef {
            name: "delete_item",
            description: "Deletes an item; the lines that used it keep what they say.",
            schema: obj(json!({"item": k("Item: numeric id or name.")}), &["item"]),
        },
        ToolDef {
            name: "list_documents",
            description: "Lists quotes, invoices and credit notes, newest first, with their number (label; none for a draft invoice), status and total.",
            schema: obj(
                json!({"kind": s("quote, invoice or credit_note (default all)."), "customer": k(CUSTOMER),
                       "status": s("draft, sent, accepted, declined (quotes) or issued (invoices and credit notes).")}),
                &[],
            ),
        },
        ToolDef {
            name: "get_document",
            description: "A quote, invoice or credit note with its lines, the tax of each rate and its totals; also the quote it comes from, the invoice made of it, the invoice it corrects and the credit notes of it.",
            schema: obj(json!({"id": n(DOCUMENT)}), &["id"]),
        },
        ToolDef {
            name: "create_document",
            description: "Writes a new quote or a draft invoice. A quote is numbered at once; an invoice gets its number when it is issued (issue_document), so that deleting drafts leaves no gap.",
            schema: obj(document_properties(json!({"kind": s("quote or invoice.")})), &["kind", "customer"]),
        },
        ToolDef {
            name: "update_document",
            description: "Changes a quote not yet made into an invoice, or a draft invoice or credit note: only the fields given change, and lines replaces every line. An issued invoice is never changed: it is corrected with a credit note.",
            schema: obj(document_properties(json!({"id": n(DOCUMENT)})), &["id"]),
        },
        ToolDef {
            name: "delete_document",
            description: "Deletes a quote, or an invoice or credit note that was never issued.",
            schema: obj(json!({"id": n(DOCUMENT)}), &["id"]),
        },
        ToolDef {
            name: "set_quote_status",
            description: "Marks a quote as draft, sent, accepted or declined.",
            schema: obj(
                json!({"id": n(DOCUMENT), "status": s("draft, sent, accepted or declined.")}),
                &["id", "status"],
            ),
        },
        ToolDef {
            name: "invoice_quote",
            description: "Makes an invoice of a quote, with its customer, notes and lines: a draft, or issued at once with issue. The quote becomes accepted and keeps the link; a quote makes one invoice.",
            schema: obj(
                json!({"id": n("Id of the quote."), "date": s("Date of the invoice (default: today)."),
                       "issue": b("Issue the invoice at once: it takes its number and its entry is posted.")}),
                &["id"],
            ),
        },
        ToolDef {
            name: "duplicate_document",
            description: "Copies a quote or an invoice, issued or not, with its customer, series, notes and lines: a new quote (numbered at once, as a draft) or a draft invoice, linked to nothing. A due date keeps its distance from the date. Credit notes are not copied.",
            schema: obj(
                json!({"id": n("Id of the quote or invoice to copy."), "date": s("Date of the copy (default: today).")}),
                &["id"],
            ),
        },
        ToolDef {
            name: "issue_document",
            description: "Issues a draft invoice or credit note: it takes the next number of its series in the year of its date, and its entry is posted (Receivables, the categories of the lines before tax, VAT payable). From then on it cannot be changed or deleted. Its date cannot come before that of the last one issued in its series.",
            schema: obj(json!({"id": n(DOCUMENT)}), &["id"]),
        },
        ToolDef {
            name: "credit_note",
            description: "Writes a draft credit note for an issued invoice, with its lines; change them with update_document to credit part of it, then issue it. Credit notes cannot take back more than the invoice.",
            schema: obj(
                json!({"id": n("Id of the issued invoice."), "date": s("Date of the credit note (default: today).")}),
                &["id"],
            ),
        },
    ]
}

/// A percentage or a quantity, as a number or as text.
fn decimal(v: &Value, places: u32, name: &str) -> Result<i64> {
    let text = match v {
        Value::Number(x) => x.to_string(),
        Value::String(t) => t.clone(),
        _ => String::new(),
    };
    parse_decimal(&text, places).ok_or_else(|| {
        anyhow!(trf(
            "\"{value}\" is not a valid {name}",
            &[("value", &text.chars().take(40).collect::<String>()), ("name", &name)]
        ))
    })
}

fn given<'a>(a: &'a Value, key: &str) -> Option<&'a Value> {
    a.get(key).filter(|v| !v.is_null())
}

/// A category, or none for empty text.
fn category_arg(db: &Db, a: &Value) -> Result<Option<Option<i64>>> {
    match opt_str(a, "category") {
        None => Ok(None),
        Some(t) if t.trim().is_empty() => Ok(Some(None)),
        Some(t) => Ok(Some(Some(db.find_category(&t)?.id))),
    }
}

fn line_arg(db: &Db, a: &Value) -> Result<DocLine> {
    let item = match opt_str(a, "item").filter(|t| !t.trim().is_empty()) {
        Some(t) => Some(db.find_sale_item(&t)?),
        None => None,
    };
    let mut l = DocLine { quantity: 1000, ..Default::default() };
    if let Some(i) = &item {
        l.description = i.name.clone();
        l.unit = i.unit.clone();
        l.unit_price = i.unit_price;
        l.tax_rate = i.tax_rate;
        l.category_id = i.category_id;
    }
    if let Some(t) = opt_str(a, "description") {
        l.description = t;
    }
    if let Some(t) = opt_str(a, "unit") {
        l.unit = t;
    }
    if let Some(v) = given(a, "quantity") {
        l.quantity = decimal(v, QUANTITY_PLACES, tr("quantity"))?;
    }
    if let Some(v) = given(a, "unit_price") {
        l.unit_price = exact_amount(v)?;
    }
    if let Some(v) = given(a, "discount") {
        l.discount = decimal(v, RATE_PLACES, tr("discount"))?;
    }
    if let Some(v) = given(a, "tax_rate") {
        l.tax_rate = decimal(v, RATE_PLACES, tr("tax rate"))?;
    }
    if let Some(c) = category_arg(db, a)? {
        l.category_id = c;
    }
    Ok(l)
}

fn lines_arg(db: &Db, a: &Value) -> Result<Option<Vec<DocLine>>> {
    match given(a, "lines") {
        None => Ok(None),
        Some(Value::Array(all)) => {
            if all.len() > crate::invoices::MAX_DOC_LINES {
                bail!(trf("a document has at most {n} lines", &[("n", &crate::invoices::MAX_DOC_LINES)]));
            }
            all.iter().map(|l| line_arg(db, l)).collect::<Result<_>>().map(Some)
        }
        Some(_) => {
            bail!(trf("the parameter \"{name}\" must be of type {type}", &[("name", &"lines"), ("type", &"array")]))
        }
    }
}

/// The document as it is, with what the call gives.
fn draft_arg(db: &Db, a: &Value, mut d: DocDraft) -> Result<DocDraft> {
    if let Some(t) = opt_str(a, "customer").filter(|t| !t.trim().is_empty()) {
        d.customer_id = db.find_customer(&t)?.id;
    }
    if let Some(date) = opt_date(a, "date")? {
        d.date = date;
    }
    if let Some(t) = opt_str(a, "due_date") {
        d.due_date = if t.trim().is_empty() { None } else { opt_date(a, "due_date")? };
    }
    if let Some(t) = opt_str(a, "series") {
        d.series = t;
    }
    if let Some(t) = opt_str(a, "notes") {
        d.notes = t;
    }
    if let Some(lines) = lines_arg(db, a)? {
        d.lines = lines;
    }
    Ok(d)
}

fn rate(v: i64) -> String {
    fmt_decimal_machine(v, RATE_PLACES)
}

/// Quantities and rates as exact decimal text; amounts in cents, made euros by `call`.
pub(super) fn document_json(d: &Document) -> Value {
    let lines: Vec<Value> = d
        .lines
        .iter()
        .map(|l| {
            json!({"description": l.line.description, "unit": l.line.unit,
                   "quantity": fmt_decimal_machine(l.line.quantity, QUANTITY_PLACES), "unit_price": l.line.unit_price,
                   "discount": rate(l.line.discount), "tax_rate": rate(l.line.tax_rate), "category_id": l.line.category_id,
                   "category": l.category, "net": l.net})
        })
        .collect();
    let taxes: Vec<Value> =
        d.totals.taxes.iter().map(|t| json!({"tax_rate": rate(t.tax_rate), "net": t.net, "tax": t.tax})).collect();
    json!({"id": d.id, "kind": d.kind, "status": d.status, "customer_id": d.customer_id, "customer": d.customer,
           "series": d.series, "number": d.number, "year": d.year, "label": d.label, "date": d.date, "due_date": d.due_date,
           "notes": d.notes, "quote_id": d.quote_id, "invoice_id": d.invoice_id, "made_invoice_id": d.made_invoice_id,
           "credit_note_ids": d.credit_note_ids, "entry_id": d.entry_id, "lines": lines,
           "totals": {"net": d.totals.net, "taxes": taxes, "tax": d.totals.tax, "total": d.totals.total}})
}

fn item_json(i: &Item) -> Value {
    json!({"id": i.id, "name": i.name, "unit": i.unit, "unit_price": i.unit_price, "tax_rate": rate(i.tax_rate),
           "category_id": i.category_id, "category": i.category})
}

/// The name of a document in messages: its kind and number, or its id for a draft invoice.
fn named(d: &Document) -> String {
    if d.label.is_empty() {
        trf("{kind} (draft {id})", &[("kind", &d.kind.label()), ("id", &d.id)])
    } else {
        trf("{kind} {id}", &[("kind", &d.kind.label()), ("id", &d.label)])
    }
}

fn kind_arg(a: &Value) -> Result<Option<DocKind>> {
    match opt_str(a, "kind").filter(|t| !t.trim().is_empty()) {
        None => Ok(None),
        Some(t) => DocKind::from_code(&t).map(Some).ok_or_else(|| {
            anyhow!(trf("\"{kind}\" is not a kind of document: use quote, invoice or credit_note", &[("kind", &t)]))
        }),
    }
}

fn status_arg(a: &Value) -> Result<Option<Status>> {
    match opt_str(a, "status").filter(|t| !t.trim().is_empty()) {
        None => Ok(None),
        Some(t) => Status::from_code(&t).map(Some).ok_or_else(|| {
            anyhow!(trf(
                "\"{status}\" is not a status: use draft, sent, accepted, declined or issued",
                &[("status", &t)]
            ))
        }),
    }
}

/// `None` when `name` is not an operation of this module.
pub(super) fn call(db: &Db, name: &str, a: &Value) -> Result<Option<Value>> {
    // A change of some fields reads the rest and writes them back: both under the same lock, so that what another
    // program wrote in between is not written over.
    if matches!(name, "save_customer" | "save_item" | "update_document") {
        return db.atomically(|| answer(db, name, a));
    }
    answer(db, name, a)
}

fn answer(db: &Db, name: &str, a: &Value) -> Result<Option<Value>> {
    Ok(Some(match name {
        "list_customers" => json!({"customers": db.customers()?}),
        "save_customer" => {
            let id = match a.get("id").filter(|v| !v.is_null()) {
                Some(_) => req_i64(a, "id")?,
                None => 0,
            };
            let mut c = if id == 0 { Customer::default() } else { db.customer(id)? };
            for (key, slot) in [
                ("name", &mut c.name),
                ("address", &mut c.address),
                ("vat_number", &mut c.vat_number),
                ("tax_code", &mut c.tax_code),
                ("email", &mut c.email),
                ("notes", &mut c.notes),
            ] {
                if let Some(t) = opt_str(a, key) {
                    *slot = t;
                }
            }
            let id = db.save_customer(&c)?;
            let c = db.customer(id)?;
            json!({"message": trf("customer \"{name}\" saved", &[("name", &c.name)]), "customer": c})
        }
        "delete_customer" => {
            let c = db.find_customer(&req_str(a, "customer")?)?;
            db.delete_customer(c.id)?;
            json!({"message": trf("customer \"{name}\" deleted", &[("name", &c.name)])})
        }
        "list_items" => {
            let all: Vec<Value> = db.sale_items()?.iter().map(item_json).collect();
            json!({"items": all})
        }
        "save_item" => {
            let id = match a.get("id").filter(|v| !v.is_null()) {
                Some(_) => req_i64(a, "id")?,
                None => 0,
            };
            let mut i = if id == 0 {
                Item::default()
            } else {
                db.sale_items()?
                    .into_iter()
                    .find(|i| i.id == id)
                    .ok_or_else(|| anyhow!(trf("item \"{name}\" not found", &[("name", &id)])))?
            };
            if let Some(t) = opt_str(a, "name") {
                i.name = t;
            }
            if let Some(t) = opt_str(a, "unit") {
                i.unit = t;
            }
            if let Some(v) = given(a, "unit_price") {
                i.unit_price = exact_amount(v)?;
            }
            if let Some(v) = given(a, "tax_rate") {
                i.tax_rate = decimal(v, RATE_PLACES, tr("tax rate"))?;
            }
            if let Some(c) = category_arg(db, a)? {
                i.category_id = c;
            }
            let id = db.save_sale_item(&i)?;
            let i = db.find_sale_item(&id.to_string())?;
            json!({"message": trf("item \"{name}\" saved", &[("name", &i.name)]), "item": item_json(&i)})
        }
        "delete_item" => {
            let i = db.find_sale_item(&req_str(a, "item")?)?;
            db.delete_sale_item(i.id)?;
            json!({"message": trf("item \"{name}\" deleted", &[("name", &i.name)])})
        }
        "list_documents" => {
            let customer = match opt_str(a, "customer").filter(|t| !t.trim().is_empty()) {
                Some(t) => Some(db.find_customer(&t)?.id),
                None => None,
            };
            let f = DocFilter { kind: kind_arg(a)?, customer_id: customer, status: status_arg(a)? };
            json!({"documents": db.documents(&f)?})
        }
        "get_document" => json!({"document": document_json(&db.document(req_i64(a, "id")?)?)}),
        "create_document" => {
            let kind = kind_arg(a)?.ok_or_else(|| missing("kind"))?;
            let customer = db.find_customer(&req_str(a, "customer")?)?;
            let empty = DocDraft {
                customer_id: customer.id,
                series: String::new(),
                date: db::today(),
                due_date: None,
                notes: String::new(),
                lines: Vec::new(),
            };
            let d = draft_arg(db, a, empty)?;
            let id = match kind {
                DocKind::Quote => db.create_quote(&d)?,
                DocKind::Invoice => db.create_invoice(&d)?,
                DocKind::CreditNote => bail!(tr("a credit note is made from its invoice: use credit_note")),
            };
            let d = db.document(id)?;
            json!({"message": trf("{document} written", &[("document", &named(&d))]), "document": document_json(&d)})
        }
        "update_document" => {
            let id = req_i64(a, "id")?;
            let now = db.document(id)?;
            let d = draft_arg(
                db,
                a,
                DocDraft {
                    customer_id: now.customer_id,
                    series: now.series.clone(),
                    date: now.date,
                    due_date: now.due_date,
                    notes: now.notes.clone(),
                    lines: now.lines.iter().map(|l| l.line.clone()).collect(),
                },
            )?;
            db.update_document(id, &d)?;
            let d = db.document(id)?;
            json!({"message": trf("{document} changed", &[("document", &named(&d))]), "document": document_json(&d)})
        }
        "delete_document" => {
            let d = db.document(req_i64(a, "id")?)?;
            db.delete_document(d.id)?;
            json!({"message": trf("{document} deleted", &[("document", &named(&d))])})
        }
        "set_quote_status" => {
            let id = req_i64(a, "id")?;
            let status = status_arg(a)?.ok_or_else(|| missing("status"))?;
            db.set_quote_status(id, status)?;
            let d = db.document(id)?;
            json!({"message": trf("{document}: {status}", &[("document", &named(&d)), ("status", &d.status.label())]),
                   "document": document_json(&d)})
        }
        "invoice_quote" => {
            let quote = req_i64(a, "id")?;
            let date = opt_date(a, "date")?.unwrap_or_else(db::today);
            let id = db.invoice_from_quote(quote, date, given_bool(a, "issue")?.unwrap_or(false))?;
            let d = db.document(id)?;
            json!({"message": trf("{document} written from the quote", &[("document", &named(&d))]), "document": document_json(&d)})
        }
        "duplicate_document" => {
            let source = req_i64(a, "id")?;
            let date = opt_date(a, "date")?.unwrap_or_else(db::today);
            let d = db.document(db.duplicate_document(source, date)?)?;
            json!({"message": trf("{document} written as a copy", &[("document", &named(&d))]), "document": document_json(&d)})
        }
        "issue_document" => {
            let d = db.issue_document(req_i64(a, "id")?)?;
            let message = trf(
                "{document} issued on {date}: {total}",
                &[("document", &named(&d)), ("date", &fmt_date(d.date)), ("total", &fmt_eur(d.totals.total))],
            );
            json!({"message": message, "document": document_json(&d)})
        }
        "credit_note" => {
            let invoice = req_i64(a, "id")?;
            let date = opt_date(a, "date")?.unwrap_or_else(db::today);
            let d = db.document(db.credit_note_for(invoice, date)?)?;
            json!({"message": trf("{document} written", &[("document", &named(&d))]), "document": document_json(&d)})
        }
        _ => return Ok(None),
    }))
}

#[cfg(test)]
mod tests;
