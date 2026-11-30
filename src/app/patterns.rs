//! Little pictures of the infill patterns, shown in the pattern lists so the person can tell
//! them apart without slicing. Each is drawn by the slicer's own infill code on a small square:
//! one layer, and in the large picture a layer higher up faintly behind it, which shows the patterns that
//! turn or drift from layer to layer.

use std::f64::consts::PI;
use std::sync::OnceLock;

use egui::{Color32, Pos2, Rect, Sense, Stroke, Vec2};
use glam::DVec2;

use crate::fdm::infill;
use crate::geom;
use crate::profiles::InfillPattern;

/// The square the patterns are drawn on, in mm. At 20 % a few lines cross it, enough to
/// tell the patterns apart in a picture the size of a letter.
const SIDE: f64 = 13.0;
const DENSITY: f64 = 0.2;
const LINE: f64 = 0.45;

/// Lines in the unit square, y up.
type Lines = Vec<Vec<DVec2>>;

/// A pattern's picture: the layer drawn in full and the one behind it.
struct Picture {
    front: Lines,
    behind: Lines,
}

fn layer(p: InfillPattern, layer: usize, z: f64) -> Lines {
    if p == InfillPattern::Lightning {
        return lightning();
    }
    let square = vec![geom::rect(DVec2::ZERO, DVec2::splat(SIDE))];
    infill::sparse(p, &square, DENSITY, LINE, z, layer, PI / 4.0, 0.0)
        .into_iter()
        .map(|l| l.into_iter().map(|q| q / SIDE).collect())
        .collect()
}

/// Lightning infill grows branches under the top surfaces only, so it has no layer to cut from a
/// square. A tree stands in for it.
fn lightning() -> Lines {
    let p = |x: f64, y: f64| DVec2::new(x, y);
    vec![
        vec![p(0.5, 0.05), p(0.5, 0.45), p(0.25, 0.75), p(0.15, 0.95)],
        vec![p(0.5, 0.45), p(0.72, 0.7), p(0.85, 0.95)],
        vec![p(0.25, 0.75), p(0.4, 0.95)],
        vec![p(0.72, 0.7), p(0.6, 0.92)],
        vec![p(0.5, 0.25), p(0.8, 0.4)],
    ]
}

fn pictures() -> &'static [Picture] {
    static ALL: OnceLock<Vec<Picture>> = OnceLock::new();
    ALL.get_or_init(|| {
        InfillPattern::ALL
            .iter()
            .map(|&p| Picture {
                front: layer(p, 10, 2.0),
                behind: if p == InfillPattern::Lightning { Vec::new() } else { layer(p, 11, 6.0) },
            })
            .collect()
    })
}

/// Draws `pattern` in `rect`, in `color`.
pub fn paint(painter: &egui::Painter, rect: Rect, pattern: InfillPattern, color: Color32) {
    let Some(i) = InfillPattern::ALL.iter().position(|p| *p == pattern) else { return };
    let picture = &pictures()[i];
    painter.rect_stroke(rect, 2.0, Stroke::new(1.0, color.gamma_multiply(0.45)), egui::StrokeKind::Inside);
    let inner = rect.shrink(1.5);
    let at = |q: &DVec2| Pos2::new(inner.left() + q.x as f32 * inner.width(), inner.bottom() - q.y as f32 * inner.height());
    let width = (rect.width() / 22.0).clamp(1.0, 2.0);
    let draw = |lines: &Lines, stroke: Stroke| {
        for l in lines {
            painter.add(egui::Shape::line(l.iter().map(at).collect(), stroke));
        }
    };
    // The layer behind only where there is room for it: in a small picture it is noise.
    if rect.width() >= 48.0 {
        draw(&picture.behind, Stroke::new(width, color.gamma_multiply(0.3)));
    }
    draw(&picture.front, Stroke::new(width, color));
}

/// `pattern`'s picture, `size` points square, with a larger one on hover.
pub fn show(ui: &mut egui::Ui, pattern: InfillPattern, size: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let color = ui.visuals().text_color();
    paint(ui.painter(), rect, pattern, color);
    resp.on_hover_ui(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(120.0), Sense::hover());
        paint(ui.painter(), rect, pattern, ui.visuals().text_color());
        ui.label(crate::i18n::tr(pattern.label()));
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pattern_has_a_picture_inside_its_square() {
        for (p, picture) in InfillPattern::ALL.iter().zip(pictures()) {
            let length: f64 = picture.front.iter().flat_map(|l| l.windows(2)).map(|w| w[0].distance(w[1])).sum();
            assert!(length > 1.0, "{p:?} draws only {length} squares of line");
            for q in picture.front.iter().chain(&picture.behind).flatten() {
                assert!((-0.01..=1.01).contains(&q.x) && (-0.01..=1.01).contains(&q.y), "{p:?} draws outside at {q:?}");
            }
        }
        // The layer behind shows how a pattern changes going up: Rectilinear turns, Lines doesn't.
        let i = |p| InfillPattern::ALL.iter().position(|x| *x == p).unwrap();
        let all = pictures();
        let same = |pic: &Picture| pic.front.len() == pic.behind.len() && pic.front.iter().zip(&pic.behind).all(|(a, b)| a == b);
        assert!(same(&all[i(InfillPattern::Lines)]));
        assert!(!same(&all[i(InfillPattern::Rectilinear)]));
    }
}
