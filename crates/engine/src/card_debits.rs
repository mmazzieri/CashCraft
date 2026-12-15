//! The debits of a credit card on the account that pays it (#85). A card can name the account it is paid from, the
//! day its statement closes and the day it is debited after that; the forecast of that account then counts each
//! debit as money going out, and the forecast of the card the same money coming in. Kept beside the tables, like the
//! minimum of an account, so the data file format does not change.

use crate::db::{Account, AccountKind, Cents, Db, TxFilter};
use crate::forecast::Item;
use crate::i18n::tr;
use crate::transfers::near;
use anyhow::{Result, anyhow, bail};
use chrono::{Datelike, Days, Months, NaiveDate, Weekday};
use serde::Serialize;

/// The statement closes on the last day of the month unless another day is set.
pub const END_OF_MONTH: u32 = 0;
/// The day of the debit when none is set.
pub const DEFAULT_DEBIT_DAY: u32 = 15;

/// How a credit card is paid.
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
pub struct CardPayment {
    /// The account the debit is taken from.
    pub account_id: i64,
    /// The day of the month the statement closes, 1 to 31, or [`END_OF_MONTH`]. A day the month does not have is
    /// its last one.
    pub closing_day: u32,
    /// The day of the month of the debit, 1 to 31: the first such day after the closing. A Saturday or a Sunday
    /// moves to the Monday.
    pub debit_day: u32,
}

impl CardPayment {
    /// The closing day of the month of `d`.
    pub fn closing_in(&self, d: NaiveDate) -> Option<NaiveDate> {
        let first = d.with_day(1)?;
        let last = first.checked_add_months(Months::new(1))?.pred_opt()?;
        match self.closing_day {
            END_OF_MONTH => Some(last),
            n => first.with_day(n.min(last.day())),
        }
    }

    /// The debit of the statement that closes on `closing`: the first `debit_day` after it, off the weekend.
    pub fn debit_after(&self, closing: NaiveDate) -> Option<NaiveDate> {
        let mut month = closing.with_day(1)?;
        let mut day = None;
        for _ in 0..2 {
            let last = month.checked_add_months(Months::new(1))?.pred_opt()?;
            let d = month.with_day(self.debit_day.clamp(1, 31).min(last.day()))?;
            if d > closing {
                day = Some(d);
                break;
            }
            month = month.checked_add_months(Months::new(1))?;
        }
        let day = day?;
        match day.weekday() {
            Weekday::Sat => day.checked_add_days(Days::new(2)),
            Weekday::Sun => day.checked_add_days(Days::new(1)),
            _ => Some(day),
        }
    }
}

fn key(card: i64) -> String {
    format!("card_payment:{card}")
}

/// The money moved by the debits on an account, by date: negative on the paying account, positive on the card.
pub(crate) struct Debit {
    pub date: NaiveDate,
    pub amount: Cents,
}

impl Db {
    /// How a card is paid, if the user said so.
    pub fn card_payment(&self, card: i64) -> Option<CardPayment> {
        let v = self.meta(&key(card))?;
        let mut parts = v.split(';').map(|p| p.trim().parse::<i64>().ok());
        let (Some(Some(account_id)), Some(Some(closing)), Some(Some(debit))) =
            (parts.next(), parts.next(), parts.next())
        else {
            return None;
        };
        let closing_day = u32::try_from(closing).ok().filter(|d| *d <= 31)?;
        let debit_day = u32::try_from(debit).ok().filter(|d| (1..=31).contains(d))?;
        Some(CardPayment { account_id, closing_day, debit_day })
    }

    /// Says how a credit card is paid, or with `None` that no account pays it.
    pub fn set_card_payment(&self, card: i64, payment: Option<CardPayment>) -> Result<()> {
        let accounts = self.accounts(true)?;
        let c = accounts.iter().find(|a| a.id == card).ok_or_else(|| anyhow!(tr("the account does not exist")))?;
        let Some(p) = payment else {
            self.conn.execute("DELETE FROM meta WHERE key=?1", [key(card)])?;
            return Ok(());
        };
        if c.kind != AccountKind::CreditCard {
            bail!(tr("only a credit card is paid from another account"));
        }
        let from = accounts
            .iter()
            .find(|a| a.id == p.account_id)
            .ok_or_else(|| anyhow!(tr("the paying account does not exist")))?;
        if from.id == card || matches!(from.kind, AccountKind::CreditCard | AccountKind::Loan) {
            bail!(tr("a card is paid from an account that holds money"));
        }
        if from.currency != c.currency {
            bail!(tr("the card and the account that pays it have different currencies"));
        }
        if p.closing_day > 31 {
            bail!(tr("the closing day goes from 1 to 31, or the end of the month"));
        }
        if !(1..=31).contains(&p.debit_day) {
            bail!(tr("the debit day goes from 1 to 31"));
        }
        self.set_meta(&key(card), &format!("{};{};{}", p.account_id, p.closing_day, p.debit_day))
    }

    /// The cards paid from an account, with how.
    pub(crate) fn cards_paid_from(&self, accounts: &[Account], account: i64) -> Vec<(Account, CardPayment)> {
        accounts
            .iter()
            .filter(|c| c.kind == AccountKind::CreditCard)
            .filter_map(|c| self.card_payment(c.id).filter(|p| p.account_id == account).map(|p| (c.clone(), p)))
            .collect()
    }

    /// The debits of a card from `today` to `until`, each a positive amount, from its balance at the end of today
    /// (`opening`) and what is ahead on it (`ahead`: what is in the books with a later date and what is scheduled).
    ///
    /// The last imported statement, when it is not paid, is debited for its own amount on its own date (one that is
    /// past counts today, unless a transaction that may be its payment is in the books). What the card owes beyond
    /// it goes, by the statement it falls in, to the debit of that statement; whatever came in between a closing
    /// and its debit (a payment made by hand, a scheduled transfer) is taken off that debit.
    pub(crate) fn card_debits(
        &self,
        card: &Account,
        p: &CardPayment,
        opening: Cents,
        ahead: &[Item],
        today: NaiveDate,
        until: NaiveDate,
    ) -> Result<Vec<Debit>> {
        let too_large = || anyhow!(tr("the amount is too large"));
        let mut out = Vec::new();
        // What is already a debit and not in the books of the card yet.
        let mut assigned: Cents = 0;
        let start = today.checked_sub_months(Months::new(3)).ok_or_else(|| anyhow!(tr("the date is not valid")))?;
        let books: Vec<_> = self
            .transactions(&TxFilter { account_id: Some(card.id), from: Some(start), ..Default::default() })?
            .into_iter()
            .filter(|t| t.date <= today)
            .collect();
        let statements: Vec<_> = self.card_statements()?.into_iter().filter(|s| s.account_id == card.id).collect();
        let last = statements.iter().max_by_key(|s| (s.closing_date, s.id));
        if let Some(s) = last
            && s.payment_id.is_none()
            && s.amount > 0
            && s.debit_date <= until
            && (near(s.debit_date, today) || s.debit_date >= today)
        {
            let paid_by_hand =
                books.iter().any(|t| t.amount == s.amount && t.transfer_peer.is_some() && near(t.date, s.debit_date));
            let neg = s.amount.checked_neg().ok_or_else(too_large)?;
            let in_the_bank = !self.matching(p.account_id, neg, s.debit_date)?.is_empty();
            if !paid_by_hand {
                // A bank line that may be the payment, not linked yet: the money is out of the bank, and still owed
                // in the books of the card. Either way the statement is not owed again by the next one.
                if !in_the_bank {
                    out.push(Debit { date: s.debit_date.max(today), amount: s.amount });
                }
                assigned = s.amount;
            }
        }
        // The statements to come: those debited from today on, after the last one imported.
        let mut closings = Vec::new();
        let mut month = start;
        while let Some(c) = p.closing_in(month) {
            if c > until {
                break;
            }
            if let Some(d) = p.debit_after(c)
                && d >= today
                && last.is_none_or(|s| c > s.closing_date)
            {
                closings.push((c, d));
            }
            month = month.checked_add_months(Months::new(1)).ok_or_else(|| anyhow!(tr("the date is not valid")))?;
        }
        // The card's balance at the end of a day, without the debits.
        let balance_at = |t: NaiveDate| -> Option<Cents> {
            let mut b = opening;
            for x in books.iter().filter(|x| x.date > t) {
                b = b.checked_sub(x.amount)?;
            }
            for i in ahead.iter().filter(|i| i.date <= t) {
                b = b.checked_add(i.amount)?;
            }
            Some(b)
        };
        let money_in = |from: NaiveDate, to: NaiveDate| -> Option<Cents> {
            let mut sum: Cents = 0;
            let past = books.iter().map(|x| (x.date, x.amount));
            for (date, amount) in past.chain(ahead.iter().map(|i| (i.date, i.amount))) {
                if amount > 0 && date > from && date <= to {
                    sum = sum.checked_add(amount)?;
                }
            }
            Some(sum)
        };
        for (n, &(c, d)) in closings.iter().enumerate() {
            if d > until {
                break;
            }
            // Money in between this closing and its debit, but not after the next closing: it belongs to one only.
            let to = closings.get(n + 1).map_or(d, |next| d.min(next.0));
            let owed = balance_at(c)
                .and_then(Cents::checked_neg)
                .and_then(|x| x.checked_sub(assigned))
                .and_then(|x| x.checked_sub(money_in(c, to)?))
                .ok_or_else(too_large)?;
            if owed > 0 {
                out.push(Debit { date: d, amount: owed });
                assigned = assigned.checked_add(owed).ok_or_else(too_large)?;
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests;
