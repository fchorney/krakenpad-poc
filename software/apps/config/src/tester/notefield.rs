//! The scrolling notefield: receptors at the top, notes rising to them at an
//! xmod speed.

use eframe::egui::{self, Color32, Pos2, Rect, Sense, Shape, Stroke, pos2, vec2};

use super::chart::{Kind, Lanes, ROWS_PER_BEAT, position};
use super::judge::{Grade, HoldState, Judge, State};

/// The widest a lane gets, points.
const LANE_MAX: f32 = 76.0;

/// An arrow pointing at its panel's direction from the centre; a square for
/// the centre.
fn arrow(centre: Pos2, size: f32, panel: u8, fill: Color32, stroke: Stroke) -> Vec<Shape> {
    let (x, y) = position(panel);
    let half = size * 0.46;
    if (x, y) == (0, 0) {
        let rect = Rect::from_center_size(centre, vec2(half * 1.5, half * 1.5));
        return vec![Shape::Rect(egui::epaint::RectShape::new(
            rect,
            4.0,
            fill,
            stroke,
            egui::StrokeKind::Middle,
        ))];
    }
    let along = vec2(f32::from(x), f32::from(y)).normalized();
    let across = vec2(-along.y, along.x);
    let at = |a: f32, c: f32| centre + along * (a * half) + across * (c * half);
    vec![
        Shape::convex_polygon(
            vec![at(1.0, 0.0), at(0.0, 0.95), at(0.0, -0.95)],
            fill,
            stroke,
        ),
        Shape::convex_polygon(
            vec![at(0.0, 0.4), at(-0.9, 0.4), at(-0.9, -0.4), at(0.0, -0.4)],
            fill,
            stroke,
        ),
    ]
}

/// The colour of a row, by where it falls in the beat.
fn quantization(row: u32) -> Color32 {
    let r = row % ROWS_PER_BEAT;
    if r == 0 {
        Color32::from_rgb(230, 60, 60)
    } else if r == 24 {
        Color32::from_rgb(60, 110, 240)
    } else if r.is_multiple_of(16) {
        Color32::from_rgb(165, 70, 220)
    } else if r.is_multiple_of(12) {
        Color32::from_rgb(235, 200, 40)
    } else if r.is_multiple_of(8) {
        Color32::from_rgb(235, 100, 180)
    } else if r.is_multiple_of(6) {
        Color32::from_rgb(240, 140, 30)
    } else if r.is_multiple_of(4) {
        Color32::from_rgb(50, 200, 210)
    } else {
        Color32::from_rgb(60, 190, 90)
    }
}

pub fn grade_colour(grade: Grade) -> Color32 {
    match grade {
        Grade::FantasticPlus => Color32::from_rgb(60, 210, 240),
        Grade::Fantastic => Color32::WHITE,
        Grade::Excellent => Color32::from_rgb(235, 180, 40),
        Grade::Great => Color32::from_rgb(80, 210, 90),
        Grade::Decent => Color32::from_rgb(180, 90, 230),
        Grade::WayOff => Color32::from_rgb(200, 130, 80),
        Grade::Miss => Color32::from_rgb(235, 70, 70),
    }
}

/// Draws the field into the space left, `beat` being the one at the receptors.
pub fn show(ui: &mut egui::Ui, judge: &Judge, lanes: Lanes, beat: f64, xmod: f32, width: f32) {
    let height = ui.available_height().max(300.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 6.0, ui.visuals().extreme_bg_color);
    let panels = lanes.panels();
    let lane = (width / panels.len() as f32).min(LANE_MAX);
    let left = rect.center().x - lane * panels.len() as f32 / 2.0;
    let receptors = rect.top() + lane;
    let x_of = |panel: u8| {
        let i = panels.iter().position(|&p| p == panel).unwrap_or(0);
        left + lane * (i as f32 + 0.5)
    };
    // At 1x a beat is an arrow high.
    let per_beat = lane * xmod;
    let y_of =
        |row: u32| receptors + (f64::from(row) / f64::from(ROWS_PER_BEAT) - beat) as f32 * per_beat;

    let outline = Stroke::new(2.0, ui.visuals().weak_text_color());
    for &panel in panels {
        let held = judge.held >> panel & 1 != 0;
        let fill = if held {
            ui.visuals().widgets.active.bg_fill
        } else {
            Color32::TRANSPARENT
        };
        painter.extend(arrow(
            pos2(x_of(panel), receptors),
            lane,
            panel,
            fill,
            outline,
        ));
    }

    // Later notes first, so the one coming up is on top.
    for n in judge.notes.iter().rev() {
        let mut y = y_of(n.note.row);
        if y > rect.bottom() + lane {
            continue;
        }
        let x = x_of(n.note.panel);
        let colour = quantization(n.note.row);
        if let Kind::Hold { end } = n.note.kind {
            if n.hold == HoldState::Held {
                continue;
            }
            // A live hold's head waits at the receptors.
            if matches!(n.hold, HoldState::Active { .. }) {
                y = y.max(receptors);
            }
            let body = Rect::from_min_max(
                pos2(x - lane * 0.2, y),
                pos2(x + lane * 0.2, y_of(end).max(y)),
            );
            let fill = match n.hold {
                HoldState::Dropped => Color32::DARK_GRAY,
                HoldState::Active { life } => {
                    Color32::from_rgb(90, 200, 120).gamma_multiply(0.4 + 0.6 * life as f32)
                }
                _ => Color32::from_rgb(90, 160, 110),
            };
            painter.rect_filled(body, 3.0, fill);
        }
        let live = matches!(n.hold, HoldState::Active { .. });
        match n.state {
            State::MineHit => continue,
            State::Judged(grade, _) if grade != Grade::Miss && !live => continue,
            _ => {}
        }
        if y < rect.top() - lane {
            continue;
        }
        let centre = pos2(x, y);
        if n.note.kind == Kind::Mine {
            let red = Color32::from_rgb(220, 50, 50);
            painter.circle(
                centre,
                lane * 0.3,
                Color32::from_gray(60),
                Stroke::new(3.0, red),
            );
            painter.circle_filled(centre, lane * 0.08, red);
        } else {
            let edge = Stroke::new(1.5, Color32::WHITE);
            painter.extend(arrow(centre, lane, n.note.panel, colour, edge));
        }
    }
}
