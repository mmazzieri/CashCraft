//! The balance an account will have in the coming days: today's balance, then what is already in the
//! books with a later date and every occurrence of the scheduled transactions that touch it, day by
//! day. It says on which day the balance first goes below the account's minimum and how much must
//! come in before then to stay above it to the end. Only what is in the books or scheduled is
//! projected.

use crate::db::{Account, AccountKind, Cents, Db, Scheduled, TxFilter, advance};
use crate::i18n::{tr, trf};
use crate::money::{fmt_date, fmt_eur};
use anyhow::{Result, anyhow, bail};
use chrono::{Datelike, Days, Months, NaiveDate};
use serde::Serialize;

/// The horizon when none is asked for, in days.
pub const DEFAULT_DAYS: i64 = 90;
/// The longest horizon, in days.
pub const MAX_DAYS: i64 = 730;
/// The most months a balance chart is projected ahead.
pub const MAX_MONTHS_AHEAD: u32 = 12;
/// The most past due dates of one scheduled transaction that are counted, about 270 years of a
/// daily one; beyond it the projection is refused rather than left short.
const MAX_OVERDUE: u32 = 100_000;

/// Something that changes the balance in the projection.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Item {
    pub date: NaiveDate,
    pub payee: String,
    pub amount: Cents,
    /// The balance after it.
    pub balance: Cents,
    /// The scheduled transaction it comes from; none for a transaction already in the books.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scheduled_id: Option<i64>,
    /// The credit card whose debit it is (#85): on the account that pays it, or on the card.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub card_id: Option<i64>,
    /// How many past due dates of a scheduled transaction, not recorded yet, it counts today
    /// together (`amount` is their sum); 0 for anything due today or later.
    #[serde(skip_serializing_if = "is_zero")]
    pub overdue: u32,
}

/// The first day below the minimum.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Shortfall {
    pub date: NaiveDate,
    /// The balance on that day.
    pub balance: Cents,
    /// What must come in by that day for its balance to be at the minimum: the minimum less `balance`.
    pub needed: Cents,
    /// What must come in, in all, for the balance to stay at the minimum or above to the end of the horizon:
    /// `needed` and the later shortfalls. Equal to `needed` when nothing later takes it lower.
    pub needed_to_end: Cents,
}

#[derive(Clone, Debug, Serialize)]
pub struct Forecast {
    pub account_id: i64,
    pub account: String,
    pub currency: String,
    pub from: NaiveDate,
    pub until: NaiveDate,
    /// The balance at the end of `from`, before anything later.
    pub balance: Cents,
    /// The minimum it is compared with; none for a card or a loan without one.
    pub minimum: Option<Cents>,
    pub items: Vec<Item>,
    /// The lowest balance and its first day (`from` when nothing lowers it).
    pub lowest: Cents,
    pub lowest_date: NaiveDate,
    pub end_balance: Cents,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shortfall: Option<Shortfall>,
}

impl Forecast {
    /// The balance at the end of each day from `from` to `until`, for a chart.
    pub fn daily(&self) -> Vec<(NaiveDate, Cents)> {
        let mut out = Vec::new();
        let mut balance = self.balance;
        let mut items = self.items.iter().peekable();
        let mut day = self.from;
        while day <= self.until {
            while let Some(i) = items.next_if(|i| i.date <= day) {
                balance = i.balance;
            }
            out.push((day, balance));
            let Some(next) = day.checked_add_days(Days::new(1)) else { break };
            day = next;
        }
        out
    }

    /// The balance at the end of each month after the one of `from`, by month as `YYYY-MM`; the last month's is
    /// the balance at `until`.
    pub fn month_ends(&self) -> Vec<(String, Cents)> {
        let daily = self.daily();
        let month = |d: &NaiveDate| (d.year(), d.month());
        daily
            .iter()
            .zip(daily.iter().skip(1).map(Some).chain([None]))
            .filter(|((d, _), next)| month(d) != month(&self.from) && next.is_none_or(|(n, _)| month(n) != month(d)))
            .map(|((d, b), _)| (d.format("%Y-%m").to_string(), *b))
            .collect()
    }

    /// One line that says how the account goes.
    pub fn message(&self) -> String {
        let first = match (&self.shortfall, self.minimum) {
            (Some(s), Some(0)) => trf(
                "{account}: below zero on {date}; {needed} must come in before then",
                &[("account", &self.account), ("date", &fmt_date(s.date)), ("needed", &fmt_eur(s.needed))],
            ),
            (Some(s), _) => trf(
                "{account}: below its minimum on {date}; {needed} must come in before then",
                &[("account", &self.account), ("date", &fmt_date(s.date)), ("needed", &fmt_eur(s.needed))],
            ),
            _ => trf(
                "{account}: lowest balance {lowest} on {date}",
                &[("account", &self.account), ("lowest", &fmt_eur(self.lowest)), ("date", &fmt_date(self.lowest_date))],
            ),
        };
        // Later shortfalls, said apart with the end of the horizon, so that the amount above stays the one due by
        // its date (#80).
        match &self.shortfall {
            Some(s) if s.needed_to_end > s.needed => format!(
                "{first}; {}",
                trf(
                    "{total} in all to stay above it until {until}",
                    &[("total", &fmt_eur(s.needed_to_end)), ("until", &fmt_date(self.until))],
                )
            ),
            _ => first,
        }
    }
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// The meta key of an account's minimum.
fn minimum_key(account_id: i64) -> String {
    format!("minimum_balance:{account_id}")
}

fn is_debt(kind: AccountKind) -> bool {
    matches!(kind, AccountKind::CreditCard | AccountKind::Loan)
}

impl Db {
    /// The minimum the user set for an account, if any.
    pub fn minimum_balance(&self, account_id: i64) -> Option<Cents> {
        self.meta(&minimum_key(account_id)).and_then(|v| v.trim().parse().ok())
    }

    /// Sets the minimum of an account, or takes it away with `None`.
    pub fn set_minimum_balance(&self, account_id: i64, minimum: Option<Cents>) -> Result<()> {
        if !self.accounts(true)?.iter().any(|a| a.id == account_id) {
            bail!(tr("the account does not exist"));
        }
        let key = minimum_key(account_id);
        match minimum {
            Some(m) => self.set_meta(&key, &m.to_string()),
            None => {
                self.conn.execute("DELETE FROM meta WHERE key=?1", [key])?;
                Ok(())
            }
        }
    }

    /// The minimum the projection uses: the one set, else zero for an account that holds money and
    /// none for a card or a loan, which are below zero by their nature.
    pub fn effective_minimum(&self, a: &Account) -> Option<Cents> {
        self.minimum_balance(a.id).or(if is_debt(a.kind) { None } else { Some(0) })
    }

    /// The projection of an account from `today` for `days` days (1 to [`MAX_DAYS`]).
    pub fn forecast(&self, account_id: i64, today: NaiveDate, days: i64) -> Result<Forecast> {
        // One read of the books, so that the balances and the schedule agree.
        self.atomically(|| {
            let a = self
                .accounts(true)?
                .into_iter()
                .find(|a| a.id == account_id)
                .ok_or_else(|| anyhow!(tr("the account does not exist")))?;
            let scheduled = self.scheduled()?;
            self.forecast_of(&a, &self.accounts(true)?, &scheduled, today, days)
        })
    }

    /// The projected balance of an account at the end of each of the `months` months after the one of `today` (1 to
    /// [`MAX_MONTHS_AHEAD`]), for its chart; nothing when nothing ahead changes it, neither a scheduled transaction
    /// nor one in the books with a later date.
    pub fn projected_month_ends(&self, account_id: i64, today: NaiveDate, months: u32) -> Result<Vec<(String, Cents)>> {
        let months = months.clamp(1, MAX_MONTHS_AHEAD);
        let until = today
            .with_day(1)
            .and_then(|first| first.checked_add_months(Months::new(months + 1)))
            .and_then(|next| next.pred_opt())
            .ok_or_else(|| anyhow!(tr("the date is not valid")))?;
        let days = (until - today).num_days().clamp(1, MAX_DAYS);
        let f = self.forecast(account_id, today, days)?;
        Ok(if f.items.is_empty() { Vec::new() } else { f.month_ends() })
    }

    /// The projections of the accounts in use.
    pub fn forecasts(&self, today: NaiveDate, days: i64) -> Result<Vec<Forecast>> {
        self.atomically(|| {
            let scheduled = self.scheduled()?;
            let all = self.accounts(true)?;
            all.iter().filter(|a| !a.archived).map(|a| self.forecast_of(a, &all, &scheduled, today, days)).collect()
        })
    }

    /// The balance of an account at the end of `today`, without what is dated later, and what changes it from
    /// today to `until`: the transactions in the books with a later date and the scheduled ones. Not the debits of
    /// the cards.
    fn projected(
        &self,
        a: &Account,
        scheduled: &[Scheduled],
        today: NaiveDate,
        until: NaiveDate,
    ) -> Result<(Cents, Vec<Item>)> {
        let too_large = || anyhow!(tr("the amount is too large"));
        let mut items: Vec<Item> = Vec::new();
        // What is in the books with a later date: out of today's balance, into the days ahead.
        let later =
            self.transactions(&TxFilter { account_id: Some(a.id), from: today.succ_opt(), ..Default::default() })?;
        let mut balance = a.balance;
        for t in later.iter().filter(|t| t.date > today) {
            balance = balance.checked_sub(t.amount).ok_or_else(too_large)?;
            if t.date <= until {
                items.push(Item {
                    date: t.date,
                    payee: t.payee.clone(),
                    amount: t.amount,
                    balance: 0,
                    scheduled_id: None,
                    card_id: None,
                    overdue: 0,
                });
            }
        }
        for s in scheduled {
            let amount = match s.to_account_id {
                None if s.account_id == a.id => s.amount,
                Some(_) if s.account_id == a.id => {
                    s.amount.checked_abs().and_then(|x| x.checked_neg()).ok_or_else(too_large)?
                }
                Some(to) if to == a.id => s.amount.checked_abs().ok_or_else(too_large)?,
                _ => continue,
            };
            let mut date = s.next_date;
            // Nothing after its last date, nor after the horizon.
            let last = s.until.map_or(until, |u| u.min(until));
            // The past due dates not recorded yet, counted today as one sum.
            let (mut late, mut late_sum): (u32, Cents) = (0, 0);
            while date < today && date <= last {
                late = late.checked_add(1).filter(|n| *n <= MAX_OVERDUE).ok_or_else(|| {
                    anyhow!(trf(
                        "\"{payee}\" has too many past due dates: record or delete what is overdue",
                        &[("payee", &s.payee)]
                    ))
                })?;
                late_sum = late_sum.checked_add(amount).ok_or_else(too_large)?;
                let next = advance(date, s.every, &s.unit);
                if next <= date {
                    break;
                }
                date = next;
            }
            if late > 0 {
                let item = Item {
                    date: today,
                    payee: s.payee.clone(),
                    amount: late_sum,
                    balance: 0,
                    scheduled_id: Some(s.id),
                    card_id: None,
                    overdue: late,
                };
                items.push(item);
            }
            // Then every due date ahead: at most one a day, so the horizon bounds them.
            while date >= today && date <= last {
                items.push(Item {
                    date,
                    payee: s.payee.clone(),
                    amount,
                    balance: 0,
                    scheduled_id: Some(s.id),
                    card_id: None,
                    overdue: 0,
                });
                let next = advance(date, s.every, &s.unit);
                if next <= date {
                    break;
                }
                date = next;
            }
        }
        Ok((balance, items))
    }

    fn forecast_of(
        &self,
        a: &Account,
        accounts: &[Account],
        scheduled: &[Scheduled],
        today: NaiveDate,
        days: i64,
    ) -> Result<Forecast> {
        if !(1..=MAX_DAYS).contains(&days) {
            bail!(trf("the days go from 1 to {max}", &[("max", &MAX_DAYS)]));
        }
        let too_large = || anyhow!(tr("the amount is too large"));
        let until = today
            .checked_add_days(Days::new(days.unsigned_abs()))
            .ok_or_else(|| anyhow!(tr("the date is not valid")))?;
        let (balance, mut items) = self.projected(a, scheduled, today, until)?;
        // The debits of the cards this account pays, and on a card those of its own (#85).
        let debit = |date, payee: String, amount, card_id| Item {
            date,
            payee,
            amount,
            balance: 0,
            scheduled_id: None,
            card_id: Some(card_id),
            overdue: 0,
        };
        for (card, p) in self.cards_paid_from(accounts, a.id) {
            let (opening, ahead) = self.projected(&card, scheduled, today, until)?;
            for d in self.card_debits(&card, &p, opening, &ahead, today, until)? {
                let payee = trf("Debit of the card {card}", &[("card", &card.name)]);
                items.push(debit(d.date, payee, d.amount.checked_neg().ok_or_else(too_large)?, card.id));
            }
        }
        if a.kind == AccountKind::CreditCard
            && let Some(p) = self.card_payment(a.id)
            && let Some(from) = accounts.iter().find(|x| x.id == p.account_id)
        {
            let debits = self.card_debits(a, &p, balance, &items, today, until)?;
            for d in debits {
                let payee = trf("Paid from {account}", &[("account", &from.name)]);
                items.push(debit(d.date, payee, d.amount, a.id));
            }
        }
        // A day counts with its balance at its end; within it, money in comes first.
        items.sort_by(|x, y| x.date.cmp(&y.date).then(y.amount.cmp(&x.amount)));
        let minimum = self.effective_minimum(a);
        let (mut lowest, mut lowest_date, mut running) = (Cents::MAX, today, balance);
        let mut first_below = None;
        let mut i = 0;
        let mut day = today;
        loop {
            while let Some(item) = items.get_mut(i).filter(|x| x.date == day) {
                running = running.checked_add(item.amount).ok_or_else(too_large)?;
                item.balance = running;
                i += 1;
            }
            if running < lowest {
                (lowest, lowest_date) = (running, day);
            }
            if first_below.is_none() && minimum.is_some_and(|m| running < m) {
                first_below = Some((day, running));
            }
            match items.get(i) {
                Some(next) => day = next.date,
                None => break,
            }
        }
        let shortfall = match (first_below, minimum) {
            (Some((date, at)), Some(m)) => {
                let needed = m.checked_sub(at).ok_or_else(too_large)?;
                let needed_to_end = m.checked_sub(lowest).ok_or_else(too_large)?;
                Some(Shortfall { date, balance: at, needed, needed_to_end })
            }
            _ => None,
        };
        Ok(Forecast {
            account_id: a.id,
            account: a.name.clone(),
            currency: a.currency.clone(),
            from: today,
            until,
            balance,
            minimum,
            items,
            lowest,
            lowest_date,
            end_balance: running,
            shortfall,
        })
    }
}

#[cfg(test)]
mod tests;
