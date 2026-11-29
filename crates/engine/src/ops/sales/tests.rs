use crate::db::Db;
use crate::ops::call;
use serde_json::{Value, json};

fn run(db: &Db, tool: &str, a: Value) -> Value {
    call(db, tool, &a, None).unwrap_or_else(|e| panic!("{tool}: {e:#}"))
}

/// From a quote to an issued invoice and a credit note, as an agent would, with amounts in euros and rates as text.
#[test]
fn a_quote_becomes_an_invoice_through_the_operations() {
    let db = Db::open_in_memory().unwrap();
    crate::db::Db::insert_category(&db, "Design", None, true).unwrap();
    run(&db, "save_customer", json!({"name": "Studio Rossi", "vat_number": "IT01234567890"}));
    run(
        &db,
        "save_item",
        json!({"name": "Hour", "unit": "h", "unit_price": "60,00", "tax_rate": "22%", "category": "Design"}),
    );
    let quote = run(
        &db,
        "create_document",
        json!({"kind": "quote", "customer": "studio rossi", "date": "2026-03-01",
               "lines": [{"item": "Hour", "quantity": "2,5"}, {"description": "Travel", "unit_price": 30, "discount": 10, "category": "Design"}]}),
    );
    let q = &quote["document"];
    assert_eq!(q["label"], "1/2026");
    assert_eq!(q["lines"][0]["quantity"], "2.5");
    assert_eq!(q["lines"][0]["tax_rate"], "22");
    assert_eq!(q["totals"]["net"], json!(177.0));
    let id = q["id"].as_i64().unwrap();
    let inv = run(&db, "invoice_quote", json!({"id": id, "date": "2026-03-10", "issue": true}));
    let inv = &inv["document"];
    assert_eq!((inv["status"].as_str(), inv["label"].as_str()), (Some("issued"), Some("1/2026")));
    assert_eq!(inv["totals"], q["totals"]);
    let listed = run(&db, "list_documents", json!({"kind": "quote"}));
    assert_eq!(listed["documents"][0]["made_invoice_id"], inv["id"]);
    let credit = run(&db, "credit_note", json!({"id": inv["id"], "date": "2026-03-11"}));
    let credit_id = credit["document"]["id"].as_i64().unwrap();
    let issued = run(&db, "issue_document", json!({"id": credit_id}));
    assert_eq!(issued["document"]["totals"]["total"], inv["totals"]["total"]);
    assert!(call(&db, "delete_document", &json!({"id": credit_id}), None).is_err());
    assert!(call(&db, "credit_note", &json!({"id": inv["id"]}), None).is_err());
    assert!(db.verify_ledger().unwrap().problems.is_empty());
}

#[test]
fn lines_that_are_not_valid_are_refused_by_name() {
    let db = Db::open_in_memory().unwrap();
    run(&db, "save_customer", json!({"name": "Rossi"}));
    for (line, word) in [
        (json!({"quantity": "1,2345"}), "quantity"),
        (json!({"tax_rate": "abc"}), "tax rate"),
        (json!({"discount": 101}), "discount"),
        (json!({"unit_price": 0.125}), "decimals"),
        (json!({"item": "none"}), "none"),
        (json!({"quantity": [1]}), "quantity"),
    ] {
        let e = call(&db, "create_document", &json!({"kind": "invoice", "customer": "Rossi", "lines": [line]}), None)
            .expect_err(&line.to_string())
            .to_string();
        assert!(e.contains(word), "{line}: {e}");
    }
    assert!(db.documents(&Default::default()).unwrap().is_empty());
}
