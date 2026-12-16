//! The pad from above: which panels are down, and each sensor live.

use eframe::egui::{self, Align2, Color32, FontId, Rect, Sense, pos2, vec2};
use krakenpad::{CAL_MAX, NUM_CHANNELS, Pad};

use super::chart::position;
use crate::groups::DRAW_ORDER;
use crate::overview::NAMES;

const CELL: f32 = 76.0;

/// `held` is a bit per panel. `pad` gives the sensor bars.
pub fn show(ui: &mut egui::Ui, pad: Option<&Pad>, held: u16) {
    let (rect, _) = ui.allocate_exact_size(vec2(CELL * 3.0, CELL * 3.0), Sense::hover());
    let v = ui.visuals().clone();
    let painter = ui.painter();
    let snapshot = pad.map(Pad::snapshot);
    for (p, name) in NAMES.iter().enumerate() {
        let (x, y) = position(p as u8);
        let cell = Rect::from_center_size(
            rect.center() + vec2(f32::from(x), f32::from(y)) * CELL,
            vec2(CELL - 4.0, CELL - 4.0),
        );
        let down = held >> p & 1 != 0;
        let fill = if down {
            v.selection.bg_fill
        } else {
            v.faint_bg_color
        };
        painter.rect_filled(cell, 6.0, fill);
        painter.text(
            cell.center_top() + vec2(0.0, 9.0),
            Align2::CENTER_CENTER,
            *name,
            FontId::proportional(11.0),
            v.text_color(),
        );
        let Some(cal) = snapshot
            .as_ref()
            .and_then(|s| s.panels[p].sample)
            .map(|s| s.calibrated())
        else {
            continue;
        };
        let bottom = cell.bottom() - 6.0;
        let top = cell.top() + 18.0;
        for (i, &ch) in DRAW_ORDER.iter().enumerate().take(NUM_CHANNELS) {
            let left = cell.left() + 12.0 + i as f32 * 13.0;
            let value = f32::from(cal[ch].unwrap_or(0).max(0) as u16) / f32::from(CAL_MAX);
            let bar = Rect::from_min_max(pos2(left, top), pos2(left + 9.0, bottom));
            painter.rect_filled(bar, 1.0, v.extreme_bg_color);
            let y = bottom - value.min(1.0) * (bottom - top);
            painter.rect_filled(
                Rect::from_min_max(pos2(bar.left(), y), bar.max),
                1.0,
                if down {
                    Color32::WHITE
                } else {
                    v.text_color().gamma_multiply(0.5)
                },
            );
        }
    }
}
