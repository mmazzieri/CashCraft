//! The menu bar at the top of the window: the data file, import and export, options and help (#93), and the
//! windows it opens that have no other place (Options, About).

use crate::gui::{App, LANGUAGES, Theme, View, error_text, language_name, pal, primary_button};
use cashcraft_engine::db::TxFilter;
use cashcraft_engine::i18n::{tr, trf, trn};
use egui::{Id, Key, KeyboardShortcut, Modifiers, RichText, Ui, Vec2};

/// A window opened from the menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuWindow {
    Options,
    About,
    /// The help, at a page (#97).
    Help(crate::help::Topic),
}

const OPEN: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::O);
const IMPORT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::I);
const OPTIONS: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Comma);
const HELP: KeyboardShortcut = KeyboardShortcut::new(Modifiers::NONE, Key::F1);
const QUIT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Q);
const NEW_TX: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::N);
const NEW_ENTRY: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::J);
const RECONCILE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::R);

/// Where the code is, said in About.
const SOURCE: &str = "https://github.com/mmazzieri/CashCraft";

/// A menu item with its shortcut written beside it, as this computer writes it.
fn item(ui: &mut Ui, enabled: bool, text: &str, keys: Option<KeyboardShortcut>) -> bool {
    hinted(ui, enabled, text, keys, None)
}

/// [`item`] with a line that says more when the pointer rests on it.
fn hinted(ui: &mut Ui, enabled: bool, text: &str, keys: Option<KeyboardShortcut>, hint: Option<&str>) -> bool {
    let mut button = egui::Button::new(text);
    if let Some(k) = keys {
        button = button.shortcut_text(ui.ctx().format_shortcut(&k));
    }
    let response = ui.add_enabled(enabled, button);
    let response = match hint {
        Some(h) => response.on_hover_text(h).on_disabled_hover_text(h),
        None => response,
    };
    response.clicked()
}

impl App {
    /// The menu bar, across the whole width of the window above the sidebar.
    pub fn menu_bar(&mut self, ui: &mut Ui) {
        egui::Panel::top("menu bar")
            .frame(egui::Frame::new().fill(pal().sidebar).inner_margin(egui::Margin::symmetric(8, 2)))
            .show(ui, |ui| {
                egui::MenuBar::new().ui(ui, |ui| {
                    ui.menu_button(tr("File"), |ui| self.file_menu(ui));
                    ui.menu_button(tr("Edit"), |ui| self.edit_menu(ui));
                    ui.menu_button(tr("View"), |ui| self.view_menu(ui));
                    ui.menu_button(tr("Help"), |ui| self.help_menu(ui));
                });
            });
    }

    fn file_menu(&mut self, ui: &mut Ui) {
        // A file in memory (trial data, a picture) has no folder to be opened from or kept in.
        let files = self.file.home.is_some() && !self.editing();
        let on_disk = files && self.db.path.is_some();
        if item(ui, files, tr("📂 Open a data file…"), Some(OPEN))
            && let Some(p) = rfd::FileDialog::new().add_filter("CashCraft", &["db", "sqlite", "cashcraft"]).pick_file()
        {
            self.open_file(p);
        }
        let save = hinted(
            ui,
            on_disk,
            tr("Save in another folder…"),
            None,
            Some(tr("A complete copy is put in the folder you choose, checked, and used from then on.")),
        );
        let movable = on_disk && !self.is_shared();
        let moving = hinted(
            ui,
            movable,
            tr("Move to another folder…"),
            None,
            Some(tr("The same, then the old file is removed. A file used through a private copy stays where it is.")),
        );
        if (save || moving)
            && let Some(home) = self.file.home.clone()
            && let Some(folder) = rfd::FileDialog::new().pick_folder()
        {
            self.keep_in(&home, folder, moving);
        }
        if item(ui, files, tr("Status of the data file and synchronisation…"), None) {
            self.open_file_window();
        }
        ui.separator();
        if item(ui, true, tr("⬇ Import a bank statement…"), Some(IMPORT)) {
            self.open_import(None);
        }
        let account = match self.view {
            View::Register(a) => a,
            _ => None,
        };
        let export = match account {
            Some(_) => tr("Export this account's transactions to CSV…"),
            None => tr("Export all transactions to CSV…"),
        };
        if item(ui, true, export, None) {
            self.export_csv(ui, account);
        }
        ui.separator();
        if item(ui, true, tr("⚙ Options…"), Some(OPTIONS)) {
            self.menu_window = Some(MenuWindow::Options);
        }
        ui.separator();
        if item(ui, true, tr("Quit"), Some(QUIT)) {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn edit_menu(&mut self, ui: &mut Ui) {
        if item(ui, true, tr("+ New transaction…"), Some(NEW_TX)) {
            self.open_new_tx();
        }
        if item(ui, true, tr("New journal entry…"), Some(NEW_ENTRY)) {
            self.open_entry();
        }
        if item(ui, true, tr("New account…"), None) {
            self.open_new_account();
        }
        ui.separator();
        let account = match self.view {
            View::Register(Some(a)) => Some(a),
            _ => None,
        };
        if item(ui, account.is_some(), tr("🔒 Reconcile this account"), Some(RECONCILE))
            && let Some(a) = account
        {
            self.go(View::Reconcile(a));
        }
    }

    fn view_menu(&mut self, ui: &mut Ui) {
        let views = [
            (View::Dashboard, tr("Overview")),
            (View::Register(None), tr("All transactions")),
            (View::Reports, tr("Reports")),
            (View::Budget, tr("Budget")),
            (View::Scheduled, tr("Scheduled")),
            (View::Sales, tr("Quotes and invoices")),
            (View::Categories, tr("Categories")),
            (View::Rules, tr("Automatic rules")),
            (View::Ledger, tr("Chart of accounts")),
        ];
        for (view, name) in views {
            if ui.selectable_label(self.view == view, name).clicked() {
                self.go(view);
                ui.close();
            }
        }
    }

    fn help_menu(&mut self, ui: &mut Ui) {
        if item(ui, true, tr("📖 CashCraft Help"), Some(HELP)) {
            self.menu_window = Some(MenuWindow::Help(crate::help::Topic::of_view(self.view)));
        }
        if item(ui, true, tr("Keyboard shortcuts"), None) {
            self.menu_window = Some(MenuWindow::Help(crate::help::Topic::Shortcuts));
        }
        ui.separator();
        let checking = self.updates.as_ref().is_none_or(|u| u.checking());
        if item(ui, !checking, tr("⟳ Check for updates now"), None)
            && let Some(u) = self.updates.as_mut()
        {
            u.check_now(ui.ctx());
        }
        ui.separator();
        if item(ui, true, tr("About CashCraft"), None) {
            self.menu_window = Some(MenuWindow::About);
        }
    }

    /// The shortcuts of the menu that no other place of the window answers: Help, Options and Quit.
    pub(crate) fn menu_shortcuts(&mut self, ui: &mut Ui) {
        if self.dialog.is_some() || self.file.window.is_some() || self.menu_window.is_some() {
            return;
        }
        if ui.input_mut(|i| i.consume_shortcut(&HELP)) {
            self.menu_window = Some(MenuWindow::Help(crate::help::Topic::of_view(self.view)));
        }
        if ui.input_mut(|i| i.consume_shortcut(&OPTIONS)) {
            self.menu_window = Some(MenuWindow::Options);
        }
        if ui.input_mut(|i| i.consume_shortcut(&QUIT)) {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// Writes the transactions of an account, or all of them, to a CSV file the user names.
    fn export_csv(&mut self, ui: &Ui, account: Option<i64>) {
        let name = match account {
            Some(a) => format!("{}.csv", self.account_name(a)),
            None => "cashcraft.csv".to_string(),
        };
        let Some(path) = rfd::FileDialog::new().add_filter("CSV", &["csv"]).set_file_name(name).save_file() else {
            return;
        };
        let filter = TxFilter { account_id: account, ..Default::default() };
        match cashcraft_engine::ops::export_csv(&self.db, &filter, &path) {
            Ok(n) => {
                let count = trn(n, "{n} transaction", "{n} transactions");
                self.notify(ui, trf("{count} written to {path}", &[("count", &count), ("path", &path.display())]));
            }
            Err(e) => self.notify(ui, error_text(&e)),
        }
    }

    /// Options and About, when one is open.
    pub fn menu_windows(&mut self, ctx: &egui::Context) {
        let Some(window) = self.menu_window else { return };
        let mut keep = true;
        let modal = egui::Modal::new(Id::unique("menu window")).show(ctx, |ui| {
            ui.set_min_width(420.0);
            match window {
                MenuWindow::Options => self.options(ui),
                MenuWindow::About => about(ui),
                MenuWindow::Help(topic) => {
                    let chosen = crate::help::show(ui, topic);
                    if chosen != topic {
                        self.menu_window = Some(MenuWindow::Help(chosen));
                    }
                }
            }
            ui.add_space(10.0);
            if primary_button(ui, tr("Close")).clicked() {
                keep = false;
            }
        });
        if !keep || modal.should_close() {
            self.menu_window = None;
        }
    }

    /// Language, theme and updates, which the foot of the sidebar held before #93.
    fn options(&mut self, ui: &mut Ui) {
        ui.heading(tr("Options"));
        ui.add_space(8.0);
        let mut chosen = self.language;
        let mut theme = self.theme;
        ui.horizontal(|ui| {
            crate::views::setting_label(ui, tr("Language"));
            egui::ComboBox::from_id_salt("language").selected_text(language_name(chosen)).show_ui(ui, |ui| {
                for l in LANGUAGES {
                    ui.selectable_value(&mut chosen, l, language_name(l));
                }
            });
        });
        ui.horizontal(|ui| {
            crate::views::setting_label(ui, tr("Theme"));
            egui::ComboBox::from_id_salt("theme").selected_text(theme.name()).show_ui(ui, |ui| {
                for t in Theme::ALL {
                    ui.selectable_value(&mut theme, t, t.name());
                }
            });
        });
        self.updates_setting(ui);
        if chosen != self.language {
            self.choose_language(ui, chosen);
        }
        if theme != self.theme {
            self.choose_theme(ui, theme);
        }
        ui.add_space(4.0);
        ui.label(
            RichText::new(tr("Language and theme are kept in the data file; updates on this computer."))
                .size(11.5)
                .color(pal().muted),
        );
    }
}

/// The program's name, version and commit, licence and where its code is.
fn about(ui: &mut Ui) {
    ui.horizontal(|ui| {
        let logo = crate::views::app_logo(ui.ctx());
        ui.add(egui::Image::new((logo.id(), Vec2::splat(48.0))));
        ui.vertical(|ui| {
            ui.heading(crate::gui::window_title());
            ui.label(
                RichText::new(tr("Personal and small-business finances, on your own computer")).color(pal().muted),
            );
        });
    });
    ui.add_space(8.0);
    ui.label(trf("Free software, licensed {licence}.", &[("licence", &env!("CARGO_PKG_LICENSE"))]));
    ui.hyperlink_to(tr("Source code"), SOURCE);
    ui.add_space(6.0);
    ui.label(
        RichText::new(tr("Works from the terminal (cashcraft-cli --help) and over MCP (cashcraft-cli mcp)"))
            .size(11.5)
            .color(pal().muted),
    );
}
