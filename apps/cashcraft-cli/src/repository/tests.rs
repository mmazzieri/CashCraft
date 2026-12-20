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
}
impl Endpoint for Server {
    fn handle(&mut self, req: Request) -> Response {
        if req.path.ends_with("/commit") {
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
    let mut s = Session::new(Server { inner, fail: None }, &token);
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
    let out = transfer(&b, &mut s, &mut space, URL, Some(Choice::Remote), &dir).unwrap();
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
