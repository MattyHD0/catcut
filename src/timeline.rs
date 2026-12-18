//! Línea de tiempo: regla, miniaturas o forma de onda, zona A–B con tiradores y cabezal.

use egui::{Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, TextureHandle, Vec2, pos2};

use crate::ffmpeg::fmt_time;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DragTarget {
    A,
    B,
    Playhead,
}

pub enum TimelineEvent {
    Seek(f64),
    SetA(f64),
    SetB(f64),
}

pub struct TimelineView<'a> {
    pub duration: f64,
    pub a: f64,
    pub b: f64,
    pub playhead: f64,
    pub thumbs: &'a [Option<TextureHandle>],
    pub wave: Option<&'a TextureHandle>,
}

const RULER_H: f32 = 18.0;
const STRIP_H: f32 = 56.0;
const WAVE_H: f32 = 34.0;
const HANDLE_GRAB: f32 = 9.0;
pub const COLOR_A_B: Color32 = Color32::from_rgb(255, 196, 61);
const COLOR_PLAYHEAD: Color32 = Color32::from_rgb(255, 92, 92);

fn tick_step(duration: f64, width: f32) -> f64 {
    const STEPS: [f64; 16] = [0.1, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 900.0, 1800.0, 3600.0];
    let px_per_sec = width as f64 / duration.max(0.001);
    STEPS.into_iter().find(|s| s * px_per_sec >= 80.0).unwrap_or(3600.0)
}

fn short_time(t: f64, step: f64) -> String {
    let full = fmt_time(t);
    if step >= 1.0 { full.split('.').next().unwrap_or(&full).to_string() } else { full }
}

pub fn show(ui: &mut egui::Ui, view: &TimelineView, drag: &mut Option<DragTarget>) -> Option<TimelineEvent> {
    let has_strip = !view.thumbs.is_empty();
    let has_wave = view.wave.is_some();
    let height = RULER_H + if has_strip { STRIP_H } else { 0.0 } + if has_wave { if has_strip { WAVE_H } else { STRIP_H } } else { 0.0 } + 6.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    let dur = view.duration.max(0.001);
    let x_of = |t: f64| rect.left() + (t / dur).clamp(0.0, 1.0) as f32 * rect.width();
    let t_of = |x: f32| (((x - rect.left()) / rect.width()).clamp(0.0, 1.0) as f64) * dur;
    let visuals = ui.visuals();

    // Regla de tiempos
    let ruler = Rect::from_min_size(rect.min, Vec2::new(rect.width(), RULER_H));
    let step = tick_step(dur, rect.width());
    let mut t = 0.0;
    while t <= dur + 1e-6 {
        let x = x_of(t);
        painter.line_segment([pos2(x, ruler.bottom() - 6.0), pos2(x, ruler.bottom())], Stroke::new(1.0, visuals.weak_text_color()));
        painter.text(pos2(x + 3.0, ruler.top() + 1.0), Align2::LEFT_TOP, short_time(t, step), FontId::proportional(11.0), visuals.weak_text_color());
        t += step;
    }

    // Miniaturas y forma de onda
    let mut y = ruler.bottom();
    let mut lanes = Rect::from_min_max(pos2(rect.left(), y), pos2(rect.right(), rect.bottom() - 6.0));
    painter.rect_filled(lanes, CornerRadius::same(4), visuals.extreme_bg_color);
    if has_strip {
        let n = view.thumbs.len();
        let w = rect.width() / n as f32;
        for (i, thumb) in view.thumbs.iter().enumerate() {
            let cell = Rect::from_min_size(pos2(rect.left() + i as f32 * w, y), Vec2::new(w, STRIP_H));
            if let Some(tex) = thumb {
                // Recorta la miniatura para llenar la celda sin deformarla.
                let tex_ratio = tex.resolution()[0] as f32 / tex.resolution()[1] as f32;
                let cell_ratio = cell.width() / cell.height();
                let uv = if tex_ratio > cell_ratio {
                    let f = cell_ratio / tex_ratio;
                    Rect::from_min_max(pos2(0.5 - f / 2.0, 0.0), pos2(0.5 + f / 2.0, 1.0))
                } else {
                    let f = tex_ratio / cell_ratio;
                    Rect::from_min_max(pos2(0.0, 0.5 - f / 2.0), pos2(1.0, 0.5 + f / 2.0))
                };
                painter.image(tex.id(), cell.shrink(0.5), uv, Color32::WHITE);
            }
        }
        y += STRIP_H;
    }
    if let Some(wave) = view.wave {
        let h = if has_strip { WAVE_H } else { STRIP_H };
        let lane = Rect::from_min_size(pos2(rect.left(), y), Vec2::new(rect.width(), h));
        painter.image(wave.id(), lane, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
    }
    lanes.max.y = lanes.max.y.max(y);

    // Oscurece lo que queda fuera del recorte
    let (xa, xb) = (x_of(view.a), x_of(view.b));
    let shade = Color32::from_black_alpha(150);
    painter.rect_filled(Rect::from_min_max(lanes.min, pos2(xa, lanes.bottom())), 0, shade);
    painter.rect_filled(Rect::from_min_max(pos2(xb, lanes.top()), lanes.max), 0, shade);
    let sel = Rect::from_min_max(pos2(xa, lanes.top()), pos2(xb, lanes.bottom()));
    painter.rect_stroke(sel, 0, Stroke::new(2.0, COLOR_A_B), StrokeKind::Inside);

    // Tiradores A y B
    for (x, label, align) in [(xa, "A", Align2::LEFT_BOTTOM), (xb, "B", Align2::RIGHT_BOTTOM)] {
        let handle = Rect::from_center_size(pos2(x, lanes.center().y), Vec2::new(8.0, lanes.height()));
        painter.rect_filled(handle, CornerRadius::same(2), COLOR_A_B);
        let label_x = if label == "A" { x + 6.0 } else { x - 6.0 };
        painter.text(pos2(label_x, lanes.bottom() - 2.0), align, label, FontId::proportional(13.0), COLOR_A_B);
    }

    // Cabezal de reproducción
    let xp = x_of(view.playhead);
    painter.line_segment([pos2(xp, rect.top()), pos2(xp, lanes.bottom() + 4.0)], Stroke::new(2.0, COLOR_PLAYHEAD));
    painter.circle_filled(pos2(xp, rect.top() + 4.0), 4.0, COLOR_PLAYHEAD);

    // Interacción
    let pointer = response.interact_pointer_pos();
    if let Some(p) = response.hover_pos() {
        let near = (p.x - xa).abs() <= HANDLE_GRAB || (p.x - xb).abs() <= HANDLE_GRAB;
        if near && p.y >= lanes.top() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
    }
    if response.drag_started() || response.clicked() {
        // Se decide qué se arrastra según dónde se presionó, no según dónde está el ratón ahora
        // (egui marca el inicio del arrastre cuando el puntero ya se ha movido unos píxeles).
        let origin = ui.input(|i| i.pointer.press_origin()).or(pointer);
        if let Some(p) = origin {
            let in_lanes = p.y >= lanes.top();
            *drag = Some(if in_lanes && (p.x - xa).abs() <= HANDLE_GRAB && (p.x - xa).abs() <= (p.x - xb).abs() {
                DragTarget::A
            } else if in_lanes && (p.x - xb).abs() <= HANDLE_GRAB {
                DragTarget::B
            } else {
                DragTarget::Playhead
            });
        }
    }
    let event = match (*drag, pointer) {
        (Some(target), Some(p)) if response.dragged() || response.clicked() || response.drag_started() => {
            let t = t_of(p.x);
            Some(match target {
                DragTarget::A => TimelineEvent::SetA(t),
                DragTarget::B => TimelineEvent::SetB(t),
                DragTarget::Playhead => TimelineEvent::Seek(t),
            })
        }
        _ => None,
    };
    if response.drag_stopped() || response.clicked() {
        *drag = None;
    }
    event
}
