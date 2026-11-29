//! The data file in the window: its status, other files, synced folders, conflicts. A shared file is read and written
//! by a thread, so that a folder that does not answer never stops the window.

use crate::gui::{App, error_text, pal, primary_button};
use crate::software;
use anyhow::Result;
use cashcraft_engine::i18n::{self, Lang, lang, tr, trf};
use cashcraft_engine::money::fmt_date;
use cashcraft_engine::store::{
    self, Differences, Hold, Home, Kept, Opened, Presence, RENEW, Report, Service, Shared, Status, Use,
};
use cashcraft_engine::{db, demo};
use egui::{Color32, Id, Key, Modifiers, RichText, Ui};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// After the last change, before it is written.
const PAUSE: f64 = 1.0;
/// How often the shared file is looked at.
const LOOK: Duration = Duration::from_secs(3);
const RETRY: Duration = Duration::from_secs(10);
/// How long closing waits for a folder that does not answer. The changes are in the copy anyway.
const LAST: Duration = Duration::from_secs(8);
/// How many differences are drawn.
const SHOWN: usize = 200;

enum Order {
    Now,
    Stop,
    PutBack,
    Recover,
    Dismiss,
    Compare(PathBuf),
}

/// What the thread last saw.
#[derive(Default)]
struct Seen {
    report: Option<std::result::Result<Report, String>>,
    busy: bool,
    others: Vec<String>,
    /// To be told to the user once.
    news: Vec<String>,
    /// Conflict files that were not dismissed, and all other versions.
    conflicts: bool,
    versions: Vec<PathBuf>,
    missing: bool,
    compared: Option<std::result::Result<Differences, String>>,
}

pub struct Syncer {
    orders: mpsc::Sender<Order>,
    stopped: mpsc::Receiver<()>,
    seen: Arc<Mutex<Seen>>,
}

fn locked(m: &Mutex<Seen>) -> MutexGuard<'_, Seen> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Syncer {
    pub fn start(shared: Shared, first: Report, redraw: impl Fn() + Send + 'static) -> Syncer {
        let (orders, receive) = mpsc::channel();
        let (tell, stopped) = mpsc::channel();
        let news = first.news();
        let seen = Arc::new(Mutex::new(Seen { report: Some(Ok(first)), news, ..Default::default() }));
        let shown = seen.clone();
        std::thread::spawn(move || {
            let mut presence = Presence::new(shared.home(), shared.path());
            let (mut renewed, mut looked): (Option<Instant>, Instant) = (None, Instant::now());
            loop {
                if renewed.is_none_or(|t| t.elapsed() >= RENEW) {
                    presence.renew(chrono::Utc::now().timestamp());
                    renewed = Some(Instant::now());
                }
                let others = presence.others(chrono::Utc::now().timestamp(), Instant::now());
                let (conflicts, versions) = (!shared.conflicts().is_empty(), shared.versions());
                let missing = shared.is_missing();
                {
                    let mut s = locked(&shown);
                    (s.others, s.conflicts, s.versions, s.missing) = (others, conflicts, versions, missing);
                }
                redraw();
                let (stop, asked) = match receive.recv_timeout(LOOK) {
                    Ok(Order::Now) => (false, true),
                    Ok(Order::Stop) | Err(RecvTimeoutError::Disconnected) => (true, true),
                    Err(RecvTimeoutError::Timeout) => (false, false),
                    Ok(order) => {
                        let done = match order {
                            Order::PutBack => shared.put_back().map(|_| ()),
                            Order::Recover => shared.recover().map(|r| locked(&shown).news.push(r.text())),
                            Order::Dismiss => shared.dismiss_conflicts(),
                            Order::Compare(other) => {
                                let found = shared.differences(&other).map_err(|e| format!("{e:#}"));
                                locked(&shown).compared = Some(found);
                                Ok(())
                            }
                            Order::Now | Order::Stop => Ok(()),
                        };
                        if let Err(e) = done {
                            locked(&shown).news.push(error_text(&e));
                        }
                        (false, true)
                    }
                };
                // Of a file that did not change nothing is read.
                let due = match locked(&shown).report.clone() {
                    Some(Ok(r)) if r.status == Status::Saved => shared.wants_sync(&r),
                    Some(Ok(r)) => shared.wants_sync(&r) && looked.elapsed() >= RETRY,
                    _ => looked.elapsed() >= RETRY,
                };
                if asked || due {
                    locked(&shown).busy = true;
                    redraw();
                    let report = shared.sync().map_err(|e| format!("{e:#}"));
                    looked = Instant::now();
                    let mut s = locked(&shown);
                    s.busy = false;
                    if let Ok(r) = &report {
                        s.news.extend(r.news());
                    }
                    s.report = Some(report);
                }
                if stop {
                    presence.leave();
                    let _ = tell.send(());
                    return;
                }
            }
        });
        Syncer { orders, stopped, seen }
    }

    pub fn now(&self) {
        let _ = self.orders.send(Order::Now);
    }

    /// Writes what there is to write and ends. False: the folder does not answer.
    pub fn stop(&self) -> bool {
        self.orders.send(Order::Stop).is_ok() && self.stopped.recv_timeout(LAST).is_ok()
    }

    /// The footer: what and in which colour.
    fn status(&self) -> (String, Color32) {
        let s = locked(&self.seen);
        match &s.report {
            _ if s.busy => (tr("saving…").into(), pal().muted),
            Some(Ok(r)) if r.status == Status::Saved && r.pending => (tr("to be saved").into(), pal().muted),
            Some(Ok(r)) if r.status == Status::Saved => (tr("saved").into(), pal().green),
            Some(Ok(r)) => (r.status.text(), pal().amber),
            Some(Err(e)) => (trf("Error: {error}", &[("error", e)]), pal().red),
            None => (tr("to be saved").into(), pal().muted),
        }
    }
}

/// What the window of the data file is doing.
#[derive(Default)]
pub struct FileWindow {
    moving: bool,
    closed: bool,
    /// What was asked of the disk, beside the window.
    asking: Option<mpsc::Receiver<Info>>,
    info: Option<Info>,
    error: String,
}

/// What the window of the data file has to know of the disk.
struct Info {
    service: Option<Service>,
    /// What the user said of the file, and whether it will be shared at the next start.
    choice: Use,
    shared_next: bool,
    /// Another file that is there by default.
    default: Option<PathBuf>,
    error: String,
}

/// Asks the disk, after saying to it how to use the file.
fn ask(home: Home, path: PathBuf, asked: Use, say: Option<Use>) -> mpsc::Receiver<Info> {
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let said = say.map_or(Ok(()), |u| home.set_choice(&path, u));
        let (shared_next, service) = store::way(&home, &path, asked);
        let default = Some(db::default_db_path()).filter(|d| *d != path && d.exists());
        let error = said.err().map(|e| error_text(&e)).unwrap_or_default();
        let _ = send.send(Info { service, choice: home.choice(&path), shared_next, default, error });
    });
    receive
}

/// A file that was opened beside the window.
enum Loaded {
    Opened(PathBuf, Box<Opened>),
    Kept(Box<Kept>),
}

/// The part of the window that knows the data file. Without a home, as in the tests, it only shows the path.
#[derive(Default)]
pub struct DataFile {
    pub home: Option<Home>,
    /// The file the user chose, not its copy.
    pub path: PathBuf,
    asked: Use,
    shared: Option<Shared>,
    syncer: Option<Syncer>,
    hold: Option<Hold>,
    writes: u64,
    changed_at: Option<f64>,
    unfocused: bool,
    pub window: Option<FileWindow>,
    /// Another file that is being opened.
    opening: Option<mpsc::Receiver<Result<Loaded>>>,
    /// The file that the one being opened takes the place of.
    old: Option<PathBuf>,
}

/// The end of a long path.
fn tail(path: &str, n: usize) -> String {
    let extra = path.chars().count().saturating_sub(n);
    if extra == 0 { path.into() } else { format!("…{}", path.chars().skip(extra + 1).collect::<String>()) }
}

/// Opens a data file; a new one gets the sample data.
pub fn open(home: &Home, path: &Path, asked: Use, must_exist: bool) -> Result<Opened> {
    let opened = store::open(home, path, asked, lang(), must_exist)?;
    if opened.is_new {
        demo::seed(&opened.db)?;
    }
    Ok(opened)
}

impl App {
    /// Shows a data file that was opened.
    pub fn of(opened: Opened, home: Home, path: PathBuf, asked: Use, ctx: &egui::Context) -> App {
        i18n::set_lang(Lang::at_start(opened.db.meta(i18n::META_KEY).as_deref()));
        let mut app = App::new(opened.db, None);
        ctx.set_theme(app.theme.preference());
        app.file.home = Some(home);
        app.file.path = path;
        app.file.asked = asked;
        if !opened.notices.is_empty() {
            app.toast = Some((opened.notices.join("\n"), ctx.input(|i| i.time) + 30.0));
        }
        if let Some((shared, report)) = opened.shared {
            let ctx = ctx.clone();
            let syncer = Syncer::start(shared.clone(), report, move || ctx.request_repaint());
            if opened.is_new {
                syncer.now();
            }
            app.file.syncer = Some(syncer);
            app.file.shared = Some(shared);
        }
        app
    }

    /// The ids on the screen stay good while a form is open, and for the time of a frame. False while something comes
    /// in: nothing may be chosen in that frame, and nobody waits for it.
    pub(crate) fn file_before(&mut self, ui: &Ui) -> bool {
        let mut steady = true;
        if let Some(shared) = &self.file.shared {
            if self.file.hold.is_none() {
                match shared.try_hold() {
                    Ok(h) => self.file.hold = h,
                    Err(e) => self.toast = Some((error_text(&e), f64::INFINITY)),
                }
            }
            steady = self.file.hold.is_some();
            let version = self.db.data_version();
            if steady && version != self.data_version {
                self.data_version = version;
                egui::Popup::close_all(ui.ctx());
                self.reload();
            }
        }
        if !steady {
            egui::Popup::close_all(ui.ctx());
            software::repaint_after(ui.ctx(), Duration::from_millis(50));
        }
        // Something being edited is finished first: the switch replaces everything the window holds.
        let received = self.file.opening.as_ref().filter(|_| !self.editing()).map(|r| r.try_recv());
        match received {
            None | Some(Err(mpsc::TryRecvError::Empty)) => {}
            Some(Err(mpsc::TryRecvError::Disconnected)) => self.file.opening = None,
            Some(Ok(Ok(loaded))) => {
                self.switch(ui, loaded);
                steady = false;
            }
            Some(Ok(Err(e))) => {
                self.file.opening = None;
                self.file.old = None;
                match &mut self.file.window {
                    Some(w) => w.error = error_text(&e),
                    None => self.notify(ui, error_text(&e)),
                }
            }
        }
        steady
    }

    pub(crate) fn file_after(&mut self, ui: &Ui) {
        let Some(syncer) = &self.file.syncer else { return };
        let now = ui.input(|i| i.time);
        let writes = self.db.conn.total_changes();
        if writes != self.file.writes {
            self.file.writes = writes;
            self.file.changed_at = Some(now);
        }
        let focused = ui.input(|i| i.viewport().focused) != Some(false);
        let left = !focused && !self.file.unfocused;
        self.file.unfocused = !focused;
        if self.file.changed_at.is_some_and(|t| left || now - t >= PAUSE) {
            self.file.changed_at = None;
            syncer.now();
        } else if self.file.changed_at.is_some() {
            software::repaint_after(ui.ctx(), Duration::from_millis(250));
        }
        let news: Vec<String> = std::mem::take(&mut locked(&syncer.seen).news);
        if !news.is_empty() {
            self.toast = Some((news.join("\n"), now + 30.0));
        }
        if !self.editing() {
            // What the programs of other computers wrote may come in.
            self.file.hold = None;
        }
    }

    pub(crate) fn file_close(&mut self) {
        self.file.hold = None;
        if let Some(s) = self.file.syncer.take() {
            s.stop();
        }
    }

    /// The same for a file that is left: the window does not wait.
    fn file_leave(&mut self) {
        self.file.hold = None;
        if let Some(s) = self.file.syncer.take() {
            std::thread::spawn(move || s.stop());
        }
    }

    /// Opens another file beside the window, which goes on drawing.
    fn open_file(&mut self, path: PathBuf) {
        let Some(home) = self.file.home.clone() else { return };
        self.file.old = None;
        self.load(move || {
            let opened = open(&home, &path, Use::Auto, true)?;
            home.remember(Some(&store::resolved(&path)))?;
            Ok(Loaded::Opened(path, Box::new(opened)))
        });
    }

    fn load(&mut self, f: impl FnOnce() -> Result<Loaded> + Send + 'static) {
        let (send, receive) = mpsc::channel();
        let language = lang();
        std::thread::spawn(move || send.send(i18n::with_lang(language, f)));
        self.file.opening = Some(receive);
    }

    fn switch(&mut self, ui: &Ui, loaded: Loaded) {
        let Some(home) = self.file.home.clone() else { return };
        let loaded = match loaded {
            Loaded::Kept(kept) => match kept.finish() {
                Ok(()) => Loaded::Kept(kept),
                Err(e) => {
                    // The folder may be slow.
                    std::thread::spawn(move || kept.discard());
                    (self.file.opening, self.file.old) = (None, None);
                    match &mut self.file.window {
                        Some(w) => w.error = error_text(&e),
                        None => self.notify(ui, error_text(&e)),
                    }
                    return;
                }
            },
            opened => opened,
        };
        self.file_leave();
        let old = self.file.old.take().filter(|_| self.file.shared.is_none());
        let (path, opened) = match loaded {
            Loaded::Opened(path, opened) => (path, *opened),
            Loaded::Kept(kept) => (kept.path.clone(), kept.opened),
        };
        *self = App::of(opened, home, path.clone(), Use::Auto, ui.ctx());
        if let Some(syncer) = &self.file.syncer {
            syncer.now();
        }
        self.notify(ui, trf("The data file is now {path}", &[("path", &path.display())]));
        if let (Some(old), Some(copy), Some(syncer)) = (old, self.db.path.clone(), &self.file.syncer) {
            let (seen, language) = (syncer.seen.clone(), lang());
            std::thread::spawn(move || {
                if let Err(e) = i18n::with_lang(language, || store::retire(&old, &copy)) {
                    locked(&seen).news.push(error_text(&e));
                }
            });
        }
    }

    pub(crate) fn is_shared(&self) -> bool {
        self.file.shared.is_some()
    }

    /// The footer.
    pub fn file_status(&mut self, ui: &mut Ui) {
        let path = match (&self.file.shared, &self.db.path) {
            (Some(s), _) => s.path().display().to_string(),
            (None, Some(p)) => p.display().to_string(),
            (None, None) => tr("trial data in memory").into(),
        };
        let text = RichText::new(trf("Data file: {path}", &[("path", &tail(&path, 90))])).size(11.5).color(pal().muted);
        if self.file.home.is_none() {
            ui.label(text);
            return;
        }
        let button = ui.add(egui::Button::new(text).frame(false));
        if button.on_hover_text(tr("Open another file, synced folders…")).clicked() && !self.editing() {
            self.open_file_window();
        }
        let small = |ui: &mut Ui, text: String, color| {
            ui.add(egui::Label::new(RichText::new(&text).size(11.5).color(color)).truncate()).on_hover_text(text);
        };
        if let Some(s) = &self.file.syncer {
            if locked(&s.seen).conflicts {
                small(ui, tr("conflict").into(), pal().red);
            }
            let (text, color) = match self.file.changed_at {
                Some(_) => (tr("to be saved").to_string(), pal().muted),
                None => s.status(),
            };
            small(ui, text, color);
            let others = locked(&s.seen).others.join(", ");
            if !others.is_empty() {
                small(ui, trf("Also open on {computer}", &[("computer", &others)]), pal().amber);
            }
        }
    }

    /// The data file in the sidebar: its name, and the window that opens another one or keeps it in a synced
    /// folder. Bottom-up, so drawn above the updates.
    pub(crate) fn file_setting(&mut self, ui: &mut Ui) {
        if self.file.home.is_none() {
            return;
        }
        let path = match (&self.file.shared, &self.db.path) {
            (Some(s), _) => s.path().to_path_buf(),
            (None, Some(p)) => p.clone(),
            (None, None) => self.file.path.clone(),
        };
        let name = match (&self.file.shared, &self.db.path) {
            (None, None) => tr("trial data in memory").to_string(),
            _ => path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        };
        let mut open = false;
        ui.horizontal(|ui| {
            crate::views::setting_label(ui, tr("Data file"));
            let text = format!("🗁 {}", tail(&name, 18));
            let keys = if cfg!(target_os = "macos") { "⌘O" } else { "Ctrl+O" };
            let hover = format!("{}\n{} ({keys})", path.display(), tr("Open another file, synced folders…"));
            open = ui.button(text).on_hover_text(hover).clicked();
        });
        if open && !self.editing() {
            self.open_file_window();
        }
    }

    /// A form, or something typed in place, is open: what it holds would be lost with the file.
    pub(crate) fn editing(&self) -> bool {
        self.dialog.is_some()
            || self.budget_edit.is_some()
            || self.rename_cat.is_some()
            || !self.new_budget.1.is_empty()
            || self.sales.editing()
    }

    /// Ctrl+O (⌘O on the Mac) opens the window of the data file, unless something is being edited.
    pub(crate) fn file_shortcut(&mut self, ui: &mut Ui) {
        if self.editing() || self.file.window.is_some() || self.file.home.is_none() {
            return;
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::O)) {
            self.open_file_window();
        }
    }

    pub(crate) fn open_file_window(&mut self) {
        let Some(home) = self.file.home.clone() else { return };
        let asking = Some(ask(home, self.file.path.clone(), self.file.asked, None));
        self.file.window = Some(FileWindow { asking, ..Default::default() });
    }

    pub fn file_window(&mut self, ctx: &egui::Context) {
        let (Some(mut w), Some(home)) = (self.file.window.take(), self.file.home.clone()) else { return };
        if let Some(info) = w.asking.as_ref().and_then(|r| r.try_recv().ok()) {
            // What is said already stays.
            if !info.error.is_empty() {
                w.error.clone_from(&info.error);
            }
            (w.asking, w.info) = (None, Some(info));
        }
        if w.asking.is_some() || self.file.opening.is_some() {
            software::repaint_after(ctx, Duration::from_millis(50));
        }
        let mut keep = true;
        let mut open_this: Option<PathBuf> = None;
        let modal = egui::Modal::new(Id::unique("data file")).show(ctx, |ui| {
            ui.set_min_width(560.0);
            ui.set_max_width(760.0);
            ui.heading(tr("Data file"));
            let path = self.file.path.clone();
            ui.label(path.display().to_string());
            let how = match (self.file.shared.is_some(), w.info.as_ref().and_then(|i| i.service)) {
                (false, None) => tr("Used directly").to_string(),
                (false, Some(k)) => trf("Used directly, in {service}", &[("service", &k.label())]),
                (true, None) => tr("Used through a private copy").to_string(),
                (true, Some(k)) => trf("Used through a private copy, in {service}", &[("service", &k.label())]),
            };
            ui.label(RichText::new(how).color(pal().muted));
            if let Some(s) = &self.file.syncer {
                let (text, color) = s.status();
                ui.label(RichText::new(text).color(color));
            }
            if w.info.as_ref().is_some_and(|i| i.shared_next != self.file.shared.is_some()) {
                ui.label(
                    RichText::new(tr("It will be used in the other way when CashCraft is started again."))
                        .color(pal().amber),
                );
            }
            ui.add_enabled_ui(w.info.is_some() && w.asking.is_none(), |ui| {
                ui.label(tr("How to use it"));
                let label = |c| match c {
                    Use::Auto => tr("Automatic"),
                    Use::Direct => tr("Directly, where it lies"),
                    Use::Shared => tr("Through a private copy (synced folders, network drives)"),
                };
                let before = w.info.as_ref().map_or(Use::Auto, |i| i.choice);
                let mut chosen = before;
                egui::ComboBox::from_id_salt("file mode").selected_text(label(before)).width(360.0).show_ui(ui, |ui| {
                    for c in Use::ALL {
                        ui.selectable_value(&mut chosen, c, label(c));
                    }
                });
                if chosen != before {
                    w.asking = Some(ask(home.clone(), path.clone(), self.file.asked, Some(chosen)));
                }
            });
            ui.add_space(8.0);
            if let Some(syncer) = &self.file.syncer {
                syncer.draw_versions(ui, &mut open_this);
                if locked(&syncer.seen).missing && ui.button(tr("Write it again where it was")).clicked() {
                    let _ = syncer.orders.send(Order::PutBack);
                }
                if syncer.has_log() {
                    ui.checkbox(&mut w.closed, tr("No program has it open, on any computer"));
                    if ui.add_enabled(w.closed, egui::Button::new(tr("Take its log away"))).clicked() {
                        w.closed = false;
                        let _ = syncer.orders.send(Order::Recover);
                    }
                }
            }
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button(tr("📂 Open another data file…")).clicked()
                    && let Some(p) =
                        rfd::FileDialog::new().add_filter("CashCraft", &["db", "sqlite", "cashcraft"]).pick_file()
                {
                    open_this = Some(p);
                }
                if let Some(default) = w.info.as_ref().and_then(|i| i.default.clone())
                    && ui.button(tr("Open the default one")).clicked()
                {
                    open_this = Some(default);
                }
            });
            ui.horizontal(|ui| {
                let clicked = ui
                    .button(tr("Keep it in a synced folder…"))
                    .on_hover_text(tr(
                        "A complete copy is put in the folder you choose, checked, and used from then on.",
                    ))
                    .clicked();
                if self.file.shared.is_none() {
                    ui.checkbox(&mut w.moving, tr("then remove the old file"));
                }
                if clicked && let Some(folder) = rfd::FileDialog::new().pick_folder() {
                    w.error.clear();
                    self.keep_in(&home, folder, w.moving);
                }
            });
            if self.file.opening.is_some() {
                ui.label(tr("Opening…"));
            }
            if !w.error.is_empty() {
                ui.label(RichText::new(&w.error).color(pal().red));
            }
            ui.add_space(8.0);
            if primary_button(ui, tr("Close")).clicked() {
                keep = false;
            }
        });
        if modal.should_close() {
            keep = false;
        }
        if let Some(p) = open_this {
            w.error.clear();
            self.open_file(p);
        }
        if keep {
            self.file.window = Some(w);
        }
    }

    /// Puts a copy of the data file in a folder and opens it, beside the window.
    pub(crate) fn keep_in(&mut self, home: &Home, folder: PathBuf, moving: bool) {
        let name = self.file.path.file_name().unwrap_or("cashcraft.db".as_ref());
        let target = folder.join(name);
        let Some(from) = self.db.path.clone() else { return };
        let (old, home) = (self.file.path.clone(), home.clone());
        self.file.old = moving.then(|| old.clone());
        self.load(move || Ok(Loaded::Kept(Box::new(store::keep(&home, &old, &from, &target)?))));
    }
}

impl Syncer {
    fn has_log(&self) -> bool {
        matches!(&locked(&self.seen).report, Some(Ok(r)) if r.status == Status::InUse)
    }

    fn draw_versions(&self, ui: &mut Ui, open_this: &mut Option<PathBuf>) {
        let mut seen = locked(&self.seen);
        if seen.versions.is_empty() {
            return;
        }
        ui.label(tr("Other versions beside it, such as those of conflicts:"));
        let mut compare = None;
        egui::ScrollArea::vertical().id_salt("versions").max_height(120.0).show(ui, |ui| {
            for v in &seen.versions {
                ui.horizontal(|ui| {
                    ui.label(v.file_name().unwrap_or_default().to_string_lossy().into_owned());
                    if ui.small_button(tr("Show what differs")).clicked() {
                        compare = Some(v.clone());
                    }
                    if ui.small_button(tr("Open it")).clicked() {
                        *open_this = Some(v.clone());
                    }
                });
            }
        });
        if let Some(v) = compare {
            seen.compared = None;
            let _ = self.orders.send(Order::Compare(v));
        }
        if seen.conflicts && ui.button(tr("Do not report these conflicts any more")).clicked() {
            let _ = self.orders.send(Order::Dismiss);
        }
        let d = match &seen.compared {
            None => return,
            Some(Ok(d)) => d,
            Some(Err(e)) => {
                ui.label(RichText::new(e).color(pal().red));
                return;
            }
        };
        egui::ScrollArea::vertical().id_salt("differences").max_height(220.0).show(ui, |ui| {
            for (title, lines) in [(tr("Only in the data file"), &d.first), (tr("Only in the other file"), &d.second)] {
                if lines.is_empty() {
                    continue;
                }
                ui.label(RichText::new(title).strong());
                for l in lines.iter().take(SHOWN) {
                    ui.label(format!("{}  {}  {}  {}", fmt_date(l.date), l.payee, l.memo, l.amounts()));
                }
                if lines.len() > SHOWN {
                    ui.label("…");
                }
            }
            for (title, lines) in [
                (tr("Envelopes only in the data file"), &d.envelopes_first),
                (tr("Envelopes only in the other file"), &d.envelopes_second),
            ] {
                if lines.is_empty() {
                    continue;
                }
                ui.label(RichText::new(title).strong());
                for l in lines.iter().take(SHOWN) {
                    ui.label(l);
                }
                if lines.len() > SHOWN {
                    ui.label("…");
                }
            }
            if d.none_listed() {
                ui.label(if d.others {
                    tr("The entries are the same; something else is different, such as names, budgets or rules.")
                } else {
                    tr("The two files hold the same.")
                });
            }
        });
    }
}

/// The window before the data file is open, and when it cannot be: try again, another one, or nothing.
pub struct Start {
    pub home: Home,
    pub path: PathBuf,
    pub must_exist: bool,
    pub asked: Use,
    pub error: String,
    pub app: Option<Box<App>>,
    /// A log lies beside the file.
    log: bool,
    closed: bool,
    /// Chosen here: remembered once it has opened.
    chosen: bool,
    opening: Option<mpsc::Receiver<std::result::Result<Opened, (String, bool)>>>,
}

impl Start {
    pub fn new(home: Home, path: PathBuf, must_exist: bool, asked: Use) -> Start {
        Start {
            home,
            path,
            must_exist,
            asked,
            error: String::new(),
            app: None,
            log: false,
            closed: false,
            chosen: false,
            opening: None,
        }
    }

    /// Opens the file beside the window; `first` is done before.
    pub fn open(&mut self, first: impl FnOnce(&Home, &Path) -> Result<()> + Send + 'static) {
        let (send, receive) = mpsc::channel();
        let (home, path, asked, must_exist) = (self.home.clone(), self.path.clone(), self.asked, self.must_exist);
        let (language, chosen) = (lang(), self.chosen);
        std::thread::spawn(move || {
            let opened = i18n::with_lang(language, || {
                let opened = first(&home, &path).and_then(|()| {
                    let mut opened = open(&home, &path, asked, must_exist)?;
                    if chosen && let Err(e) = home.remember(Some(&store::resolved(&path))) {
                        opened.notices.push(error_text(&e));
                    }
                    Ok(opened)
                });
                opened.map_err(|e| {
                    let shared = store::way(&home, &path, asked).0;
                    (error_text(&e), shared && Shared::new(&home, &path).has_log())
                })
            });
            let _ = send.send(opened);
        });
        self.opening = Some(receive);
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        let Some(got) = self.opening.as_ref().and_then(|r| r.try_recv().ok()) else { return };
        self.opening = None;
        match got {
            Ok(o) => self.app = Some(Box::new(App::of(o, self.home.clone(), self.path.clone(), self.asked, ctx))),
            Err((e, log)) => {
                eprintln!("{e}");
                (self.error, self.log) = (e, log);
            }
        }
    }

    pub fn draw(&mut self, ui: &mut Ui) {
        if self.opening.is_some() {
            ui.heading(tr("Opening…"));
            ui.label(self.path.display().to_string());
            software::repaint_after(ui.ctx(), Duration::from_millis(50));
            return;
        }
        ui.heading(tr("The data file cannot be opened"));
        ui.label(self.path.display().to_string());
        ui.label(RichText::new(&self.error).color(pal().red));
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if primary_button(ui, tr("Try again")).clicked() {
                self.open(|_, _| Ok(()));
            }
            if self.log {
                ui.checkbox(&mut self.closed, tr("No program has it open, on any computer"));
                if ui.add_enabled(self.closed, egui::Button::new(tr("Take its log away"))).clicked() {
                    self.closed = false;
                    self.open(|home, path| Shared::new(home, path).recover().map(|_| ()));
                }
            }
            if ui.button(tr("📂 Open another data file…")).clicked()
                && let Some(p) =
                    rfd::FileDialog::new().add_filter("CashCraft", &["db", "sqlite", "cashcraft"]).pick_file()
            {
                self.asked = Use::Auto;
                self.must_exist = true;
                self.path = p;
                self.chosen = true;
                self.open(|_, _| Ok(()));
            }
            if ui.button(tr("Quit")).clicked() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
        });
    }
}

impl eframe::App for Start {
    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        self.poll(ui.ctx());
        crate::gui::set_dark(ui.visuals().dark_mode);
        match &mut self.app {
            Some(app) => app.ui(ui, frame),
            None => {
                egui::CentralPanel::default().show(ui, |ui| self.draw(ui));
            }
        }
    }

    fn on_exit(&mut self) {
        if let Some(app) = &mut self.app {
            app.on_exit();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::{Dialog, TxForm};
    use cashcraft_engine::db::{AccountKind, NewTx};

    struct Place(PathBuf);
    impl Drop for Place {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    impl Place {
        fn new(name: &str) -> Place {
            let dir = std::env::temp_dir().join(format!("cashcraft-window-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("folder")).unwrap();
            Place(dir)
        }
        fn file(&self) -> PathBuf {
            self.0.join("folder").join("books.db")
        }
        fn home(&self, computer: &str) -> Home {
            Home { dir: self.0.join(computer), computer: computer.into() }
        }
        fn names(&self) -> Vec<String> {
            let all = std::fs::read_dir(self.0.join("folder")).unwrap();
            let mut out: Vec<String> = all.map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
            out.sort();
            out
        }
    }

    fn add(db: &db::Db, payee: &str) {
        let account_id = db.accounts(true).unwrap()[0].id;
        db.add_transaction(&NewTx {
            account_id,
            date: db::today(),
            amount: -1,
            payee: payee.into(),
            ..Default::default()
        })
        .unwrap();
    }

    fn has(db: &db::Db, payee: &str) -> bool {
        db.transactions(&Default::default()).unwrap().iter().any(|t| t.payee == payee)
    }

    /// What eframe does at each frame, for the data file.
    fn frame(ctx: &egui::Context, app: &mut App, time: f64, focused: bool) {
        let mut input = egui::RawInput { time: Some(time), focused, ..Default::default() };
        input.viewports.entry(egui::ViewportId::ROOT).or_default().focused = Some(focused);
        ctx.run_ui(input, |ui| {
            app.file_before(ui);
            app.status_bar(ui);
            app.file_window(&ui.ctx().clone());
            app.file_after(ui);
        })
        .textures_delta
        .clear();
    }

    fn until(what: &str, mut f: impl FnMut() -> bool) {
        let start = Instant::now();
        while !f() {
            assert!(start.elapsed() < Duration::from_secs(90), "{what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn the_window_writes_and_sees_what_others_write() {
        let p = Place::new("sync");
        let ctx = egui::Context::default();
        let seed = open(&p.home("two"), &p.file(), Use::Shared, false).unwrap();
        seed.db.clear_accounts().unwrap();
        seed.db.add_account("Bank", AccountKind::Bank, "EUR", 0, "").unwrap();
        let (two, other) = (seed.db, seed.shared.unwrap().0);
        other.sync().unwrap();
        let o = open(&p.home("one"), &p.file(), Use::Shared, true).unwrap();
        let mut app = App::of(o, p.home("one"), p.file(), Use::Shared, &ctx);
        frame(&ctx, &mut app, 0.0, true);
        // Written after a pause.
        add(&app.db, "paused");
        frame(&ctx, &mut app, 1.0, true);
        assert!(app.file.changed_at.is_some());
        frame(&ctx, &mut app, 2.5, true);
        assert!(app.file.changed_at.is_none());
        let seen = |payee: &str| {
            until(payee, || {
                other.sync().unwrap();
                has(&two, payee)
            });
        };
        seen("paused");
        // At once when the window is left.
        add(&app.db, "left");
        frame(&ctx, &mut app, 3.0, false);
        assert!(app.file.changed_at.is_none());
        seen("left");
        frame(&ctx, &mut app, 4.0, true);
        // A form that is open comes first; what another computer wrote is seen once it is closed.
        app.dialog = Some(Dialog::Tx(TxForm::default()));
        frame(&ctx, &mut app, 5.0, true);
        assert!(app.file.hold.is_some());
        add(&two, "from two");
        other.sync().unwrap();
        app.file.syncer.as_ref().unwrap().now();
        until("held", || {
            frame(&ctx, &mut app, 6.0, true);
            app.file.syncer.as_ref().unwrap().status().0.contains("close the form")
        });
        assert!(!has(&app.db, "from two"));
        app.dialog = None;
        until("adopted", || {
            frame(&ctx, &mut app, 7.0, true);
            app.file.syncer.as_ref().unwrap().now();
            app.txs.iter().any(|t| t.payee == "from two")
        });
        // Both change: the user is told, and nothing is lost.
        app.dialog = Some(Dialog::Tx(TxForm::default()));
        frame(&ctx, &mut app, 7.5, true);
        until("all saved", || {
            other.sync().unwrap();
            app.file.syncer.as_ref().unwrap().status().0 == "saved"
        });
        add(&two, "theirs");
        other.sync().unwrap();
        add(&app.db, "mine");
        app.dialog = None;
        app.file.syncer.as_ref().unwrap().now();
        until("conflict", || {
            frame(&ctx, &mut app, 8.0, true);
            app.toast.as_ref().is_some_and(|t| t.0.contains("Nothing was lost"))
        });
        assert!(p.names().iter().any(|n| n.contains("(conflict one ")));
        app.open_file_window();
        frame(&ctx, &mut app, 8.5, true);
        let versions = || locked(&app.file.syncer.as_ref().unwrap().seen).versions.clone();
        until("versions", || !versions().is_empty());
        let _ = app.file.syncer.as_ref().unwrap().orders.send(Order::Compare(versions().remove(0)));
        until("compared", || {
            let s = locked(&app.file.syncer.as_ref().unwrap().seen);
            matches!(&s.compared, Some(Ok(d)) if d.second.iter().any(|l| l.payee == "mine"))
        });
        frame(&ctx, &mut app, 9.0, true);
        frame(&ctx, &mut app, 10.0, true);
        assert!(app.file.window.is_some());
        // Closing writes the last change and leaves nothing behind.
        app.file.window = None;
        add(&app.db, "last");
        app.file_close();
        other.sync().unwrap();
        assert!(has(&two, "last"));
        assert!(p.names().iter().all(|n| n.ends_with(".db")), "{:?}", p.names());
    }

    #[test]
    fn ctrl_o_opens_the_data_file_window_but_not_over_a_form() {
        let p = Place::new("ctrl-o");
        let ctx = egui::Context::default();
        let home = p.home("one");
        let o = open(&home, &p.file(), Use::Direct, false).unwrap();
        let mut app = App::of(o, home, p.file(), Use::Direct, &ctx);
        let press = |app: &mut App| {
            let key = egui::Event::Key {
                key: Key::O,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::COMMAND,
            };
            let input = egui::RawInput { events: vec![key], ..Default::default() };
            ctx.run_ui(input, |ui| app.file_shortcut(ui)).textures_delta.clear();
        };
        app.dialog = Some(Dialog::Tx(TxForm::default()));
        press(&mut app);
        assert!(app.file.window.is_none(), "a form that is open keeps the keys");
        app.dialog = None;
        app.budget_edit = Some((1, "12".into()));
        press(&mut app);
        assert!(app.file.window.is_none(), "an amount being typed keeps the keys");
        app.budget_edit = None;
        press(&mut app);
        assert!(app.file.window.is_some());
    }

    #[test]
    fn a_file_opened_meanwhile_waits_for_what_is_being_edited() {
        let p = Place::new("wait-edit");
        let ctx = egui::Context::default();
        let old = p.0.join("books.db");
        let home = p.home("one");
        let o = open(&home, &old, Use::Direct, false).unwrap();
        let mut app = App::of(o, home.clone(), old.clone(), Use::Direct, &ctx);
        app.keep_in(&home, p.0.join("folder"), false);
        // The window is closed and an amount is typed while the copy is made.
        app.file.window = None;
        app.budget_edit = Some((1, "12".into()));
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(3) {
            frame(&ctx, &mut app, 1.0, true);
            assert!(app.file.shared.is_none(), "the file changed under an amount being typed");
            assert_eq!(app.budget_edit.as_ref().map(|b| b.1.as_str()), Some("12"));
            std::thread::sleep(Duration::from_millis(20));
        }
        app.budget_edit = None;
        until("opened", || {
            frame(&ctx, &mut app, 2.0, true);
            app.file.shared.is_some()
        });
    }

    #[test]
    fn a_file_is_kept_in_a_folder_and_the_old_one_removed() {
        let p = Place::new("keep");
        let ctx = egui::Context::default();
        let old = p.0.join("books.db");
        let home = p.home("one");
        let o = open(&home, &old, Use::Direct, false).unwrap();
        let mut app = App::of(o, home.clone(), old.clone(), Use::Direct, &ctx);
        add(&app.db, "x");
        app.keep_in(&home, p.0.join("folder"), true);
        until("opened", || {
            frame(&ctx, &mut app, 1.0, true);
            app.file.shared.is_some()
        });
        assert!(has(&app.db, "x"));
        until("removed", || {
            let toast = app.toast.as_ref().map(|t| t.0.clone()).unwrap_or_default();
            frame(&ctx, &mut app, 1.2, true);
            assert!(!toast.contains("left where"), "{toast}");
            !old.exists()
        });
        assert_eq!(home.recent(), Some(store::resolved(&p.file())));
        app.keep_in(&home, p.0.join("folder"), false);
        app.open_file_window();
        until("taken", || {
            frame(&ctx, &mut app, 1.5, true);
            app.file.window.as_ref().is_some_and(|w| w.error.contains("already"))
        });
        // One that cannot be opened leaves things as they are.
        std::fs::write(p.0.join("bad.db"), "not a data file").unwrap();
        app.file.window = Some(FileWindow::default());
        app.open_file(p.0.join("bad.db"));
        until("refused", || {
            frame(&ctx, &mut app, 2.0, true);
            app.file.window.as_ref().is_some_and(|w| !w.error.is_empty())
        });
        assert!(has(&app.db, "x"));
        app.file_close();
    }

    #[test]
    fn the_window_does_not_wait_while_something_comes_in() {
        let p = Place::new("steady");
        let ctx = egui::Context::default();
        let o = open(&p.home("one"), &p.file(), Use::Shared, false).unwrap();
        let mut app = App::of(o, p.home("one"), p.file(), Use::Shared, &ctx);
        let copy = app.db.path.clone().unwrap();
        let lock = std::fs::File::open(copy.with_file_name("hold.lock")).unwrap();
        until("locked", || lock.try_lock().is_ok());
        let mut steady = true;
        let mut draw = |steady: &mut bool| {
            ctx.run_ui(Default::default(), |ui| *steady = app.file_before(ui)).textures_delta.clear();
        };
        draw(&mut steady);
        assert!(!steady);
        lock.unlock().unwrap();
        until("steady", || {
            draw(&mut steady);
            steady
        });
        app.file_close();
    }

    #[test]
    fn what_cannot_be_opened_is_said_and_tried_again() {
        let p = Place::new("start");
        let ctx = egui::Context::default();
        let mut start = Start::new(p.home("one"), p.file(), true, Use::Shared);
        let go = |start: &mut Start| {
            start.open(|_, _| Ok(()));
            ctx.run_ui(Default::default(), |ui| start.draw(ui)).textures_delta.clear();
            until("opened", || {
                start.poll(&ctx);
                start.opening.is_none()
            });
        };
        go(&mut start);
        assert!(start.app.is_none() && start.error.contains("not there") && !p.file().exists());
        // One that is chosen is remembered when it opens.
        start.chosen = true;
        go(&mut start);
        assert_eq!(p.home("one").recent(), None);
        ctx.run_ui(Default::default(), |ui| start.draw(ui)).textures_delta.clear();
        start.must_exist = false;
        std::fs::write(p.0.join("folder").join("books.db-wal"), "").unwrap();
        go(&mut start);
        assert!(start.app.is_none() && start.log);
        std::fs::remove_file(p.0.join("folder").join("books.db-wal")).unwrap();
        go(&mut start);
        assert!(start.app.is_some());
        assert_eq!(p.home("one").recent(), Some(store::resolved(&p.file())));
        eframe::App::on_exit(&mut start);
        assert!(p.file().exists());
    }
}
