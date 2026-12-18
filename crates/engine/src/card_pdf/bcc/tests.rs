use super::*;
use crate::money::parse_date;
use crate::pdf::tests::{Font, document, read_pages};
use crate::testing::{Item, Seeded};

/// A statement laid out as the real one, with invented contents: the date of the statement printed
/// twice over, a purchase in another currency whose description is above its amount, a refund.
pub fn statement() -> Vec<Item> {
    let mut v: Vec<Item> = Vec::new();
    let mut add = |page, y, words: &[(f64, &str)]| {
        for (x, text) in words {
            v.push(Item { page, x: *x, y, text: text.to_string() });
        }
    };
    let heading = [
        (39.0, "DATA ACQUISTO"),
        (107.0, "DATA REGISTR."),
        (170.0, "DESCRIZIONE DELLE OPERAZIONI"),
        (491.0, "IMPORTO IN EURO"),
    ];
    let foot = "Imposta di bollo assolta in modo virtuale";
    add(0, 147.0, &[(38.0, "DDaattaa EEssttrraattttoo CCoonnttoo::")]);
    add(0, 158.0, &[(38.0, "2288//1111//22002266")]);
    add(0, 191.0, &[(38.0, "Cognome e nome:"), (174.0, "Saldo attuale:")]);
    add(0, 202.0, &[(38.0, "ROSSI MARIA"), (174.0, "95,91")]);
    add(0, 235.0, &[(174.0, "deve pervenirci entro il:")]);
    add(0, 246.0, &[(174.0, "16/12/2026")]);
    add(0, 329.0, &heading);
    add(0, 342.0, &[(171.0, "SALDO PRECEDENTE A VS. DEBITO"), (528.0, "300,00")]);
    add(0, 355.0, &[(50.0, "29/10/2026"), (115.0, "29/10/2026"), (170.0, "ADDEBITO IN C/C"), (527.0, "-300,00")]);
    add(0, 371.0, &[(38.0, "Carta N. 5282 **** **** 4321")]);
    add(
        0,
        381.0,
        &[(50.0, "30/10/2026"), (115.0, "31/10/2026"), (170.0, "BAR DEL CORSO ESEMPIO ITA"), (543.0, "3,50")],
    );
    add(0, 389.0, &[(170.0, "NEGOZIO ONLINE ESEMPIO USA")]);
    add(0, 392.5, &[(50.0, "02/11/2026"), (115.0, "03/11/2026"), (539.0, "46,10")]);
    add(0, 396.5, &[(170.0, "50,00 USD")]);
    add(
        0,
        406.0,
        &[
            (50.0, "02/11/2026"),
            (115.0, "03/11/2026"),
            (170.0, "COMMISSIONE DI CONVERSIONE VALUTARIA"),
            (543.0, "0,69"),
        ],
    );
    add(
        0,
        417.0,
        &[(50.0, "05/11/2026"), (115.0, "06/11/2026"), (170.0, "RIMBORSO NEGOZIO ESEMPIO"), (532.0, "-20,00")],
    );
    add(
        0,
        428.0,
        &[(50.0, "10/11/2026"), (115.0, "11/11/2026"), (170.0, "DISTRIBUTORE ESEMPIO ITA"), (539.0, "40,00")],
    );
    add(
        0,
        439.0,
        &[(50.0, "10/11/2026"), (115.0, "11/11/2026"), (170.0, "SPESE TRANSAZIONI BENZINA"), (543.0, "0,62")],
    );
    add(0, 780.0, &[(40.0, foot)]);
    add(1, 137.0, &heading);
    add(1, 150.0, &[(50.0, "20/11/2026"), (115.0, "21/11/2026"), (170.0, "LIBRERIA ESEMPIO ITA"), (539.0, "25,00")]);
    add(1, 449.0, &[(38.0, "Commissioni e piani rateali")]);
    add(1, 472.0, &[(171.0, "SALDO ATTUALE A VS. DEBITO"), (532.0, "95,91")]);
    add(1, 501.0, &[(55.0, "Come da vostre istruzioni abbiamo provveduto all'addebito automatico di:")]);
    add(1, 507.0, &[(493.0, "Valuta:"), (522.0, "15/12/2026")]);
    add(1, 548.0, &[(137.0, "RIEPILOGO OPERAZIONI"), (284.0, "Saldo precedente addebitato:"), (391.0, "300,00")]);
    add(1, 558.0, &[(314.0, "Transazioni a debito:"), (391.0, "115,91")]);
    add(1, 579.0, &[(312.0, "Transazioni a credito:"), (391.0, "320,00")]);
    add(1, 599.0, &[(344.0, "Saldo finale:"), (391.0, "95,91")]);
    add(1, 720.0, &[(40.0, foot)]);
    v
}

/// The statement with some text replaced.
fn with(changes: &[(&str, &str)]) -> Vec<Item> {
    let mut v = statement();
    for (from, to) in changes {
        assert!(v.iter().any(|i| i.text.contains(from)), "{from}");
        for i in v.iter_mut() {
            i.text = i.text.replace(from, to);
        }
    }
    v
}

fn read(items: &[Item]) -> Result<Statement, Failure> {
    super::super::parse(&read_pages(&document(Font::Type3, items))?)
}

#[test]
fn a_statement_is_read_with_its_dates_signs_and_totals() {
    let s = read(&statement()).unwrap();
    let d = parse_date;
    assert_eq!((s.closing, s.debit_date, s.debit), (d("2026-11-28"), d("2026-12-15"), Some(9_591)));
    assert_eq!(s.cards, ["4321"]);
    assert!(s.is_sound() && s.unread == 0, "{:?}", s.checks);
    assert_eq!(s.checks.len(), 3);
    let rows: Vec<_> =
        s.rows.iter().map(|r| (r.date.to_string(), r.amount, r.payee.as_str(), r.memo.as_str())).collect();
    // The payment of the statement before is not a movement of the card: the bank account has it.
    assert_eq!(
        rows,
        [
            ("2026-10-30".into(), -350, "BAR DEL CORSO ESEMPIO ITA", ""),
            ("2026-11-02".into(), -4_610, "NEGOZIO ONLINE ESEMPIO USA", "50,00 USD"),
            ("2026-11-02".into(), -69, "COMMISSIONE DI CONVERSIONE VALUTARIA", ""),
            ("2026-11-05".into(), 2_000, "RIMBORSO NEGOZIO ESEMPIO", ""),
            ("2026-11-10".into(), -4_000, "DISTRIBUTORE ESEMPIO ITA", ""),
            ("2026-11-10".into(), -62, "SPESE TRANSAZIONI BENZINA", ""),
            ("2026-11-20".into(), -2_500, "LIBRERIA ESEMPIO ITA", ""),
        ]
    );
}

#[test]
fn the_dates_may_be_printed_once_and_the_debit_have_no_value_date() {
    let s = read(&with(&[("2288//1111//22002266", "28/11/2026"), ("Valuta:", "")])).unwrap();
    assert_eq!((s.closing, s.debit_date), (parse_date("2026-11-28"), parse_date("2026-12-16")));
    assert!(s.is_sound());
}

#[test]
fn what_does_not_add_up_is_not_sound() {
    for change in [("115,91", "115,92"), ("-20,00", "-21,00"), ("25,00", "26,00")] {
        let s = read(&with(&[change])).unwrap();
        assert!(!s.is_sound(), "{change:?}");
    }
    // A movement with its day and no amount.
    let s = read(&with(&[("40,00", "quaranta")])).unwrap();
    assert!(s.unread > 0 && !s.is_sound());
}

#[test]
fn only_the_box_of_the_debit_gives_its_value_date() {
    let s = read(&with(&[("BAR DEL CORSO ESEMPIO ITA", "SERVIZIO VALUTA: 30/10/2026")])).unwrap();
    assert_eq!(s.debit_date, parse_date("2026-12-15"));
    // Without one in the box, the day the payment is due: not a value date written further down.
    let s = read(&with(&[("Valuta:", ""), ("Saldo finale:", "Valuta: 30/10/2026")])).unwrap();
    assert_eq!(s.debit_date, parse_date("2026-12-16"));
}

#[test]
fn a_row_without_the_day_of_its_purchase_is_not_read() {
    let s = read(&with(&[("30/10/2026", "")])).unwrap();
    assert!(s.unread > 0 && !s.is_sound());
}

/// Words lost, repeated or changed into others: an answer, never a panic.
#[test]
fn damaged_text_never_panics() {
    let good = statement();
    let pieces =
        ["-", "99999999999999,99", "Carta N.", "Valuta:", "SALDO ATTUALE A VS. DEBITO", "//", "31/02/2026", "**"];
    let mut r = Seeded(7);
    for _ in 0..60 {
        let mut items = good.clone();
        for _ in 0..=r.next(8) {
            let n = r.next(items.len());
            match r.next(3) {
                0 => {
                    items.remove(n.min(items.len().saturating_sub(1)));
                }
                1 => {
                    let copy = items[n].clone();
                    items.push(Item { y: copy.y + r.next(12) as f64, ..copy });
                }
                _ => items[n].text = pieces[r.next(pieces.len())].to_string(),
            }
        }
        let _ = read(&items);
    }
}
