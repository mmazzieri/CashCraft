//! Quotes and invoices: the lists, the form of a document with its lines and live totals, the customers and the items
//! that are sold, all from `cashcraft_engine::invoices`.

use crate::gui::{App, card, category_combo, error_text, pal, primary_button, small_caps};
use anyhow::{Result, anyhow};
use cashcraft_engine::db::{self, Category, Db};
use cashcraft_engine::einvoice::{self, EInvoice, ImportedInvoice};
use cashcraft_engine::i18n::{tr, trf, trn};
use cashcraft_engine::invoices::{
    Customer, DocDraft, DocFilter, DocKind, DocLine, DocSummary, Document, Item, QUANTITY_PLACES, RATE_PLACES, Status,
    Totals, fmt_decimal, line_net, parse_decimal, totals,
};
use cashcraft_engine::money::{fmt_date, fmt_eur, fmt_plain, parse_amount, parse_date};
use egui::{self, RichText, Ui};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Quotes,
    Invoices,
    Customers,
    Items,
}

impl Tab {
    const ALL: [Tab; 4] = [Tab::Quotes, Tab::Invoices, Tab::Customers, Tab::Items];

    fn label(self) -> &'static str {
        match self {
            Tab::Quotes => tr("Quotes"),
            Tab::Invoices => tr("Invoices and credit notes"),
            Tab::Customers => tr("Customers"),
            Tab::Items => tr("Items and services"),
        }
    }
}

/// A line as it is typed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LineForm {
    pub description: String,
    pub unit: String,
    pub quantity: String,
    pub price: String,
    pub discount: String,
    pub tax: String,
    pub category: Option<i64>,
}

impl LineForm {
    fn of(l: &DocLine) -> Self {
        LineForm {
            description: l.description.clone(),
            unit: l.unit.clone(),
            quantity: fmt_decimal(l.quantity, QUANTITY_PLACES),
            price: fmt_plain(l.unit_price),
            discount: if l.discount == 0 { String::new() } else { fmt_decimal(l.discount, RATE_PLACES) },
            tax: fmt_decimal(l.tax_rate, RATE_PLACES),
            category: l.category_id,
        }
    }

    fn of_item(i: &Item) -> Self {
        LineForm {
            description: i.name.clone(),
            unit: i.unit.clone(),
            quantity: fmt_decimal(1000, QUANTITY_PLACES),
            price: fmt_plain(i.unit_price),
            discount: String::new(),
            tax: fmt_decimal(i.tax_rate, RATE_PLACES),
            category: i.category_id,
        }
    }

    fn is_blank(&self) -> bool {
        self.description.trim().is_empty() && self.price.trim().is_empty()
    }

    pub fn read(&self) -> Result<DocLine> {
        let decimal = |t: &str, places, what: &str, empty: i64| -> Result<i64> {
            if t.trim().is_empty() {
                return Ok(empty);
            }
            parse_decimal(t, places).ok_or_else(|| {
                anyhow!(trf("\"{value}\" is not a valid {name}", &[("value", &t.trim()), ("name", &what)]))
            })
        };
        let price = if self.price.trim().is_empty() { 0 } else { parse_amount(&self.price)? };
        Ok(DocLine {
            description: self.description.clone(),
            unit: self.unit.clone(),
            quantity: decimal(&self.quantity, QUANTITY_PLACES, tr("quantity"), 1000)?,
            unit_price: price,
            discount: decimal(&self.discount, RATE_PLACES, tr("discount"), 0)?,
            tax_rate: decimal(&self.tax, RATE_PLACES, tr("tax rate"), 0)?,
            category_id: self.category,
        })
    }
}

impl SalesState {
    /// Closes the editors of customers and items, which hold what other computers write while they are open.
    pub fn leave(&mut self) {
        self.customer = None;
        self.item = None;
        self.import = None;
    }

    /// Closes an editor of customers or items that is no longer on screen.
    fn close_hidden(&mut self) {
        if self.form.is_some() || self.tab != Tab::Customers {
            self.customer = None;
        }
        if self.form.is_some() || self.tab != Tab::Items {
            self.item = None;
        }
        if self.form.is_some() || self.tab != Tab::Invoices {
            self.import = None;
        }
    }

    /// A form is open where something can be typed: what other computers write waits until it closes.
    pub fn editing(&self) -> bool {
        self.form.as_ref().is_some_and(|f| !f.read_only()) || self.customer.is_some() || self.item.is_some()
    }

    /// Changes the language with `switch`, writing again in it the numbers and dates being typed, so that each keeps
    /// the value it had: "1.234" is a thousand in Italian and one point two in English. What cannot be read is left.
    pub fn switch_language(&mut self, switch: impl FnOnce()) {
        let lines: Vec<Option<DocLine>> =
            self.form.iter().flat_map(|f| &f.lines).map(|l| if l.is_blank() { None } else { l.read().ok() }).collect();
        let dates = self.form.as_ref().map(|f| (parse_date(&f.date), parse_date(&f.due)));
        let item = self.item.as_ref().and_then(|i| i.read().ok().map(|x| (x.unit_price, x.tax_rate)));
        switch();
        if let Some(f) = self.form.as_mut() {
            for (form, read) in f.lines.iter_mut().zip(lines) {
                if let Some(l) = read {
                    *form = LineForm::of(&l);
                }
            }
            if let Some((date, due)) = dates {
                if let Some(d) = date {
                    f.date = fmt_date(d);
                }
                if let Some(d) = due {
                    f.due = fmt_date(d);
                }
            }
        }
        if let (Some(i), Some((price, tax))) = (self.item.as_mut(), item) {
            if !i.price.trim().is_empty() {
                i.price = fmt_plain(price);
            }
            i.tax = fmt_decimal(tax, RATE_PLACES);
        }
    }
}

/// A document as it is shown and typed.
#[derive(Clone, Debug)]
pub struct DocForm {
    pub id: Option<i64>,
    pub kind: DocKind,
    pub status: Status,
    pub label: String,
    pub customer: Option<i64>,
    /// The name an issued document was issued to, which a later change of the customer does not change.
    pub customer_name: String,
    pub date: String,
    pub due: String,
    pub series: String,
    pub notes: String,
    pub lines: Vec<LineForm>,
    pub quote_id: Option<i64>,
    pub invoice_id: Option<i64>,
    pub made_invoice_id: Option<i64>,
    pub credit_note_ids: Vec<i64>,
    /// The last totals that could be worked out.
    pub totals: Totals,
    /// The user pressed Issue and is asked to confirm.
    pub confirm_issue: bool,
    pub error: String,
}

impl DocForm {
    pub fn new(kind: DocKind, customer: Option<i64>) -> Self {
        DocForm {
            id: None,
            kind,
            status: Status::Draft,
            label: String::new(),
            customer,
            customer_name: String::new(),
            date: fmt_date(db::today()),
            due: String::new(),
            series: String::new(),
            notes: String::new(),
            lines: vec![LineForm { quantity: fmt_decimal(1000, QUANTITY_PLACES), ..Default::default() }],
            quote_id: None,
            invoice_id: None,
            made_invoice_id: None,
            credit_note_ids: Vec::new(),
            totals: Totals::default(),
            confirm_issue: false,
            error: String::new(),
        }
    }

    pub fn of(d: &Document) -> Self {
        DocForm {
            id: Some(d.id),
            kind: d.kind,
            status: d.status,
            label: d.label.clone(),
            customer: Some(d.customer_id),
            customer_name: d.customer.clone(),
            date: fmt_date(d.date),
            due: d.due_date.map(fmt_date).unwrap_or_default(),
            series: d.series.clone(),
            notes: d.notes.clone(),
            lines: d.lines.iter().map(|l| LineForm::of(&l.line)).collect(),
            quote_id: d.quote_id,
            invoice_id: d.invoice_id,
            made_invoice_id: d.made_invoice_id,
            credit_note_ids: d.credit_note_ids.clone(),
            totals: d.totals.clone(),
            confirm_issue: false,
            error: String::new(),
        }
    }

    /// Issued, or a quote that became an invoice: shown, not typed.
    pub fn read_only(&self) -> bool {
        self.status == Status::Issued || self.made_invoice_id.is_some()
    }

    pub fn read(&self) -> Result<DocDraft> {
        let date = parse_date(&self.date).ok_or_else(|| anyhow!(tr("the date is not valid")))?;
        let due_date = match self.due.trim() {
            "" => None,
            t => Some(parse_date(t).ok_or_else(|| anyhow!(tr("the due date is not valid")))?),
        };
        Ok(DocDraft {
            customer_id: self.customer.ok_or_else(|| anyhow!(tr("choose the customer")))?,
            series: self.series.clone(),
            date,
            due_date,
            notes: self.notes.clone(),
            lines: self.lines.iter().filter(|l| !l.is_blank()).map(LineForm::read).collect::<Result<_>>()?,
        })
    }

    /// Writes the document, new or changed; returns its id.
    pub fn save(&self, db: &Db) -> Result<i64> {
        let d = self.read()?;
        match self.id {
            Some(id) => db.update_document(id, &d).map(|_| id),
            None if self.kind == DocKind::Quote => db.create_quote(&d),
            None => db.create_invoice(&d),
        }
    }

    fn title(&self) -> String {
        match (self.id, self.label.is_empty()) {
            (None, _) => match self.kind {
                DocKind::Quote => tr("New quote").to_string(),
                DocKind::Invoice => tr("New invoice").to_string(),
                DocKind::CreditNote => tr("New credit note").to_string(),
            },
            (Some(_), true) => trf("{kind}, draft", &[("kind", &self.kind.label())]),
            (Some(_), false) => trf("{kind} {id}", &[("kind", &self.kind.label()), ("id", &self.label)]),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct CustomerForm {
    pub customer: Customer,
    pub error: String,
}

#[derive(Clone, Debug, Default)]
pub struct ItemForm {
    pub id: i64,
    pub name: String,
    pub unit: String,
    pub price: String,
    pub tax: String,
    pub category: Option<i64>,
    pub error: String,
}

impl ItemForm {
    fn of(i: &Item) -> Self {
        ItemForm {
            id: i.id,
            name: i.name.clone(),
            unit: i.unit.clone(),
            price: fmt_plain(i.unit_price),
            tax: fmt_decimal(i.tax_rate, RATE_PLACES),
            category: i.category_id,
            error: String::new(),
        }
    }

    pub fn read(&self) -> Result<Item> {
        let tax = match self.tax.trim() {
            "" => 0,
            t => parse_decimal(t, RATE_PLACES).ok_or_else(|| {
                anyhow!(trf("\"{value}\" is not a valid {name}", &[("value", &t), ("name", &tr("tax rate"))]))
            })?,
        };
        Ok(Item {
            id: self.id,
            name: self.name.clone(),
            unit: self.unit.clone(),
            unit_price: if self.price.trim().is_empty() { 0 } else { parse_amount(&self.price)? },
            tax_rate: tax,
            category_id: self.category,
            category: String::new(),
        })
    }
}

/// The documents, the customers and the items, as read.
pub type Read = (Vec<DocSummary>, Vec<Customer>, Vec<Item>);

/// What the screen shows, read again when the data changes.
#[derive(Default)]
pub struct SalesState {
    pub tab: Tab,
    pub read: Option<std::result::Result<Read, String>>,
    pub form: Option<DocForm>,
    pub customer: Option<CustomerForm>,
    pub item: Option<ItemForm>,
    /// Invoices read from the files of an invoicing service, waiting to be imported.
    pub import: Option<ImportForm>,
    /// A document that could not be opened.
    pub error: String,
}

/// The electronic invoices of a file, shown as they would be imported before anything is written.
#[derive(Clone, Debug)]
pub struct ImportForm {
    pub path: std::path::PathBuf,
    /// What the file holds, or why it cannot be read.
    pub invoices: std::result::Result<Vec<EInvoice>, String>,
    /// The income category of the fees, and the one of the pension fund contribution (none: the same).
    pub category: Option<i64>,
    pub fund: Option<i64>,
    /// What an import would do with the categories chosen, or why it cannot.
    pub preview: Option<std::result::Result<Vec<ImportedInvoice>, String>>,
}

impl ImportForm {
    /// Reads the file at `path`: one invoice, or a ZIP of them.
    pub fn open(path: std::path::PathBuf, category: Option<i64>) -> Self {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let invoices = einvoice::read_file(&path)
            .and_then(|bytes| einvoice::read_bytes(&name, &bytes))
            .map_err(|e| format!("{e:#}"));
        ImportForm { path, invoices, category, fund: None, preview: None }
    }

    /// Imports the invoices into `db`, or only says what would happen when `dry_run`.
    fn run(&self, db: &Db, dry_run: bool) -> Result<Vec<ImportedInvoice>> {
        let invoices = self.invoices.clone().map_err(|e| anyhow!(e))?;
        let category = self.category.ok_or_else(|| anyhow!(tr("choose the income category of the invoices")))?;
        db.import_einvoices(invoices, category, self.fund, dry_run)
    }
}

/// What a button of the form asked for, done once the form is drawn.
enum Action {
    Open(i64),
    Save,
    Issue,
    Invoice,
    Credit,
    Duplicate,
    Delete,
    Status(Status),
    Close,
}

/// The first income category, for a new line.
fn first_income(cats: &[Category]) -> Option<i64> {
    cats.iter().find(|c| c.is_income).map(|c| c.id)
}

fn status_color(s: Status) -> egui::Color32 {
    match s {
        Status::Issued | Status::Accepted => pal().green,
        Status::Declined => pal().red,
        Status::Sent => pal().blue,
        Status::Draft => pal().muted,
    }
}

impl App {
    pub(crate) fn sales_view(&mut self, ui: &mut Ui) {
        if self.sales.read.is_none() {
            let read = (|| -> Result<_> {
                Ok((self.db.documents(&DocFilter::default())?, self.db.customers()?, self.db.sale_items()?))
            })();
            self.sales.read = Some(read.map_err(|e| format!("{e:#}")));
        }
        let (docs, customers, items) = match self.sales.read.clone() {
            Some(Ok(r)) => r,
            Some(Err(e)) => {
                ui.label(
                    RichText::new(trf("The quotes and invoices cannot be read: {error}", &[("error", &e)]))
                        .color(pal().red),
                );
                if ui.link(tr("Try again")).clicked() {
                    self.sales.read = None;
                }
                return;
            }
            None => return,
        };
        ui.horizontal(|ui| {
            for t in Tab::ALL {
                if ui.selectable_label(self.sales.tab == t && self.sales.form.is_none(), t.label()).clicked() {
                    self.sales.tab = t;
                    self.sales.form = None;
                }
            }
            ui.add_space(16.0);
            let customer = customers.first().map(|c| c.id);
            if primary_button(ui, tr("+ Quote")).clicked() {
                self.sales.form = Some(self.new_form(DocKind::Quote, customer));
            }
            if ui.button(tr("+ Invoice")).clicked() {
                self.sales.form = Some(self.new_form(DocKind::Invoice, customer));
            }
            if self.sales.tab == Tab::Invoices
                && self.sales.form.is_none()
                && ui.button(tr("Import electronic invoices…")).clicked()
                && let Some(path) =
                    rfd::FileDialog::new().add_filter(tr("Electronic invoices"), &["xml", "zip"]).pick_file()
            {
                self.sales.import = Some(ImportForm::open(path, first_income(&self.categories)));
            }
        });
        self.sales.close_hidden();
        ui.add_space(10.0);
        if !self.sales.error.is_empty() {
            ui.label(RichText::new(&self.sales.error).color(pal().red));
        }
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            if self.sales.form.is_some() {
                self.doc_form(ui, &customers, &items);
                return;
            }
            match self.sales.tab {
                Tab::Quotes => self.doc_list(ui, &docs, true),
                Tab::Invoices => {
                    if self.sales.import.is_some() {
                        self.import_card(ui);
                        ui.add_space(10.0);
                    }
                    self.doc_list(ui, &docs, false)
                }
                Tab::Customers => self.customers_tab(ui, &customers),
                Tab::Items => self.items_tab(ui, &items),
            }
        });
    }

    /// The invoices of a file of the invoicing service, as they would be imported, with the categories they go to.
    fn import_card(&mut self, ui: &mut Ui) {
        let Some(form) = self.sales.import.as_mut() else { return };
        if form.preview.is_none() {
            form.preview = Some(form.run(&self.db, true).map_err(|e| format!("{e:#}")));
        }
        let incomes: Vec<Category> = self.categories.iter().filter(|c| c.is_income).cloned().collect();
        let mut close = false;
        let mut import = false;
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            small_caps(ui, tr("Import electronic invoices"));
            ui.label(RichText::new(form.path.display().to_string()).color(pal().muted));
            ui.add_space(6.0);
            let mut changed = false;
            egui::Grid::new("einvoice_categories").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                ui.label(tr("Category of the fees"));
                changed |= category_combo(ui, "einvoice_category", &incomes, &mut form.category, tr("(choose)"));
                ui.end_row();
                ui.label(tr("Category of the pension fund contribution"));
                changed |= category_combo(ui, "einvoice_fund", &incomes, &mut form.fund, tr("same as the fees"));
                ui.end_row();
            });
            if changed {
                form.preview = None;
            }
            ui.add_space(6.0);
            let mut new = 0;
            match &form.preview {
                Some(Ok(rows)) => {
                    egui::Grid::new("einvoice_rows").num_columns(5).striped(true).spacing([14.0, 4.0]).show(ui, |ui| {
                        for r in rows {
                            ui.label(&r.number_text);
                            ui.label(fmt_date(r.date));
                            ui.label(&r.customer);
                            ui.label(fmt_eur(r.total));
                            if r.outcome == "present" {
                                ui.label(RichText::new(tr("in the books already")).color(pal().muted));
                            } else {
                                new += 1;
                                ui.label(RichText::new(tr("to import")).color(pal().green));
                            }
                            ui.end_row();
                        }
                    });
                }
                Some(Err(e)) => {
                    ui.label(RichText::new(e).color(pal().red));
                }
                None => {}
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let label = trn(new, "Import {n} invoice", "Import {n} invoices");
                if ui.add_enabled(new > 0, egui::Button::new(label)).clicked() {
                    import = true;
                }
                if ui.button(tr("Close")).clicked() {
                    close = true;
                }
            });
        });
        if import {
            let r = form.run(&self.db, false).map(|rows| {
                let new = rows.iter().filter(|r| r.outcome == "new").count();
                trn(new, "{n} invoice imported", "{n} invoices imported")
            });
            match r {
                Ok(m) => {
                    self.sales.import = None;
                    self.sales.read = None;
                    self.act(ui, Ok(m));
                }
                Err(e) => {
                    form.preview = Some(Err(format!("{e:#}")));
                }
            }
        } else if close {
            self.sales.import = None;
        }
    }

    fn new_form(&self, kind: DocKind, customer: Option<i64>) -> DocForm {
        let mut f = DocForm::new(kind, customer);
        if let Some(l) = f.lines.first_mut() {
            l.category = first_income(&self.categories);
        }
        f
    }

    fn doc_list(&mut self, ui: &mut Ui, docs: &[DocSummary], quotes: bool) {
        let shown: Vec<&DocSummary> = docs.iter().filter(|d| (d.kind == DocKind::Quote) == quotes).collect();
        let mut open = None;
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            if shown.is_empty() {
                let text = if quotes {
                    tr("No quotes yet. Add the customers, then write a quote with + Quote.")
                } else {
                    tr("No invoices yet: make one from an accepted quote, or with + Invoice.")
                };
                ui.label(RichText::new(text).color(pal().muted));
                return;
            }
            egui::Grid::new(("sales", quotes)).striped(true).num_columns(6).spacing([18.0, 8.0]).show(ui, |ui| {
                for h in [tr("Number"), tr("Date"), tr("Customer"), tr("Total"), tr("Status"), ""] {
                    small_caps(ui, h);
                }
                ui.end_row();
                for d in shown {
                    let number = match (d.label.is_empty(), d.kind) {
                        (true, _) => tr("draft").to_string(),
                        (false, DocKind::CreditNote) => trf("{kind} {id}", &[("kind", &tr("CN")), ("id", &d.label)]),
                        (false, _) => d.label.clone(),
                    };
                    let row = ui.add(egui::Label::new(RichText::new(number).strong()).sense(egui::Sense::click()));
                    ui.label(fmt_date(d.date));
                    ui.label(&d.customer);
                    let total = if d.kind == DocKind::CreditNote { -d.total } else { d.total };
                    ui.label(fmt_eur(total));
                    let status = match d.made_invoice_id {
                        Some(_) => tr("Invoiced"),
                        None => d.status.label(),
                    };
                    ui.label(RichText::new(status).color(status_color(d.status)));
                    if ui.small_button(tr("Open")).clicked() || row.clicked() {
                        open = Some(d.id);
                    }
                    ui.end_row();
                }
            });
        });
        if let Some(id) = open {
            self.open_document(id);
        }
    }

    pub(crate) fn open_document(&mut self, id: i64) {
        match self.db.document(id) {
            Ok(d) => {
                self.sales.error.clear();
                self.sales.tab = if d.kind == DocKind::Quote { Tab::Quotes } else { Tab::Invoices };
                self.sales.form = Some(DocForm::of(&d));
            }
            Err(e) => self.sales.error = error_text(&e),
        }
    }

    fn doc_form(&mut self, ui: &mut Ui, customers: &[Customer], items: &[Item]) {
        let cats = self.categories.clone();
        let Some(mut f) = self.sales.form.take() else { return };
        let mut action = None;
        let locked = f.read_only();
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if ui.link(tr("⬅ All documents")).clicked() {
                    action = Some(Action::Close);
                }
                ui.add_space(12.0);
                ui.label(RichText::new(f.title()).size(17.0).strong());
                ui.label(RichText::new(f.status.label()).color(status_color(f.status)));
            });
            if let Some(q) = f.quote_id
                && ui.link(tr("Made from a quote: open it")).clicked()
            {
                action = Some(Action::Open(q));
            }
            if let Some(inv) = f.invoice_id
                && ui.link(tr("Corrects an invoice: open it")).clicked()
            {
                action = Some(Action::Open(inv));
            }
            if let Some(inv) = f.made_invoice_id
                && ui.link(tr("This quote became an invoice: open it")).clicked()
            {
                action = Some(Action::Open(inv));
            }
            for id in f.credit_note_ids.clone() {
                if ui.link(trf("Credit note {id}: open it", &[("id", &id)])).clicked() {
                    action = Some(Action::Open(id));
                }
            }
            ui.add_space(6.0);
            ui.add_enabled_ui(!locked, |ui| {
                egui::Grid::new("doc_head").num_columns(4).spacing([12.0, 6.0]).show(ui, |ui| {
                    ui.label(tr("Customer"));
                    let name = if locked && !f.customer_name.is_empty() {
                        f.customer_name.clone()
                    } else {
                        f.customer
                            .and_then(|c| customers.iter().find(|x| x.id == c))
                            .map(|c| c.name.clone())
                            .unwrap_or_else(|| tr("choose…").to_string())
                    };
                    ui.add_enabled_ui(f.kind != DocKind::CreditNote, |ui| {
                        egui::ComboBox::from_id_salt("doc_customer").selected_text(name).width(240.0).show_ui(
                            ui,
                            |ui| {
                                for c in customers {
                                    ui.selectable_value(&mut f.customer, Some(c.id), &c.name);
                                }
                            },
                        );
                    });
                    ui.label(tr("Date"));
                    ui.add(egui::TextEdit::singleline(&mut f.date).desired_width(100.0));
                    ui.end_row();
                    ui.label(tr("Series"));
                    ui.add_enabled_ui(f.kind != DocKind::Quote || f.id.is_none(), |ui| {
                        ui.add(egui::TextEdit::singleline(&mut f.series).desired_width(80.0))
                            .on_hover_text(tr("Optional: each series is numbered from 1 every year"));
                    });
                    ui.label(tr("Due date"));
                    ui.add(egui::TextEdit::singleline(&mut f.due).desired_width(100.0).hint_text(tr("none")));
                    ui.end_row();
                });
                if customers.is_empty() {
                    ui.label(RichText::new(tr("Add a customer first, in Customers.")).color(pal().amber));
                }
                ui.add_space(8.0);
                lines_grid(ui, &mut f, &cats, items);
                ui.add_space(6.0);
                ui.label(tr("Notes"));
                ui.add(egui::TextEdit::multiline(&mut f.notes).desired_rows(2).desired_width(f32::INFINITY));
            });
            // The totals as typed, or the last ones that could be worked out.
            let typed: Option<Vec<DocLine>> = f.lines.iter().filter(|l| !l.is_blank()).map(|l| l.read().ok()).collect();
            if let Some(t) = typed.and_then(|l| totals(&l).ok()) {
                f.totals = t;
            }
            ui.add_space(6.0);
            ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| {
                ui.label(trf("Before tax: {amount}", &[("amount", &fmt_eur(f.totals.net))]));
                for t in f.totals.taxes.iter().filter(|t| t.tax != 0) {
                    let rate = fmt_decimal(t.tax_rate, RATE_PLACES);
                    ui.label(trf(
                        "Tax {rate}% on {base}: {amount}",
                        &[("rate", &rate), ("base", &fmt_eur(t.net)), ("amount", &fmt_eur(t.tax))],
                    ));
                }
                ui.label(
                    RichText::new(trf("Total: {amount}", &[("amount", &fmt_eur(f.totals.total))])).size(17.0).strong(),
                );
            });
            ui.add_space(8.0);
            if !f.error.is_empty() {
                ui.label(RichText::new(&f.error).color(pal().red));
            }
            if f.confirm_issue {
                ui.label(
                    RichText::new(tr(
                        "Once issued it takes the next number and its entry is posted: it can no longer be changed or deleted, only corrected with a credit note.",
                    ))
                    .color(pal().amber),
                );
                ui.horizontal(|ui| {
                    if primary_button(ui, tr("Issue")).clicked() {
                        action = Some(Action::Issue);
                    }
                    if ui.button(tr("Cancel")).clicked() {
                        f.confirm_issue = false;
                    }
                });
                return;
            }
            ui.horizontal(|ui| {
                if !locked && primary_button(ui, tr("Save")).clicked() {
                    action = Some(Action::Save);
                }
                match f.kind {
                    DocKind::Quote if f.made_invoice_id.is_none() => {
                        ui.label(tr("Status"));
                        let mut s = f.status;
                        egui::ComboBox::from_id_salt("quote_status").selected_text(s.label()).show_ui(ui, |ui| {
                            for x in Status::QUOTE {
                                ui.selectable_value(&mut s, x, x.label());
                            }
                        });
                        if s != f.status {
                            action = Some(Action::Status(s));
                        }
                        if ui
                            .add_enabled(f.status != Status::Declined, egui::Button::new(tr("Make the invoice")))
                            .on_hover_text(tr("A draft invoice with these lines, dated today"))
                            .clicked()
                        {
                            action = Some(Action::Invoice);
                        }
                    }
                    DocKind::Invoice | DocKind::CreditNote if f.status != Status::Issued => {
                        if ui.button(tr("Issue…")).clicked() {
                            f.confirm_issue = true;
                        }
                    }
                    DocKind::Invoice => {
                        let credit = ui
                            .button(tr("Credit note…"))
                            .on_hover_text(tr("A draft credit note with the lines of the invoice"));
                        if credit.clicked() {
                            action = Some(Action::Credit);
                        }
                    }
                    _ => {}
                }
                if f.kind != DocKind::CreditNote
                    && f.id.is_some()
                    && ui
                        .button(tr("Duplicate"))
                        .on_hover_text(tr("A new copy with the same customer and lines, dated today"))
                        .clicked()
                {
                    action = Some(Action::Duplicate);
                }
                if !locked && f.id.is_some() && ui.button(RichText::new(tr("🗑 Delete")).color(pal().red)).clicked() {
                    action = Some(Action::Delete);
                }
            });
        });
        self.sales.form = Some(f);
        if let Some(a) = action {
            self.form_action(ui, a);
        }
    }

    /// Does what a button of the form asked; an error stays in the form.
    fn form_action(&mut self, ui: &Ui, a: Action) {
        let Some(f) = self.sales.form.clone() else { return };
        // The id a new document took when it was saved, kept when what follows fails, so that it is not saved twice.
        let saved = std::cell::Cell::new(None);
        let save = |f: &DocForm| -> Result<i64> {
            let id = f.save(&self.db)?;
            saved.set(Some(id));
            Ok(id)
        };
        let done = (|| -> Result<(Option<i64>, String)> {
            Ok(match a {
                Action::Close => (None, String::new()),
                Action::Open(id) => (Some(id), String::new()),
                Action::Save => (Some(f.save(&self.db)?), tr("Document saved").to_string()),
                Action::Status(s) => {
                    let id = save(&f)?;
                    self.db.set_quote_status(id, s)?;
                    (Some(id), s.label().to_string())
                }
                Action::Issue => {
                    let id = save(&f)?;
                    let d = self.db.issue_document(id)?;
                    let message = trf("{kind} {id} issued", &[("kind", &d.kind.label()), ("id", &d.label)]);
                    (Some(id), message)
                }
                Action::Invoice => {
                    let id = save(&f)?;
                    let inv = self.db.invoice_from_quote(id, db::today(), false)?;
                    (Some(inv), tr("Draft invoice written: check it, then issue it").to_string())
                }
                Action::Credit => {
                    let id = f.id.ok_or_else(|| anyhow!(tr("the invoice is not saved")))?;
                    // Not before the invoice, whose date may be ahead of today.
                    let date = self.db.document(id)?.date.max(db::today());
                    let note = self.db.credit_note_for(id, date)?;
                    (Some(note), tr("Draft credit note written: change the lines to credit part of it").to_string())
                }
                Action::Duplicate => {
                    // What is on screen is copied: a document that can still change is saved first.
                    let id = if f.read_only() {
                        f.id.ok_or_else(|| anyhow!(tr("the document is not saved")))?
                    } else {
                        save(&f)?
                    };
                    let copy = self.db.duplicate_document(id, db::today())?;
                    (Some(copy), tr("Copy written: check it and change what differs").to_string())
                }
                Action::Delete => {
                    if let Some(id) = f.id {
                        self.db.delete_document(id)?;
                    }
                    (None, tr("Deleted").to_string())
                }
            })
        })();
        match done {
            Ok((open, message)) => {
                self.act(ui, Ok(message));
                self.sales.form = None;
                if let Some(id) = open {
                    self.open_document(id);
                }
            }
            Err(e) => {
                if saved.get().is_some() {
                    self.sales.read = None;
                }
                if let Some(f) = self.sales.form.as_mut() {
                    f.error = error_text(&e);
                    f.confirm_issue = false;
                    if let Some(id) = saved.get() {
                        f.id = Some(id);
                    }
                }
            }
        }
    }

    fn customers_tab(&mut self, ui: &mut Ui, customers: &[Customer]) {
        let mut close = false;
        let mut save = false;
        let mut delete = None;
        ui.horizontal_top(|ui| {
            card(ui, |ui| {
                ui.set_width(320.0);
                if customers.is_empty() {
                    ui.label(RichText::new(tr("No customers yet.")).color(pal().muted));
                }
                for c in customers {
                    let chosen = self.sales.customer.as_ref().is_some_and(|f| f.customer.id == c.id);
                    if ui.selectable_label(chosen, &c.name).clicked() {
                        self.sales.customer = Some(CustomerForm { customer: c.clone(), error: String::new() });
                    }
                }
                ui.add_space(6.0);
                if ui.button(tr("+ Customer")).clicked() {
                    self.sales.customer = Some(CustomerForm::default());
                }
            });
            if let Some(f) = self.sales.customer.as_mut() {
                card(ui, |ui| {
                    ui.set_width(ui.available_width().min(520.0));
                    let c = &mut f.customer;
                    egui::Grid::new("customer_form").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                        for (label, value) in [
                            (tr("Name"), &mut c.name),
                            (tr("VAT number"), &mut c.vat_number),
                            (tr("Tax code"), &mut c.tax_code),
                            (tr("Email"), &mut c.email),
                        ] {
                            ui.label(label);
                            ui.add(egui::TextEdit::singleline(value).desired_width(320.0));
                            ui.end_row();
                        }
                        ui.label(tr("Address"));
                        ui.add(egui::TextEdit::multiline(&mut c.address).desired_rows(3).desired_width(320.0));
                        ui.end_row();
                        ui.label(tr("Notes"));
                        ui.add(egui::TextEdit::multiline(&mut c.notes).desired_rows(2).desired_width(320.0));
                        ui.end_row();
                    });
                    if !f.error.is_empty() {
                        ui.label(RichText::new(&f.error).color(pal().red));
                    }
                    ui.horizontal(|ui| {
                        if primary_button(ui, tr("Save")).clicked() {
                            save = true;
                        }
                        if ui.button(tr("Close")).clicked() {
                            close = true;
                        }
                        if c.id != 0 && ui.button(RichText::new(tr("🗑 Delete")).color(pal().red)).clicked() {
                            delete = Some(c.id);
                        }
                    });
                });
            }
        });
        if close {
            self.sales.customer = None;
        }
        if save && let Some(f) = self.sales.customer.clone() {
            match self.db.save_customer(&f.customer) {
                Ok(id) => {
                    self.act(ui, Ok(tr("Customer saved").to_string()));
                    self.sales.customer =
                        self.db.customer(id).ok().map(|customer| CustomerForm { customer, error: String::new() });
                }
                Err(e) => {
                    if let Some(f) = self.sales.customer.as_mut() {
                        f.error = error_text(&e);
                    }
                }
            }
        }
        if let Some(id) = delete {
            match self.db.delete_customer(id) {
                Ok(()) => {
                    self.sales.customer = None;
                    self.act(ui, Ok(tr("Customer deleted").to_string()));
                }
                Err(e) => {
                    if let Some(f) = self.sales.customer.as_mut() {
                        f.error = error_text(&e);
                    }
                }
            }
        }
    }

    fn items_tab(&mut self, ui: &mut Ui, items: &[Item]) {
        let cats = self.categories.clone();
        let mut close = false;
        let mut save = false;
        let mut delete = None;
        ui.horizontal_top(|ui| {
            card(ui, |ui| {
                ui.set_width(320.0);
                if items.is_empty() {
                    ui.label(
                        RichText::new(tr("No items yet: they fill the lines of quotes and invoices."))
                            .color(pal().muted),
                    );
                }
                for i in items {
                    let chosen = self.sales.item.as_ref().is_some_and(|f| f.id == i.id);
                    let text = format!("{}  ·  {}", i.name, fmt_eur(i.unit_price));
                    if ui.selectable_label(chosen, text).clicked() {
                        self.sales.item = Some(ItemForm::of(i));
                    }
                }
                ui.add_space(6.0);
                if ui.button(tr("+ Item")).clicked() {
                    self.sales.item = Some(ItemForm { category: first_income(&cats), ..Default::default() });
                }
            });
            if let Some(f) = self.sales.item.as_mut() {
                card(ui, |ui| {
                    ui.set_width(ui.available_width().min(520.0));
                    egui::Grid::new("item_form").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                        ui.label(tr("Name"));
                        ui.add(egui::TextEdit::singleline(&mut f.name).desired_width(320.0));
                        ui.end_row();
                        ui.label(tr("Unit"));
                        ui.add(egui::TextEdit::singleline(&mut f.unit).desired_width(80.0).hint_text(tr("h, pcs…")));
                        ui.end_row();
                        ui.label(tr("Price before tax"));
                        ui.add(egui::TextEdit::singleline(&mut f.price).desired_width(120.0));
                        ui.end_row();
                        ui.label(tr("Tax rate %"));
                        ui.add(egui::TextEdit::singleline(&mut f.tax).desired_width(60.0));
                        ui.end_row();
                        ui.label(tr("Category"));
                        category_combo(ui, "item_category", &cats, &mut f.category, tr("(none)"));
                        ui.end_row();
                    });
                    if !f.error.is_empty() {
                        ui.label(RichText::new(&f.error).color(pal().red));
                    }
                    ui.horizontal(|ui| {
                        if primary_button(ui, tr("Save")).clicked() {
                            save = true;
                        }
                        if ui.button(tr("Close")).clicked() {
                            close = true;
                        }
                        if f.id != 0 && ui.button(RichText::new(tr("🗑 Delete")).color(pal().red)).clicked() {
                            delete = Some(f.id);
                        }
                    });
                });
            }
        });
        if close {
            self.sales.item = None;
        }
        if save && let Some(f) = self.sales.item.clone() {
            match f.read().and_then(|i| self.db.save_sale_item(&i)) {
                Ok(id) => {
                    self.act(ui, Ok(tr("Item saved").to_string()));
                    self.sales.item = self.db.find_sale_item(&id.to_string()).ok().map(|i| ItemForm::of(&i));
                }
                Err(e) => {
                    if let Some(f) = self.sales.item.as_mut() {
                        f.error = error_text(&e);
                    }
                }
            }
        }
        if let Some(id) = delete {
            let r = self.db.delete_sale_item(id).map(|_| tr("Item deleted").to_string());
            self.sales.item = None;
            self.act(ui, r);
        }
    }
}

/// The lines of a document: one row each, with its amount, and a row to add one or an item.
fn lines_grid(ui: &mut Ui, f: &mut DocForm, cats: &[Category], items: &[Item]) {
    let locked = f.read_only();
    let mut remove = None;
    egui::Grid::new("doc_lines").striped(true).num_columns(9).spacing([8.0, 4.0]).show(ui, |ui| {
        for h in [
            tr("Description"),
            tr("Quantity"),
            tr("Unit"),
            tr("Price"),
            tr("Discount %"),
            tr("Tax %"),
            tr("Category"),
            tr("Amount"),
            "",
        ] {
            small_caps(ui, h);
        }
        ui.end_row();
        for (i, l) in f.lines.iter_mut().enumerate() {
            let field = |ui: &mut Ui, text: &mut String, width: f32| {
                ui.add_sized([width, 22.0], egui::TextEdit::singleline(text));
            };
            field(ui, &mut l.description, 240.0);
            field(ui, &mut l.quantity, 56.0);
            field(ui, &mut l.unit, 40.0);
            field(ui, &mut l.price, 90.0);
            field(ui, &mut l.discount, 48.0);
            field(ui, &mut l.tax, 48.0);
            ui.push_id(("line_category", i), |ui| {
                category_combo(ui, &format!("line_category_{i}"), cats, &mut l.category, tr("(choose)"));
            });
            match l.read().and_then(|x| line_net(&x)) {
                Ok(net) => ui.label(fmt_eur(net)),
                Err(_) => ui.label(RichText::new("—").color(pal().red)),
            };
            if !locked && ui.small_button("🗑").on_hover_text(tr("Remove the line")).clicked() {
                remove = Some(i);
            }
            ui.end_row();
        }
    });
    if let Some(i) = remove {
        f.lines.remove(i);
    }
    if locked {
        return;
    }
    ui.horizontal(|ui| {
        if ui.button(tr("+ Line")).clicked() {
            let category = f.lines.last().and_then(|l| l.category).or_else(|| first_income(cats));
            let tax = f.lines.last().map(|l| l.tax.clone()).unwrap_or_default();
            f.lines.push(LineForm {
                quantity: fmt_decimal(1000, QUANTITY_PLACES),
                tax,
                category,
                ..Default::default()
            });
        }
        if !items.is_empty() {
            let mut chosen: Option<&Item> = None;
            egui::ComboBox::from_id_salt("add_item").selected_text(tr("+ From an item…")).show_ui(ui, |ui| {
                for i in items {
                    if ui.selectable_label(false, &i.name).clicked() {
                        chosen = Some(i);
                    }
                }
            });
            if let Some(i) = chosen {
                // An empty first line is taken by the item.
                if f.lines.len() == 1 && f.lines.first().is_some_and(LineForm::is_blank) {
                    f.lines.clear();
                }
                f.lines.push(LineForm::of_item(i));
            }
        }
    });
}

#[cfg(test)]
mod tests;
