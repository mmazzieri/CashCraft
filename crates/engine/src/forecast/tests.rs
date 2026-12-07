use super::*;
use crate::db::{AccountKind, NewScheduled, NewTx};
use crate::i18n::{Lang, with_lang};
use crate::ledger::tests::assert_sound;
use crate::money::parse_date;

fn day(s: &str) -> NaiveDate {
    parse_date(s).unwrap()
}

fn tx(db: &Db, account_id: i64, date: &str, amount: Cents, payee: &str) {
    db.add_transaction(&NewTx { account_id, date: day(date), amount, payee: payee.into(), ..Default::default() })
        .unwrap()
        .unwrap();
}

fn every_month(db: &Db, account_id: i64, to: Option<i64>, amount: Cents, payee: &str, next: &str) -> i64 {
    db.add_scheduled(&NewScheduled {
        account_id,
        to_account_id: to,
        amount,
        payee: payee.into(),
        memo: String::new(),
        category_id: None,
        next_date: day(next),
        every: 1,
        unit: "month".into(),
        until: None,
        by_times: false,
    })
    .unwrap()
}

#[test]
fn a_monthly_payment_shows_the_first_day_below_zero_and_what_is_needed() {
    let db = Db::open_in_memory().unwrap();
    let bank = db.add_account("Bank", AccountKind::Bank, "EUR", 100_000, "").unwrap();
    every_month(&db, bank, None, -40_000, "Rent", "2026-01-31");
    let f = db.forecast(bank, day("2026-01-15"), 90).unwrap();
    // 31 Jan, end of February, 31 March: three rents.
    let rents: Vec<NaiveDate> = f.items.iter().map(|i| i.date).collect();
    assert_eq!(rents.len(), 3);
    assert!(rents.windows(2).all(|w| w[0] < w[1]));
    assert_eq!(f.minimum, Some(0));
    let s = f.shortfall.clone().unwrap();
    assert_eq!(s.date, rents[2]);
    assert_eq!(s.balance, f.lowest);
    assert_eq!(f.lowest + s.needed, 0);
    assert_eq!(s.needed_to_end, s.needed);
    assert!(f.message().contains("below zero"));
    assert!(!f.message().contains("in all"));
    assert_sound(&db, "forecast");
}

/// The amount of the warning is what its date asks for; the rents after it are said apart (#80).
#[test]
fn the_warning_asks_for_what_its_date_needs_and_tells_the_rest_apart() {
    let db = Db::open_in_memory().unwrap();
    let bank = db.add_account("Bank", AccountKind::Bank, "EUR", 10_000, "").unwrap();
    every_month(&db, bank, None, -40_000, "Rent", "2026-01-31");
    let f = db.forecast(bank, day("2026-01-15"), 90).unwrap();
    let s = f.shortfall.clone().unwrap();
    // Below zero with the first rent: what that day needs is what puts its balance back at zero.
    assert_eq!(s.date, day("2026-01-31"));
    assert_eq!(s.balance + s.needed, 0);
    // The two rents after it make the whole horizon need more, and the message says so on its own.
    assert!(s.needed_to_end > s.needed);
    assert_eq!(f.lowest + s.needed_to_end, 0);
    let message = with_lang(Lang::En, || f.message());
    assert!(message.contains(&fmt_eur(s.needed)), "{message}");
    assert!(message.contains(&fmt_eur(s.needed_to_end)), "{message}");
    assert!(message.find(&fmt_eur(s.needed)) < message.find(&fmt_eur(s.needed_to_end)), "{message}");
    assert_sound(&db, "first shortfall");
}

#[test]
fn a_transfer_counts_on_both_accounts() {
    let db = Db::open_in_memory().unwrap();
    let bank = db.add_account("Bank", AccountKind::Bank, "EUR", 10_000, "").unwrap();
    let savings = db.add_account("Savings", AccountKind::Savings, "EUR", 0, "").unwrap();
    every_month(&db, bank, Some(savings), 3_000, "To savings", "2026-02-01");
    let today = day("2026-01-20");
    let out = db.forecast(bank, today, 20).unwrap();
    let into = db.forecast(savings, today, 20).unwrap();
    assert!(out.end_balance < out.balance);
    assert!(into.end_balance > into.balance);
    assert_eq!(out.balance - out.end_balance, into.end_balance - into.balance);
    assert_sound(&db, "transfer");
}

#[test]
fn an_overdue_occurrence_counts_today() {
    let db = Db::open_in_memory().unwrap();
    let bank = db.add_account("Bank", AccountKind::Bank, "EUR", 1_000, "").unwrap();
    every_month(&db, bank, None, -5_000, "Insurance", "2026-01-05");
    let today = day("2026-01-20");
    let f = db.forecast(bank, today, 5).unwrap();
    let first = f.items.first().unwrap();
    assert_eq!(first.overdue, 1);
    assert_eq!(first.date, today);
    assert_eq!(f.shortfall.unwrap().date, today);
    assert_sound(&db, "overdue");
}

#[test]
fn a_long_overdue_daily_schedule_is_counted_whole() {
    let db = Db::open_in_memory().unwrap();
    let bank = db.add_account("Bank", AccountKind::Bank, "EUR", 1_000_000, "").unwrap();
    db.add_scheduled(&NewScheduled {
        account_id: bank,
        to_account_id: None,
        amount: -100,
        payee: "Daily".into(),
        memo: String::new(),
        category_id: None,
        next_date: day("2023-01-01"),
        every: 1,
        unit: "day".into(),
        until: None,
        by_times: false,
    })
    .unwrap();
    let today = day("2026-01-01");
    let f = db.forecast(bank, today, 10).unwrap();
    let late = f.items.iter().find(|i| i.overdue > 0).unwrap();
    // Every day of the three years behind, not a part of them; then today and each of the ten ahead.
    assert!(late.overdue > 1000);
    assert_eq!(late.amount, -100 * i64::from(late.overdue));
    assert_eq!(f.items.iter().filter(|i| i.overdue == 0).count(), 11);
    assert_sound(&db, "daily");
}

#[test]
fn a_minimum_is_crossed_or_not() {
    let db = Db::open_in_memory().unwrap();
    let bank = db.add_account("Bank", AccountKind::Bank, "EUR", 50_000, "").unwrap();
    every_month(&db, bank, None, -10_000, "Loan", "2026-02-10");
    let today = day("2026-01-20");
    assert!(db.forecast(bank, today, 30).unwrap().shortfall.is_none());
    db.set_minimum_balance(bank, Some(45_000)).unwrap();
    let f = db.forecast(bank, today, 30).unwrap();
    let s = f.shortfall.clone().unwrap();
    assert_eq!(s.date, day("2026-02-10"));
    assert_eq!(f.lowest + s.needed, 45_000);
    assert!(f.message().contains("minimum"));
    db.set_minimum_balance(bank, None).unwrap();
    assert_eq!(db.minimum_balance(bank), None);
    assert!(db.set_minimum_balance(bank + 99, Some(1)).is_err());
    assert_sound(&db, "minimum");
}

#[test]
fn a_booked_transaction_with_a_later_date_is_projected_on_its_day() {
    let db = Db::open_in_memory().unwrap();
    let bank = db.add_account("Bank", AccountKind::Bank, "EUR", 0, "").unwrap();
    tx(&db, bank, "2026-01-02", 20_000, "Salary");
    tx(&db, bank, "2026-01-25", -30_000, "Car");
    let today = day("2026-01-10");
    let f = db.forecast(bank, today, 30).unwrap();
    // Today's balance leaves out the later transaction, which comes on its day.
    assert!(f.balance > f.end_balance);
    assert_eq!(f.items.len(), 1);
    assert_eq!(f.shortfall.unwrap().date, day("2026-01-25"));
    assert_sound(&db, "later");
}

#[test]
fn a_card_has_no_minimum_unless_one_is_set() {
    let db = Db::open_in_memory().unwrap();
    let card = db.add_account("Card", AccountKind::CreditCard, "EUR", -10_000, "").unwrap();
    every_month(&db, card, None, -5_000, "Shop", "2026-02-01");
    let today = day("2026-01-20");
    let f = db.forecast(card, today, 30).unwrap();
    assert_eq!(f.minimum, None);
    assert!(f.shortfall.is_none());
    assert!(f.message().contains("lowest"));
    db.set_minimum_balance(card, Some(-12_000)).unwrap();
    assert!(db.forecast(card, today, 30).unwrap().shortfall.is_some());
    assert_sound(&db, "card");
}

#[test]
fn hostile_days_are_refused() {
    let db = Db::open_in_memory().unwrap();
    let bank = db.add_account("Bank", AccountKind::Bank, "EUR", 0, "").unwrap();
    for d in [0, -1, MAX_DAYS + 1, i64::MAX, i64::MIN] {
        assert!(db.forecast(bank, day("2026-01-01"), d).is_err(), "{d}");
    }
    assert!(db.forecast(bank, NaiveDate::MAX, 1).is_err());
    assert!(db.forecast(bank + 99, day("2026-01-01"), 1).is_err());
}

#[test]
fn the_daily_balances_follow_the_items() {
    let db = Db::open_in_memory().unwrap();
    let bank = db.add_account("Bank", AccountKind::Bank, "EUR", 1_000, "").unwrap();
    every_month(&db, bank, None, -100, "Fee", "2026-01-03");
    let f = db.forecast(bank, day("2026-01-01"), 10).unwrap();
    let daily = f.daily();
    assert_eq!(daily.len(), 11);
    assert_eq!(daily.first().unwrap().1, f.balance);
    assert_eq!(daily.last().unwrap().1, f.end_balance);
    assert!(daily.iter().any(|&(_, b)| b == f.lowest));
    assert_sound(&db, "daily balances");
}

#[test]
fn deleting_an_account_forgets_its_minimum() {
    let db = Db::open_in_memory().unwrap();
    let bank = db.add_account("Bank", AccountKind::Bank, "EUR", 0, "").unwrap();
    db.set_minimum_balance(bank, Some(500)).unwrap();
    db.delete_account(bank).unwrap();
    assert_eq!(db.meta(&format!("minimum_balance:{bank}")), None);
    assert_sound(&db, "deleted");
}

#[test]
fn every_account_in_use_has_a_forecast() {
    let db = Db::open_in_memory().unwrap();
    db.add_account("A", AccountKind::Bank, "EUR", 0, "").unwrap();
    db.add_account("B", AccountKind::Cash, "EUR", 0, "").unwrap();
    assert_eq!(db.forecasts(day("2026-01-01"), 30).unwrap().len(), 2);
}

#[test]
fn clearing_the_accounts_forgets_their_minimums() {
    let db = Db::open_in_memory().unwrap();
    let bank = db.add_account("Bank", AccountKind::Bank, "EUR", 0, "").unwrap();
    db.set_minimum_balance(bank, Some(500)).unwrap();
    db.set_meta("demo", "1").unwrap();
    db.clear_accounts().unwrap();
    // A new account, which may get the same id, starts with none.
    let again = db.add_account("Again", AccountKind::Bank, "EUR", 0, "").unwrap();
    assert_eq!(db.minimum_balance(again), None);
    assert_eq!(db.meta(&format!("minimum_balance:{bank}")), None);
    assert_sound(&db, "cleared");
}

#[test]
fn the_projection_stops_at_the_last_date_of_a_repetition() {
    let db = Db::open_in_memory().unwrap();
    let bank = db.add_account("Bank", AccountKind::Bank, "EUR", 100_000, "").unwrap();
    db.add_scheduled(&NewScheduled {
        account_id: bank,
        to_account_id: None,
        amount: -10_000,
        payee: "Loan".into(),
        memo: String::new(),
        category_id: None,
        next_date: day("2026-01-01"),
        every: 1,
        unit: "month".into(),
        until: Some(day("2026-02-15")),
        by_times: false,
    })
    .unwrap();
    // Due on 1 January, past, and on 1 February; never on 1 March.
    let f = db.forecast(bank, day("2026-01-15"), 90).unwrap();
    let total: Cents = f.items.iter().map(|i| i.amount).sum();
    assert_eq!(total, -20_000);
}
