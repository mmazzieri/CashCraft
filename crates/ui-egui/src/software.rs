//! Drawing without a graphics card: when the window is drawn by the processor, it is drawn less often.
//!
//! The flag is set once, when the window opens on a processor adapter. With a graphics card nothing changes.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use eframe::egui::{self, Ui};

static SOFTWARE: AtomicBool = AtomicBool::new(false);

/// Whether the window is drawn by the processor.
pub fn is_software() -> bool {
    SOFTWARE.load(Ordering::Relaxed)
}

pub fn set_software(software: bool) {
    SOFTWARE.store(software, Ordering::Relaxed);
}

/// The shortest wait before a timed repaint while drawing by the processor.
pub const SOFTWARE_MIN_WAIT: Duration = Duration::from_millis(250);

/// How often the window looks for changes made by the command line or MCP.
pub const CHECK_EVERY: Duration = Duration::from_secs(1);

/// The same while drawing by the processor.
pub const SOFTWARE_CHECK_EVERY: Duration = Duration::from_secs(2);

/// The wait before a timed repaint: never under [`SOFTWARE_MIN_WAIT`] while drawing by the processor.
pub fn capped(wanted: Duration, software: bool) -> Duration {
    if software { wanted.max(SOFTWARE_MIN_WAIT) } else { wanted }
}

/// Asks for a repaint after `wanted`, or later while drawing by the processor.
pub fn repaint_after(ctx: &egui::Context, wanted: Duration) {
    ctx.request_repaint_after(capped(wanted, is_software()));
}

/// How often the window looks for changes made by the command line or MCP.
pub fn check_every(software: bool) -> Duration {
    if software { SOFTWARE_CHECK_EVERY } else { CHECK_EVERY }
}

/// The time of egui's animations: none while drawing by the processor (the app has no motion setting of its own).
pub fn animation_time(software: bool, usual: f32) -> f32 {
    if software { 0.0 } else { usual }
}

/// A spinner: still, and woken now and then, while drawing by the processor; egui's own otherwise.
pub fn spinner(ui: &mut Ui) {
    spinner_at(ui, is_software());
}

pub(crate) fn spinner_at(ui: &mut Ui, software: bool) {
    if !software {
        ui.spinner();
        return;
    }
    let size = ui.style().spacing.interact_size.y;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    if ui.is_rect_visible(rect) {
        let radius = rect.height().min(rect.width()) * 0.5 - 2.0;
        let color = ui.visuals().strong_text_color();
        ui.painter().circle_stroke(rect.center(), radius, egui::Stroke::new(3.0, color));
        ui.ctx().request_repaint_after(SOFTWARE_MIN_WAIT);
    }
}
