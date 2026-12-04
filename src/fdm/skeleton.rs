//! Centre lines of narrow shapes, for walls that follow the part's real width.
//!
//! A narrow piece of a layer (a thin rib, a letter, the strip left between two
//! walls, a pointed tip) is drawn into a fine grid. Each cell learns how far it
//! is from the edge, the grid is thinned down to its one-cell-wide middle, and
//! the middle is traced into lines. Each point of a line is printed as wide as
//! the shape is there: twice its distance from the edge.

use super::{ExPath, Feature};
use crate::geom::{self, Region};
use glam::DVec2;

/// What shapes the centre lines.
#[derive(Clone, Copy, Debug)]
pub struct Widths {
    /// Narrower than this, a line is left out.
    pub min: f64,
    /// Wider than this, a line is printed at this width.
    pub max: f64,
    /// Widths are evened out over this length of line, in mm.
    pub transition: f64,
    /// A short branch into a corner blunter than this, in degrees, is left out:
    /// the walls already print that corner.
    pub angle: f64,
}

/// The most cells one piece is drawn into; larger pieces get coarser cells.
const MOST_CELLS: f64 = 2.0e6;

/// Variable-width centre lines for every island of `region`.
pub fn centre_lines(region: &Region, feature: Feature, widths: Widths) -> Vec<ExPath> {
    let mut out = Vec::new();
    for isl in geom::islands(region) {
        let reg = isl.region();
        if geom::region_area(&reg).abs() < widths.min * widths.min * 0.5 {
            continue;
        }
        for line in island_lines(&reg, widths) {
            out.extend(to_paths(&line, feature, widths));
        }
    }
    out
}

/// One traced line: points and the width at each.
type Line = Vec<(DVec2, f64)>;

struct Grid {
    origin: DVec2,
    cell: f64,
    nx: usize,
    ny: usize,
}

impl Grid {
    fn at(&self, i: usize, j: usize) -> DVec2 {
        self.origin + DVec2::new((i as f64 + 0.5) * self.cell, (j as f64 + 0.5) * self.cell)
    }
}

fn island_lines(reg: &Region, widths: Widths) -> Vec<Line> {
    let Some((mn, mx)) = geom::bbox(reg) else { return Vec::new() };
    let size = mx - mn;
    let mut cell = (widths.min / 6.0).clamp(0.01, 0.05);
    let cells = |c: f64| (size.x / c + 3.0) * (size.y / c + 3.0);
    while cells(cell) > MOST_CELLS {
        cell *= 1.5;
    }
    let g = Grid { origin: mn - DVec2::splat(cell), cell, nx: (size.x / cell).ceil() as usize + 3, ny: (size.y / cell).ceil() as usize + 3 };
    // Inside: the cell's centre lies in the region, found row by row.
    let mut inside = vec![false; g.nx * g.ny];
    for (a, b) in geom::hatch(reg, 0.0, cell, g.origin.y + cell * 0.5) {
        let j = ((a.y - g.origin.y) / cell - 0.5).round() as i64;
        if j < 0 || j as usize >= g.ny {
            continue;
        }
        let (x0, x1) = (a.x.min(b.x), a.x.max(b.x));
        let i0 = ((x0 - g.origin.x) / cell - 0.5).ceil().max(0.0) as usize;
        let i1 = (((x1 - g.origin.x) / cell - 0.5).floor() as i64).min(g.nx as i64 - 1);
        for i in i0..=(i1.max(-1) as usize).min(g.nx - 1) {
            if i as i64 <= i1 {
                inside[j as usize * g.nx + i] = true;
            }
        }
    }
    let dist = distance_to_edge(&inside, g.nx, g.ny);
    let mut skel = inside.clone();
    thin(&mut skel, g.nx, g.ny);
    let half = |k: usize| (dist[k].sqrt() - 0.5).max(0.5) * cell;
    let mut lines: Vec<Line> = trace(&skel, g.nx, g.ny)
        .into_iter()
        .map(|branch| branch.into_iter().map(|k| (g.at(k % g.nx, k / g.nx), 2.0 * half(k))).collect())
        .collect();
    stitch(&mut lines, cell * 2.5);
    prune(&mut lines, widths);
    for l in &mut lines {
        smooth(l, widths.transition);
    }
    lines
}

/// Squared distance, in cells, from each inside cell to the nearest outside
/// cell (exact, two passes of the lower envelope of parabolas).
fn distance_to_edge(inside: &[bool], nx: usize, ny: usize) -> Vec<f64> {
    const FAR: f64 = 1e20;
    let mut d: Vec<f64> = inside.iter().map(|&i| if i { FAR } else { 0.0 }).collect();
    let mut column = vec![0.0; ny];
    for i in 0..nx {
        for j in 0..ny {
            column[j] = d[j * nx + i];
        }
        let out = envelope(&column);
        for j in 0..ny {
            d[j * nx + i] = out[j];
        }
    }
    for j in 0..ny {
        let row = &d[j * nx..(j + 1) * nx].to_vec();
        let out = envelope(row);
        d[j * nx..(j + 1) * nx].copy_from_slice(&out);
    }
    d
}

/// One dimension of the distance transform: for each position the least
/// `f[q] + (p - q)²`.
fn envelope(f: &[f64]) -> Vec<f64> {
    let n = f.len();
    let mut out = vec![0.0; n];
    let mut v = vec![0usize; n];
    let mut z = vec![0.0f64; n + 1];
    let mut k = 0usize;
    z[0] = f64::NEG_INFINITY;
    z[1] = f64::INFINITY;
    for q in 1..n {
        loop {
            let p = v[k];
            let s = ((f[q] + (q * q) as f64) - (f[p] + (p * p) as f64)) / (2.0 * (q as f64 - p as f64));
            if s <= z[k] && k > 0 {
                k -= 1;
                continue;
            }
            if s <= z[k] {
                // k == 0 and the new parabola wins everywhere so far.
                v[0] = q;
                z[0] = f64::NEG_INFINITY;
                z[1] = f64::INFINITY;
                break;
            }
            k += 1;
            v[k] = q;
            z[k] = s;
            z[k + 1] = f64::INFINITY;
            break;
        }
    }
    k = 0;
    for (q, o) in out.iter_mut().enumerate() {
        while z[k + 1] < q as f64 {
            k += 1;
        }
        let p = v[k];
        *o = (q as f64 - p as f64).powi(2) + f[p];
    }
    out
}

/// Thins the inside cells down to lines one cell wide, keeping them connected
/// (Zhang and Suen's two sub-steps, repeated until nothing changes).
fn thin(g: &mut [bool], nx: usize, ny: usize) {
    let mut gone = Vec::new();
    loop {
        let mut changed = false;
        for step in 0..2 {
            gone.clear();
            for j in 1..ny - 1 {
                for i in 1..nx - 1 {
                    let k = j * nx + i;
                    if !g[k] {
                        continue;
                    }
                    // Neighbours clockwise from straight up.
                    let n = [g[k - nx], g[k - nx + 1], g[k + 1], g[k + nx + 1], g[k + nx], g[k + nx - 1], g[k - 1], g[k - nx - 1]];
                    let count = n.iter().filter(|b| **b).count();
                    if !(2..=6).contains(&count) {
                        continue;
                    }
                    let turns = (0..8).filter(|&m| !n[m] && n[(m + 1) % 8]).count();
                    if turns != 1 {
                        continue;
                    }
                    let (a, b) = if step == 0 { (n[0] && n[2] && n[4], n[2] && n[4] && n[6]) } else { (n[0] && n[2] && n[6], n[0] && n[4] && n[6]) };
                    if !a && !b {
                        gone.push(k);
                    }
                }
            }
            for &k in &gone {
                g[k] = false;
            }
            changed |= !gone.is_empty();
        }
        if !changed {
            break;
        }
    }
    // Thinning leaves steps on slanted lines: a cell whose neighbours stay
    // linked to each other without it carries nothing, and makes a false fork.
    // Take those out, but never the end of a line.
    for j in 1..ny - 1 {
        for i in 1..nx - 1 {
            let k = j * nx + i;
            if !g[k] {
                continue;
            }
            let n = [g[k - nx], g[k - nx + 1], g[k + 1], g[k + nx + 1], g[k + nx], g[k + nx - 1], g[k - 1], g[k - nx - 1]];
            if n.iter().filter(|b| **b).count() >= 2 && neighbour_groups(&n) == 1 {
                g[k] = false;
            }
        }
    }
}

/// How many separate groups the set cells around one cell form, linked
/// corner to corner as well as side to side (clockwise from straight up:
/// sides at even places, corners at odd).
fn neighbour_groups(n: &[bool; 8]) -> usize {
    let mut parent: [usize; 8] = [0, 1, 2, 3, 4, 5, 6, 7];
    fn root(p: &mut [usize; 8], mut i: usize) -> usize {
        while p[i] != i {
            i = p[i];
        }
        i
    }
    let mut link = |a: usize, b: usize| {
        if n[a] && n[b] {
            let (ra, rb) = (root(&mut parent, a), root(&mut parent, b));
            parent[ra] = rb;
        }
    };
    for m in 0..8 {
        // Cells next to each other around the ring touch.
        link(m, (m + 1) % 8);
    }
    for m in [0, 2, 4, 6] {
        // Two sides at right angles touch at their corners.
        link(m, (m + 2) % 8);
    }
    let mut roots: Vec<usize> = (0..8).filter(|&m| n[m]).map(|m| root(&mut parent, m)).collect();
    roots.sort_unstable();
    roots.dedup();
    roots.len()
}

/// The lines of a thinned grid, as runs of cells between ends and forks.
/// A closed ring with no fork comes back as one run that starts and ends on
/// the same cell.
fn trace(g: &[bool], nx: usize, ny: usize) -> Vec<Vec<usize>> {
    let around = |k: usize| -> Vec<usize> {
        let (i, j) = ((k % nx) as i64, (k / nx) as i64);
        let mut v = Vec::with_capacity(8);
        for (di, dj) in [(0, -1), (1, -1), (1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1)] {
            let (a, b) = (i + di, j + dj);
            if a >= 0 && b >= 0 && (a as usize) < nx && (b as usize) < ny && g[b as usize * nx + a as usize] {
                v.push(b as usize * nx + a as usize);
            }
        }
        v
    };
    let cells: Vec<usize> = (0..g.len()).filter(|&k| g[k]).collect();
    let is_node = |k: usize| around(k).len() != 2;
    let mut used: ahash::AHashSet<(usize, usize)> = ahash::AHashSet::new();
    let mut out = Vec::new();
    let walk = |start: usize, first: usize, used: &mut ahash::AHashSet<(usize, usize)>| -> Vec<usize> {
        let mut run = vec![start, first];
        used.insert((start, first));
        used.insert((first, start));
        let (mut prev, mut at) = (start, first);
        while !is_node(at) && at != start {
            let Some(next) = around(at).into_iter().find(|&n| n != prev && !used.contains(&(at, n))) else { break };
            used.insert((at, next));
            used.insert((next, at));
            run.push(next);
            prev = at;
            at = next;
        }
        run
    };
    for &k in cells.iter().filter(|&&k| is_node(k)) {
        if around(k).is_empty() {
            out.push(vec![k]);
            continue;
        }
        for n in around(k) {
            if !used.contains(&(k, n)) {
                let run = walk(k, n, &mut used);
                // Two forks side by side: no line between them.
                if !(run.len() == 2 && is_node(run[1])) {
                    out.push(run);
                }
            }
        }
    }
    // Rings without a fork.
    for &k in &cells {
        if let Some(n) = around(k).into_iter().find(|&n| !used.contains(&(k, n))) {
            out.push(walk(k, n, &mut used));
        }
    }
    out
}

/// Joins lines whose ends meet. Thinning leaves small knots of cells where a
/// line only bends, which split it; where exactly two ends lie within `reach`
/// of each other they become one line again, and a line whose two ends meet
/// closes into a ring. Where three or more ends meet, a real fork, each end
/// moves to their middle so the lines share it exactly.
fn stitch(lines: &mut Vec<Line>, reach: f64) {
    loop {
        let ends: Vec<(usize, bool, DVec2)> = lines.iter().enumerate().filter(|(_, l)| !l.is_empty()).flat_map(|(i, l)| [(i, false, l[0].0), (i, true, l[l.len() - 1].0)]).collect();
        let mut joined = false;
        for (a, &(la, end_a, pa)) in ends.iter().enumerate() {
            let near: Vec<usize> = (0..ends.len()).filter(|&b| b != a && ends[b].2.distance(pa) <= reach).collect();
            if near.len() != 1 {
                continue;
            }
            let (lb, end_b, pb) = ends[near[0]];
            // Only when the other end has no one else close by either.
            if (0..ends.len()).filter(|&c| c != near[0] && ends[c].2.distance(pb) <= reach).count() != 1 {
                continue;
            }
            if la == lb {
                // A ring: both ends of one line meet.
                let first = lines[la][0];
                if lines[la].len() > 3 && lines[la][lines[la].len() - 1].0 != first.0 {
                    lines[la].push(first);
                    joined = true;
                }
                continue;
            }
            let mut first = std::mem::take(&mut lines[la]);
            let mut second = std::mem::take(&mut lines[lb]);
            if !end_a {
                first.reverse();
            }
            if end_b {
                second.reverse();
            }
            first.extend(second);
            lines[la] = first;
            joined = true;
            break;
        }
        lines.retain(|l| !l.is_empty());
        if !joined {
            break;
        }
    }
    // Forks: three or more ends close together meet at their middle.
    let ends: Vec<(usize, bool, DVec2)> = lines.iter().enumerate().flat_map(|(i, l)| [(i, false, l[0].0), (i, true, l[l.len() - 1].0)]).collect();
    for &(_, _, p) in &ends {
        let group: Vec<&(usize, bool, DVec2)> = ends.iter().filter(|e| e.2.distance(p) <= reach).collect();
        if group.len() < 3 {
            continue;
        }
        let mid = group.iter().map(|e| e.2).sum::<DVec2>() / group.len() as f64;
        for &&(i, at_end, _) in &group {
            let l = &mut lines[i];
            let k = if at_end { l.len() - 1 } else { 0 };
            l[k].0 = mid;
        }
    }
}

/// Leaves out short branches running into a blunt corner: there the width
/// grows fast towards the fork, and the walls already print the corner.
/// A long branch, or one into a sharp tip, stays.
fn prune(lines: &mut Vec<Line>, w: Widths) {
    let ends = |l: &Line| (l[0].0, l[l.len() - 1].0);
    let mut count: ahash::AHashMap<(i64, i64), usize> = ahash::AHashMap::new();
    let key = |p: DVec2| ((p.x * 1000.0).round() as i64, (p.y * 1000.0).round() as i64);
    for l in lines.iter() {
        let (a, b) = ends(l);
        *count.entry(key(a)).or_default() += 1;
        *count.entry(key(b)).or_default() += 1;
    }
    let max_tan = (w.angle.to_radians() * 0.5).tan();
    lines.retain(|l| {
        if l.len() < 2 {
            return false;
        }
        let (a, b) = ends(l);
        let (free_a, free_b) = (count[&key(a)] == 1, count[&key(b)] == 1);
        // A branch is a spur when one end is free and the other is a fork.
        if free_a == free_b {
            return true;
        }
        let (tip, fork) = if free_a { (l[0], l[l.len() - 1]) } else { (l[l.len() - 1], l[0]) };
        let length: f64 = l.windows(2).map(|p| p[0].0.distance(p[1].0)).sum();
        let blunt = (fork.1 - tip.1) * 0.5 > length * max_tan;
        !(blunt && length < fork.1)
    });
}

/// Evens widths out along a line over `length` mm, so the flow changes gently.
fn smooth(l: &mut Line, length: f64) {
    if l.len() < 3 || length <= 0.0 {
        return;
    }
    let mut along = vec![0.0; l.len()];
    for k in 1..l.len() {
        along[k] = along[k - 1] + l[k - 1].0.distance(l[k].0);
    }
    let src: Vec<f64> = l.iter().map(|p| p.1).collect();
    let half = length * 0.5;
    let (mut lo, mut hi, mut sum) = (0usize, 0usize, 0.0);
    for k in 0..l.len() {
        while hi < l.len() && along[hi] <= along[k] + half {
            sum += src[hi];
            hi += 1;
        }
        while along[lo] < along[k] - half {
            sum -= src[lo];
            lo += 1;
        }
        l[k].1 = sum / (hi - lo) as f64;
    }
}

/// Lines for the printer: points about 0.2 mm apart, a new line wherever the
/// width changes by more than a tenth, and nothing narrower than the minimum.
fn to_paths(line: &Line, feature: Feature, w: Widths) -> Vec<ExPath> {
    let mut pts: Line = Vec::new();
    for &(p, width) in line {
        if pts.last().is_none_or(|q| q.0.distance(p) >= 0.2) {
            pts.push((p, width.min(w.max)));
        }
    }
    if let (Some(last), Some(end)) = (pts.last().copied(), line.last()) {
        if last.0.distance(end.0) > 1e-6 {
            pts.push((end.0, end.1.min(w.max)));
        }
    }
    let mut out = Vec::new();
    let mut run: Vec<DVec2> = Vec::new();
    let mut run_w: Vec<f64> = Vec::new();
    let flush = |run: &mut Vec<DVec2>, run_w: &mut Vec<f64>, out: &mut Vec<ExPath>| {
        if run.len() >= 2 {
            let width = run_w.iter().sum::<f64>() / run_w.len() as f64;
            out.push(ExPath::open(std::mem::take(run), width, feature));
        } else {
            run.clear();
        }
        run_w.clear();
    };
    for (k, &(p, width)) in pts.iter().enumerate() {
        if width < w.min {
            flush(&mut run, &mut run_w, &mut out);
            continue;
        }
        let mean = if run_w.is_empty() { width } else { run_w.iter().sum::<f64>() / run_w.len() as f64 };
        if !run.is_empty() && (width - mean).abs() > mean * 0.1 {
            let joint = run[run.len() - 1];
            flush(&mut run, &mut run_w, &mut out);
            // The next line starts where the last one ended, so nothing is left between.
            if k > 0 {
                run.push(joint);
                run_w.push(width);
            }
        }
        run.push(p);
        run_w.push(width);
    }
    flush(&mut run, &mut run_w, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn widths() -> Widths {
        Widths { min: 0.2, max: 0.8, transition: 0.4, angle: 10.0 }
    }

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Region {
        vec![geom::rect(DVec2::new(x0, y0), DVec2::new(x1, y1))]
    }

    /// Area the lines cover: length times width.
    fn covered(paths: &[ExPath]) -> f64 {
        paths.iter().map(|p| p.pts.windows(2).map(|s| s[0].distance(s[1])).sum::<f64>() * p.width).sum()
    }

    #[test]
    fn a_thin_strip_becomes_one_line_its_own_width() {
        let paths = centre_lines(&rect(0.0, 0.0, 20.0, 0.6), Feature::OuterWall, widths());
        assert!(!paths.is_empty());
        for p in &paths {
            assert!((p.width - 0.6).abs() < 0.06, "width {}", p.width);
            assert!(p.pts.iter().all(|q| (q.y - 0.3).abs() < 0.05), "{:?}", p.pts);
        }
        let length: f64 = paths.iter().map(|p| p.pts.windows(2).map(|s| s[0].distance(s[1])).sum::<f64>()).sum();
        assert!(length > 19.0 && length < 20.0, "{length}");
    }

    #[test]
    fn a_wedge_is_filled_with_a_line_growing_with_it() {
        // 20 mm long, 1.0 mm wide at its base, to a point.
        let wedge = vec![geom::path_from(&[DVec2::new(0.0, 0.0), DVec2::new(20.0, 0.5), DVec2::new(0.0, 1.0)])];
        let paths = centre_lines(&wedge, Feature::OuterWall, widths());
        let area = 10.0;
        let c = covered(&paths);
        assert!(c > area * 0.8 && c < area * 1.1, "covered {c} of {area}");
        assert!(paths.iter().all(|p| p.width >= 0.2 && p.width <= 0.8));
        // Wider lines towards the base.
        let at = |x: f64| paths.iter().find(|p| p.pts.iter().any(|q| (q.x - x).abs() < 0.3)).map(|p| p.width).unwrap_or(0.0);
        assert!(at(3.0) > at(12.0), "{} at 3 mm, {} at 12 mm", at(3.0), at(12.0));
    }

    #[test]
    fn a_ring_comes_back_as_a_closed_line() {
        let ring = geom::diff(&vec![geom::circle(DVec2::ZERO, 5.3, 96)], &vec![geom::circle(DVec2::ZERO, 4.7, 96)]);
        let paths = centre_lines(&ring, Feature::GapFill, widths());
        let length: f64 = paths.iter().map(|p| p.pts.windows(2).map(|s| s[0].distance(s[1])).sum::<f64>()).sum();
        let around = 2.0 * std::f64::consts::PI * 5.0;
        assert!((length - around).abs() < around * 0.05, "{length} of {around}");
        assert!(paths.iter().all(|p| (p.width - 0.6).abs() < 0.08), "{:?}", paths.iter().map(|p| p.width).collect::<Vec<_>>());
    }

    #[test]
    fn blunt_corner_spurs_are_left_out() {
        // An L of two 0.6 mm strips: one corner, no spurs into it.
        let l = geom::union(&[rect(0.0, 0.0, 10.0, 0.6), rect(0.0, 0.0, 0.6, 10.0)].concat());
        let paths = centre_lines(&l, Feature::OuterWall, widths());
        let ends: Vec<DVec2> = paths.iter().flat_map(|p| [p.pts[0], p.pts[p.pts.len() - 1]]).collect();
        // No line ends near the outer corner at (0, 0).
        // The lines meet at the inner elbow, about (0.3, 0.3), and nothing runs into the outer corner.
        assert!(ends.iter().all(|e| e.length() > 0.35), "{ends:?}");
    }

    #[test]
    fn the_distance_transform_is_exact_on_a_square() {
        let n = 9;
        let mut inside = vec![false; n * n];
        for j in 1..n - 1 {
            for i in 1..n - 1 {
                inside[j * n + i] = true;
            }
        }
        let d = distance_to_edge(&inside, n, n);
        assert_eq!(d[4 * n + 4], 16.0);
        assert_eq!(d[n + 1], 1.0);
        assert_eq!(d[2 * n + 3], 4.0);
    }
}
