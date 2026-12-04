//! Organic tree supports: round branches that start thin under each overhang, grow thicker
//! as they go down, bend round the model with room to spare, and join into trunks that keep
//! the area of the branches they carry.

use crate::geom::{self, EdgeIndex, Region};
use glam::DVec2;

/// How organic branches grow.
#[derive(Clone, Copy, Debug)]
pub struct Shape {
    /// Radius where a branch touches the model.
    pub tip: f64,
    /// Radius a single branch grows to as it goes down.
    pub branch: f64,
    /// Steepest a branch may lean, as the sideways move per mm down.
    pub lean: f64,
    /// Room kept between a branch and the model, beyond the model's own gap.
    pub room: f64,
    /// How far apart tips are put under an overhang.
    pub spacing: f64,
}

/// Down this far, a branch grows from its tip to its full radius.
const GROWS_OVER: f64 = 6.0;
/// Trunks keep the area of what they carry, up to this radius.
const THICKEST: f64 = 6.0;

#[derive(Clone, Copy, Debug)]
struct Branch {
    p: DVec2,
    r: f64,
    /// How far below its tip the branch has come, in mm.
    depth: f64,
    /// Area of the full branches it carries, as radius squared.
    carried: f64,
    group: u32,
}

/// Which branches have joined, and which of them ended on the model.
#[derive(Default)]
struct Joins {
    parent: Vec<u32>,
    landed: Vec<bool>,
}

impl Joins {
    fn add(&mut self) -> u32 {
        self.parent.push(self.parent.len() as u32);
        self.landed.push(false);
        self.parent.len() as u32 - 1
    }
    fn find(&mut self, mut g: u32) -> u32 {
        while self.parent[g as usize] != g {
            let up = self.parent[self.parent[g as usize] as usize];
            self.parent[g as usize] = up;
            g = up;
        }
        g
    }
    fn join(&mut self, a: u32, b: u32) -> u32 {
        let (a, b) = (self.find(a), self.find(b));
        if a != b {
            self.parent[a as usize] = b;
            self.landed[b as usize] |= self.landed[a as usize];
        }
        b
    }
}

/// Tips under one layer's overhang: spread over it `spacing` apart, at least one per island.
fn tips(over: &Region, spacing: f64) -> Vec<DVec2> {
    let mut out = Vec::new();
    for isl in geom::islands(over) {
        let reg = isl.region();
        let before = out.len();
        for (a, b) in geom::hatch(&reg, 0.0, spacing, spacing * 0.5) {
            let count = (a.distance(b) / spacing).ceil().max(1.0) as usize;
            for k in 0..count {
                out.push(a.lerp(b, (k as f64 + 0.5) / count as f64));
            }
        }
        if out.len() == before {
            if let Some((mn, mx)) = geom::bbox(&reg) {
                out.push((mn + mx) * 0.5);
            }
        }
    }
    out
}

/// The circles of every branch on each layer, from the top down. `over[i]` is what needs
/// holding up on layer i, `keep_out[i]` where branches may not go (the model with its gap).
/// With `plate_only`, branches that would end on the model are taken out whole.
pub fn grow(over: &[Region], keep_out: &[EdgeIndex], heights: &[f64], gap: usize, shape: Shape, plate_only: bool) -> Vec<Vec<(DVec2, f64)>> {
    let n = over.len();
    let mut layers: Vec<Vec<(DVec2, f64, u32)>> = vec![Vec::new(); n];
    let mut branches: Vec<Branch> = Vec::new();
    let mut joins = Joins::default();
    for i in (0..n).rev() {
        if let Some(o) = over.get(i + gap + 1).filter(|o| !o.is_empty()) {
            for p in tips(o, shape.spacing) {
                branches.push(Branch { p, r: shape.tip, depth: 0.0, carried: shape.branch * shape.branch, group: joins.add() });
            }
        }
        if branches.is_empty() {
            continue;
        }
        let h = heights[i];
        let step = h * shape.lean;
        // Lean toward the nearest neighbour, so branches find each other and join.
        let before = branches.clone();
        for (k, b) in branches.iter_mut().enumerate() {
            let near = before
                .iter()
                .enumerate()
                .filter(|(o, _)| *o != k)
                .map(|(_, o)| o.p)
                .filter(|q| q.distance(b.p) < shape.spacing * 4.0)
                .min_by(|x, y| x.distance_squared(b.p).total_cmp(&y.distance_squared(b.p)));
            if let Some(q) = near {
                let d = q - b.p;
                let len = d.length();
                if len > 1e-6 {
                    b.p += d / len * step.min(len * 0.5);
                }
            }
        }
        // Keep clear of the model by the branch's own radius, moving sideways no more than
        // the lean allows. A branch that can't, ends on the model.
        let idx = &keep_out[i];
        branches.retain_mut(|b| {
            if idx.is_empty() {
                return true;
            }
            let room = b.r + shape.room;
            let inside = idx.inside(b.p);
            let near = if inside { idx.nearest_boundary(b.p) } else { idx.nearest_boundary_within(b.p, room) };
            let Some(q) = near else { return true };
            let away = if inside { (q - b.p).normalize_or_zero() } else { (b.p - q).normalize_or_zero() };
            let to = q + away * room;
            if to.distance(b.p) <= step * 1.5 + 1e-9 && !idx.inside(to) {
                b.p = to;
                return true;
            }
            if !inside {
                // Too close to slip past this layer: it narrows instead, but never below its tip.
                b.r = (q.distance(b.p) - shape.room).max(shape.tip);
                return true;
            }
            let g = joins.find(b.group);
            joins.landed[g as usize] = true;
            false
        });
        // Branches that touch become one trunk, with the area of both.
        let mut joined: Vec<Branch> = Vec::with_capacity(branches.len());
        'each: for b in &branches {
            for t in joined.iter_mut() {
                if t.p.distance(b.p) < (t.r + b.r) * 0.5 {
                    let (wt, wb) = (t.carried, b.carried);
                    t.p = (t.p * wt + b.p * wb) / (wt + wb);
                    t.carried = wt + wb;
                    t.depth = t.depth.max(b.depth);
                    t.r = t.r.max(b.r);
                    t.group = joins.join(b.group, t.group);
                    continue 'each;
                }
            }
            joined.push(*b);
        }
        branches = joined;
        for b in branches.iter_mut() {
            b.depth += h;
            // From the tip out to a full branch, then as thick as the area it carries.
            let grown = shape.tip + (shape.branch - shape.tip) * (b.depth / GROWS_OVER).min(1.0);
            let full = b.carried.sqrt().min(THICKEST);
            let want = if b.carried > shape.branch * shape.branch * 1.01 { full.max(grown) } else { grown };
            // Grow gently, so a trunk stays round.
            b.r = (b.r + h * shape.lean.max(0.3)).min(want).max(b.r.min(want));
        }
        layers[i] = branches.iter().map(|b| (b.p, b.r, b.group)).collect();
    }
    layers
        .into_iter()
        .map(|layer| {
            layer
                .into_iter()
                .filter(|(_, _, g)| {
                    let root = joins.find(*g) as usize;
                    !plate_only || !joins.landed[root]
                })
                .map(|(p, r, _)| (p, r))
                .collect()
        })
        .collect()
}
