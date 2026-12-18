//! The help inside the program (#97): short pages for the person using CashCraft, in the language of the window,
//! read without a network. Help › CashCraft Help, or F1 at the page of the view on screen.
//!
//! The pages are Markdown files beside the sources (`help/en`, `help/it`), each written whole in its language rather
//! than sentence by sentence through `it.tsv`. Only a little of Markdown is read: `#` and `##` headings, `- ` items,
//! numbered items, paragraphs and `**bold**`. Keys are written as on Windows and Linux (`Ctrl+O`) and shown as this
//! computer writes them (`⌘O` on the Mac).

use crate::gui::{View, pal};
use cashcraft_engine::i18n::{Lang, lang, tr};
use egui::text::{LayoutJob, TextFormat};
use egui::{FontId, RichText, Ui};

/// A page of the help.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Topic {
    Start,
    Import,
    Rules,
    Scheduled,
    Reconcile,
    Budget,
    Invoices,
    Ledger,
    DataFile,
    Shortcuts,
}

impl Topic {
    pub const ALL: [Topic; 10] = [
        Topic::Start,
        Topic::Import,
        Topic::Rules,
        Topic::Scheduled,
        Topic::Reconcile,
        Topic::Budget,
        Topic::Invoices,
        Topic::Ledger,
        Topic::DataFile,
        Topic::Shortcuts,
    ];

    /// The page about what a view shows, for F1.
    pub fn of_view(view: View) -> Topic {
        match view {
            View::Dashboard | View::Reports => Topic::Start,
            View::Register(_) => Topic::Import,
            View::Categories | View::Rules => Topic::Rules,
            View::Scheduled => Topic::Scheduled,
            View::Reconcile(_) => Topic::Reconcile,
            View::Budget => Topic::Budget,
            View::Sales => Topic::Invoices,
            View::Ledger => Topic::Ledger,
        }
    }

    /// The text of the page in a language.
    pub fn page(self, language: Lang) -> &'static str {
        match (language, self) {
            (Lang::En, Topic::Start) => include_str!("../help/en/start.md"),
            (Lang::En, Topic::Import) => include_str!("../help/en/import.md"),
            (Lang::En, Topic::Rules) => include_str!("../help/en/rules.md"),
            (Lang::En, Topic::Scheduled) => include_str!("../help/en/scheduled.md"),
            (Lang::En, Topic::Reconcile) => include_str!("../help/en/reconcile.md"),
            (Lang::En, Topic::Budget) => include_str!("../help/en/budget.md"),
            (Lang::En, Topic::Invoices) => include_str!("../help/en/invoices.md"),
            (Lang::En, Topic::Ledger) => include_str!("../help/en/ledger.md"),
            (Lang::En, Topic::DataFile) => include_str!("../help/en/datafile.md"),
            (Lang::En, Topic::Shortcuts) => include_str!("../help/en/shortcuts.md"),
            (Lang::It, Topic::Start) => include_str!("../help/it/start.md"),
            (Lang::It, Topic::Import) => include_str!("../help/it/import.md"),
            (Lang::It, Topic::Rules) => include_str!("../help/it/rules.md"),
            (Lang::It, Topic::Scheduled) => include_str!("../help/it/scheduled.md"),
            (Lang::It, Topic::Reconcile) => include_str!("../help/it/reconcile.md"),
            (Lang::It, Topic::Budget) => include_str!("../help/it/budget.md"),
            (Lang::It, Topic::Invoices) => include_str!("../help/it/invoices.md"),
            (Lang::It, Topic::Ledger) => include_str!("../help/it/ledger.md"),
            (Lang::It, Topic::DataFile) => include_str!("../help/it/datafile.md"),
            (Lang::It, Topic::Shortcuts) => include_str!("../help/it/shortcuts.md"),
        }
    }

    /// The title of the page: its first heading.
    pub fn title(self, language: Lang) -> &'static str {
        let page = self.page(language);
        page.lines().find_map(|l| l.strip_prefix("# ")).unwrap_or(page.lines().next().unwrap_or_default()).trim()
    }
}

/// The help: the topics on the left, the page on the right. Returns the topic chosen.
pub fn show(ui: &mut Ui, topic: Topic) -> Topic {
    let language = lang();
    let mut chosen = topic;
    ui.heading(tr("CashCraft Help"));
    ui.add_space(6.0);
    let height = (ui.ctx().content_rect().height() * 0.65).clamp(240.0, 640.0);
    // A row of a fixed height: the line between the topics and the page would otherwise take all the height there is.
    ui.allocate_ui_with_layout(egui::vec2(740.0, height), egui::Layout::left_to_right(egui::Align::Min), |ui| {
        ui.set_height(height);
        ui.vertical(|ui| {
            ui.set_width(200.0);
            for t in Topic::ALL {
                if ui.selectable_label(t == chosen, t.title(language)).clicked() {
                    chosen = t;
                }
            }
        });
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt(("help page", chosen.title(Lang::En)))
            .auto_shrink([false, false])
            .max_height(height)
            .show(ui, |ui| {
                // The page reads from top to bottom, whatever the row around it.
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.set_width(520.0);
                    render(ui, chosen.page(language));
                });
            });
    });
    chosen
}

/// Draws the little Markdown of a page.
pub fn render(ui: &mut Ui, page: &str) {
    let page = crate::gui::keys(page);
    for block in page.split("\n\n") {
        let block = block.trim();
        if block.is_empty() {
            continue;
        }
        if let Some(h) = block.strip_prefix("# ") {
            ui.label(RichText::new(h).size(20.0).strong().color(pal().text));
            ui.add_space(4.0);
            continue;
        }
        if let Some(h) = block.strip_prefix("## ") {
            ui.add_space(6.0);
            ui.label(RichText::new(h).size(15.5).strong().color(pal().text));
            continue;
        }
        let lines: Vec<&str> = block.lines().collect();
        let listed = lines.iter().all(|l| l.starts_with("- ") || numbered(l).is_some());
        if listed {
            for l in lines {
                let (mark, text) = match l.strip_prefix("- ") {
                    Some(t) => ("•".to_string(), t),
                    None => numbered(l).unwrap_or(("".into(), l)),
                };
                ui.horizontal_top(|ui| {
                    ui.add_sized([18.0, 0.0], egui::Label::new(RichText::new(mark).color(pal().muted)));
                    paragraph(ui, text);
                });
            }
        } else {
            paragraph(ui, &lines.join(" "));
        }
        ui.add_space(6.0);
    }
}

/// "3. text" as ("3.", "text").
fn numbered(line: &str) -> Option<(String, &str)> {
    let (n, rest) = line.split_once(". ")?;
    (!n.is_empty() && n.len() <= 3 && n.chars().all(|c| c.is_ascii_digit())).then(|| (format!("{n}."), rest))
}

/// A paragraph whose `**bold**` parts are drawn strong (the window's strongest text colour, as `RichText::strong`),
/// wrapped to the width.
fn paragraph(ui: &mut Ui, text: &str) {
    let font = FontId::proportional(13.5);
    let (normal, strong) = (ui.visuals().text_color(), ui.visuals().strong_text_color());
    let mut job = LayoutJob::default();
    for (i, part) in text.split("**").enumerate() {
        let color = if i % 2 == 1 { strong } else { normal };
        job.append(part, 0.0, TextFormat { font_id: font.clone(), color, ..Default::default() });
    }
    // Wrapped also inside the row of a list item, where a label would otherwise run on in one line.
    ui.add(egui::Label::new(job).wrap());
}
