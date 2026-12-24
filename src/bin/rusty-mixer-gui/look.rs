//! How the window looks: colours, fonts, icons and controls.

use std::sync::Arc;

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Pos2, Rect, Response, Sense, Shadow, Stroke, StrokeKind, Vec2, vec2,
};

pub const BACK: Color32 = Color32::from_rgb(19, 21, 26);
pub const PANEL: Color32 = Color32::from_rgb(27, 30, 37);
pub const RIBBON: Color32 = Color32::from_rgb(36, 40, 49);
pub const CARD: Color32 = Color32::from_rgb(35, 39, 48);
pub const RAISED: Color32 = Color32::from_rgb(52, 58, 71);
pub const LINE: Color32 = Color32::from_rgb(54, 60, 73);
pub const TEXT: Color32 = Color32::from_rgb(224, 228, 235);
pub const DIM: Color32 = Color32::from_rgb(146, 154, 168);
pub const ACCENT: Color32 = Color32::from_rgb(58, 150, 221);
pub const PLAYHEAD: Color32 = Color32::from_rgb(255, 140, 40);
/// Markers to find places by.
pub const MARKER: Color32 = Color32::from_rgb(95, 200, 125);
/// What's marked to be cut out.
pub const MARKED: Color32 = Color32::from_rgb(235, 70, 70);

/// Characters of Windows' own icon font.
pub mod icon {
    pub const ADD: &str = "\u{E710}";
    pub const CLOSE: &str = "\u{E711}";
    pub const CUT: &str = "\u{E8C6}";
    pub const DOWN: &str = "\u{E70D}";
    pub const FIT: &str = "\u{E9A6}";
    pub const FLAG: &str = "\u{E7C1}";
    pub const GRIP: &str = "\u{E7C2}";
    pub const MARK: &str = "\u{E7E6}";
    pub const MORE: &str = "\u{E712}";
    pub const PLAY: &str = "\u{E768}";
    pub const PLAY_SOLID: &str = "\u{F5B0}";
    pub const POINTER: &str = "\u{E8B0}";
    pub const REDO: &str = "\u{E7A6}";
    pub const RIGHT: &str = "\u{E76C}";
    pub const START: &str = "\u{E892}";
    pub const STOP: &str = "\u{E71A}";
    pub const STOP_SOLID: &str = "\u{EE95}";
    pub const UNDO: &str = "\u{E7A7}";
    pub const ZOOM_IN: &str = "\u{E8A3}";
    pub const ZOOM_OUT: &str = "\u{E71F}";
}

pub fn icons(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("icons".into()))
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

/// The dark theme, and Windows' fonts in place of the toolkit's thin one.
pub fn setup(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let stock = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let folder = std::env::var_os("WINDIR").map_or_else(|| "C:/Windows".into(), std::path::PathBuf::from).join("Fonts");
    // Without a file the family still exists, and falls back to stock fonts.
    let mut family = |name: FontFamily, files: &[&str]| {
        let mut list = Vec::new();
        for file in files {
            if let Ok(bytes) = std::fs::read(folder.join(file)) {
                fonts.font_data.insert((*file).into(), Arc::new(FontData::from_owned(bytes)));
                list.push((*file).to_string());
            }
        }
        list.extend(stock.iter().cloned());
        fonts.families.insert(name, list);
    };
    family(FontFamily::Proportional, &["segoeui.ttf", "seguisym.ttf"]);
    family(FontFamily::Name("bold".into()), &["seguisb.ttf", "seguisym.ttf"]);
    // Windows 11's icons, or Windows 10's, which share their numbering.
    family(FontFamily::Name("icons".into()), &["SegoeIcons.ttf", "segmdl2.ttf"]);
    ctx.set_fonts(fonts);

    ctx.set_theme(egui::Theme::Dark);
    ctx.style_mut_of(egui::Theme::Dark, |style| {
        style.always_scroll_the_only_direction = true;
        style.spacing.item_spacing = vec2(8.0, 6.0);
        style.spacing.button_padding = vec2(10.0, 4.0);
        style.spacing.interact_size.y = 24.0;
        let v = &mut style.visuals;
        v.panel_fill = PANEL;
        v.window_fill = CARD;
        v.window_stroke = Stroke::new(1.0, LINE);
        v.extreme_bg_color = BACK;
        v.faint_bg_color = CARD;
        v.weak_text_color = Some(DIM);
        v.selection.bg_fill = ACCENT.gamma_multiply(0.55);
        v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
        v.error_fg_color = Color32::from_rgb(255, 120, 110);
        v.slider_trailing_fill = true;
        v.window_corner_radius = CornerRadius::same(8);
        v.menu_corner_radius = CornerRadius::same(8);
        v.popup_shadow = Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(120) };
        let w = &mut v.widgets;
        w.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
        for (state, fill, text) in [
            (&mut w.noninteractive, PANEL, TEXT),
            (&mut w.inactive, RAISED, TEXT),
            (&mut w.hovered, Color32::from_rgb(66, 74, 90), Color32::WHITE),
            (&mut w.active, ACCENT, Color32::WHITE),
            (&mut w.open, RAISED, Color32::WHITE),
        ] {
            state.bg_fill = fill;
            state.weak_bg_fill = fill;
            state.fg_stroke.color = text;
            state.corner_radius = CornerRadius::same(5);
        }
        w.hovered.bg_stroke = Stroke::new(1.0, Color32::from_rgb(88, 98, 118));
    });
}

/// A song's colours: a dark one behind its parts, a middle one for their
/// headers, and a bright one for its waveform.
#[derive(Clone, Copy)]
pub struct Tint {
    pub dark: Color32,
    pub middle: Color32,
    pub bright: Color32,
}

pub fn tint(index: usize) -> Tint {
    let hue = (0.56 + index as f32 * 0.382) % 1.0;
    let color = |s, v| egui::ecolor::Hsva::new(hue, s, v, 1.0).into();
    Tint { dark: color(0.8, 0.055), middle: color(0.82, 0.19), bright: color(0.6, 0.72) }
}

pub fn card() -> egui::Frame {
    egui::Frame::new().fill(CARD).stroke(Stroke::new(1.0, LINE)).corner_radius(8).inner_margin(Margin::same(10))
}

/// Room for a control, and how brightly to draw it: 0 at rest, 1 under the mouse.
fn control(ui: &mut egui::Ui, size: Vec2, label: &str, enabled: bool, on: bool) -> (Rect, Response, f32) {
    sensing(ui, size, label, enabled, on, if enabled { Sense::click() } else { Sense::hover() })
}

fn sensing(ui: &mut egui::Ui, size: Vec2, label: &str, enabled: bool, on: bool, sense: Sense) -> (Rect, Response, f32) {
    let (rect, response) = ui.allocate_exact_size(size, sense);
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, enabled, on, label));
    let glow = ui.ctx().animate_bool_with_time(response.id, enabled && response.hovered(), 0.1);
    (rect, response, glow)
}

fn face(ui: &egui::Ui, rect: Rect, response: &Response, glow: f32, on: bool) {
    let painter = ui.painter();
    if on {
        painter.rect_filled(rect, 5.0, ACCENT.gamma_multiply(0.35));
        painter.rect_stroke(rect, 5.0, Stroke::new(1.0, ACCENT), StrokeKind::Inside);
    }
    let pressed = if response.is_pointer_button_down_on() { 0.6 } else { 1.0 };
    painter.rect_filled(rect, 5.0, Color32::from_white_alpha((glow * pressed * 26.0) as u8));
    if response.has_focus() {
        painter.rect_stroke(rect, 5.0, Stroke::new(1.5, ACCENT), StrokeKind::Inside);
    }
}

fn ink(enabled: bool) -> (Color32, Color32) {
    if enabled { (TEXT, Color32::from_rgb(118, 190, 245)) } else { (DIM.gamma_multiply(0.45), DIM.gamma_multiply(0.45)) }
}

/// The round play button.
pub fn play_button(ui: &mut egui::Ui, playing: bool, busy: bool, enabled: bool) -> Response {
    let label = if playing { "Stop" } else { "Play" };
    let (rect, response, glow) = control(ui, Vec2::splat(36.0), label, enabled && !busy, false);
    let fill = if enabled { ACCENT.lerp_to_gamma(Color32::WHITE, glow * 0.18) } else { RAISED };
    let radius = 16.5 + glow * 1.5;
    ui.painter().circle_filled(rect.center(), radius, fill);
    if response.has_focus() {
        ui.painter().circle_stroke(rect.center(), radius + 2.0, Stroke::new(1.5, TEXT));
    }
    if busy {
        egui::Spinner::new().color(Color32::WHITE).paint_at(ui, Rect::from_center_size(rect.center(), Vec2::splat(18.0)));
    } else {
        let glyph = if playing { icon::STOP_SOLID } else { icon::PLAY_SOLID };
        let color = if enabled { Color32::WHITE } else { DIM };
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, glyph, icons(14.0), color);
    }
    response
}

/// Something to switch on or off.
pub fn pill(ui: &mut egui::Ui, label: &str, on: &mut bool, color: Color32) -> Response {
    let text = ui.painter().layout_no_wrap(label.into(), FontId::proportional(12.5), if *on { Color32::WHITE } else { DIM });
    let (rect, response, glow) = control(ui, vec2(text.size().x + 34.0, 24.0), label, true, *on);
    if response.clicked() {
        *on = !*on;
    }
    let painter = ui.painter();
    painter.rect_filled(rect, 12.0, if *on { color.gamma_multiply(0.35) } else { BACK });
    painter.rect_filled(rect, 12.0, Color32::from_white_alpha((glow * 20.0) as u8));
    let edge = if response.has_focus() { Color32::WHITE } else if *on { color } else { LINE };
    painter.rect_stroke(rect, 12.0, Stroke::new(1.0, edge), StrokeKind::Inside);
    let dot = rect.left_center() + vec2(14.0, 0.0);
    if *on {
        painter.circle_filled(dot, 4.0, color);
    } else {
        painter.circle_stroke(dot, 3.5, Stroke::new(1.0, DIM));
    }
    painter.galley(Pos2::new(rect.left() + 24.0, rect.center().y - text.size().y / 2.0), text, TEXT);
    response
}

/// A panel's name.
pub fn title(ui: &mut egui::Ui, text: &str) {
    ui.add(egui::Label::new(egui::RichText::new(text).font(bold(14.0))).selectable(false));
}

/// The program's name.
pub fn logo(ui: &mut egui::Ui, size: f32) {
    ui.spacing_mut().item_spacing.x = size / 10.0;
    for (word, color) in [("rusty", PLAYHEAD), ("mixer", TEXT)] {
        ui.add(egui::Label::new(egui::RichText::new(word).font(bold(size)).color(color)).selectable(false));
    }
}

/// An icon beside its name.
pub fn small(ui: &mut egui::Ui, icon: &str, label: &str, enabled: bool) -> Response {
    named(ui, icon, label, enabled, if enabled { Sense::click() } else { Sense::hover() })
}

/// Like [`small`], but to drag.
pub fn small_drag(ui: &mut egui::Ui, icon: &str, label: &str) -> Response {
    named(ui, icon, label, true, Sense::drag()).on_hover_cursor(egui::CursorIcon::Grab)
}

fn named(ui: &mut egui::Ui, icon: &str, label: &str, enabled: bool, sense: Sense) -> Response {
    let text = ui.painter().layout_no_wrap(label.into(), FontId::proportional(12.5), ink(enabled).0);
    let (rect, response, glow) = sensing(ui, vec2(text.size().x + 38.0, 26.0), label, enabled, false, sense);
    ui.painter().rect_filled(rect, 5.0, RAISED.gamma_multiply(0.7));
    face(ui, rect, &response, glow, false);
    ui.painter().text(rect.left_center() + vec2(16.0, 0.0), Align2::CENTER_CENTER, icon, icons(13.0), ink(enabled).1);
    ui.painter().galley(Pos2::new(rect.left() + 29.0, rect.center().y - text.size().y / 2.0), text, TEXT);
    response
}

/// Just an icon. `label` says what it does, to screen readers and on hover.
pub fn icon_button(ui: &mut egui::Ui, icon: &str, label: &str) -> Response {
    icon_if(ui, icon, label, true)
}

pub fn icon_if(ui: &mut egui::Ui, icon: &str, label: &str, enabled: bool) -> Response {
    let (rect, response, glow) = control(ui, Vec2::splat(26.0), label, enabled, false);
    face(ui, rect, &response, glow, false);
    let color = if enabled { DIM.lerp_to_gamma(Color32::WHITE, 0.4 + glow * 0.6) } else { ink(false).0 };
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, icon, icons(14.0), color);
    response.on_hover_text(label)
}

/// An icon for one of several choices.
pub fn icon_toggle(ui: &mut egui::Ui, icon: &str, label: &str, on: bool) -> Response {
    let (rect, response, glow) = control(ui, Vec2::splat(32.0), label, true, on);
    face(ui, rect, &response, glow, on);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, icon, icons(16.0), if on { Color32::WHITE } else { DIM });
    response.on_hover_text(label)
}

/// A small square switch with a letter on it.
pub fn letter(ui: &mut egui::Ui, letter: &str, label: &str, on: &mut bool, color: Color32) {
    let (rect, response, glow) = control(ui, vec2(22.0, 20.0), label, true, *on);
    if response.clicked() {
        *on = !*on;
    }
    ui.painter().rect_filled(rect, 4.0, if *on { color } else { RAISED });
    face(ui, rect, &response, glow, false);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, letter, bold(11.5), if *on { BACK } else { DIM });
    response.on_hover_text(label);
}

/// A row to open something, with a line about it.
pub fn row(ui: &mut egui::Ui, title: &str, about: &str) -> Response {
    let (rect, response, glow) = control(ui, vec2(ui.available_width(), 44.0), title, true, false);
    face(ui, rect, &response, glow, false);
    let painter = ui.painter_at(rect);
    painter.text(rect.left_center() + vec2(8.0, -9.0), Align2::LEFT_CENTER, title, bold(13.5), TEXT);
    painter.text(rect.left_center() + vec2(8.0, 9.0), Align2::LEFT_CENTER, about, FontId::proportional(12.0), DIM);
    response
}

/// How loud the mix is: 1 is as loud as it goes.
pub fn meter(ui: &mut egui::Ui, level: f32) {
    let (rect, response) = ui.allocate_exact_size(vec2(110.0, 8.0), Sense::hover());
    ui.painter().rect_filled(rect, 3.0, BACK);
    // Ears hear in proportion, so it goes by dB, from -48.
    let along = (1.0 + 20.0 * level.max(1e-6).log10() / 48.0).clamp(0.0, 1.0);
    let color = if along > 0.96 { PLAYHEAD } else { Color32::from_rgb(90, 200, 130) };
    ui.painter().rect_filled(rect.with_max_x(rect.left() + rect.width() * along), 3.0, color);
    response.on_hover_text("How loud the mix is");
}
