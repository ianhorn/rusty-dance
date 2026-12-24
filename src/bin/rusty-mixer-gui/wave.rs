//! A track's waveform: drag across it to choose a stretch, click to play from
//! a point.

use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};

use crate::look::{self, PLAYHEAD};

/// The quietest and loudest sample in each of many slices.
pub struct Peaks(Vec<[f32; 2]>);

impl Peaks {
    pub fn of(samples: &[f32]) -> Peaks {
        const SLICES: usize = 32_000;
        let per = samples.len().div_ceil(SLICES).max(1);
        Peaks(
            samples
                .chunks(per)
                .map(|c| c.iter().fold([0.0f32, 0.0], |[lo, hi], s| [lo.min(*s), hi.max(*s)]))
                .collect(),
        )
    }

    /// The range over a fraction `a..b` of the track.
    pub fn over(&self, a: f32, b: f32) -> [f32; 2] {
        let n = self.0.len();
        let first = ((a * n as f32) as usize).min(n.saturating_sub(1));
        let last = ((b * n as f32).ceil() as usize).clamp(first + 1, n.max(first + 1));
        self.0.get(first..last.min(n)).unwrap_or_default().iter().fold([0.0, 0.0], |[lo, hi], [l, h]| [lo.min(*l), hi.max(*h)])
    }
}

#[derive(Default)]
pub struct Picked {
    /// A stretch dragged across, while dragging and when let go.
    pub dragged: Option<(f64, f64)>,
    /// Clicked without dragging, at this time.
    pub clicked: Option<f64>,
    /// Dragging has just stopped.
    pub done: bool,
}

/// Draws the waveform of a track `seconds` long, the `chosen` stretch
/// highlighted, the `cuts` in red, and the playhead at `playing`.
pub fn show(
    ui: &mut egui::Ui,
    shape: &dyn Fn(f32, f32) -> [f32; 2],
    seconds: f64,
    chosen: Option<(f64, f64)>,
    cuts: &[(f64, f64)],
    playing: Option<f64>,
    height: f32,
    color: Color32,
) -> Picked {
    let size = Vec2::new(ui.available_width().max(100.0), height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Slider, true, "Waveform"));
    let visuals = ui.visuals();
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 6.0, visuals.extreme_bg_color);

    let seconds = seconds.max(0.001);
    let x_of = |t: f64| rect.left() + (t / seconds).clamp(0.0, 1.0) as f32 * rect.width();
    let t_of = |x: f32| ((x - rect.left()) / rect.width()).clamp(0.0, 1.0) as f64 * seconds;

    if let Some((a, b)) = chosen {
        let span = Rect::from_x_y_ranges(x_of(a)..=x_of(b), rect.y_range());
        painter.rect_filled(span, 0.0, color.gamma_multiply(0.16));
        for x in [x_of(a), x_of(b)] {
            painter.vline(x, rect.y_range(), Stroke::new(1.5, color));
        }
    }

    // A tick every 30 seconds, labelled each minute.
    let faint = visuals.weak_text_color();
    let mut t = 30.0;
    while t < seconds {
        let x = x_of(t);
        painter.line_segment([Pos2::new(x, rect.bottom() - 6.0), Pos2::new(x, rect.bottom())], Stroke::new(1.0, faint));
        if (t as u32).is_multiple_of(60) {
            painter.text(
                Pos2::new(x + 2.0, rect.bottom() - 2.0),
                egui::Align2::LEFT_BOTTOM,
                format!("{}:00", t as u32 / 60),
                egui::FontId::proportional(10.0),
                faint,
            );
        }
        t += 30.0;
    }

    // Clear of the times along the bottom.
    let half = (rect.height() - 12.0) / 2.0 - 2.0;
    let middle = rect.top() + 2.0 + half;
    let width = rect.width().max(1.0);
    for px in 0..rect.width() as usize {
        let (a, b) = (px as f32 / width, (px + 1) as f32 / width);
        let [lo, hi] = shape(a, b);
        let x = rect.left() + px as f32 + 0.5;
        let top = middle - hi.clamp(-1.0, 1.0) * half;
        let bottom = (middle - lo.clamp(-1.0, 1.0) * half).max(top + 1.0);
        let inside = chosen.is_none_or(|(a, b)| (x_of(a)..=x_of(b)).contains(&x));
        let wave = if inside { color } else { look::RAISED };
        painter.line_segment([Pos2::new(x, top), Pos2::new(x, bottom)], Stroke::new(1.0, wave));
    }

    for (a, b) in cuts {
        let span = Rect::from_x_y_ranges(x_of(*a)..=x_of(*b), rect.y_range());
        painter.rect_filled(span, 0.0, look::MARKED.gamma_multiply(0.38));
    }

    if let Some(t) = playing {
        let x = x_of(t);
        painter.line_segment([Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())], Stroke::new(2.0, PLAYHEAD));
    }

    let mut picked = Picked { done: response.drag_stopped(), ..Default::default() };
    let start_id = response.id.with("drag start");
    // From where the mouse went down: it's only a drag once it has moved some.
    if response.drag_started()
        && let Some(p) = ui.input(|i| i.pointer.press_origin())
    {
        ui.data_mut(|d| d.insert_temp(start_id, t_of(p.x)));
    }
    if (response.dragged() || response.drag_stopped())
        && let (Some(start), Some(p)) = (ui.data(|d| d.get_temp::<f64>(start_id)), response.interact_pointer_pos())
    {
        let now = t_of(p.x);
        picked.dragged = Some((start.min(now), start.max(now)));
    }
    if response.clicked()
        && let Some(p) = response.interact_pointer_pos()
    {
        picked.clicked = Some(t_of(p.x));
    }
    response.on_hover_cursor(egui::CursorIcon::Text);
    picked
}
