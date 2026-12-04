//! Automatic rules: the screen, the form of a rule with the live count, and the preview of a run.

use crate::gui::{
    App, Dialog, account_combo, card, category_combo, cut, form_row, money, or_report, pal, primary_button,
};
use crate::software;
use anyhow::Result;
use cashcraft_engine::db::{Account, Category, Db, Transaction, TxFilter};
use cashcraft_engine::i18n::{lang, tr, trf, trn, with_lang};
use cashcraft_engine::money::{fmt_date, fmt_plain, parse_amount};
use cashcraft_engine::rules::{Matches, Place, Plan, Rule, Scope, Sign, broken_message, count_matches, parse_tags};
use egui::{self, Color32, Frame, Margin, RichText, Ui, Vec2};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

/// A rule as it is written.
pub struct RuleForm {
    pub id: Option<i64>,
    pub rule: Rule,
    pub min: String,
    pub max: String,
    pub tags: String,
    /// Before the other rules.
    pub first: bool,
    /// Applied, once saved, to the transactions it matches.
    pub apply: bool,
    /// Those too whose category or payee was set by hand.
    pub overwrite: bool,
    /// What the live count is of.
    txs: Arc<Vec<Transaction>>,
    count: LiveCount,
    pub error: String,
}

impl RuleForm {
    pub fn new(db: &Db, rule: Rule, id: Option<i64>, first: bool) -> Result<Self> {
        let text = |a: Option<i64>| a.map(fmt_plain).unwrap_or_default();
        Ok(RuleForm {
            id,
            min: text(rule.amount_min),
            max: text(rule.amount_max),
            tags: rule.tags.join(", "),
            rule,
            first,
            apply: true,
            overwrite: false,
            txs: Arc::new(db.transactions(&TxFilter::default())?),
            count: LiveCount::default(),
            error: String::new(),
        })
    }

    pub fn read(&self) -> Result<Rule> {
        let amount = |t: &str| if t.trim().is_empty() { Ok(None) } else { parse_amount(t).map(Some) };
        Ok(Rule {
            id: self.id.unwrap_or_default(),
            amount_min: amount(&self.min)?,
            amount_max: amount(&self.max)?,
            tags: parse_tags(&self.tags)?,
            ..self.rule.clone()
        })
    }

    /// How many transactions the rule matches as it is written now; `None` while it is not known. Counted beside
    /// the window, once the user stops writing.
    pub fn count(&mut self) -> Option<Counted> {
        let rule = match self.read() {
            Ok(r) => r,
            Err(e) => return Some(Err(format!("{e:#}"))),
        };
        self.count.of(rule, &self.txs)
    }
}

/// How many match, and whether those are all.
pub type Counted = std::result::Result<Matches, String>;

/// How long a rule stays as it is before it is counted.
const PAUSE: Duration = Duration::from_millis(250);
/// How long a count may take.
const LONGEST: Duration = Duration::from_secs(2);

#[derive(Default)]
struct LiveCount {
    /// The rule as it was last seen, and since when.
    rule: Option<(Rule, Option<Instant>)>,
    running: Option<(mpsc::Receiver<Counted>, Arc<AtomicBool>)>,
    done: Option<Counted>,
}

impl LiveCount {
    fn of(&mut self, rule: Rule, txs: &Arc<Vec<Transaction>>) -> Option<Counted> {
        if self.rule.as_ref().is_none_or(|(of, _)| *of != rule) {
            self.stop();
            self.rule = Some((rule, Some(Instant::now())));
            self.done = None;
        }
        if let Some((rule, since)) = &mut self.rule
            && since.is_some_and(|s| s.elapsed() >= PAUSE)
        {
            *since = None;
            let (send, receive) = mpsc::channel();
            let stop = Arc::new(AtomicBool::new(false));
            let (rule, txs, told, language) = (rule.clone(), txs.clone(), stop.clone(), lang());
            std::thread::spawn(move || {
                let n = with_lang(language, || count_matches(&rule, &txs, LONGEST, &told));
                // Nobody may be waiting any more.
                let _ = send.send(n.map_err(|e| format!("{e:#}")));
            });
            self.running = Some((receive, stop));
        }
        if let Some((receive, _)) = &self.running
            && let Ok(n) = receive.try_recv()
        {
            self.done = Some(n);
            self.running = None;
        }
        self.done.clone()
    }

    fn stop(&mut self) {
        if let Some((_, stop)) = self.running.take() {
            stop.store(true, Ordering::Relaxed);
        }
    }
}

impl Drop for LiveCount {
    fn drop(&mut self) {
        self.stop();
    }
}

/// What a run would change.
#[derive(Default)]
pub struct RunForm {
    pub scope: Scope,
    pub plan: Option<(Scope, Plan)>,
    pub error: String,
}

/// The widths of a rule's row: its place, when, then, and the buttons. The text takes what is left.
pub fn rule_columns(width: f32) -> [f32; 4] {
    let (number, buttons) = (32.0, 170.0);
    let text = (width - number - buttons).max(200.0);
    [number, text * 0.62, text * 0.38, buttons]
}

pub fn rule_cell(ui: &mut Ui, width: f32, add: impl FnOnce(&mut Ui)) {
    let size = Vec2::new(width, 0.0);
    ui.allocate_ui_with_layout(size, egui::Layout::top_down(egui::Align::Min), |ui| {
        ui.set_width(width);
        add(ui);
    });
}

/// At most two lines, the rest in the tooltip.
pub fn two_lines(ui: &mut Ui, text: &str, color: Color32) {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let mut job = egui::text::LayoutJob::simple(text.to_string(), font, color, ui.available_width() - 14.0);
    job.wrap.max_rows = 2;
    let galley = ui.painter().layout_job(job);
    let cut = galley.elided;
    let r = ui.label(galley);
    if cut {
        r.on_hover_text(text);
    }
}

impl App {
    pub fn rules_view(&mut self, ui: &mut Ui) {
        if self.rules.is_none() {
            let rules = or_report(self.db.rules(), &mut self.toast);
            let last = or_report(self.db.last_rule_run(), &mut self.toast);
            self.rules = Some((rules, last));
        }
        let Some((rules, last)) = self.rules.clone() else { return };
        let mut open: Option<Rule> = None;
        let mut run = false;
        let mut undo = false;
        let mut moved: Option<(i64, Place)> = None;
        let mut delete: Option<i64> = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            card(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new(tr(
                        "Rules run from the first to the last on every new or imported transaction without a category. \
                         The first that matches decides the category; tags are those of every rule that matches.",
                    ))
                    .color(pal().muted),
                );
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    if primary_button(ui, tr("+ New rule")).clicked() {
                        open = Some(Rule::default());
                    }
                    run = ui.button(tr("▶ Apply to transactions…")).clicked();
                    if let Some(l) = &last {
                        let text = trn(
                            l.changed,
                            "Undo the last run ({n} transaction)…",
                            "Undo the last run ({n} transactions)…",
                        );
                        undo = ui.button(text).on_hover_text(&l.made_at).clicked();
                    }
                });
            });
            ui.add_space(12.0);
            card(ui, |ui| {
                ui.set_width(ui.available_width());
                if rules.is_empty() {
                    ui.label(RichText::new(tr("There are no rules.")).color(pal().muted));
                    return;
                }
                let [number, when, then, buttons] = rule_columns(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    for (w, h) in [(number, ""), (when, tr("When")), (then, tr("Then"))] {
                        rule_cell(ui, w, |ui| {
                            ui.label(RichText::new(h.to_uppercase()).size(11.0).color(pal().muted));
                        });
                    }
                });
                ui.spacing_mut().item_spacing.y = 0.0;
                for (i, r) in rules.iter().enumerate() {
                    let fill = if i % 2 == 0 { pal().zebra } else { Color32::TRANSPARENT };
                    Frame::new().fill(fill).inner_margin(Margin::symmetric(0, 5)).show(ui, |ui| {
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            rule_cell(ui, number, |ui| {
                                ui.label(RichText::new((i + 1).to_string()).color(pal().muted))
                                    .on_hover_text(trf("Rule {id}", &[("id", &r.id)]));
                            });
                            rule_cell(ui, when, |ui| {
                                two_lines(ui, &r.conditions(), pal().text);
                                if let Some(p) = &r.problem {
                                    two_lines(ui, &trf("skipped: {problem}", &[("problem", p)]), pal().red);
                                }
                            });
                            rule_cell(ui, then, |ui| two_lines(ui, &r.actions(), pal().accent));
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.allocate_ui_with_layout(
                                Vec2::new(buttons, ui.spacing().interact_size.y),
                                egui::Layout::left_to_right(egui::Align::Min),
                                |ui| {
                                    if ui.add_enabled(i > 0, egui::Button::new("⬆").small()).clicked() {
                                        moved = Some((r.id, Place::Up));
                                    }
                                    if ui.add_enabled(i + 1 < rules.len(), egui::Button::new("⬇").small()).clicked() {
                                        moved = Some((r.id, Place::Down));
                                    }
                                    if ui.small_button("✏").clicked() {
                                        open = Some(r.clone());
                                    }
                                    if ui.small_button("🗑").clicked() {
                                        delete = Some(r.id);
                                    }
                                },
                            );
                        });
                    });
                }
            });
        });
        if let Some(r) = open {
            let id = (r.id != 0).then_some(r.id);
            self.open_rule(r, id, false);
        }
        if run {
            self.dialog = Some(Dialog::RunRules(RunForm::default()));
        }
        if undo {
            self.dialog = last.map(Dialog::ConfirmUndoRules);
        }
        if let Some((id, to)) = moved {
            let r = self.db.move_rule(id, to).map(|_| String::new());
            self.act(ui, r);
        }
        if let Some(id) = delete {
            let r = self.db.delete_rule(id).map(|_| tr("Rule deleted").to_string());
            self.act(ui, r);
        }
    }

    pub fn open_rule(&mut self, rule: Rule, id: Option<i64>, first: bool) {
        match RuleForm::new(&self.db, rule, id, first) {
            Ok(f) => self.dialog = Some(Dialog::Rule(Box::new(f))),
            Err(e) => self.toast = Some((format!("{e:#}"), f64::INFINITY)),
        }
    }

    /// A rule that categorizes others like this transaction.
    pub fn open_rule_from(&mut self, t: &Transaction) {
        match self.db.rule_from(t.id) {
            Ok(r) => self.open_rule(r, None, true),
            Err(e) => self.toast = Some((format!("{e:#}"), f64::INFINITY)),
        }
    }

    /// Saves the rule of a form and, when it says so, applies it to the transactions it matches, all of it or
    /// nothing; what to tell.
    pub(crate) fn save_rule(&self, r: &Rule, f: &RuleForm) -> Result<String> {
        self.db.atomically(|| {
            let (id, said) = match f.id {
                Some(id) => (self.db.update_rule(r).map(|_| id)?, tr("Rule changed")),
                None => (self.db.insert_rule(r, f.first)?, tr("Rule added")),
            };
            if !f.apply {
                return Ok(said.to_string());
            }
            let scope = Scope { all: true, overwrite: f.overwrite, of_rule: Some(id) };
            let n = self.db.run_rules(scope, None)?.changed;
            let changed = trn(n, "{n} transaction changed", "{n} transactions changed");
            Ok(format!("{said}; {changed}"))
        })
    }

    /// The rules that set something of a transaction, one a line.
    pub fn rules_of(&self, t: &Transaction) -> Result<String> {
        let all = self.db.rules()?;
        let one = |id: i64| match all.iter().find(|r| r.id == id) {
            Some(r) => trf("rule {id}: {what}", &[("id", &id), ("what", &r.summary())]),
            None => trf("rule {id}, deleted", &[("id", &id)]),
        };
        Ok(t.rules.ids().into_iter().map(one).collect::<Vec<_>>().join("\n"))
    }

    pub fn rule_dialog(
        &mut self,
        ui: &mut Ui,
        f: &mut RuleForm,
        accounts: &[Account],
        cats: &[Category],
    ) -> (bool, Option<Result<String>>) {
        let mut keep = true;
        let mut message = None;
        ui.set_min_width(620.0);
        ui.heading(if f.id.is_some() { tr("Edit rule") } else { tr("New rule") });
        ui.add_space(6.0);
        ui.label(RichText::new(tr("When all of these are met (leave out what does not matter):")).strong());
        let hint = if f.rule.regex { tr("regular expression") } else { tr("keywords, e.g. bakery|pastry shop") };
        for (label, text) in [
            (tr("Payee or notes"), &mut f.rule.pattern),
            (tr("Payee"), &mut f.rule.payee),
            (tr("Notes"), &mut f.rule.memo),
        ] {
            form_row(ui, label, |ui| {
                ui.add(egui::TextEdit::singleline(text).hint_text(hint).desired_width(380.0));
            });
        }
        form_row(ui, "", |ui| {
            ui.checkbox(&mut f.rule.regex, tr("Regular expressions, instead of keywords separated by |"));
        });
        form_row(ui, tr("Amount €"), |ui| {
            ui.label(tr("from"));
            ui.add(egui::TextEdit::singleline(&mut f.min).desired_width(90.0));
            ui.label(tr("to"));
            ui.add(egui::TextEdit::singleline(&mut f.max).desired_width(90.0));
            egui::ComboBox::from_id_salt("rulesign").selected_text(f.rule.sign.label()).show_ui(ui, |ui| {
                for s in Sign::ALL {
                    ui.selectable_value(&mut f.rule.sign, s, s.label());
                }
            });
        });
        form_row(ui, tr("Account"), |ui| {
            let mut limited = f.rule.account_id.is_some();
            if ui.checkbox(&mut limited, tr("only this one")).changed() {
                f.rule.account_id = if limited { accounts.first().map(|a| a.id) } else { None };
            }
            if limited {
                account_combo(ui, "ruleacc", accounts, &mut f.rule.account_id);
            }
        });
        ui.add_space(6.0);
        ui.label(RichText::new(tr("Then:")).strong());
        form_row(ui, tr("Category"), |ui| {
            category_combo(ui, "rulecat", cats, &mut f.rule.category_id, tr("None"));
        });
        form_row(ui, tr("Tags"), |ui| {
            ui.add(egui::TextEdit::singleline(&mut f.tags).hint_text(tr("separated by commas")).desired_width(280.0));
        });
        form_row(ui, tr("New payee"), |ui| {
            let hint =
                if f.rule.regex { tr("$1 is what the first group matched") } else { tr("rename payee (optional)") };
            ui.add(egui::TextEdit::singleline(&mut f.rule.rename_payee).hint_text(hint).desired_width(380.0));
        });
        if f.id.is_none() {
            form_row(ui, "", |ui| {
                ui.checkbox(&mut f.first, tr("Before the other rules"));
            });
        }
        ui.add_space(6.0);
        match f.count() {
            Some(Ok(m)) => {
                let n = m.matches;
                let text = if m.whole {
                    trn(n, "It matches {n} transaction", "It matches {n} transactions")
                } else {
                    trn(n, "It matches {n} transaction at least", "It matches {n} transactions at least")
                };
                ui.label(RichText::new(text).strong().color(pal().accent));
                if m.by_hand > 0 {
                    let text = trn(
                        m.by_hand,
                        "{n} of them has a category chosen by hand, which changes only with the box below ticked.",
                        "{n} of them have a category chosen by hand, which changes only with the box below ticked.",
                    );
                    ui.label(RichText::new(text).color(pal().muted));
                }
            }
            Some(Err(e)) => {
                ui.label(RichText::new(e).color(pal().amber));
            }
            None => {
                ui.label(RichText::new(tr("Counting…")).color(pal().muted));
                software::repaint_after(ui.ctx(), Duration::from_millis(50));
            }
        }
        ui.checkbox(&mut f.apply, tr("Apply it now to the transactions it matches"))
            .on_hover_text(tr("The order of the rules counts: a rule before this one may decide first. \
                              In Automatic rules this run can be undone, as the last one: the one before can then no longer be."));
        if f.apply {
            ui.indent("ruleover", |ui| {
                ui.checkbox(&mut f.overwrite, tr("Also those whose category or payee was set by hand"))
                    .on_hover_text(tr("Tags that were removed by hand are put back too."));
            });
        }
        if !f.error.is_empty() {
            ui.label(RichText::new(&f.error).color(pal().red));
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if primary_button(ui, tr("Save")).clicked() {
                let saved = f.read().and_then(|r| self.save_rule(&r, f));
                match saved {
                    Ok(m) => {
                        message = Some(Ok(m));
                        keep = false;
                    }
                    Err(e) => f.error = format!("{e:#}"),
                }
            }
            if ui.button(tr("Cancel")).clicked() {
                keep = false;
            }
        });
        (keep, message)
    }

    pub fn run_dialog(&mut self, ui: &mut Ui, f: &mut RunForm) -> (bool, Option<Result<String>>) {
        let mut keep = true;
        let mut message = None;
        ui.set_min_width(780.0);
        ui.heading(tr("Apply the rules"));
        ui.label(RichText::new(tr("Transfers and splits are left alone.")).color(pal().muted));
        ui.add_space(6.0);
        ui.radio_value(&mut f.scope, Scope::default(), tr("Transactions without a category"));
        let all = Scope { all: true, overwrite: false, of_rule: None };
        ui.radio_value(&mut f.scope, all, tr("All: also tags, payees and the categories that rules set"));
        let overwrite = Scope { all: true, overwrite: true, of_rule: None };
        ui.radio_value(&mut f.scope, overwrite, tr("All, also the categories and payees set by hand"));
        if f.plan.as_ref().is_none_or(|(of, _)| *of != f.scope) {
            match self.db.plan_rules(f.scope) {
                Ok(p) => {
                    f.plan = Some((f.scope, p));
                    f.error.clear();
                }
                Err(e) => {
                    f.plan = Some((f.scope, Plan::default()));
                    f.error = format!("{e:#}");
                }
            }
        }
        let Some((_, plan)) = &f.plan else { return (keep, message) };
        ui.add_space(8.0);
        let n = plan.changes.len();
        ui.label(RichText::new(trn(n, "{n} transaction would change", "{n} transactions would change")).strong());
        if !plan.broken.is_empty() {
            ui.label(RichText::new(broken_message(&plan.broken)).color(pal().red));
        }
        egui::ScrollArea::vertical().id_salt("run_preview").max_height(320.0).auto_shrink([false, true]).show_rows(
            ui,
            22.0,
            n,
            |ui, range| {
                egui::Grid::new("run").striped(true).num_columns(5).min_row_height(22.0).spacing([14.0, 0.0]).show(
                    ui,
                    |ui| {
                        for c in plan.changes.get(range).unwrap_or_default() {
                            ui.label(RichText::new(fmt_date(c.date)).color(pal().muted));
                            ui.label(cut(&c.payee, 30));
                            ui.label(money(c.amount));
                            let mut what = Vec::new();
                            if let Some(x) = &c.new_category {
                                let old = if c.category.is_empty() { "—" } else { &c.category };
                                what.push(format!("{old} ➡ {x}"));
                            }
                            what.extend(c.new_payee.as_ref().map(|p| format!("\"{p}\"")));
                            what.extend(c.new_tags.iter().map(|t| format!("#{t}")));
                            let what = what.join(", ");
                            ui.label(RichText::new(cut(&what, 56)).color(pal().accent)).on_hover_text(what);
                            let ids: Vec<String> = c.rules.iter().map(i64::to_string).collect();
                            ui.label(
                                RichText::new(trf("rules {ids}", &[("ids", &ids.join(", "))]))
                                    .color(pal().muted)
                                    .size(12.0),
                            );
                            ui.end_row();
                        }
                    },
                );
            },
        );
        if !f.error.is_empty() {
            ui.label(RichText::new(&f.error).color(pal().red));
        }
        ui.add_space(8.0);
        let token = plan.token.clone();
        ui.horizontal(|ui| {
            if ui.add_enabled(n > 0, egui::Button::new(tr("Apply these changes"))).clicked() {
                match self.db.run_rules(f.scope, Some(&token)) {
                    Ok(r) => {
                        message = Some(Ok(trn(
                            r.changed,
                            "{n} transaction changed by the rules",
                            "{n} transactions changed by the rules",
                        )));
                        keep = false;
                    }
                    Err(e) => {
                        // What is shown next is how things are now.
                        f.plan = self.db.plan_rules(f.scope).ok().map(|p| (f.scope, p));
                        f.error = format!("{e:#}");
                    }
                }
            }
            if ui.button(tr("Cancel")).clicked() {
                keep = false;
            }
        });
        (keep, message)
    }
}
