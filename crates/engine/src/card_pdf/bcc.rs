//! The monthly statement of the cards of the cooperative banks (CartaBCC): one list of movements with the
//! day of the purchase and of its registration, the balance before and after, and what the bank account
//! is debited. What is read is checked against the totals of its summary.

use super::{Check, CheckKind, ROW_REACH, Row, Statement, amounts, compact, day, figure, find_label, has, line_text};
use crate::db::Cents;
use crate::money::checked_total;
use crate::pdf::{Failure, Line, Page, Word};
use chrono::NaiveDate;

/// Where a list of movements ends: its last balance, or the foot of its page.
const ENDS: [&str; 2] = ["SALDOATTUALEAVSDEBITO", "IMPOSTADIBOLLOASSOLTA"];
/// How far below the line of the automatic debit its value date is, in points.
const BOX: f64 = 25.0;
/// How the payment of the statement before is written in the list.
const PAYMENT: &str = "ADDEBITOINCC";

/// Whether the pages are such a statement.
pub(super) fn is_one(pages: &[Page]) -> bool {
    let lines = || pages.iter().flatten();
    lines().any(heading) && lines().any(|l| has(l, "SALDOATTUALEAVSDEBITO"))
}

/// The headings of the list: where the description and the amount start.
fn heading(line: &Line) -> bool {
    has(line, "DATAACQUISTO") && has(line, "DESCRIZIONE") && has(line, "IMPORTO")
}

fn x_of(line: &Line, label: &str) -> Option<f64> {
    find_label(&line.words, label).and_then(|(i, _)| line.words.get(i)).map(|w| w.x0)
}

/// Text printed twice, a hair apart, comes out with each character twice: "2288//1100".
fn single(text: &str) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    let pairs = chars.chunks(2);
    pairs.clone().all(|p| matches!(p, [a, b] if a == b)).then(|| pairs.filter_map(|p| p.first()).collect())
}

/// A date written alone, maybe twice over.
fn date_of(words: &[&Word]) -> Option<NaiveDate> {
    let text: String = words.iter().map(|w| w.text.as_str()).collect();
    day(&text).or_else(|| single(&text).and_then(|t| day(&t)))
}

/// The date of the statement: alone, at the left, above the list of the first page.
fn closing(page: &Page) -> Option<NaiveDate> {
    let top = page.iter().find(|l| heading(l)).map_or(f64::INFINITY, |l| l.y);
    page.iter().filter(|l| l.y < top).find_map(|l| {
        let left: Vec<&Word> = l.words.iter().filter(|w| w.x0 < 120.0).collect();
        date_of(&left)
    })
}

/// "Valuta: 15/12/2026".
fn value_date(line: &Line) -> Option<NaiveDate> {
    let (_, next) = find_label(&line.words, "VALUTA")?;
    line.words.get(next..)?.iter().find_map(|w| day(&w.text))
}

/// The day the bank is debited: the value date of the debit, else the day the payment is due.
fn debit_date(pages: &[Page]) -> Option<NaiveDate> {
    // Only in the box of the automatic debit, just below its line: other text may say "valuta" too.
    let value = pages.iter().find_map(|page| {
        let top = page.iter().find(|l| has(l, "ALLADDEBITOAUTOMATICO"))?.y;
        page.iter().filter(|l| l.y > top - 2.0 && l.y < top + BOX).find_map(value_date)
    });
    value.or_else(|| {
        let page = pages.first()?;
        let label = page.iter().find(|l| has(l, "ENTROIL"))?;
        let x = label.words.first()?.x0;
        page.iter()
            .filter(|l| l.y > label.y && l.y < label.y + 20.0)
            .flat_map(|l| &l.words)
            .find(|w| (w.x0 - x).abs() < 10.0)
            .and_then(|w| day(&w.text))
    })
}

/// The figure printed under a label of the first page.
fn under(page: &Page, label: &str) -> Option<Cents> {
    let (y, x) = page.iter().find_map(|l| Some((l.y, x_of(l, label)?)))?;
    page.iter().filter(|l| l.y > y && l.y < y + 15.0).find_map(|l| {
        let near: Vec<Word> = l.words.iter().filter(|w| (w.x0 - x).abs() < 10.0).cloned().collect();
        amounts(&near).first().map(|a| a.1)
    })
}

/// "15,25 USD": the amount in the currency of a purchase.
fn is_foreign(text: &str) -> bool {
    let mut words = text.split_whitespace();
    let (Some(amount), Some(currency), None) = (words.next(), words.next(), words.next()) else { return false };
    super::amount(amount).is_some() && currency.len() == 3 && currency.chars().all(|c| c.is_ascii_uppercase())
}

/// The card of a line "Carta N. 5282 **** **** 5962": its last digits.
fn card(line: &Line, description: f64) -> Option<Option<String>> {
    let first = line.words.first().filter(|w| w.x0 < description - 6.0)?;
    if compact(&first.text) != "CARTA" {
        return None;
    }
    let text: String = line.words.iter().skip(1).map(|w| compact(&w.text)).collect();
    let digits = text.chars().rev().take_while(char::is_ascii_digit).count();
    let last = text.get(text.len() - digits..).filter(|_| digits >= 4);
    Some(last.and_then(|d| d.get(d.len() - 4..)).map(str::to_string))
}

#[derive(Default)]
struct Read {
    rows: Vec<Row>,
    /// The payments of the statement before, as written: negative.
    paid: Vec<Cents>,
    previous: Option<Cents>,
    cards: Vec<String>,
    unread_card: bool,
    unread: usize,
}

/// The movements of a page, below the headings of its list.
fn page_rows(page: &Page, read: &mut Read) {
    let Some(top) = page.iter().find(|l| heading(l)) else { return };
    let (Some(registered), Some(description), Some(amount)) =
        (x_of(top, "DATAREGISTR"), x_of(top, "DESCRIZIONE"), x_of(top, "IMPORTO"))
    else {
        return;
    };
    let lines: Vec<&Line> =
        page.iter().filter(|l| l.y > top.y + 2.0).take_while(|l| !ENDS.iter().any(|e| has(l, e))).collect();
    let euro = |l: &Line| amounts(&l.words).into_iter().rfind(|(w, _)| w.x1 > amount).map(|(w, v)| (w.x0, v));
    // The day of the purchase, in its own column: a row whose first date is that of its registration is not read.
    let date = |l: &Line| {
        l.words.first().filter(|w| w.x0 < description - 6.0).map(|w| day(&w.text).filter(|_| w.x0 < registered))
    };
    let mut anchors: Vec<(usize, NaiveDate, f64, Cents)> = Vec::new();
    let mut loose = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        if has(l, "SALDOPRECEDENTEAVSDEBITO") {
            read.previous = euro(l).map(|e| e.1);
            continue;
        }
        if let Some(c) = card(l, description) {
            match c {
                Some(c) if read.cards.contains(&c) => {}
                Some(c) => read.cards.push(c),
                None => read.unread_card = true,
            }
            continue;
        }
        match (date(l), euro(l)) {
            (Some(Some(d)), Some((x, v))) => anchors.push((i, d, x, v)),
            (Some(_), _) if l.words.first().is_some_and(|w| super::looks_like_day(&w.text)) => read.unread += 1,
            _ => loose.push(i),
        }
    }
    let y = |i: usize| lines.get(i).map_or(0.0, |l| l.y);
    let mut own: Vec<Vec<usize>> = anchors.iter().map(|a| vec![a.0]).collect();
    for i in loose {
        let nearest = anchors
            .iter()
            .enumerate()
            .map(|(n, a)| (n, (y(a.0) - y(i)).abs()))
            .filter(|(_, d)| *d <= ROW_REACH)
            .min_by(|a, b| a.1.total_cmp(&b.1));
        match nearest.and_then(|(n, _)| own.get_mut(n)) {
            Some(o) => o.push(i),
            // A heading of the list, or a line with nothing that counts.
            None => read.unread += usize::from(lines.get(i).is_some_and(|l| euro(l).is_some())),
        }
    }
    for ((anchor, date, amount_x, value), mut mine) in anchors.into_iter().zip(own) {
        mine.sort_unstable();
        let (mut words, mut note) = (Vec::new(), Vec::new());
        for i in mine {
            let Some(l) = lines.get(i) else { continue };
            if i != anchor && euro(l).is_some() {
                // An amount without a date is not part of a description.
                read.unread += 1;
                continue;
            }
            let end = if i == anchor { amount_x } else { amount };
            let part: Vec<Word> =
                l.words.iter().filter(|w| w.x0 >= description - 6.0 && w.x0 < end - 5.0).cloned().collect();
            let text = line_text(&part);
            if is_foreign(&text) {
                note.push(text);
            } else if !text.is_empty() {
                words.push(text);
            }
        }
        let description = words.join(" ");
        if compact(&description) == PAYMENT {
            read.paid.push(value);
        } else {
            read.rows.push(Row { date, amount: value, description, note: note.join(" — ") });
        }
    }
}

pub(super) fn parse(pages: &[Page]) -> Result<Statement, Failure> {
    let sum = |v: &mut dyn Iterator<Item = Cents>| checked_total(v).ok_or(Failure::Unknown);
    let mut read = Read::default();
    for page in pages {
        page_rows(page, &mut read);
    }
    let all: Vec<&Line> = pages.iter().flatten().collect();
    let mut s = Statement {
        closing: pages.first().and_then(closing),
        debit_date: debit_date(pages),
        debit: figure(&all, "SALDOATTUALEAVSDEBITO"),
        cards: read.cards,
        unread_card: read.unread_card,
        unread: read.unread,
        ..Statement::default()
    };
    let spent = sum(&mut read.rows.iter().map(|r| r.amount).filter(|a| *a > 0))?;
    s.checks.push(Check { kind: CheckKind::Purchases, expected: figure(&all, "TRANSAZIONIADEBITO"), found: spent });
    let rows = sum(&mut read.rows.iter().map(|r| r.amount))?;
    let paid = sum(&mut read.paid.iter().copied())?;
    let found = sum(&mut [read.previous.unwrap_or(0), rows, paid].into_iter())?;
    s.checks.push(Check { kind: CheckKind::Debit, expected: s.debit, found });
    if let (Some(said), Some(debit)) = (pages.first().and_then(|p| under(p, "SALDOATTUALE")), s.debit) {
        s.checks.push(Check { kind: CheckKind::FirstPage, expected: Some(debit), found: said });
    }
    super::finish(s, read.rows)
}

#[cfg(test)]
mod tests;
