use super::*;
use crate::db::{NewScheduled, NewTx};
use crate::forecast::Forecast;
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

/// A bank with money and a card paid from it, closing at the end of the month and debited on the 15th.
fn bank_and_card(db: &Db) -> (i64, i64) {
    let bank = db.add_account("Bank", AccountKind::Bank, "EUR", 500_000, "").unwrap();
    let card = db.add_account("Card", AccountKind::CreditCard, "EUR", 0, "").unwrap();
    let p = CardPayment { account_id: bank, closing_day: END_OF_MONTH, debit_day: DEFAULT_DEBIT_DAY };
    db.set_card_payment(card, Some(p)).unwrap();
    (bank, card)
}

fn debits(f: &Forecast) -> Vec<(NaiveDate, Cents)> {
    f.items.iter().filter(|i| i.card_id.is_some()).map(|i| (i.date, i.amount)).collect()
}

#[test]
fn what_the_card_owes_is_debited_on_the_paying_account_and_paid_on_the_card() {
    let db = Db::open_in_memory().unwrap();
    let (bank, card) = bank_and_card(&db);
    tx(&db, card, "2026-11-20", -30_000, "Shop");
    tx(&db, card, "2026-12-05", -7_000, "Fuel");
    let today = day("2026-12-07");
    let on_bank = debits(&db.forecast(bank, today, 60).unwrap());
    // November's purchase on the debit after the end of November, December's on the one after the end of December.
    assert_eq!(on_bank.len(), 2, "{on_bank:?}");
    assert!(on_bank[0].0 > today && on_bank[0].0 < day("2026-12-31"));
    assert!(on_bank[1].0 > day("2026-12-31"));
    assert_eq!(on_bank[0].1, -30_000);
    assert_eq!(on_bank[1].1, -7_000);
    // The card gets the same money on the same days, and owes nothing after them.
    let f = db.forecast(card, today, 60).unwrap();
    let on_card = debits(&f);
    assert_eq!(on_card, on_bank.iter().map(|(d, a)| (*d, -a)).collect::<Vec<_>>());
    assert_eq!(f.end_balance, 0);
    assert_sound(&db, "card debits");
}

#[test]
fn a_payment_in_the_books_ends_the_debit() {
    let db = Db::open_in_memory().unwrap();
    let (bank, card) = bank_and_card(&db);
    tx(&db, card, "2026-11-20", -30_000, "Shop");
    let before = debits(&db.forecast(bank, day("2026-12-07"), 30).unwrap());
    assert_eq!(before.len(), 1);
    db.add_transfer(bank, card, before[0].0, 30_000, "").unwrap();
    // On the day of the debit and after it, the payment is in the books: nothing more goes out.
    for today in [before[0].0, before[0].0.succ_opt().unwrap()] {
        assert!(debits(&db.forecast(bank, today, 30).unwrap()).is_empty(), "{today}");
    }
}

#[test]
fn an_unpaid_statement_is_debited_for_its_own_amount_and_a_later_purchase_waits_for_the_next() {
    let db = Db::open_in_memory().unwrap();
    let (bank, card) = bank_and_card(&db);
    tx(&db, card, "2026-10-10", -100_000, "Shop");
    db.record_card_statement(card, day("2026-10-31"), day("2026-11-16"), 100_000, "s1").unwrap();
    tx(&db, card, "2026-11-03", -20_000, "Fuel");
    let today = day("2026-11-05");
    let on_bank = debits(&db.forecast(bank, today, 60).unwrap());
    assert_eq!(on_bank, vec![(day("2026-11-16"), -100_000), (day("2026-12-15"), -20_000)]);
    // Once the bank's line of the debit is imported, the statement is no longer due.
    tx(&db, bank, "2026-11-16", -100_000, "Nexi");
    let after = debits(&db.forecast(bank, day("2026-11-17"), 60).unwrap());
    assert_eq!(after, vec![(day("2026-12-15"), -20_000)]);
}

#[test]
fn a_purchase_scheduled_on_the_card_and_a_transfer_scheduled_to_it_count_once() {
    let db = Db::open_in_memory().unwrap();
    let (bank, card) = bank_and_card(&db);
    let monthly = |account_id, to_account_id, amount, payee: &str, next| {
        db.add_scheduled(&NewScheduled {
            account_id,
            to_account_id,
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
    };
    monthly(card, None, -1_999, "Streaming", "2026-12-03");
    let today = day("2026-12-01");
    let f = db.forecast(bank, today, 50).unwrap();
    // December's subscription is debited in January.
    assert_eq!(debits(&f), vec![(day("2027-01-15"), -1_999)]);
    // A transfer the user scheduled to pay the card by hand is taken off the debit: the bank pays it once.
    monthly(bank, Some(card), 1_000, "Card", "2027-01-10");
    let g = db.forecast(bank, today, 50).unwrap();
    assert_eq!(g.end_balance, f.end_balance);
    assert_eq!(debits(&g), vec![(day("2027-01-15"), -999)]);
}

#[test]
fn a_card_without_a_paying_account_changes_no_other_forecast() {
    let db = Db::open_in_memory().unwrap();
    let (bank, card) = bank_and_card(&db);
    tx(&db, card, "2026-11-20", -30_000, "Shop");
    db.set_card_payment(card, None).unwrap();
    assert_eq!(db.card_payment(card), None);
    let today = day("2026-12-07");
    assert!(debits(&db.forecast(bank, today, 60).unwrap()).is_empty());
    assert!(debits(&db.forecast(card, today, 60).unwrap()).is_empty());
}

#[test]
fn only_a_card_is_paid_and_only_from_an_account_with_money_in_its_currency() {
    let db = Db::open_in_memory().unwrap();
    let (bank, card) = bank_and_card(&db);
    let usd = db.add_account("Dollars", AccountKind::Bank, "USD", 0, "").unwrap();
    let other = db.add_account("Other card", AccountKind::CreditCard, "EUR", 0, "").unwrap();
    let p = |account_id, closing_day, debit_day| Some(CardPayment { account_id, closing_day, debit_day });
    assert!(db.set_card_payment(bank, p(card, 0, 15)).is_err());
    assert!(db.set_card_payment(card, p(usd, 0, 15)).is_err());
    assert!(db.set_card_payment(card, p(other, 0, 15)).is_err());
    assert!(db.set_card_payment(card, p(card, 0, 15)).is_err());
    assert!(db.set_card_payment(card, p(bank, 32, 15)).is_err());
    assert!(db.set_card_payment(card, p(bank, 0, 0)).is_err());
    assert!(db.set_card_payment(card, p(bank + 99, 0, 15)).is_err());
    // What was set before a refused change stays.
    assert_eq!(db.card_payment(card).map(|p| p.account_id), Some(bank));
}

#[test]
fn deleting_either_account_forgets_how_the_card_is_paid() {
    let db = Db::open_in_memory().unwrap();
    let (bank, card) = bank_and_card(&db);
    db.delete_account(bank).unwrap();
    assert_eq!(db.card_payment(card), None);
    let db = Db::open_in_memory().unwrap();
    let (bank, card) = bank_and_card(&db);
    db.delete_account(card).unwrap();
    assert_eq!(db.meta(&format!("card_payment:{card}")), None);
    assert!(db.forecast(bank, day("2026-12-07"), 30).is_ok());
}

#[test]
fn the_debit_comes_after_the_closing_and_never_on_a_weekend() {
    for closing_day in [END_OF_MONTH, 1, 15, 28, 31] {
        for debit_day in [1, 5, 15, 28, 31] {
            let p = CardPayment { account_id: 1, closing_day, debit_day };
            let mut d = day("2026-01-10");
            while d < day("2028-01-01") {
                let c = p.closing_in(d).unwrap();
                assert_eq!((c.year(), c.month()), (d.year(), d.month()));
                let debit = p.debit_after(c).unwrap();
                assert!(debit > c && (debit - c).num_days() <= 34, "{c} {debit} {closing_day} {debit_day}");
                assert!(!matches!(debit.weekday(), Weekday::Sat | Weekday::Sun));
                d = d.checked_add_months(Months::new(1)).unwrap();
            }
        }
    }
}
