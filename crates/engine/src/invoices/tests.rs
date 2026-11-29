use super::*;
use crate::db::Db;
use crate::ledger::tests::assert_sound;
use crate::money::parse_date;

fn day(s: &str) -> NaiveDate {
    parse_date(s).unwrap()
}

thread_local! {
    /// The income category of the books of the test, for every line.
    static INCOME: std::cell::Cell<Option<i64>> = const { std::cell::Cell::new(None) };
}

fn line(description: &str, quantity: &str, price: Cents, tax: &str) -> DocLine {
    DocLine {
        description: description.into(),
        quantity: parse_decimal(quantity, QUANTITY_PLACES).unwrap(),
        unit_price: price,
        tax_rate: parse_decimal(tax, RATE_PLACES).unwrap(),
        category_id: INCOME.get(),
        ..Default::default()
    }
}

/// A file with a customer and an income category.
fn books() -> (Db, i64, i64) {
    let db = Db::open_in_memory().unwrap();
    let customer = db.save_customer(&Customer { name: "Studio Rossi".into(), ..Default::default() }).unwrap();
    let category = db.insert_category("Consulting", None, true).unwrap();
    INCOME.set(Some(category));
    (db, customer, category)
}

fn draft(customer: i64, date: &str, lines: Vec<DocLine>) -> DocDraft {
    DocDraft {
        customer_id: customer,
        series: String::new(),
        date: day(date),
        due_date: None,
        notes: String::new(),
        lines,
    }
}

fn balance_of(db: &Db, system: &str) -> Cents {
    balance_of_ledger(db, db.system_ledger(system).unwrap())
}

fn balance_of_category(db: &Db, category: i64) -> Cents {
    balance_of_ledger(db, db.category_ledger(Some(category)).unwrap())
}

fn balance_of_ledger(db: &Db, id: i64) -> Cents {
    db.ledger_accounts().unwrap().into_iter().find(|a| a.id == id).unwrap().balances.iter().map(|b| b.amount).sum()
}

#[test]
fn decimals_are_read_exactly_and_written_back() {
    assert_eq!(parse_decimal("1,5", 3), Some(1500));
    assert_eq!(parse_decimal("22%", 2), Some(2200));
    assert_eq!(parse_decimal("-0.125", 3), Some(-125));
    assert_eq!(parse_decimal("1.2345", 3), None);
    for bad in ["", "-", "1,2,3", "1e3", "abc", "99999999999999999999999"] {
        assert_eq!(parse_decimal(bad, 3), None, "{bad}");
    }
    for v in [0, 1500, -125, 2200, 1] {
        assert_eq!(parse_decimal(&fmt_decimal_machine(v, 3), 3), Some(v));
    }
}

#[test]
fn tax_is_worked_out_on_the_sum_of_each_rate() {
    // Three lines of 0.33 at 22%: 0.99, whose tax rounds to 0.22, while three taxes of 0.07 would be 0.21.
    let lines =
        vec![line("a", "1", 33, "22"), line("b", "1", 33, "22"), line("c", "1", 33, "22"), line("d", "2", 1000, "4")];
    let t = totals(&lines).unwrap();
    assert_eq!(t.taxes.len(), 2);
    assert_eq!(t.taxes.iter().find(|x| x.tax_rate == 2200).unwrap().tax, 22);
    assert_eq!(t.net + t.tax, t.total);
    assert_eq!(t.taxes.iter().map(|x| x.net).sum::<Cents>(), t.net);
    let discounted = DocLine { discount: 1000, ..line("e", "3", 1000, "0") };
    assert_eq!(line_net(&discounted).unwrap(), 2700);
    // A discount from outside the bounds is an error, never an overflow.
    for discount in [i64::MIN, i64::MAX] {
        assert!(line_net(&DocLine { discount, ..line("f", "1", 1, "0") }).is_err());
    }
}

#[test]
fn a_quote_made_into_an_invoice_keeps_its_lines_and_totals() {
    let (db, customer, category) = books();
    let mut lines = vec![line("Analysis", "2,5", 8000, "22"), line("Travel", "1", 4550, "0")];
    lines[0].category_id = Some(category);
    lines[1].discount = 1000;
    let quote =
        db.create_quote(&DocDraft { notes: "Valid 30 days".into(), ..draft(customer, "2026-03-01", lines) }).unwrap();
    let q = db.document(quote).unwrap();
    let invoice = db.invoice_from_quote(quote, day("2026-03-20"), false).unwrap();
    let inv = db.document(invoice).unwrap();
    assert_eq!(inv.kind, DocKind::Invoice);
    assert_eq!(inv.quote_id, Some(quote));
    assert_eq!(
        inv.lines.iter().map(|l| &l.line).collect::<Vec<_>>(),
        q.lines.iter().map(|l| &l.line).collect::<Vec<_>>()
    );
    assert_eq!(inv.totals, q.totals);
    assert_eq!(inv.notes, q.notes);
    let q = db.document(quote).unwrap();
    assert_eq!((q.status, q.made_invoice_id), (Status::Accepted, Some(invoice)));
    // One invoice for a quote, and the quote stays as it was accepted.
    assert!(db.invoice_from_quote(quote, day("2026-03-21"), false).is_err());
    assert!(db.update_document(quote, &draft(customer, "2026-03-01", vec![])).is_err());
    assert!(db.delete_document(quote).is_err());
    // An issued invoice has the same total as the quote.
    assert_eq!(db.issue_document(invoice).unwrap().totals.total, q.totals.total);
}

#[test]
fn numbers_have_no_gap_after_drafts_are_deleted() {
    let (db, customer, _) = books();
    let new = |date: &str| db.create_invoice(&draft(customer, date, vec![line("Work", "1", 10000, "22")])).unwrap();
    let (a, b, c) = (new("2026-01-10"), new("2026-01-11"), new("2026-01-12"));
    assert!(db.document(a).unwrap().number.is_none());
    db.issue_document(a).unwrap();
    db.delete_document(b).unwrap();
    let d = new("2026-01-13");
    db.delete_document(c).unwrap();
    db.issue_document(d).unwrap();
    let e = new("2026-01-14");
    db.issue_document(e).unwrap();
    let numbers: Vec<i64> = [a, d, e].iter().map(|id| db.document(*id).unwrap().number.unwrap()).collect();
    assert_eq!(numbers, [1, 2, 3]);
    assert_eq!(db.document(e).unwrap().label, "3/2026");
    // A new year starts again from one, and a series has numbers of its own.
    let next_year = new("2027-01-02");
    assert_eq!(db.issue_document(next_year).unwrap().number, Some(1));
    let other = db
        .create_invoice(&DocDraft {
            series: "B".into(),
            ..draft(customer, "2027-01-03", vec![line("x", "1", 100, "0")])
        })
        .unwrap();
    assert_eq!(db.issue_document(other).unwrap().label, "1/B/2027");
    assert_sound(&db, "numbered");
}

#[test]
fn an_invoice_cannot_be_dated_before_the_last_one_of_its_series() {
    let (db, customer, _) = books();
    let late = db.create_invoice(&draft(customer, "2026-05-10", vec![line("x", "1", 100, "0")])).unwrap();
    let early = db.create_invoice(&draft(customer, "2026-05-01", vec![line("x", "1", 100, "0")])).unwrap();
    db.issue_document(late).unwrap();
    assert!(db.issue_document(early).is_err());
    assert!(db.document(early).unwrap().number.is_none());
    db.update_document(early, &draft(customer, "2026-05-10", vec![line("x", "1", 100, "0")])).unwrap();
    assert_eq!(db.issue_document(early).unwrap().number, Some(2));
    assert_sound(&db, "in order");
}

#[test]
fn issuing_posts_the_receivable_the_income_and_the_tax() {
    let (db, customer, category) = books();
    let mut work = line("Work", "1", 100_000, "22");
    work.category_id = Some(category);
    let stamp = DocLine { category_id: Some(category), ..line("Stamp", "1", 200, "0") };
    let id = db.create_invoice(&draft(customer, "2026-02-01", vec![work, stamp])).unwrap();
    let before = db.monthly_totals(12, day("2026-12-31")).unwrap();
    let inv = db.issue_document(id).unwrap();
    assert_eq!(balance_of(&db, RECEIVABLES), inv.totals.total);
    assert_eq!(balance_of(&db, VAT_PAYABLE), -inv.totals.tax);
    let entry = db.entry(inv.entry_id.unwrap()).unwrap();
    assert_eq!(entry.postings.iter().map(|p| p.amount).sum::<Cents>(), 0);
    assert_eq!(entry.payee, "Studio Rossi");
    let after = db.monthly_totals(12, day("2026-12-31")).unwrap();
    let income = |m: &Vec<crate::db::MonthTotal>| m.iter().map(|x| x.income).sum::<Cents>();
    assert_eq!(income(&after) - income(&before), inv.totals.net);
    assert_sound(&db, "issued");
}

#[test]
fn an_issued_invoice_is_neither_changed_nor_deleted() {
    let (db, customer, category) = books();
    let mut work = line("Work", "1", 5000, "22");
    work.category_id = Some(category);
    let id = db.create_invoice(&draft(customer, "2026-02-01", vec![work])).unwrap();
    let inv = db.issue_document(id).unwrap();
    assert!(db.update_document(id, &draft(customer, "2026-02-01", vec![line("Other", "1", 1, "0")])).is_err());
    assert!(db.delete_document(id).is_err());
    assert!(db.issue_document(id).is_err());
    assert!(db.delete_entry(inv.entry_id.unwrap()).is_err());
    // Its income stays in the category the invoice says.
    let entry = db.entry(inv.entry_id.unwrap()).unwrap();
    let other = db.insert_category("Other", None, true).unwrap();
    for p in &entry.postings {
        assert!(db.set_posting_category(p.id, Some(other)).is_err());
    }
    // Not even another program that writes to the file.
    for sql in [
        "DELETE FROM sale_documents",
        "UPDATE sale_documents SET number = 7",
        "UPDATE sale_lines SET unit_price = 1",
        "DELETE FROM sale_lines",
        "DELETE FROM entries",
        "UPDATE sale_lines SET category_id = NULL",
    ] {
        assert!(db.conn.execute_batch(sql).is_err(), "{sql}");
    }
    // The category of a line goes with the category, as its posting moves to Uncategorized.
    db.delete_category(category).unwrap();
    let kept = db.document(id).unwrap();
    assert_eq!((kept.totals, kept.lines[0].line.category_id), (inv.totals, None));
    assert_sound(&db, "kept");
}

#[test]
fn a_credit_note_takes_back_what_was_invoiced_and_no_more() {
    let (db, customer, _) = books();
    let id = db.create_invoice(&draft(customer, "2026-02-01", vec![line("Work", "2", 10000, "22")])).unwrap();
    let inv = db.issue_document(id).unwrap();
    let credit = db.credit_note_for(id, day("2026-02-10")).unwrap();
    let c = db.document(credit).unwrap();
    assert_eq!((c.kind, c.invoice_id, c.totals.total), (DocKind::CreditNote, Some(id), inv.totals.total));
    // Half of it.
    db.update_document(
        credit,
        &DocDraft { notes: c.notes.clone(), ..draft(customer, "2026-02-10", vec![line("Work", "1", 10000, "22")]) },
    )
    .unwrap();
    let c = db.issue_document(credit).unwrap();
    assert_eq!(c.label, "1/2026");
    assert_eq!(balance_of(&db, RECEIVABLES), inv.totals.total - c.totals.total);
    assert_eq!(db.document(id).unwrap().credit_note_ids, [credit]);
    // The rest, then nothing more.
    let second = db.credit_note_for(id, day("2026-02-11")).unwrap();
    let too_much = draft(customer, "2026-02-11", vec![line("Work", "2", 10000, "22")]);
    db.update_document(second, &too_much).unwrap();
    assert!(db.issue_document(second).is_err());
    db.update_document(second, &draft(customer, "2026-02-11", vec![line("Work", "1", 10000, "22")])).unwrap();
    db.issue_document(second).unwrap();
    assert_eq!(balance_of(&db, RECEIVABLES), 0);
    assert_eq!(balance_of(&db, VAT_PAYABLE), 0);
    assert!(db.credit_note_for(id, day("2026-02-12")).is_err());
    assert_sound(&db, "credited");
}

#[test]
fn what_cannot_be_issued_is_refused_with_nothing_written() {
    let (db, customer, _) = books();
    let empty = db.create_invoice(&draft(customer, "2026-02-01", vec![])).unwrap();
    let zero = db.create_invoice(&draft(customer, "2026-02-01", vec![line("Free", "1", 0, "22")])).unwrap();
    let quote = db.create_quote(&draft(customer, "2026-02-01", vec![line("x", "1", 100, "0")])).unwrap();
    let uncategorized = db
        .create_invoice(&draft(customer, "2026-02-01", vec![DocLine { category_id: None, ..line("x", "1", 100, "0") }]))
        .unwrap();
    for id in [empty, zero, quote, uncategorized] {
        assert!(db.issue_document(id).is_err());
    }
    assert!(db.entries(&Default::default()).unwrap().is_empty());
    for bad in [
        DocLine { tax_rate: FULL + 1, ..line("x", "1", 1, "0") },
        DocLine { discount: -1, ..line("x", "1", 1, "0") },
        DocLine { quantity: MAX_QUANTITY + 1, ..line("x", "1", 1, "0") },
        DocLine { unit_price: MAX_AMOUNT + 1, ..line("x", "1", 1, "0") },
        DocLine { quantity: MAX_QUANTITY, unit_price: MAX_AMOUNT, ..line("x", "1", 1, "0") },
        DocLine { description: "x".repeat(MAX_TEXT + 1), ..line("x", "1", 1, "0") },
        DocLine { category_id: Some(999_999), ..line("x", "1", 1, "0") },
    ] {
        assert!(db.create_invoice(&draft(customer, "2026-02-01", vec![bad])).is_err());
    }
    assert!(db.create_invoice(&draft(999_999, "2026-02-01", vec![])).is_err());
    let lines = vec![line("x", "1", 1, "0"); MAX_DOC_LINES + 1];
    assert!(db.create_invoice(&draft(customer, "2026-02-01", lines)).is_err());
    assert_eq!(db.documents(&DocFilter::default()).unwrap().len(), 4);
}

#[test]
fn quotes_are_numbered_at_once_and_change_status() {
    let (db, customer, _) = books();
    let a = db.create_quote(&draft(customer, "2026-04-01", vec![line("x", "1", 100, "0")])).unwrap();
    let b = db.create_quote(&draft(customer, "2026-04-02", vec![line("x", "1", 100, "0")])).unwrap();
    assert_eq!((db.document(a).unwrap().number, db.document(b).unwrap().number), (Some(1), Some(2)));
    db.set_quote_status(b, Status::Declined).unwrap();
    assert!(db.invoice_from_quote(b, day("2026-04-03"), true).is_err());
    assert!(db.set_quote_status(b, Status::Issued).is_err());
    let inv = db.invoice_from_quote(a, day("2026-04-03"), true).unwrap();
    assert_eq!(db.document(inv).unwrap().status, Status::Issued);
    assert!(db.set_quote_status(a, Status::Declined).is_err());
    let quotes = db.documents(&DocFilter { kind: Some(DocKind::Quote), ..Default::default() }).unwrap();
    assert_eq!(quotes.iter().find(|q| q.id == a).unwrap().made_invoice_id, Some(inv));
    assert_sound(&db, "quoted");
}

#[test]
fn customers_and_items() {
    let (db, customer, category) = books();
    assert!(db.save_customer(&Customer { name: "studio rossi".into(), ..Default::default() }).is_err());
    assert!(db.save_customer(&Customer { name: " ".into(), ..Default::default() }).is_err());
    // Names are told apart as they are looked up, beyond ASCII too.
    db.save_customer(&Customer { name: "Élan".into(), ..Default::default() }).unwrap();
    assert!(db.save_customer(&Customer { name: "élan".into(), ..Default::default() }).is_err());
    assert_eq!(db.find_customer("STUDIO ROSSI").unwrap().id, customer);
    let item = db
        .save_sale_item(&Item {
            name: "Hour".into(),
            unit: "h".into(),
            unit_price: 6000,
            tax_rate: 2200,
            category_id: Some(category),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(db.find_sale_item("hour").unwrap().category, "Consulting");
    assert!(db.save_sale_item(&Item { name: "x".into(), tax_rate: -1, ..Default::default() }).is_err());
    db.create_quote(&draft(customer, "2026-04-01", vec![])).unwrap();
    assert!(db.delete_customer(customer).is_err());
    let other = db.save_customer(&Customer { name: "Bianchi".into(), ..Default::default() }).unwrap();
    db.delete_customer(other).unwrap();
    db.delete_sale_item(item).unwrap();
    assert!(db.sale_items().unwrap().is_empty());
}

#[test]
fn clearing_the_accounts_keeps_the_invoices() {
    let (db, customer, _) = books();
    let id = db.create_invoice(&draft(customer, "2026-02-01", vec![line("Work", "1", 100, "0")])).unwrap();
    db.issue_document(id).unwrap();
    db.add_account("Bank", crate::db::AccountKind::Bank, "EUR", 1000, "").unwrap();
    db.clear_accounts().unwrap();
    assert!(db.document(id).unwrap().entry_id.is_some());
    assert_sound(&db, "cleared");
}

#[test]
fn a_credit_note_takes_back_each_rate_as_it_was_invoiced() {
    let (db, customer, _) = books();
    let id = db.create_invoice(&draft(customer, "2026-02-01", vec![line("Work", "1", 10000, "22")])).unwrap();
    let inv = db.issue_document(id).unwrap();
    let credit = db.credit_note_for(id, day("2026-02-10")).unwrap();
    // The same total with no tax would leave the tax payable and take too much income back.
    db.update_document(credit, &draft(customer, "2026-02-10", vec![line("Work", "1", inv.totals.total, "0")])).unwrap();
    assert!(db.issue_document(credit).is_err());
    // Nor can it be dated before the invoice once it is changed.
    db.update_document(credit, &draft(customer, "2026-01-31", vec![line("Work", "1", 10000, "22")])).unwrap();
    assert!(db.issue_document(credit).is_err());
    db.update_document(credit, &draft(customer, "2026-02-01", vec![line("Work", "1", 10000, "22")])).unwrap();
    db.issue_document(credit).unwrap();
    assert_eq!((balance_of(&db, RECEIVABLES), balance_of(&db, VAT_PAYABLE)), (0, 0));
    assert_sound(&db, "by rate");
}

#[test]
fn the_next_credit_note_has_the_lines_still_to_credit() {
    let (db, customer, _) = books();
    let lines = vec![line("Work", "1", 10000, "0"), line("Work", "1", 10000, "0")];
    let id = db.create_invoice(&draft(customer, "2026-02-01", lines)).unwrap();
    db.issue_document(id).unwrap();
    let first = db.credit_note_for(id, day("2026-02-10")).unwrap();
    db.update_document(first, &draft(customer, "2026-02-10", vec![line("Work", "1", 10000, "0")])).unwrap();
    db.issue_document(first).unwrap();
    let second = db.credit_note_for(id, day("2026-02-11")).unwrap();
    assert_eq!(db.document(second).unwrap().lines.len(), 1);
    db.issue_document(second).unwrap();
    assert_eq!(balance_of(&db, RECEIVABLES), 0);
    assert_sound(&db, "two credits");
}

#[test]
fn an_invoice_whose_category_went_is_still_credited() {
    let (db, customer, category) = books();
    let id = db.create_invoice(&draft(customer, "2026-02-01", vec![line("Work", "1", 10000, "22")])).unwrap();
    db.issue_document(id).unwrap();
    db.delete_category(category).unwrap();
    let credit = db.credit_note_for(id, day("2026-02-10")).unwrap();
    db.issue_document(credit).unwrap();
    assert_eq!(balance_of(&db, RECEIVABLES), 0);
    assert_eq!(balance_of(&db, crate::ledger::UNCATEGORIZED), 0);
    // A new invoice still needs a category on every line.
    let later = db
        .create_invoice(&draft(customer, "2026-02-11", vec![DocLine { category_id: None, ..line("x", "1", 100, "0") }]))
        .unwrap();
    assert!(db.issue_document(later).is_err());
    assert_sound(&db, "credited after the category went");
}

#[test]
fn a_sale_goes_to_a_category_of_income() {
    let (db, customer, _) = books();
    let rent = db.insert_category("Rent", None, false).unwrap();
    let id = db
        .create_invoice(&draft(
            customer,
            "2026-02-01",
            vec![DocLine { category_id: Some(rent), ..line("x", "1", 100, "0") }],
        ))
        .unwrap();
    assert!(db.issue_document(id).is_err());
    assert!(db.entries(&Default::default()).unwrap().is_empty());
}

#[test]
fn a_credit_note_lowers_the_income_of_its_month() {
    let (db, customer, _) = books();
    let id = db.create_invoice(&draft(customer, "2026-02-01", vec![line("Work", "1", 10000, "0")])).unwrap();
    db.issue_document(id).unwrap();
    let credit = db.credit_note_for(id, day("2026-03-01")).unwrap();
    db.issue_document(credit).unwrap();
    let months = db.monthly_totals(2, day("2026-03-31")).unwrap();
    assert_eq!(months.iter().map(|m| (m.income, m.expense)).collect::<Vec<_>>(), [(10000, 0), (-10000, 0)]);
}

#[test]
fn an_issued_invoice_keeps_the_name_it_was_issued_to() {
    let (db, customer, _) = books();
    let id = db.create_invoice(&draft(customer, "2026-02-01", vec![line("Work", "1", 100, "0")])).unwrap();
    let draft_id = db.create_invoice(&draft(customer, "2026-02-02", vec![line("Work", "1", 100, "0")])).unwrap();
    db.issue_document(id).unwrap();
    let mut c = db.customer(customer).unwrap();
    c.name = "Rossi & Partners".into();
    db.save_customer(&c).unwrap();
    assert_eq!(db.document(id).unwrap().customer, "Studio Rossi");
    assert_eq!(db.document(draft_id).unwrap().customer, "Rossi & Partners");
    let listed = db.documents(&DocFilter::default()).unwrap();
    assert_eq!(listed.iter().find(|d| d.id == id).unwrap().customer, "Studio Rossi");
}

#[test]
fn a_credit_note_neither_turns_a_rate_round_nor_credits_categories_that_still_exist() {
    let (db, customer, category) = books();
    let other = db.insert_category("Training", None, true).unwrap();
    let lines =
        vec![line("Work", "1", 10000, "0"), DocLine { category_id: Some(other), ..line("Course", "1", 90000, "0") }];
    let id = db.create_invoice(&draft(customer, "2026-02-01", lines)).unwrap();
    db.issue_document(id).unwrap();
    // A negative line at a rate the invoice did not have would make tax out of nothing.
    let credit = db.credit_note_for(id, day("2026-02-10")).unwrap();
    let odd = vec![line("Work", "1", 10000, "0"), line("Tax", "-1", 1000, "100")];
    db.update_document(credit, &draft(customer, "2026-02-10", odd)).unwrap();
    assert!(db.issue_document(credit).is_err());
    // With the first category gone, only its amount can be credited without one.
    db.delete_category(category).unwrap();
    let all_uncategorized = vec![DocLine { category_id: None, ..line("All", "1", 100_000, "0") }];
    db.update_document(credit, &draft(customer, "2026-02-10", all_uncategorized)).unwrap();
    assert!(db.issue_document(credit).is_err());
    let right = vec![
        DocLine { category_id: None, ..line("Work", "1", 10000, "0") },
        db.document(id).unwrap().lines[1].line.clone(),
    ];
    db.update_document(credit, &draft(customer, "2026-02-10", right)).unwrap();
    db.issue_document(credit).unwrap();
    assert_eq!(balance_of(&db, RECEIVABLES), 0);
    assert_eq!(balance_of(&db, crate::ledger::UNCATEGORIZED), 0);
    assert_sound(&db, "credited by category");
}

#[test]
fn an_invoice_stays_income_when_its_category_goes() {
    let (db, customer, category) = books();
    let id = db.create_invoice(&draft(customer, "2026-02-01", vec![line("Work", "1", 10000, "0")])).unwrap();
    db.issue_document(id).unwrap();
    db.delete_category(category).unwrap();
    let months = db.monthly_totals(1, day("2026-02-28")).unwrap();
    assert_eq!(months.iter().map(|m| (m.income, m.expense)).collect::<Vec<_>>(), [(10000, 0)]);
    // The report by category says the same.
    let totals = db.category_totals(day("2026-02-01"), day("2026-02-28")).unwrap();
    assert_eq!(crate::db::CategoryTotal::income_and_expense(&totals).unwrap(), (10000, 0));
}

#[test]
fn a_credit_note_takes_back_each_category_as_it_was_invoiced() {
    let (db, customer, a) = books();
    let b = db.insert_category("Training", None, true).unwrap();
    let lines =
        vec![line("Advice", "1", 10000, "0"), DocLine { category_id: Some(b), ..line("Course", "1", 90000, "0") }];
    let id = db.create_invoice(&draft(customer, "2026-02-01", lines.clone())).unwrap();
    db.issue_document(id).unwrap();
    let credit = db.credit_note_for(id, day("2026-02-10")).unwrap();
    // The whole amount in one category would leave one with too much income and the other below nothing.
    db.update_document(credit, &draft(customer, "2026-02-10", vec![line("Advice", "1", 100000, "0")])).unwrap();
    assert!(db.issue_document(credit).is_err());
    db.update_document(credit, &draft(customer, "2026-02-10", lines)).unwrap();
    db.issue_document(credit).unwrap();
    let in_category = |c: i64| balance_of_category(&db, c);
    assert_eq!((in_category(a), in_category(b), balance_of(&db, RECEIVABLES)), (0, 0, 0));
    assert_sound(&db, "by category");
}

#[test]
fn the_last_credit_note_takes_back_every_category() {
    let (db, customer, _) = books();
    let b = db.insert_category("Training", None, true).unwrap();
    let lines =
        vec![line("Advice", "10", 1000, "0"), DocLine { category_id: Some(b), ..line("Course", "-2", 1000, "0") }];
    let id = db.create_invoice(&draft(customer, "2026-02-01", lines.clone())).unwrap();
    db.issue_document(id).unwrap();
    let credit = db.credit_note_for(id, day("2026-02-10")).unwrap();
    // The whole total in one category would leave income in both, with nothing more to credit.
    db.update_document(credit, &draft(customer, "2026-02-10", vec![line("Advice", "8", 1000, "0")])).unwrap();
    assert!(db.issue_document(credit).is_err());
    db.update_document(credit, &draft(customer, "2026-02-10", lines)).unwrap();
    db.issue_document(credit).unwrap();
    assert_eq!(balance_of(&db, RECEIVABLES), 0);
    assert_sound(&db, "last credit");
}

#[test]
fn a_copy_is_a_new_document_linked_to_nothing() {
    let (db, customer, _) = books();
    let lines = vec![line("Analysis", "2,5", 8000, "22"), line("Travel", "1", 4550, "0")];
    let src = DocDraft {
        series: "A".into(),
        due_date: Some(day("2026-03-31")),
        notes: "Valid 30 days".into(),
        ..draft(customer, "2026-03-01", lines)
    };
    let quote = db.create_quote(&src).unwrap();
    let invoice = db.invoice_from_quote(quote, day("2026-03-05"), true).unwrap();
    // A quote made into an invoice is copied into a new quote, with a number of its own, as a draft.
    let q2 = db.document(db.duplicate_document(quote, day("2026-04-10")).unwrap()).unwrap();
    let q = db.document(quote).unwrap();
    assert_eq!(q2.kind, DocKind::Quote);
    assert_eq!(q2.status, Status::Draft);
    assert_eq!((q2.series.as_str(), q2.year, q2.number), ("A", Some(2026), Some(q.number.unwrap() + 1)));
    assert_eq!((q2.date, q2.due_date), (day("2026-04-10"), Some(day("2026-05-10"))));
    assert_eq!(q2.notes, q.notes);
    assert_eq!(q2.totals, q.totals);
    assert_eq!(
        q2.lines.iter().map(|l| &l.line).collect::<Vec<_>>(),
        q.lines.iter().map(|l| &l.line).collect::<Vec<_>>()
    );
    assert_eq!((q2.made_invoice_id, q2.quote_id, q2.invoice_id), (None, None, None));
    // The copy can be made into an invoice of its own.
    assert!(db.invoice_from_quote(q2.id, day("2026-04-11"), false).is_ok());
    // An issued invoice is copied into a draft, with no number until it is issued, and no link to the quote.
    let i2 = db.document(db.duplicate_document(invoice, day("2026-04-12")).unwrap()).unwrap();
    assert_eq!((i2.kind, i2.status, i2.number, i2.entry_id), (DocKind::Invoice, Status::Draft, None, None));
    assert_eq!((i2.quote_id, &i2.series), (None, &db.document(invoice).unwrap().series));
    assert_eq!(i2.totals, db.document(invoice).unwrap().totals);
    db.issue_document(i2.id).unwrap();
    // A credit note is not copied.
    let credit = db.credit_note_for(invoice, day("2026-04-13")).unwrap();
    assert!(db.duplicate_document(credit, day("2026-04-14")).is_err());
    assert_sound(&db, "copies");
}
