//! Shared palette and styled widget helpers for the Freefall desktop UI.
//! Some helpers are intentionally available for future UI work.
#![allow(dead_code)]

use std::collections::BTreeMap;

use eframe::egui::{
    self, Color32, CornerRadius, FontId, Margin, RichText, Stroke, TextStyle, Theme,
};

pub const BG: Color32 = Color32::from_rgb(10, 14, 20);
pub const PANEL: Color32 = Color32::from_rgb(15, 21, 30);
pub const CARD: Color32 = Color32::from_rgb(21, 29, 40);
pub const CARD_HOVER: Color32 = Color32::from_rgb(28, 38, 52);
pub const BORDER: Color32 = Color32::from_rgb(38, 50, 66);
pub const INPUT: Color32 = Color32::from_rgb(11, 16, 23);
pub const TEXT: Color32 = Color32::from_rgb(230, 237, 243);
pub const MUTED: Color32 = Color32::from_rgb(139, 152, 170);
pub const ACCENT: Color32 = Color32::from_rgb(94, 234, 212);
pub const ACCENT_DIM: Color32 = Color32::from_rgb(45, 212, 191);
pub const ACCENT_SOFT: Color32 = Color32::from_rgb(18, 46, 49);
pub const ACCENT_TEXT: Color32 = Color32::from_rgb(6, 19, 20);
pub const BLUE: Color32 = Color32::from_rgb(96, 165, 250);
pub const BLUE_SOFT: Color32 = Color32::from_rgb(20, 34, 56);
pub const GREEN: Color32 = Color32::from_rgb(52, 211, 153);
pub const GREEN_SOFT: Color32 = Color32::from_rgb(15, 44, 36);
pub const YELLOW: Color32 = Color32::from_rgb(251, 191, 36);
pub const YELLOW_SOFT: Color32 = Color32::from_rgb(52, 40, 14);
pub const RED: Color32 = Color32::from_rgb(248, 113, 113);
pub const RED_SOFT: Color32 = Color32::from_rgb(54, 22, 24);

/// Applies the dark Freefall theme to every egui style slot (dark and light),
/// so headless tests and both themes render identically.
pub fn apply(ctx: &egui::Context) {
    ctx.set_theme(egui::ThemePreference::Dark);
    ctx.all_styles_mut(|style| {
        style.text_styles = BTreeMap::from([
            (TextStyle::Small, FontId::proportional(11.5)),
            (TextStyle::Body, FontId::proportional(14.0)),
            (TextStyle::Button, FontId::proportional(14.0)),
            (TextStyle::Heading, FontId::proportional(22.0)),
            (TextStyle::Monospace, FontId::monospace(12.5)),
        ]);
        style.spacing.item_spacing = egui::vec2(8.0, 8.0);
        style.spacing.button_padding = egui::vec2(12.0, 7.0);
        style.spacing.interact_size = egui::vec2(40.0, 28.0);
        style.spacing.text_edit_width = 380.0;
        style.spacing.combo_width = 180.0;
        style.spacing.window_margin = Margin::same(12);
        style.spacing.indent = 18.0;
        let v = &mut style.visuals;
        v.dark_mode = true;
        v.panel_fill = BG;
        v.window_fill = PANEL;
        v.faint_bg_color = CARD;
        v.extreme_bg_color = INPUT;
        v.text_edit_bg_color = Some(INPUT);
        v.window_stroke = Stroke::new(1.0, BORDER);
        v.window_corner_radius = CornerRadius::same(12);
        v.menu_corner_radius = CornerRadius::same(10);
        v.hyperlink_color = ACCENT;
        v.warn_fg_color = YELLOW;
        v.error_fg_color = RED;
        v.weak_text_color = Some(MUTED);
        v.code.bg_color = INPUT;
        v.code.stroke = Stroke::new(1.0, BORDER);
        v.code.text_color = Some(TEXT);
        v.code.corner_radius = CornerRadius::same(6);
        v.selection.bg_fill = Color32::from_rgb(24, 66, 72);
        v.selection.stroke = Stroke::new(1.0, ACCENT);

        v.widgets.noninteractive.bg_fill = CARD;
        v.widgets.noninteractive.weak_bg_fill = CARD;
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
        v.widgets.noninteractive.corner_radius = CornerRadius::same(8);

        v.widgets.inactive.bg_fill = CARD;
        v.widgets.inactive.weak_bg_fill = CARD;
        v.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
        v.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
        v.widgets.inactive.corner_radius = CornerRadius::same(8);

        v.widgets.hovered.bg_fill = CARD_HOVER;
        v.widgets.hovered.weak_bg_fill = CARD_HOVER;
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT_DIM);
        v.widgets.hovered.fg_stroke = Stroke::new(1.5, TEXT);
        v.widgets.hovered.corner_radius = CornerRadius::same(8);

        v.widgets.active.bg_fill = ACCENT_SOFT;
        v.widgets.active.weak_bg_fill = ACCENT_SOFT;
        v.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);
        v.widgets.active.fg_stroke = Stroke::new(1.5, ACCENT);
        v.widgets.active.corner_radius = CornerRadius::same(8);

        v.widgets.open.bg_fill = CARD_HOVER;
        v.widgets.open.weak_bg_fill = CARD_HOVER;
        v.widgets.open.bg_stroke = Stroke::new(1.0, BORDER);
        v.widgets.open.fg_stroke = Stroke::new(1.0, TEXT);
        v.widgets.open.corner_radius = CornerRadius::same(8);
    });
    // Theme was just pinned dark, so only the dark style matters for rendering.
    let _ = Theme::Dark;
}

/// A filled, bordered card used to group related controls.
pub fn card() -> egui::Frame {
    egui::Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(16))
}

/// A softer card for nested content inside a card.
pub fn subcard() -> egui::Frame {
    egui::Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(12))
}

/// Primary call to action: teal fill, dark label.
pub fn primary_button(text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(
        RichText::new(text.into())
            .color(ACCENT_TEXT)
            .strong()
            .size(14.0),
    )
    .fill(ACCENT)
    .stroke(Stroke::NONE)
    .corner_radius(CornerRadius::same(8))
    .min_size(egui::vec2(0.0, 34.0))
}

/// Secondary action: card fill with a visible border.
pub fn secondary_button(text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.into()).color(TEXT).size(14.0))
        .fill(CARD)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(8))
        .min_size(egui::vec2(0.0, 34.0))
}

/// Destructive action: tinted red border and label.
pub fn danger_button(text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.into()).color(RED).strong().size(14.0))
        .fill(RED_SOFT)
        .stroke(Stroke::new(1.0, RED))
        .corner_radius(CornerRadius::same(8))
        .min_size(egui::vec2(0.0, 34.0))
}

pub fn page_header(ui: &mut egui::Ui, title: &str, subtitle: &str) {
    ui.label(RichText::new(title).size(26.0).strong().color(TEXT));
    ui.label(RichText::new(subtitle).size(13.5).color(MUTED));
    ui.add_space(6.0);
}

pub fn section_title(ui: &mut egui::Ui, title: &str) {
    ui.label(RichText::new(title).size(16.0).strong().color(TEXT));
}

pub fn muted(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.label(RichText::new(text.into()).size(12.0).color(MUTED));
}

#[allow(dead_code)]
pub fn badge(ui: &mut egui::Ui, text: &str, fg: Color32, bg: Color32) {
    egui::Frame::new()
        .fill(bg)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.5).strong().color(fg));
        });
}

/// A full-width sidebar navigation entry with a title and a short subtitle.
pub fn nav_item(ui: &mut egui::Ui, selected: bool, title: &str, subtitle: &str) -> bool {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 48.0), egui::Sense::click());
    let hovered = response.hovered();
    let fill = if selected {
        ACCENT_SOFT
    } else if hovered {
        CARD_HOVER
    } else {
        Color32::TRANSPARENT
    };
    let stroke = if selected {
        Stroke::new(1.0, ACCENT_DIM)
    } else {
        Stroke::NONE
    };
    let painter = ui.painter();
    painter.rect(
        rect,
        CornerRadius::same(10),
        fill,
        stroke,
        egui::StrokeKind::Inside,
    );
    if selected {
        let bar = egui::Rect::from_min_size(
            rect.left_top() + egui::vec2(0.0, 10.0),
            egui::vec2(3.0, rect.height() - 20.0),
        );
        painter.rect_filled(bar, CornerRadius::same(2), ACCENT);
    }
    painter.text(
        rect.left_top() + egui::vec2(14.0, 8.0),
        egui::Align2::LEFT_TOP,
        title,
        FontId::proportional(14.0),
        if selected { ACCENT } else { TEXT },
    );
    painter.text(
        rect.left_top() + egui::vec2(14.0, 27.0),
        egui::Align2::LEFT_TOP,
        subtitle,
        FontId::proportional(11.0),
        MUTED,
    );
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// A labelled form row: muted label above a full-width control area.
#[allow(dead_code)]
pub fn field_label(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(12.5).color(MUTED));
}

/// A compact status pill with a colored dot and message.
pub fn status_line(ui: &mut egui::Ui, text: &str, color: Color32) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
        ui.painter().circle_filled(rect.center(), 4.0, color);
        ui.label(RichText::new(text).size(12.5).color(color));
    });
}

/// A thin divider.
#[allow(dead_code)]
pub fn divider(ui: &mut egui::Ui) {
    ui.add_space(4.0);
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::ZERO, BORDER);
    ui.add_space(4.0);
}
