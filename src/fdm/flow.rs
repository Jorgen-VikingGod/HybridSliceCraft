//! Flow that follows the move: pressure advance from a few measured points, less
//! plastic on short lines in small areas, and a limit on how fast the flow may change.

use super::writer::Mv;
use glam::DVec3;

/// Rows of numbers from text: one row per line or per `;`, numbers split by commas or spaces.
/// Rows that don't have `width` numbers are skipped.
pub fn rows(text: &str, width: usize) -> Vec<Vec<f64>> {
    text.split(['\n', ';'])
        .map(|l| l.split([',', ' ', '\t']).filter(|w| !w.trim().is_empty()).map(|w| w.trim().parse::<f64>()).collect::<Result<Vec<_>, _>>())
        .filter_map(|r| r.ok())
        .filter(|r| r.len() == width && r.iter().all(|v| v.is_finite()))
        .collect()
}

/// A line through points, flat past the first and the last.
pub fn along(points: &[(f64, f64)], x: f64) -> f64 {
    let Some(first) = points.first() else { return 1.0 };
    if x <= first.0 {
        return first.1;
    }
    for w in points.windows(2) {
        let ((x0, y0), (x1, y1)) = (w[0], w[1]);
        if x <= x1 {
            let t = if x1 - x0 > 1e-12 { (x - x0) / (x1 - x0) } else { 1.0 };
            return y0 + (y1 - y0) * t;
        }
    }
    points[points.len() - 1].1
}

/// The small-area curve: (line length in mm, flow factor), sorted by length.
pub fn small_area_curve(text: &str) -> Vec<(f64, f64)> {
    let mut c: Vec<(f64, f64)> = rows(text, 2).into_iter().map(|r| (r[0].max(0.0), r[1].clamp(0.0, 2.0))).collect();
    c.sort_by(|a, b| a.0.total_cmp(&b.0));
    c
}

/// Pressure advance measured at a few flows and accelerations.
#[derive(Clone, Debug, Default)]
pub struct PaModel {
    /// For each acceleration, sorted: (flow in mm³/s, pressure advance), sorted by flow.
    levels: Vec<(f64, Vec<(f64, f64)>)>,
}

impl PaModel {
    /// Reads rows of "flow, acceleration, value". None without a usable row.
    pub fn parse(text: &str) -> Option<PaModel> {
        let mut levels: Vec<(f64, Vec<(f64, f64)>)> = Vec::new();
        for r in rows(text, 3) {
            let (flow, accel, k) = (r[0], r[1], r[2].max(0.0));
            match levels.iter_mut().find(|l| (l.0 - accel).abs() < 0.5) {
                Some(l) => l.1.push((flow, k)),
                None => levels.push((accel, vec![(flow, k)])),
            }
        }
        if levels.is_empty() {
            return None;
        }
        for l in &mut levels {
            l.1.sort_by(|a, b| a.0.total_cmp(&b.0));
        }
        levels.sort_by(|a, b| a.0.total_cmp(&b.0));
        Some(PaModel { levels })
    }

    /// The value for a flow and an acceleration: along the flow at each measured
    /// acceleration, then between the two accelerations either side.
    pub fn value(&self, flow: f64, accel: f64) -> f64 {
        let at: Vec<(f64, f64)> = self.levels.iter().map(|(a, pts)| (*a, along(pts, flow))).collect();
        along(&at, accel)
    }
}

/// Slows extrusions so the flow (mm³/s) changes by at most `slope` mm³/s per second
/// between one move and the next. Moves where the flow has to climb or fall are cut
/// into pieces first, so only their ends slow down. A travel or a retraction starts over.
pub(super) fn limit_flow_change(moves: &mut Vec<Mv>, start: DVec3, slope: f64) {
    if slope <= 0.0 || moves.is_empty() {
        return;
    }
    const PIECE: f64 = 0.5;
    const MOST_PIECES: usize = 24;
    // Cut long extrusions next to a big change of flow.
    let flow_of = |m: &Mv| if let Mv::Ext { area, speed, .. } = m { Some(area * speed) } else { None };
    let mut out: Vec<Mv> = Vec::with_capacity(moves.len());
    let mut pos = start;
    for i in 0..moves.len() {
        let m = &moves[i];
        let to = match m {
            Mv::Travel { to, .. } | Mv::Ext { to, .. } => Some(*to),
            _ => None,
        };
        if let Mv::Ext { to, width, height, area, speed, feature } = m {
            let q = area * speed;
            let near = |j: Option<usize>| j.and_then(|j| moves.get(j)).and_then(flow_of);
            let differs = |o: Option<f64>| o.is_some_and(|o| (o - q).abs() > 1e-6);
            let len = pos.distance(*to);
            if (differs(near(i.checked_sub(1))) || differs(near(Some(i + 1)))) && len > PIECE * 1.5 {
                let n = ((len / PIECE).ceil() as usize).min(MOST_PIECES);
                for k in 1..=n {
                    let p = pos.lerp(*to, k as f64 / n as f64);
                    out.push(Mv::Ext { to: p, width: *width, height: *height, area: *area, speed: *speed, feature: *feature });
                }
                pos = *to;
                continue;
            }
        }
        out.push(m.clone());
        if let Some(t) = to {
            pos = t;
        }
    }
    *moves = out;

    // Lengths of each extrusion, then the flow each may have.
    let mut len = vec![0.0; moves.len()];
    let mut pos = start;
    for (i, m) in moves.iter().enumerate() {
        if let Mv::Travel { to, .. } | Mv::Ext { to, .. } = m {
            len[i] = pos.distance(*to);
            pos = *to;
        }
    }
    // A move at flow q over length L with bead area A takes L·A/q seconds; climbing by at most
    // slope·t from the flow before gives q² − q₀·q − slope·L·A ≤ 0.
    let most = |q0: f64, l: f64, a: f64| (q0 + (q0 * q0 + 4.0 * slope * l * a).sqrt()) * 0.5;
    let cap = |order: &mut dyn Iterator<Item = usize>, moves: &mut Vec<Mv>| {
        let mut before: Option<f64> = None;
        for i in order {
            match &mut moves[i] {
                Mv::Ext { area, speed, .. } => {
                    let q = *area * *speed;
                    if let Some(q0) = before {
                        let limit = most(q0, len[i], *area);
                        if q > limit {
                            *speed = limit / area.max(1e-9);
                        }
                    }
                    before = Some(*area * *speed);
                }
                Mv::Raw(_) => {}
                _ => before = None,
            }
        }
    };
    let n = moves.len();
    cap(&mut (0..n), moves);
    // Backwards, so the flow also falls gently into a slow part.
    cap(&mut (0..n).rev(), moves);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fdm::Feature;

    #[test]
    fn rows_skip_what_does_not_fit() {
        let r = rows("1, 2, 3\n4 5 6; x, 1, 2\n7, 8", 3);
        assert_eq!(r, vec![vec![1.0, 2.0, 3.0], vec![4.0, 5.0, 6.0]]);
    }

    #[test]
    fn pressure_advance_follows_flow_and_acceleration() {
        let m = PaModel::parse("5, 1000, 0.04\n20, 1000, 0.02\n5, 5000, 0.05\n20, 5000, 0.03").unwrap();
        assert!((m.value(5.0, 1000.0) - 0.04).abs() < 1e-9);
        assert!((m.value(12.5, 1000.0) - 0.03).abs() < 1e-9);
        assert!((m.value(12.5, 3000.0) - 0.035).abs() < 1e-9);
        // Flat past the measured points.
        assert!((m.value(40.0, 9000.0) - 0.03).abs() < 1e-9);
        assert!(PaModel::parse("nothing here").is_none());
    }

    #[test]
    fn flow_climbs_no_faster_than_the_limit() {
        let ext = |x: f64, speed: f64| Mv::Ext { to: DVec3::new(x, 0.0, 0.2), width: 0.4, height: 0.2, area: 0.08, speed, feature: Feature::InnerWall };
        // 2 mm slow, then 20 mm fast, then 2 mm slow.
        let mut moves = vec![ext(2.0, 10.0), ext(22.0, 200.0), ext(24.0, 10.0)];
        let slope = 200.0;
        limit_flow_change(&mut moves, DVec3::new(0.0, 0.0, 0.2), slope);
        let mut pos = DVec3::new(0.0, 0.0, 0.2);
        let mut prev: Option<f64> = None;
        let mut fastest: f64 = 0.0;
        for m in &moves {
            let Mv::Ext { to, area, speed, .. } = m else { continue };
            let q = area * speed;
            let t = pos.distance(*to) / speed;
            if let Some(p) = prev {
                // The change from the move before fits in the time of the one or the other.
                assert!((q - p).abs() <= slope * t.max(pos.distance(*to) / (p / area)) + 1e-6, "{p} to {q}");
            }
            fastest = fastest.max(*speed);
            prev = Some(q);
            pos = *to;
        }
        // The long middle still reaches its full speed.
        assert!(fastest > 199.0, "{fastest}");
        assert!(moves.len() > 10);
    }
}
