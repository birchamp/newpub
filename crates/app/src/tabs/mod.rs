//! Ribbon tabs beyond Home and View. Each tab owns its state and its windows.

pub(crate) mod design;
pub(crate) mod insert;
pub(crate) mod mailings;
pub(crate) mod review;

use crate::NewpubApp;

impl NewpubApp {
    /// Where a tab's tool window opens: below the ribbon, in the corner of the canvas beside the page.
    pub(crate) fn tool_window_pos(&self) -> egui::Pos2 {
        self.view.canvas_area.left_top() + egui::vec2(16.0, 16.0)
    }

    /// Windows opened from the ribbon tabs (called every frame).
    pub(crate) fn tab_windows(&mut self, ctx: &egui::Context) {
        self.insert_windows(ctx);
        self.design_windows(ctx);
        self.mailings_windows(ctx);
        self.review_windows(ctx);
    }
}
