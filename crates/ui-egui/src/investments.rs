//! The balance of an account month by month, below its register and in the reports; above the register of an
//! investment account, its value: what it is worth, what was put in and what it gained, the values written so far and
//! a row to write today's, all from `cashcraft_engine::valuations`.

use crate::gui::{App, amount_color, card, error_text, line_chart, money, pal, primary_button, small_caps};
use cashcraft_engine::db::{self, AccountKind};
use cashcraft_engine::i18n::{tr, trf};
use cashcraft_engine::money::{fmt_date, fmt_eur, parse_amount, parse_date};
use cashcraft_engine::valuations::Performance;
use egui::{self, RichText, Ui};

/// The balance at the end of each month, or why it could not be read.
pub type Balances = Result<Vec<(String, cashcraft_engine::db::Cents)>, String>;

/// The projected balance at the end of each coming month, or why it could not be made.
pub type Ahead = Result<Vec<(String, cashcraft_engine::db::Cents)>, String>;

/// What a chart of balances was read for: the account, the day and how far back.
pub type BalancesKey = (i64, chrono::NaiveDate, Span);

/// What is typed in the row of a new value, and the values of the account shown, read again when the data changes.
#[derive(Default)]
pub struct ValuesState {
    pub account: Option<i64>,
    pub read: Option<Result<Performance, String>>,
    pub date: String,
    pub value: String,
    pub error: String,
    /// The list of values is open.
    pub open: bool,
}

impl App {
    /// The card above the register of an investment account.
    pub(crate) fn values_card(&mut self, ui: &mut Ui, account_id: i64) {
        let investment = self.accounts.iter().any(|a| a.id == account_id && a.kind == AccountKind::Investment);
        if !investment {
            return;
        }
        if self.values.account != Some(account_id) {
            self.values = ValuesState { account: Some(account_id), ..Default::default() };
        }
        if self.values.date.is_empty() {
            self.values.date = fmt_date(db::today());
        }
        if self.values.read.is_none() {
            self.values.read = Some(self.db.performance(account_id).map_err(|e| format!("{e:#}")));
        }
        let read = self.values.read.clone();
        let mut delete = None;
        let mut save = false;
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            let p = match read {
                Some(Ok(p)) => p,
                Some(Err(e)) => {
                    ui.label(
                        RichText::new(trf("The value of the account cannot be read: {error}", &[("error", &e)]))
                            .color(pal().red),
                    );
                    if ui.link(tr("Try again")).clicked() {
                        self.values.read = None;
                    }
                    return;
                }
                None => return,
            };
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 28.0;
                figure(ui, tr("Worth"), RichText::new(fmt_eur(p.balance)).color(pal().text));
                figure(ui, tr("Put in"), RichText::new(fmt_eur(p.invested)).color(pal().text));
                let gain = match percent(p.gain, p.invested) {
                    Some(pct) => format!("{} ({pct})", fmt_eur(p.gain)),
                    None => fmt_eur(p.gain),
                };
                figure(ui, tr("Gain"), RichText::new(gain).color(amount_color(p.gain)));
            });
            ui.add_space(2.0);
            let note = match &p.last {
                Some(v) => trf("Last value written: {date}.", &[("date", &fmt_date(v.date))]).to_string(),
                None => tr("No value written yet: the balance is the money put in.").to_string(),
            };
            ui.label(RichText::new(note).size(12.0).color(pal().muted));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(tr("Worth on"));
                ui.add(egui::TextEdit::singleline(&mut self.values.date).desired_width(100.0))
                    .on_hover_text(tr("The day of the value, as the bank or the platform shows it"));
                ui.label("€");
                let r = ui.add(
                    egui::TextEdit::singleline(&mut self.values.value).hint_text(cashcraft_engine::money::fmt_plain(0)).desired_width(120.0),
                );
                let entered = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if primary_button(ui, tr("Write the value"))
                    .on_hover_text(tr(
                        "The balance becomes this value; the difference is a change in value, neither income nor spending",
                    ))
                    .clicked()
                    || entered
                {
                    save = true;
                }
            });
            if !self.values.error.is_empty() {
                ui.label(RichText::new(&self.values.error).color(pal().red));
            }
            if !p.valuations.is_empty() {
                ui.add_space(4.0);
                let n = p.valuations.len();
                let title = trf("Values written ({n})", &[("n", &n)]);
                egui::CollapsingHeader::new(title).id_salt(("values", account_id)).default_open(self.values.open).show(
                    ui,
                    |ui| {
                        egui::ScrollArea::vertical().id_salt(("valuescroll", account_id)).max_height(180.0).show(
                            ui,
                            |ui| {
                                egui::Grid::new(("valuegrid", account_id))
                                    .striped(true)
                                    .num_columns(4)
                                    .spacing([18.0, 4.0])
                                    .show(ui, |ui| {
                                        for h in [tr("Date"), tr("Value"), tr("Change in value"), ""] {
                                            small_caps(ui, h);
                                        }
                                        ui.end_row();
                                        for v in p.valuations.iter().rev() {
                                            ui.label(fmt_date(v.date));
                                            ui.label(fmt_eur(v.balance));
                                            ui.label(money(v.amount));
                                            if ui.small_button("🗑").on_hover_text(tr("Delete this value")).clicked()
                                            {
                                                delete = Some(v.date);
                                            }
                                            ui.end_row();
                                        }
                                    });
                            },
                        );
                    },
                );
            }
        });
        ui.add_space(8.0);
        if save {
            let written = (|| -> anyhow::Result<String> {
                let date = parse_date(&self.values.date).ok_or_else(|| anyhow::anyhow!(tr("the date is not valid")))?;
                let value = parse_amount(&self.values.value)?;
                let v = self.db.record_valuation(account_id, date, value)?;
                Ok(trf("Worth {value} on {date}", &[("value", &fmt_eur(v.balance)), ("date", &fmt_date(v.date))])
                    .to_string())
            })();
            match written {
                Ok(m) => {
                    self.values.value.clear();
                    self.values.error.clear();
                    self.values.open = true;
                    self.act(ui, Ok(m));
                }
                Err(e) => self.values.error = error_text(&e),
            }
        }
        if let Some(date) = delete {
            let r = self.db.delete_valuation(account_id, date).map(|_| tr("Value deleted").to_string());
            self.act(ui, r);
        }
    }
}

/// How far back the chart of a balance goes.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Span {
    HalfYear,
    #[default]
    Year,
    TwoYears,
    FiveYears,
    /// Every month since the first transaction of the account.
    All,
}

impl Span {
    pub const ALL: [Span; 5] = [Span::HalfYear, Span::Year, Span::TwoYears, Span::FiveYears, Span::All];

    pub fn label(self) -> &'static str {
        match self {
            Span::HalfYear => tr("6 months"),
            Span::Year => tr("1 year"),
            Span::TwoYears => tr("2 years"),
            Span::FiveYears => tr("5 years"),
            Span::All => tr("Since the first transaction"),
        }
    }

    /// How many months ahead a chart of `shown` months goes: a quarter of them, from 3 to 12.
    pub fn months_ahead(shown: usize) -> u32 {
        u32::try_from(shown / 4).unwrap_or(u32::MAX).clamp(3, cashcraft_engine::forecast::MAX_MONTHS_AHEAD)
    }

    /// The months shown; none for all of them.
    pub fn months(self) -> Option<u32> {
        match self {
            Span::HalfYear => Some(6),
            Span::Year => Some(12),
            Span::TwoYears => Some(24),
            Span::FiveYears => Some(60),
            Span::All => None,
        }
    }
}

/// The height the chart of the balances takes below a register, open or folded.
pub fn balance_chart_height(open: bool) -> f32 {
    if open { 300.0 } else { 54.0 }
}

impl App {
    /// The chooser of how far back the chart goes.
    fn span_combo(&mut self, ui: &mut Ui, salt: &str) {
        egui::ComboBox::from_id_salt(salt).selected_text(self.balance_span.label()).width(170.0).show_ui(ui, |ui| {
            for s in Span::ALL {
                ui.selectable_value(&mut self.balance_span, s, s.label());
            }
        });
    }

    /// The balance of an account at the end of each month of the span chosen, then, dashed, the one projected for the
    /// months ahead; read again when the account, the span, the day or the data change. A read that fails is said,
    /// with a way to try again; a projection that fails leaves the past drawn.
    fn balance_lines(&mut self, ui: &mut Ui, account_id: i64, height: f32) {
        let key = (account_id, db::today(), self.balance_span);
        if self.balances.as_ref().is_none_or(|(k, _)| *k != key) {
            let read = self.db.balance_history(account_id, key.2.months(), key.1).map_err(|e| format!("{e:#}"));
            let shown = read.as_ref().map_or(0, Vec::len);
            let ahead = self
                .db
                .projected_month_ends(account_id, key.1, Span::months_ahead(shown))
                .map_err(|e| format!("{e:#}"));
            self.balances = Some((key, read));
            self.balances_ahead = Some((key, ahead));
        }
        let ahead = match self.balances_ahead.as_ref().filter(|(k, _)| *k == key).map(|(_, a)| a) {
            Some(Ok(a)) => Ok(a.clone()),
            Some(Err(e)) => Err(e.clone()),
            None => Ok(Vec::new()),
        };
        match self.balances.as_ref().map(|(_, r)| r) {
            Some(Ok(data)) => {
                line_chart(ui, data, ahead.as_deref().unwrap_or_default(), height);
                match &ahead {
                    Ok(a) if !a.is_empty() => {
                        ui.label(
                            RichText::new(tr(
                                "Dashed: the projected balance, from the transactions with a later date and the scheduled ones.",
                            ))
                            .size(12.0)
                            .color(pal().muted),
                        );
                    }
                    Ok(_) => {}
                    Err(e) => {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(trf("The projection could not be made: {error}", &[("error", e)]))
                                    .color(pal().red),
                            );
                            if ui.link(tr("Try again")).clicked() {
                                self.balances = None;
                            }
                        });
                    }
                }
            }
            Some(Err(e)) => {
                ui.label(RichText::new(trf("The balances cannot be read: {error}", &[("error", e)])).color(pal().red));
                if ui.link(tr("Try again")).clicked() {
                    self.balances = None;
                }
            }
            None => {}
        }
    }

    /// Below the register of an account: its balance month by month, open until folded.
    pub(crate) fn balance_chart(&mut self, ui: &mut Ui, account_id: i64) {
        ui.add_space(8.0);
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            let open = self.balances_open;
            ui.horizontal(|ui| {
                let hint = if open { tr("Fold the chart") } else { tr("Open the chart") };
                let (_, icon) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::click());
                egui::collapsing_header::paint_default_icon(ui, if open { 1.0 } else { 0.0 }, &icon);
                let title = RichText::new(tr("Balance over time")).size(15.0).strong().color(pal().text);
                let label = ui.add(egui::Label::new(title).sense(egui::Sense::click()));
                if icon.on_hover_text(hint).clicked() || label.on_hover_text(hint).clicked() {
                    self.balances_open = !open;
                }
                if open {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        self.span_combo(ui, "balance_span");
                    });
                }
            });
            if open {
                ui.add_space(4.0);
                self.balance_lines(ui, account_id, 200.0);
            }
        });
    }

    /// In the reports: the balance of the account chosen, month by month.
    pub(crate) fn report_balance(&mut self, ui: &mut Ui) {
        let accounts: Vec<(i64, String)> = self.accounts.iter().map(|a| (a.id, a.name.clone())).collect();
        if self.report_account.is_none_or(|id| !accounts.iter().any(|(a, _)| *a == id)) {
            self.report_account = accounts.first().map(|(id, _)| *id);
        }
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Balance of an account over time")).size(15.0).strong().color(pal().text));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    self.span_combo(ui, "report_balance_span");
                    let name = accounts
                        .iter()
                        .find(|(id, _)| Some(*id) == self.report_account)
                        .map_or(String::new(), |(_, n)| n.clone());
                    egui::ComboBox::from_id_salt("report_balance_account").selected_text(name).width(200.0).show_ui(
                        ui,
                        |ui| {
                            for (id, n) in &accounts {
                                ui.selectable_value(&mut self.report_account, Some(*id), n);
                            }
                        },
                    );
                });
            });
            ui.add_space(6.0);
            match self.report_account {
                Some(id) => self.balance_lines(ui, id, 200.0),
                None => {
                    ui.label(RichText::new(tr("There are no accounts yet.")).color(pal().muted));
                }
            }
        });
    }
}

fn figure(ui: &mut Ui, label: &str, value: RichText) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        small_caps(ui, label);
        ui.label(value.size(18.0).strong());
    });
}

/// The gain as a share of what was put in, with one decimal; none when nothing was put in.
fn percent(gain: i64, invested: i64) -> Option<String> {
    if invested <= 0 {
        return None;
    }
    let tenths = i128::from(gain).checked_mul(1000)?.checked_div(i128::from(invested))?;
    let sign = if tenths < 0 { "-" } else { "+" };
    let tenths = tenths.unsigned_abs();
    let sep = if cashcraft_engine::i18n::lang() == cashcraft_engine::i18n::Lang::It { "," } else { "." };
    Some(format!("{sign}{}{sep}{}%", tenths / 10, tenths % 10))
}
