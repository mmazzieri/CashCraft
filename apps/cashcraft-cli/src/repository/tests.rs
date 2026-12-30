use super::*;
use cashcraft_engine::{
    db::AccountKind,
    ledger::{NewEntry, NewLine},
};
use craft_repository_protocol::{Limits, Request, Response};
use craft_repository_reference::Reference;
const URL: &str = "https://books.example";

#[test]
fn sample_book_round_trips() {
    let db = Db::open_in_memory().unwrap();
    cashcraft_engine::demo::seed(&db).unwrap();
    let original = books::read(&db).unwrap();
    let copy = verify(&original).unwrap();
    assert_eq!(books::read(&copy).unwrap(), original);
    sound(&db);
    sound(&copy);
}
struct Server {
    inner: Reference,
    fail: Option<usize>,
    lose_head: Option<String>,
}
impl Endpoint for Server {
    fn handle(&mut self, req: Request) -> Response {
        if req.path.ends_with("/commit") {
            if self.lose_head.as_ref().is_some_and(|id| String::from_utf8_lossy(&req.body).contains(id)) {
                self.lose_head = None;
                let accepted = self.inner.handle(req);
                assert_eq!(accepted.status, 200);
                return Response::error(503, "unavailable", "lost reply");
            }
            assert!(!String::from_utf8_lossy(&req.body).contains("Private bank"));
            if let Some(n) = &mut self.fail {
                if *n == 0 {
                    return Response::error(503, "unavailable", "offline");
                }
                *n -= 1;
            }
        }
        self.inner.handle(req)
    }
}
fn setup() -> (Session<Server>, Space, Db) {
    let mut inner = Reference::new(Limits { max_commit_records: 8, max_page_records: 7, ..Default::default() });
    let token = inner.add_account();
    let mut s = Session::new(Server { inner, fail: None, lose_head: None }, &token);
    let (keys, recovery) = s.create_account("test", KdfParams::LEAST).unwrap();
    let space = s.create_space(&keys, "cashcraft").unwrap();
    assert!(s.unlock("wrong").is_err());
    let recovered = s.unlock_with_recovery(&recovery).unwrap();
    s.open_space(&recovered, space.keys.space()).unwrap();
    let db = Db::open_in_memory().unwrap();
    db.add_account("Private bank", AccountKind::Bank, "EUR", 10000, "").unwrap();
    bind(&db, URL, &space).unwrap();
    (s, space, db)
}
fn post(db: &Db, n: i64) -> i64 {
    let line =
        |name, amount| NewLine { ledger_account_id: db.find_ledger_account(name).unwrap().id, amount, currency: None };
    db.post_entry(&NewEntry {
        date: chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
        payee: "test".into(),
        memo: String::new(),
        lines: vec![line("Private bank", -n), line("Health", n)],
    })
    .unwrap()
}
fn sound(db: &Db) {
    assert!(db.trial_balance(None).unwrap().is_zero());
    assert!(db.verify_ledger().unwrap().problems.is_empty());
}
fn exchange(db: &Db, s: &mut Session<Server>, space: &mut Space) -> Result<Value> {
    transfer(db, s, space, URL, None, &std::env::temp_dir())
}
#[test]
fn two_devices_merge_offline_postings_and_deletions() {
    cashcraft_engine::i18n::with_lang(cashcraft_engine::i18n::Lang::En, || {
        let (mut s, mut space, a) = setup();
        exchange(&a, &mut s, &mut space).unwrap();
        let b = checkout(&mut s, &mut space, URL).unwrap();
        let id = post(&a, 350);
        post(&b, 500);
        exchange(&a, &mut s, &mut space).unwrap();
        exchange(&b, &mut s, &mut space).unwrap();
        exchange(&a, &mut s, &mut space).unwrap();
        assert_eq!(books::read(&a).unwrap(), books::read(&b).unwrap());
        assert_eq!(a.verify_ledger().unwrap().entries, 3);
        b.delete_entry(id).unwrap();
        exchange(&b, &mut s, &mut space).unwrap();
        exchange(&a, &mut s, &mut space).unwrap();
        assert_eq!(a.verify_ledger().unwrap().entries, 2);
        let last = exchange(&a, &mut s, &mut space).unwrap();
        assert_eq!(last["sent"], 0);
        assert_eq!(last["received"], 0);
        sound(&a);
        sound(&b);
    });
}
#[test]
fn interrupted_writes_keep_the_old_head_and_resume() {
    let (mut s, mut space, a) = setup();
    s.endpoint().fail = Some(1);
    assert!(exchange(&a, &mut s, &mut space).is_err());
    assert!(checkout(&mut s, &mut space, URL).is_err());
    s.endpoint().fail = None;
    exchange(&a, &mut s, &mut space).unwrap();
    let old = books::read(&a).unwrap();
    a.set_meta("note", "changed").unwrap();
    s.endpoint().fail = Some(1);
    assert!(exchange(&a, &mut s, &mut space).is_err());
    let b = checkout(&mut s, &mut space, URL).unwrap();
    assert_eq!(old, books::read(&b).unwrap());
    s.endpoint().fail = None;
    exchange(&a, &mut s, &mut space).unwrap();
    exchange(&b, &mut s, &mut space).unwrap();
    assert_eq!(b.meta("note").as_deref(), Some("changed"));
    sound(&a);
    sound(&b);
}
#[test]
fn conflicting_edits_require_choice_and_preserve_both_books() {
    let (mut s, mut space, a) = setup();
    exchange(&a, &mut s, &mut space).unwrap();
    let b = checkout(&mut s, &mut space, URL).unwrap();
    a.set_meta("note", "left").unwrap();
    b.set_meta("note", "right").unwrap();
    exchange(&a, &mut s, &mut space).unwrap();
    assert!(exchange(&b, &mut s, &mut space).unwrap_err().to_string().contains("conflicts"));
    assert_eq!(b.meta("note").as_deref(), Some("right"));
    let dir = std::env::temp_dir().join(format!("cashcraft-conflict-{}", space.keys.space()));
    let failure = exchange(&b, &mut s, &mut space).unwrap_err().to_string();
    let code = failure.split_whitespace().last().unwrap();
    b.set_meta("other", "changed").unwrap();
    assert!(transfer(&b, &mut s, &mut space, URL, Some((Choice::Remote, code)), &dir).is_err());
    let failure = exchange(&b, &mut s, &mut space).unwrap_err().to_string();
    let code = failure.split_whitespace().last().unwrap();
    let out = transfer(&b, &mut s, &mut space, URL, Some((Choice::Remote, code)), &dir).unwrap();
    assert_eq!(out["backups"].as_array().unwrap().len(), 2);
    for (p, expected) in out["backups"].as_array().unwrap().iter().zip(["right", "left"]) {
        let path = Path::new(p.as_str().unwrap());
        let copy = Db::open(path).unwrap().0;
        assert_eq!(copy.meta("note").as_deref(), Some(expected));
        sound(&copy);
        drop(copy);
        std::fs::remove_file(path).unwrap();
    }
    std::fs::remove_dir(dir).unwrap();
    assert_eq!(b.meta("note").as_deref(), Some("left"));
    sound(&a);
    sound(&b);
}
#[test]
fn deletion_survives_lost_head_reply_and_another_failed_retry() {
    cashcraft_engine::i18n::with_lang(cashcraft_engine::i18n::Lang::En, || {
        for initial in [true, false] {
            let (mut s, mut space, a) = setup();
            if !initial {
                exchange(&a, &mut s, &mut space).unwrap();
            }
            let id = post(&a, 456);
            s.endpoint().lose_head = Some(space.keys.record_id(b"cashcraft/head").unwrap());
            assert!(exchange(&a, &mut s, &mut space).unwrap_err().to_string().contains("lost reply"));
            let b = checkout(&mut s, &mut space, URL).unwrap();
            assert_eq!(b.verify_ledger().unwrap().entries, 2);
            a.delete_entry(id).unwrap();
            b.set_meta("other", "new").unwrap();
            exchange(&b, &mut s, &mut space).unwrap();
            s.endpoint().fail = Some(0);
            assert!(exchange(&a, &mut s, &mut space).is_err());
            s.endpoint().fail = None;
            exchange(&a, &mut s, &mut space).unwrap();
            exchange(&b, &mut s, &mut space).unwrap();
            assert_eq!(b.verify_ledger().unwrap().entries, 1);
            assert_eq!(a.meta("other").as_deref(), Some("new"));
            sound(&a);
            sound(&b);
        }
    });
}
#[test]
fn valuation_reflects_the_other_devices_contribution() {
    let (mut s, mut space, a) = setup();
    let bank = a.accounts(true).unwrap()[0].id;
    let fund = a.add_account("Fund", AccountKind::Investment, "EUR", 10000, "").unwrap();
    exchange(&a, &mut s, &mut space).unwrap();
    let b = checkout(&mut s, &mut space, URL).unwrap();
    a.add_transfer(bank, fund, chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(), 1000, "cash").unwrap();
    b.record_valuation(fund, chrono::NaiveDate::from_ymd_opt(2026, 2, 1).unwrap(), 12000).unwrap();
    exchange(&a, &mut s, &mut space).unwrap();
    exchange(&b, &mut s, &mut space).unwrap();
    exchange(&a, &mut s, &mut space).unwrap();
    for db in [&a, &b] {
        let p = db.performance(fund).unwrap();
        assert_eq!((p.balance, p.gain), (12000, 1000));
        sound(db);
    }
}
#[test]
fn only_original_issues_and_deleted_categories_sync() {
    use cashcraft_engine::invoices::{Customer, DocDraft, DocLine};
    let (mut s, mut space, a) = setup();
    let customer = a.save_customer(&Customer { name: "Customer".into(), ..Default::default() }).unwrap();
    let cat = a.category_by_path("Consulting", true, true).unwrap();
    let date = chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
    let d = DocDraft {
        customer_id: customer,
        date,
        due_date: None,
        series: String::new(),
        notes: String::new(),
        lines: vec![DocLine {
            description: "Work".into(),
            quantity: 1000,
            unit_price: 2000,
            tax_rate: 2200,
            category_id: Some(cat),
            ..Default::default()
        }],
    };
    let id = a.create_invoice(&d).unwrap();
    exchange(&a, &mut s, &mut space).unwrap();
    let b = checkout(&mut s, &mut space, URL).unwrap();
    assert!(b.issue_document(id).is_err());
    a.issue_document(id).unwrap();
    exchange(&a, &mut s, &mut space).unwrap();
    exchange(&b, &mut s, &mut space).unwrap();
    a.delete_category(cat).unwrap();
    exchange(&a, &mut s, &mut space).unwrap();
    exchange(&b, &mut s, &mut space).unwrap();
    assert!(b.document(id).unwrap().lines[0].line.category_id.is_none());
    let credit = b.credit_note_for(id, date).unwrap();
    assert!(b.issue_document(credit).is_err());
    exchange(&b, &mut s, &mut space).unwrap();
    exchange(&a, &mut s, &mut space).unwrap();
    a.issue_document(credit).unwrap();
    exchange(&a, &mut s, &mut space).unwrap();
    exchange(&b, &mut s, &mut space).unwrap();
    b.check_repository_credit().unwrap();
    sound(&a);
    sound(&b);
}

#[test]
fn independently_valid_books_cannot_merge_past_the_balance_limit() {
    cashcraft_engine::i18n::with_lang(cashcraft_engine::i18n::Lang::En, || {
        let (mut s, mut space, a) = setup();
        let amount = cashcraft_engine::money::MAX_AMOUNT;
        for _ in 0..9 {
            post(&a, amount);
        }
        exchange(&a, &mut s, &mut space).unwrap();
        let b = checkout(&mut s, &mut space, URL).unwrap();
        post(&a, amount * 3 / 4);
        post(&b, amount * 3 / 4);
        exchange(&a, &mut s, &mut space).unwrap();
        let before = books::read(&b).unwrap();
        assert!(exchange(&b, &mut s, &mut space).unwrap_err().to_string().contains("too large"));
        assert_eq!(books::read(&b).unwrap(), before);
        sound(&a);
        sound(&b);
    });
}
#[test]
fn conflicts_select_whole_drafts_and_one_conversion_per_quote() {
    use cashcraft_engine::invoices::{Customer, DocDraft, DocLine};
    let (mut s, mut space, a) = setup();
    let customer = a.save_customer(&Customer { name: "Test".into(), ..Default::default() }).unwrap();
    let cat = a.category_by_path("Service", true, true).unwrap();
    let date = chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
    let draft = |amount| DocDraft {
        customer_id: customer,
        date,
        due_date: None,
        series: String::new(),
        notes: String::new(),
        lines: vec![DocLine {
            description: "Service".into(),
            quantity: 1000,
            unit_price: amount,
            tax_rate: 0,
            category_id: Some(cat),
            ..Default::default()
        }],
    };
    let id = a.create_invoice(&draft(1000)).unwrap();
    let quote = a.create_quote(&draft(3000)).unwrap();
    exchange(&a, &mut s, &mut space).unwrap();
    let b = checkout(&mut s, &mut space, URL).unwrap();
    let base = books::read(&a).unwrap();
    a.update_document(id, &draft(1200)).unwrap();
    b.update_document(id, &draft(1400)).unwrap();
    let first = a.invoice_from_quote(quote, date, false).unwrap();
    let second = b.invoice_from_quote(quote, date, false).unwrap();
    let (merged, conflicts) =
        books::merge(&base, &books::read(&a).unwrap(), &books::read(&b).unwrap(), Some(Choice::Local)).unwrap();
    assert_eq!(conflicts.len(), 2);
    let restored = verify(&merged).unwrap();
    assert_eq!(restored.document(id).unwrap().totals.total, 1200);
    assert_eq!(restored.document(quote).unwrap().made_invoice_id, Some(first));
    assert!(restored.document(second).is_err());
    sound(&restored);
    sound(&a);
    sound(&b);
}
#[test]
fn simultaneous_valuations_are_a_single_conflict() {
    let (mut s, mut space, a) = setup();
    let fund = a.add_account("Fund", AccountKind::Investment, "EUR", 10000, "").unwrap();
    exchange(&a, &mut s, &mut space).unwrap();
    let b = checkout(&mut s, &mut space, URL).unwrap();
    let base = books::read(&a).unwrap();
    let day = chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
    a.record_valuation(fund, day, 12000).unwrap();
    b.record_valuation(fund, day, 13000).unwrap();
    let (merged, conflicts) =
        books::merge(&base, &books::read(&a).unwrap(), &books::read(&b).unwrap(), Some(Choice::Remote)).unwrap();
    assert_eq!(conflicts.len(), 1);
    let restored = verify(&merged).unwrap();
    assert_eq!(restored.valuations(fund).unwrap().len(), 1);
    assert_eq!(restored.performance(fund).unwrap().balance, 13000);
    sound(&restored);
    sound(&a);
    sound(&b);
}
