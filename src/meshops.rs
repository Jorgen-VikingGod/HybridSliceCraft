//! Tools that change a model's shape: joining, subtracting and intersecting models,
//! simplifying a model with too many triangles, and text or SVG drawings raised on or cut
//! into its surface.
//!
//! Booleans find where the triangles of the two surfaces cross. Every point of that seam is
//! named by the edge and the face that make it and worked out once, so both surfaces are cut
//! through exactly the same corners and the result closes. Each cut triangle is laid out
//! again along its seam pieces, and then every connected part of either surface is kept or
//! dropped by whether it lies inside the other model, found by casting rays.
//! Simplifying collapses edges in order of their quadric error (Garland and Heckbert,
//! "Surface Simplification Using Quadric Error Metrics", 1997).

use crate::geom::{self, Island, Region};
use crate::mesh::{Bvh, Mesh};
use glam::{DVec2, DVec3, Vec3};
use std::cmp::Ordering;
use std::collections::BinaryHeap;

// Hash maps with a fixed seed: the order a map is walked in decides some ties, and the same
// models must give the same result every time.
#[derive(Clone, Copy, Default)]
struct Fixed;
impl std::hash::BuildHasher for Fixed {
    type Hasher = ahash::AHasher;
    fn build_hasher(&self) -> ahash::AHasher {
        ahash::RandomState::with_seeds(0x243f_6a88, 0x85a3_08d3, 0x1319_8a2e, 0x0370_7344).build_hasher()
    }
}
type AHashMap<K, V> = std::collections::HashMap<K, V, Fixed>;
type AHashSet<K> = std::collections::HashSet<K, Fixed>;

// ------------------------------------------------------------------ booleans

/// How two models are combined.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoolOp {
    /// Both, as one solid.
    Join,
    /// The first, with the second taken out of it.
    Subtract,
    /// Only where both are.
    Intersect,
}

/// A corner of the result: an original corner of either model, or a seam point where an edge
/// of one model passes through a face of the other.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Key {
    /// Corner `i` of model 0 or 1.
    Corner(u8, u32),
    /// Model `m`'s edge (lower corner, higher corner) through face `f` of the other model.
    Cross(u8, u32, u32, u32),
}

/// Both models in one list of corners (model 1's after model 0's), in f64.
struct Pair<'a> {
    meshes: [&'a Mesh; 2],
    pos: [Vec<DVec3>; 2],
}

impl Pair<'_> {
    fn tri(&self, m: usize, f: u32) -> [u32; 3] {
        self.meshes[m].t[f as usize]
    }
    fn corner(&self, m: usize, i: u32) -> DVec3 {
        self.pos[m][i as usize]
    }
    /// Face `f`'s plane as (normal, a point), the normal not scaled.
    fn plane(&self, m: usize, f: u32) -> (DVec3, DVec3) {
        let t = self.tri(m, f);
        let (a, b, c) = (self.corner(m, t[0]), self.corner(m, t[1]), self.corner(m, t[2]));
        ((b - a).cross(c - a), a)
    }
    /// Which side of face `f` of model `m` corner `i` of the other model is on. A corner in
    /// the plane counts as in front, the same way every time, so every edge crosses a plane
    /// at most once and the two triangles sharing it agree.
    fn side(&self, m: usize, f: u32, i: u32) -> (f64, bool) {
        let (n, a) = self.plane(m, f);
        let d = n.dot(self.corner(1 - m, i) - a);
        (d, d >= 0.0)
    }
    /// Where edge (u, v) of model `m` passes through face `f` of the other model.
    fn cross(&self, m: usize, u: u32, v: u32, f: u32) -> (Key, DVec3) {
        let (u, v) = (u.min(v), u.max(v));
        let (du, _) = self.side(1 - m, f, u);
        let (dv, _) = self.side(1 - m, f, v);
        if du == 0.0 {
            return (Key::Corner(m as u8, u), self.corner(m, u));
        }
        if dv == 0.0 {
            return (Key::Corner(m as u8, v), self.corner(m, v));
        }
        let t = du / (du - dv);
        (Key::Cross(m as u8, u, v, f), self.corner(m, u).lerp(self.corner(m, v), t))
    }
    /// The two points where face `f` of model `m` meets the plane of face `g` of the other,
    /// when its corners are on both sides.
    fn crossing(&self, m: usize, f: u32, g: u32) -> Option<[(Key, DVec3); 2]> {
        let t = self.tri(m, f);
        let s = t.map(|i| self.side(1 - m, g, i).1);
        if s[0] == s[1] && s[1] == s[2] {
            return None;
        }
        let mut out = Vec::with_capacity(2);
        for k in 0..3 {
            if s[k] != s[(k + 1) % 3] {
                out.push(self.cross(m, t[k], t[(k + 1) % 3], g));
            }
        }
        (out.len() == 2).then(|| [out[0], out[1]])
    }
}

/// The seam piece where face `fa` of model 0 and face `fb` of model 1 cross, as its two ends.
fn seam_piece(p: &Pair, fa: u32, fb: u32) -> Option<[(Key, DVec3); 2]> {
    let a = p.crossing(0, fa, fb)?;
    let b = p.crossing(1, fb, fa)?;
    let dir = p.plane(0, fa).0.cross(p.plane(1, fb).0);
    if dir.length_squared() < 1e-24 {
        return None;
    }
    let t = |q: &(Key, DVec3)| q.1.dot(dir);
    let (a0, a1) = if t(&a[0]) <= t(&a[1]) { (a[0], a[1]) } else { (a[1], a[0]) };
    let (b0, b1) = if t(&b[0]) <= t(&b[1]) { (b[0], b[1]) } else { (b[1], b[0]) };
    // Both faces lie along the same line; the piece is where their stretches overlap.
    let lo = if t(&a0) >= t(&b0) { a0 } else { b0 };
    let hi = if t(&a1) <= t(&b1) { a1 } else { b1 };
    (t(&lo) < t(&hi) && lo.0 != hi.0).then_some([lo, hi])
}

/// Lay a triangle out again along the seam pieces on it. `corners` are the result's corner
/// numbers, `edge_points` the seam points on each edge (from corner k to k+1), `pieces` the
/// seam pieces; `at` gives any corner's position. Returns the new triangles, turned like
/// the original.
fn split_face(corners: [u32; 3], edge_points: [Vec<u32>; 3], pieces: &[(u32, u32)], at: &dyn Fn(u32) -> DVec3) -> Vec<[u32; 3]> {
    let (p0, p1, p2) = (at(corners[0]), at(corners[1]), at(corners[2]));
    let normal = (p1 - p0).cross(p2 - p0);
    // Flatten onto the plane the triangle faces most, keeping it anticlockwise.
    let axis = normal.abs().max_position();
    let flip = normal[axis] < 0.0;
    let flat = |p: DVec3| -> DVec2 {
        let q = match axis {
            0 => DVec2::new(p.y, p.z),
            1 => DVec2::new(p.z, p.x),
            _ => DVec2::new(p.x, p.y),
        };
        if flip { DVec2::new(q.y, q.x) } else { q }
    };
    // The graph: the triangle's edges cut at their seam points, and the seam pieces.
    let mut edges: AHashSet<(u32, u32)> = AHashSet::default();
    let add = |edges: &mut AHashSet<(u32, u32)>, a: u32, b: u32| {
        if a != b {
            edges.insert((a.min(b), a.max(b)));
        }
    };
    for k in 0..3 {
        let (a, b) = (corners[k], corners[(k + 1) % 3]);
        let (pa, pb) = (at(a), at(b));
        let mut on = edge_points[k].clone();
        on.sort_by(|x, y| (at(*x) - pa).dot(pb - pa).total_cmp(&(at(*y) - pa).dot(pb - pa)));
        on.dedup();
        let mut prev = a;
        for q in on.into_iter().chain([b]) {
            add(&mut edges, prev, q);
            prev = q;
        }
    }
    for &(a, b) in pieces {
        add(&mut edges, a, b);
    }
    // Loose ends inside the triangle (a seam that stops) bound nothing; take them away.
    loop {
        let mut degree: AHashMap<u32, u32> = AHashMap::default();
        for &(a, b) in &edges {
            *degree.entry(a).or_default() += 1;
            *degree.entry(b).or_default() += 1;
        }
        let before = edges.len();
        edges.retain(|(a, b)| degree[a] > 1 && degree[b] > 1);
        if edges.len() == before {
            break;
        }
    }
    // Neighbours of each point in anticlockwise order.
    let mut around: AHashMap<u32, Vec<u32>> = AHashMap::default();
    for &(a, b) in &edges {
        around.entry(a).or_default().push(b);
        around.entry(b).or_default().push(a);
    }
    let pos2: AHashMap<u32, DVec2> = around.keys().map(|&i| (i, flat(at(i)))).collect();
    for (i, list) in around.iter_mut() {
        let c = pos2[i];
        list.sort_by(|x, y| {
            let (dx, dy) = (pos2[x] - c, pos2[y] - c);
            dx.y.atan2(dx.x).total_cmp(&dy.y.atan2(dy.x))
        });
    }
    // Walk every face of the graph, keeping it on the left.
    let mut used: AHashSet<(u32, u32)> = AHashSet::default();
    let mut loops: Vec<Vec<u32>> = Vec::new();
    for &(a, b) in &edges {
        for (s, e) in [(a, b), (b, a)] {
            if used.contains(&(s, e)) {
                continue;
            }
            let mut ring = Vec::new();
            let (mut u, mut v) = (s, e);
            for _ in 0..100_000 {
                used.insert((u, v));
                ring.push(u);
                let list = &around[&v];
                let i = list.iter().position(|&x| x == u).unwrap_or(0);
                let w = list[(i + list.len() - 1) % list.len()];
                u = v;
                v = w;
                if (u, v) == (s, e) {
                    break;
                }
            }
            loops.push(ring);
        }
    }
    let area = |ring: &[u32]| -> f64 { (0..ring.len()).map(|i| pos2[&ring[i]].perp_dot(pos2[&ring[(i + 1) % ring.len()]])).sum::<f64>() * 0.5 };
    let inside = |ring: &[u32], p: DVec2| -> bool {
        let mut c = false;
        for i in 0..ring.len() {
            let (a, b) = (pos2[&ring[i]], pos2[&ring[(i + 1) % ring.len()]]);
            if (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x) {
                c = !c;
            }
        }
        c
    };
    let faces: Vec<&Vec<u32>> = loops.iter().filter(|r| area(r) > 0.0).collect();
    // A clockwise loop not running along the triangle's edge outlines a seam island: a hole in
    // the smallest face around it.
    let mut holes: Vec<Vec<&Vec<u32>>> = vec![Vec::new(); faces.len()];
    for ring in loops.iter().filter(|r| area(r) < 0.0 && !r.iter().any(|i| corners.contains(i))) {
        let p = pos2[&ring[0]];
        let holder = faces.iter().enumerate().filter(|(_, f)| !f.iter().any(|i| ring.contains(i)) && inside(f, p)).min_by(|x, y| area(x.1).total_cmp(&area(y.1)));
        if let Some((k, _)) = holder {
            holes[k].push(ring);
        }
    }
    // Triangulate each face, with points kept in fixed-point units of 1e-10 mm so each one
    // maps back to its corner number: two seam points can be as little as 1e-7 mm apart.
    let scale = 1e10 / geom::SCALE;
    let mut by_point: AHashMap<(i64, i64), u32> = AHashMap::default();
    let to_path = |ring: &[u32], by_point: &mut AHashMap<(i64, i64), u32>| -> clipper2_rust::Path64 {
        ring.iter()
            .map(|i| {
                let q = pos2[i] * scale;
                let p = clipper2_rust::Point64::new(geom::to_i(q.x), geom::to_i(q.y));
                by_point.insert((p.x, p.y), *i);
                p
            })
            .collect()
    };
    let mut out = Vec::new();
    for (k, face) in faces.iter().enumerate() {
        if face.len() == 3 && holes[k].is_empty() {
            out.push([face[0], face[1], face[2]]);
            continue;
        }
        let island = Island { outer: to_path(face, &mut by_point), holes: holes[k].iter().map(|h| to_path(h, &mut by_point)).collect() };
        let (pts, tris) = crate::mesh::triangulate(&island);
        // Ear clipping turns all its triangles one way; follow the face's own turn.
        let turn: f64 = tris.iter().map(|t| (pts[t[1] as usize] - pts[t[0] as usize]).perp_dot(pts[t[2] as usize] - pts[t[0] as usize])).sum();
        for t in tris {
            let t = if turn < 0.0 { [t[0], t[2], t[1]] } else { t };
            let id = |j: u32| -> Option<u32> {
                let p = geom::pt(pts[j as usize]);
                by_point.get(&(p.x, p.y)).copied()
            };
            if let (Some(a), Some(b), Some(c)) = (id(t[0]), id(t[1]), id(t[2])) {
                if a != b && b != c && a != c {
                    out.push([a, b, c]);
                }
            }
        }
    }
    // Faces were walked anticlockwise in the flattened view, which looks along the normal.
    out
}

/// Inside or outside a model for a point, by the number of surface crossings along three
/// rays; the majority wins, so a ray grazing an edge doesn't decide alone.
fn inside(bvh: &Bvh, p: Vec3) -> bool {
    let dirs = [Vec3::new(0.5773, 0.5774, 0.5772), Vec3::new(-0.3192, 0.8071, -0.4967), Vec3::new(0.7071, -0.4083, -0.5773)];
    let mut votes = 0;
    for d in dirs {
        let d = d.normalize();
        let mut origin = p;
        let mut crossings = 0;
        for _ in 0..1000 {
            let Some(hit) = bvh.cast(origin, d, 1e7) else { break };
            crossings += 1;
            origin = hit.point + d * 1e-4;
        }
        if crossings % 2 == 1 {
            votes += 1;
        }
    }
    votes >= 2
}

/// Where a piece of one surface lies against the other model.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Side {
    Inside,
    Outside,
    /// On the other surface, facing the same way.
    Same,
    /// On the other surface, facing the other way.
    Opposite,
}

fn side_of(bvh: &Bvh, tri: [DVec3; 3]) -> Side {
    let c = (tri[0] + tri[1] + tri[2]) / 3.0;
    let n = (tri[1] - tri[0]).cross(tri[2] - tri[0]).normalize_or_zero();
    // A piece lying on the other surface: a short ray across it meets a face parallel to it.
    let probe = 1e-3;
    if let Some(hit) = bvh.cast((c + n * probe).as_vec3(), (-n).as_vec3(), (2.0 * probe) as f32) {
        let d = hit.normal.as_dvec3().dot(n);
        if d.abs() > 0.999 && (hit.point.as_dvec3() - c).dot(n).abs() < 2e-4 {
            return if d > 0.0 { Side::Same } else { Side::Opposite };
        }
    }
    if inside(bvh, c.as_vec3()) {
        Side::Inside
    } else {
        Side::Outside
    }
}

fn tri_box(p: &Pair, m: usize, f: u32) -> (DVec3, DVec3) {
    let t = p.tri(m, f);
    let (a, b, c) = (p.corner(m, t[0]), p.corner(m, t[1]), p.corner(m, t[2]));
    (a.min(b).min(c), a.max(b).max(c))
}

/// Combine two closed models (both in the same coordinates).
pub fn boolean(a: &Mesh, b: &Mesh, op: BoolOp) -> Mesh {
    let (mut a, mut b) = (a.clone(), b.clone());
    weld_near(&mut a, 1e-6);
    weld_near(&mut b, 1e-6);
    let pair = Pair { meshes: [&a, &b], pos: [a.v.iter().map(|v| v.as_dvec3()).collect(), b.v.iter().map(|v| v.as_dvec3()).collect()] };
    let (na, nb) = (a.t.len() as u32, b.t.len() as u32);
    let grow = 1e-6;
    let bounds = |m: &Mesh| {
        let (lo, hi) = m.bounds();
        (lo.as_dvec3() - grow, hi.as_dvec3() + grow)
    };
    let (box_a, box_b) = (bounds(&a), bounds(&b));
    let touches = |x: (DVec3, DVec3), y: (DVec3, DVec3)| x.0.cmple(y.1).all() && y.0.cmple(x.1).all();
    // Model 1's faces near model 0, in a grid, to find the pairs that may cross.
    let near_b: Vec<u32> = (0..nb).filter(|&f| touches(tri_box(&pair, 1, f), box_a)).collect();
    let cell = {
        let size = box_b.1 - box_b.0;
        (size.x.max(size.y).max(size.z) / (near_b.len() as f64).cbrt().max(1.0)).max(0.05)
    };
    let key = |p: DVec3| ((p.x / cell).floor() as i64, (p.y / cell).floor() as i64, (p.z / cell).floor() as i64);
    let mut grid: AHashMap<(i64, i64, i64), Vec<u32>> = AHashMap::default();
    for &f in &near_b {
        let (lo, hi) = tri_box(&pair, 1, f);
        let (l, h) = (key(lo), key(hi));
        for x in l.0..=h.0 {
            for y in l.1..=h.1 {
                for z in l.2..=h.2 {
                    grid.entry((x, y, z)).or_default().push(f);
                }
            }
        }
    }
    let near_a: Vec<u32> = (0..na).filter(|&f| touches(tri_box(&pair, 0, f), box_b)).collect();
    let pieces: Vec<(u32, u32, [(Key, DVec3); 2])> = {
        use rayon::prelude::*;
        near_a
            .par_iter()
            .flat_map_iter(|&fa| {
                let (lo, hi) = tri_box(&pair, 0, fa);
                let (l, h) = (key(lo), key(hi));
                let mut seen = AHashSet::default();
                let mut found = Vec::new();
                for x in l.0..=h.0 {
                    for y in l.1..=h.1 {
                        for z in l.2..=h.2 {
                            for &fb in grid.get(&(x, y, z)).into_iter().flatten() {
                                if seen.insert(fb) && touches((lo, hi), tri_box(&pair, 1, fb)) {
                                    if let Some(s) = seam_piece(&pair, fa, fb) {
                                        found.push((fa, fb, s));
                                    }
                                }
                            }
                        }
                    }
                }
                found
            })
            .collect()
    };
    // Number the result's corners: both models' own, then the seam points. A seam point at
    // the very place of another point (a corner, or the same crossing named from the face on
    // the other side of an edge it passes through) takes that point's number.
    let mut v: Vec<DVec3> = pair.pos[0].iter().chain(pair.pos[1].iter()).copied().collect();
    let mut ids: AHashMap<Key, u32> = AHashMap::default();
    let offset = [0u32, a.v.len() as u32];
    let same = 1e-7f64;
    let gkey = |p: DVec3| ((p.x / 1e-3).floor() as i64, (p.y / 1e-3).floor() as i64, (p.z / 1e-3).floor() as i64);
    let mut spots: AHashMap<(i64, i64, i64), Vec<u32>> = AHashMap::default();
    for (i, p) in v.iter().enumerate() {
        spots.entry(gkey(*p)).or_default().push(i as u32);
    }
    let mut id_of = |k: Key, p: DVec3, v: &mut Vec<DVec3>| -> u32 {
        if let Key::Corner(m, i) = k {
            return offset[m as usize] + i;
        }
        if let Some(&i) = ids.get(&k) {
            return i;
        }
        let c = gkey(p);
        let mut found = None;
        'look: for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    for &i in spots.get(&(c.0 + dx, c.1 + dy, c.2 + dz)).into_iter().flatten() {
                        if v[i as usize].distance_squared(p) <= same * same {
                            found = Some(i);
                            break 'look;
                        }
                    }
                }
            }
        }
        let i = found.unwrap_or_else(|| {
            v.push(p);
            let i = v.len() as u32 - 1;
            spots.entry(c).or_default().push(i);
            i
        });
        ids.insert(k, i);
        i
    };
    // Seam pieces and edge points per cut face, for both models.
    let mut cut: [AHashMap<u32, (Vec<(u32, u32)>, [Vec<u32>; 3])>; 2] = [AHashMap::default(), AHashMap::default()];
    // Each seam piece, with the two faces that made it.
    let mut seam: AHashMap<(u32, u32), (u32, u32)> = AHashMap::default();
    for (fa, fb, [p, q]) in &pieces {
        let (i, j) = (id_of(p.0, p.1, &mut v), id_of(q.0, q.1, &mut v));
        if i == j {
            continue;
        }
        seam.insert((i.min(j), i.max(j)), (*fa, *fb));
        for (m, f) in [(0usize, *fa), (1, *fb)] {
            let entry = cut[m].entry(f).or_insert_with(|| (Vec::new(), [Vec::new(), Vec::new(), Vec::new()]));
            entry.0.push((i, j));
            let t = pair.tri(m, f).map(|x| offset[m] + x);
            // A seam point on one of the face's edges cuts that edge.
            for id in [i, j] {
                if t.contains(&id) {
                    continue;
                }
                let p = v[id as usize];
                for k in 0..3 {
                    let (x, y) = (v[t[k] as usize], v[t[(k + 1) % 3] as usize]);
                    let d = y - x;
                    let s = (p - x).dot(d) / d.length_squared().max(1e-30);
                    if s > 0.0 && s < 1.0 && (x + d * s).distance_squared(p) <= same * same * 100.0 {
                        entry.1[k].push(id);
                    }
                }
            }
        }
    }
    // A face's edge is cut wherever the neighbour across it was, too.
    for m in 0..2 {
        let mut by_edge: AHashMap<(u32, u32), Vec<u32>> = AHashMap::default();
        for (f, (_, pts)) in &cut[m] {
            let t = pair.tri(m, *f).map(|x| offset[m] + x);
            for k in 0..3 {
                let (x, y) = (t[k], t[(k + 1) % 3]);
                by_edge.entry((x.min(y), x.max(y))).or_default().extend(&pts[k]);
            }
        }
        for (_, list) in by_edge.iter_mut() {
            list.sort_unstable();
            list.dedup();
        }
        let faces = pair.meshes[m].t.len() as u32;
        for f in 0..faces {
            let t = pair.tri(m, f).map(|x| offset[m] + x);
            let pts: [Vec<u32>; 3] = std::array::from_fn(|k| {
                let (x, y) = (t[k], t[(k + 1) % 3]);
                by_edge.get(&(x.min(y), x.max(y))).cloned().unwrap_or_default()
            });
            if pts.iter().any(|p| !p.is_empty()) {
                let entry = cut[m].entry(f).or_insert_with(|| (Vec::new(), [Vec::new(), Vec::new(), Vec::new()]));
                entry.1 = pts;
            }
        }
    }
    // Every face of both models, cut ones laid out again: (model, triangle).
    let at = |i: u32| v[i as usize];
    let mut tris: Vec<(u8, [u32; 3])> = Vec::with_capacity((na + nb) as usize + pieces.len() * 4);
    for m in 0..2 {
        for f in 0..pair.meshes[m].t.len() as u32 {
            let corners = pair.tri(m, f).map(|i| offset[m] + i);
            match cut[m].get(&f) {
                Some((pcs, pts)) => {
                    for t in split_face(corners, pts.clone(), pcs, &at) {
                        tris.push((m as u8, t));
                    }
                }
                None => tris.push((m as u8, corners)),
            }
        }
    }
    // Parts of each surface that hang together without crossing the seam are all inside or
    // all outside: one ray decides for each.
    let mut parent: Vec<u32> = (0..tris.len() as u32).collect();
    fn root(p: &mut [u32], mut i: u32) -> u32 {
        while p[i as usize] != i {
            p[i as usize] = p[p[i as usize] as usize];
            i = p[i as usize];
        }
        i
    }
    // Only within one model: two models' pieces can share an edge between seam points that
    // is no seam piece itself (where both faces drew the same line across), and must not join.
    let mut by_edge: AHashMap<(u8, u32, u32), u32> = AHashMap::with_capacity_and_hasher(tris.len() * 2, Fixed::default());
    for (ti, (m, t)) in tris.iter().enumerate() {
        for k in 0..3 {
            let (x, y) = (t[k], t[(k + 1) % 3]);
            let e = (x.min(y), x.max(y));
            if seam.contains_key(&e) {
                continue;
            }
            let e = (*m, e.0, e.1);
            match by_edge.get(&e) {
                Some(&other) => {
                    let (r1, r2) = (root(&mut parent, ti as u32), root(&mut parent, other));
                    if r1 != r2 {
                        parent[r2 as usize] = r1;
                    }
                }
                None => {
                    by_edge.insert(e, ti as u32);
                }
            }
        }
    }
    let area = |t: &[u32; 3]| (at(t[1]) - at(t[0])).cross(at(t[2]) - at(t[0])).length();
    let bvh = [Bvh::new(&a), Bvh::new(&b)];
    let boxes = [box_a, box_b];
    // Triangles lying on the other surface (faces touching) are decided one by one.
    let flat_on: Vec<Option<Side>> = {
        use rayon::prelude::*;
        tris.par_iter()
            .map(|(m, t)| {
                let p = t.map(at);
                let bx = (p[0].min(p[1]).min(p[2]), p[0].max(p[1]).max(p[2]));
                if !touches(bx, boxes[1 - *m as usize]) {
                    return None;
                }
                // Three corners in a row (an edge cut at a seam point) face nowhere; such a
                // sliver goes with the part around it.
                let longest = (p[1] - p[0]).length_squared().max((p[2] - p[1]).length_squared()).max((p[0] - p[2]).length_squared());
                if (p[1] - p[0]).cross(p[2] - p[0]).length() <= 1e-6 * longest {
                    return None;
                }
                match side_of(&bvh[1 - *m as usize], p) {
                    s @ (Side::Same | Side::Opposite) => Some(s),
                    _ => None,
                }
            })
            .collect()
    };
    let mut pick: AHashMap<u32, usize> = AHashMap::default();
    for ti in 0..tris.len() {
        let r = root(&mut parent, ti as u32);
        if flat_on[ti].is_some() {
            pick.entry(r).or_insert(ti);
            continue;
        }
        let best = pick.entry(r).or_insert(ti);
        if flat_on[*best].is_some() || area(&tris[ti].1) > area(&tris[*best].1) {
            *best = ti;
        }
    }
    // Next to the seam, a part is outside the other model where its triangles stand in front
    // of the other model's face there: exact, where a ray from close by could miscount.
    let mut lean: AHashMap<u32, f64> = AHashMap::default();
    for ti in 0..tris.len() {
        let (m, t) = tris[ti];
        if flat_on[ti].is_some() {
            continue;
        }
        for k in 0..3 {
            let (x, y) = (t[k], t[(k + 1) % 3]);
            let Some(&(fa, fb)) = seam.get(&(x.min(y), x.max(y))) else { continue };
            let (n, o) = if m == 0 { pair.plane(1, fb) } else { pair.plane(0, fa) };
            let d = n.normalize_or_zero().dot(at(t[(k + 2) % 3]) - o);
            *lean.entry(root(&mut parent, ti as u32)).or_default() += d;
        }
    }
    let sides: AHashMap<u32, Side> = {
        use rayon::prelude::*;
        pick.par_iter()
            .map(|(&r, &ti)| {
                let (m, t) = tris[ti];
                let c = t.map(at);
                let mid = ((c[0] + c[1] + c[2]) / 3.0).as_vec3();
                let s = match (flat_on[ti], lean.get(&r)) {
                    (Some(s), _) => s,
                    (None, Some(&d)) if d != 0.0 => if d > 0.0 { Side::Outside } else { Side::Inside },
                    _ => if inside(&bvh[1 - m as usize], mid) { Side::Inside } else { Side::Outside },
                };
                (r, s)
            })
            .collect::<Vec<_>>()
            .into_iter()
            .collect()
    };
    let keep = |m: u8, s: Side| match (op, m) {
        (BoolOp::Join, 0) => matches!(s, Side::Outside | Side::Same),
        (BoolOp::Subtract, 0) => matches!(s, Side::Outside | Side::Opposite),
        (BoolOp::Intersect, 0) => matches!(s, Side::Inside | Side::Same),
        (BoolOp::Join, _) => s == Side::Outside,
        (_, _) => s == Side::Inside,
    };
    let mut out = Mesh { v: v.iter().map(|p| p.as_vec3()).collect(), t: Vec::new() };
    for ti in 0..tris.len() {
        let (m, mut t) = tris[ti];
        let s = flat_on[ti].unwrap_or_else(|| sides[&root(&mut parent, ti as u32)]);
        if keep(m, s) {
            if m == 1 && op == BoolOp::Subtract {
                t.swap(1, 2);
            }
            out.t.push(t);
        }
    }
    // Corners of the two models at the very same place (faces that touch) become one.
    weld_near(&mut out, 1e-6);
    drop_folds(&mut out);
    out.compact();
    out
}

/// Remove triangles with a repeated corner, and pairs of the same triangle facing both ways
/// (a fold of no thickness); of two copies facing the same way, one stays.
fn drop_folds(m: &mut Mesh) {
    let mut seen: AHashMap<[u32; 3], (usize, bool)> = AHashMap::with_capacity_and_hasher(m.t.len(), Fixed::default());
    let mut keep = vec![true; m.t.len()];
    for (i, t) in m.t.iter().enumerate() {
        if t[0] == t[1] || t[1] == t[2] || t[0] == t[2] {
            keep[i] = false;
            continue;
        }
        // The same three corners in turning order, starting at the smallest.
        let low = *t.iter().min().unwrap_or(&t[0]);
        let r = t.iter().position(|x| *x == low).unwrap_or(0);
        let k = [t[r], t[(r + 1) % 3], t[(r + 2) % 3]];
        let flipped = [k[0], k[2], k[1]];
        if let Some(&(j, true)) = seen.get(&flipped) {
            keep[i] = false;
            keep[j] = false;
            seen.insert(flipped, (j, false));
        } else if seen.get(&k).is_some_and(|x| x.1) {
            keep[i] = false;
        } else {
            seen.insert(k, (i, true));
        }
    }
    let mut i = 0;
    m.t.retain(|_| {
        i += 1;
        keep[i - 1]
    });
}

/// Join corners closer than `eps`, looking in the neighbouring grid cells too, so two
/// copies of one point on either side of a cell border still meet. Triangles that lose a
/// corner go.
pub fn weld_near(m: &mut Mesh, eps: f32) {
    let k = 1.0 / eps;
    let cell = |p: Vec3| ((p.x * k).floor() as i64, (p.y * k).floor() as i64, (p.z * k).floor() as i64);
    let mut grid: AHashMap<(i64, i64, i64), Vec<u32>> = AHashMap::with_capacity_and_hasher(m.v.len(), Fixed::default());
    let mut kept: Vec<Vec3> = Vec::with_capacity(m.v.len());
    let mut remap = Vec::with_capacity(m.v.len());
    for p in &m.v {
        let c = cell(*p);
        let mut found = None;
        'look: for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    if let Some(list) = grid.get(&(c.0 + dx, c.1 + dy, c.2 + dz)) {
                        if let Some(&i) = list.iter().find(|&&i| kept[i as usize].distance_squared(*p) <= eps * eps) {
                            found = Some(i);
                            break 'look;
                        }
                    }
                }
            }
        }
        let id = found.unwrap_or_else(|| {
            kept.push(*p);
            let id = kept.len() as u32 - 1;
            grid.entry(c).or_default().push(id);
            id
        });
        remap.push(id);
    }
    m.v = kept;
    m.t = m.t.iter().map(|t| [remap[t[0] as usize], remap[t[1] as usize], remap[t[2] as usize]]).filter(|t| t[0] != t[1] && t[1] != t[2] && t[0] != t[2]).collect();
}

/// Where a cut left a corner of one triangle in the middle of a neighbour's edge, split
/// the neighbour there, so the surface is closed again.
pub fn fix_t_junctions(m: &mut Mesh) -> usize {
    let tol = 1e-4f64;
    let mut fixed = 0;
    for _ in 0..4 {
        let mut count: AHashMap<(u32, u32), u32> = AHashMap::with_capacity_and_hasher(m.t.len() * 2, Fixed::default());
        for t in &m.t {
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                *count.entry((a.min(b), a.max(b))).or_default() += 1;
            }
        }
        let open: AHashSet<(u32, u32)> = count.into_iter().filter(|(_, c)| *c == 1).map(|(e, _)| e).collect();
        if open.is_empty() {
            break;
        }
        // Corners of open edges, in a grid, are the only ones that can sit on another open edge.
        let corners: Vec<u32> = {
            let mut s: Vec<u32> = open.iter().flat_map(|&(a, b)| [a, b]).collect();
            s.sort_unstable();
            s.dedup();
            s
        };
        let cell = 0.5f32;
        let key = |p: Vec3| ((p.x / cell).floor() as i32, (p.y / cell).floor() as i32, (p.z / cell).floor() as i32);
        let mut grid: AHashMap<(i32, i32, i32), Vec<u32>> = AHashMap::default();
        for &c in &corners {
            grid.entry(key(m.v[c as usize])).or_default().push(c);
        }
        let mut changed = false;
        let mut new_t = Vec::with_capacity(m.t.len());
        for t in std::mem::take(&mut m.t) {
            let mut split_at: Option<(usize, Vec<u32>)> = None;
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                if !open.contains(&(a.min(b), a.max(b))) {
                    continue;
                }
                let (pa, pb) = (m.v[a as usize].as_dvec3(), m.v[b as usize].as_dvec3());
                let d = pb - pa;
                let len2 = d.length_squared();
                if len2 < 1e-12 {
                    continue;
                }
                let (lo, hi) = (key(pa.min(pb).as_vec3()), key(pa.max(pb).as_vec3()));
                let cells = (hi.0 - lo.0 + 1) as i64 * (hi.1 - lo.1 + 1) as i64 * (hi.2 - lo.2 + 1) as i64;
                let mut on: Vec<(f64, u32)> = Vec::new();
                let mut test = |c: u32| {
                    if c == a || c == b {
                        return;
                    }
                    if t.contains(&c) {
                        return;
                    }
                    let p = m.v[c as usize].as_dvec3();
                    let s = (p - pa).dot(d) / len2;
                    if s > 1e-6 && s < 1.0 - 1e-6 && (pa + d * s).distance_squared(p) < tol * tol {
                        on.push((s, c));
                    }
                };
                if cells > 20_000 {
                    corners.iter().for_each(|&c| test(c));
                } else {
                    for x in lo.0..=hi.0 {
                        for y in lo.1..=hi.1 {
                            for z in lo.2..=hi.2 {
                                if let Some(list) = grid.get(&(x, y, z)) {
                                    list.iter().for_each(|&c| test(c));
                                }
                            }
                        }
                    }
                }
                if !on.is_empty() {
                    on.sort_by(|x, y| x.0.total_cmp(&y.0));
                    on.dedup_by_key(|x| x.1);
                    split_at = Some((k, on.into_iter().map(|x| x.1).collect()));
                    break;
                }
            }
            match split_at {
                Some((k, points)) => {
                    let (a, b, c) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
                    let mut prev = a;
                    for p in points.into_iter().chain([b]) {
                        new_t.push([prev, p, c]);
                        prev = p;
                    }
                    fixed += 1;
                    changed = true;
                }
                None => new_t.push(t),
            }
        }
        m.t = new_t;
        if !changed {
            break;
        }
    }
    fixed
}

// ------------------------------------------------------------------ simplify

/// A symmetric 4×4 quadric: a² ab ac ad b² bc bd c² cd d².
#[derive(Clone, Copy, Default)]
struct Quadric([f64; 10]);

impl Quadric {
    fn plane(n: DVec3, d: f64, w: f64) -> Quadric {
        let (a, b, c) = (n.x, n.y, n.z);
        Quadric([a * a * w, a * b * w, a * c * w, a * d * w, b * b * w, b * c * w, b * d * w, c * c * w, c * d * w, d * d * w])
    }
    fn add(&self, o: &Quadric) -> Quadric {
        let mut q = *self;
        for i in 0..10 {
            q.0[i] += o.0[i];
        }
        q
    }
    fn error(&self, p: DVec3) -> f64 {
        let q = &self.0;
        let (x, y, z) = (p.x, p.y, p.z);
        q[0] * x * x + 2.0 * q[1] * x * y + 2.0 * q[2] * x * z + 2.0 * q[3] * x + q[4] * y * y + 2.0 * q[5] * y * z + 2.0 * q[6] * y + q[7] * z * z + 2.0 * q[8] * z + q[9]
    }
    /// The point of least error, when there is one.
    fn best(&self) -> Option<DVec3> {
        let q = &self.0;
        let m = glam::DMat3::from_cols(DVec3::new(q[0], q[1], q[2]), DVec3::new(q[1], q[4], q[5]), DVec3::new(q[2], q[5], q[7]));
        let det = m.determinant();
        (det.abs() > 1e-10).then(|| m.inverse() * -DVec3::new(q[3], q[6], q[8]))
    }
}

#[derive(PartialEq)]
struct Candidate {
    cost: f64,
    a: u32,
    b: u32,
    stamp: (u32, u32),
    at: DVec3,
}
impl Eq for Candidate {}
impl Ord for Candidate {
    fn cmp(&self, o: &Self) -> Ordering {
        o.cost.total_cmp(&self.cost)
    }
}
impl PartialOrd for Candidate {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

/// Fewer triangles, with no corner moving further than about `max_error` mm from the
/// original surface. Open borders stay where they are.
pub fn simplify(mesh: &Mesh, max_error: f32) -> Mesh {
    let mut m = mesh.clone();
    m.weld(1e-5);
    let nv = m.v.len();
    let mut pos: Vec<DVec3> = m.v.iter().map(|v| v.as_dvec3()).collect();
    let mut faces = m.t.clone();
    let mut alive = vec![true; faces.len()];
    let mut vf: Vec<Vec<u32>> = vec![Vec::new(); nv];
    let mut q = vec![Quadric::default(); nv];
    let mut edge_faces: AHashMap<(u32, u32), u32> = AHashMap::default();
    for (fi, f) in faces.iter().enumerate() {
        let (a, b, c) = (pos[f[0] as usize], pos[f[1] as usize], pos[f[2] as usize]);
        let n = (b - a).cross(c - a);
        let len = n.length();
        if len > 1e-14 {
            let n = n / len;
            let k = Quadric::plane(n, -n.dot(a), 1.0);
            for &i in f {
                q[i as usize] = q[i as usize].add(&k);
            }
        }
        for k in 0..3 {
            vf[f[k] as usize].push(fi as u32);
            let (x, y) = (f[k], f[(k + 1) % 3]);
            *edge_faces.entry((x.min(y), x.max(y))).or_default() += 1;
        }
    }
    // An open border is held in place by planes standing on it.
    let mut border = vec![false; nv];
    for f in &faces {
        let (a, b, c) = (pos[f[0] as usize], pos[f[1] as usize], pos[f[2] as usize]);
        let n = (b - a).cross(c - a).normalize_or_zero();
        for k in 0..3 {
            let (x, y) = (f[k], f[(k + 1) % 3]);
            if edge_faces[&(x.min(y), x.max(y))] == 1 {
                border[x as usize] = true;
                border[y as usize] = true;
                let e = pos[y as usize] - pos[x as usize];
                let side = e.cross(n).normalize_or_zero();
                let k2 = Quadric::plane(side, -side.dot(pos[x as usize]), 1.0);
                q[x as usize] = q[x as usize].add(&k2);
                q[y as usize] = q[y as usize].add(&k2);
            }
        }
    }
    let limit = (max_error as f64).powi(2);
    let mut stamp = vec![0u32; nv];
    let mut dead = vec![false; nv];
    let candidate = |a: u32, b: u32, pos: &[DVec3], q: &[Quadric], stamp: &[u32], border: &[bool]| -> Option<Candidate> {
        let qq = q[a as usize].add(&q[b as usize]);
        let (pa, pb) = (pos[a as usize], pos[b as usize]);
        // A border corner stays on the border: it may only move to the other end along it.
        let mut options = vec![pa, pb, (pa + pb) * 0.5];
        if let Some(p) = qq.best() {
            if p.distance(pa + (pb - pa) * 0.5) <= pa.distance(pb) {
                options.push(p);
            }
        }
        if border[a as usize] && !border[b as usize] {
            options = vec![pa];
        } else if border[b as usize] && !border[a as usize] {
            options = vec![pb];
        }
        let (at, cost) = options.into_iter().map(|p| (p, qq.error(p).max(0.0))).min_by(|x, y| x.1.total_cmp(&y.1))?;
        Some(Candidate { cost, a, b, stamp: (stamp[a as usize], stamp[b as usize]), at })
    };
    let mut heap = BinaryHeap::new();
    for &(a, b) in edge_faces.keys() {
        if let Some(c) = candidate(a, b, &pos, &q, &stamp, &border) {
            heap.push(c);
        }
    }
    let neighbours = |v: u32, faces: &[[u32; 3]], alive: &[bool], vf: &[Vec<u32>]| -> AHashSet<u32> {
        vf[v as usize].iter().filter(|&&f| alive[f as usize]).flat_map(|&f| faces[f as usize]).filter(|&x| x != v).collect()
    };
    while let Some(c) = heap.pop() {
        if c.cost > limit {
            break;
        }
        let (a, b) = (c.a, c.b);
        if dead[a as usize] || dead[b as usize] || (stamp[a as usize], stamp[b as usize]) != c.stamp {
            continue;
        }
        let shared: Vec<u32> = vf[a as usize].iter().copied().filter(|&f| alive[f as usize] && faces[f as usize].contains(&b)).collect();
        if shared.is_empty() || shared.len() > 2 {
            continue;
        }
        // The two ends may share only the corners of the faces on the edge, or the surface pinches.
        let (na, nb) = (neighbours(a, &faces, &alive, &vf), neighbours(b, &faces, &alive, &vf));
        if na.intersection(&nb).count() != shared.len() {
            continue;
        }
        // No face around the edge may turn over or shrink to nothing.
        let mut ok = true;
        for &f in vf[a as usize].iter().chain(vf[b as usize].iter()) {
            if !alive[f as usize] || shared.contains(&f) {
                continue;
            }
            let t = faces[f as usize];
            let p = |i: u32| if i == a || i == b { c.at } else { pos[i as usize] };
            let old = (pos[t[1] as usize] - pos[t[0] as usize]).cross(pos[t[2] as usize] - pos[t[0] as usize]);
            let new = (p(t[1]) - p(t[0])).cross(p(t[2]) - p(t[0]));
            if new.length_squared() < 1e-14 || old.normalize_or_zero().dot(new.normalize_or_zero()) < 0.2 {
                ok = false;
                break;
            }
        }
        if !ok {
            continue;
        }
        for &f in &shared {
            alive[f as usize] = false;
        }
        let moved: Vec<u32> = vf[b as usize].iter().copied().filter(|&f| alive[f as usize]).collect();
        for f in moved {
            for i in faces[f as usize].iter_mut() {
                if *i == b {
                    *i = a;
                }
            }
            vf[a as usize].push(f);
        }
        vf[b as usize].clear();
        vf[a as usize].retain(|&f| alive[f as usize]);
        dead[b as usize] = true;
        pos[a as usize] = c.at;
        q[a as usize] = q[a as usize].add(&q[b as usize]);
        border[a as usize] |= border[b as usize];
        stamp[a as usize] += 1;
        for n in neighbours(a, &faces, &alive, &vf) {
            if let Some(c) = candidate(a, n, &pos, &q, &stamp, &border) {
                heap.push(c);
            }
        }
    }
    let mut out = Mesh { v: pos.iter().map(|p| p.as_vec3()).collect(), t: faces.into_iter().zip(alive).filter(|(_, a)| *a).map(|(f, _)| f).collect() };
    out.compact();
    out
}

// ------------------------------------------------------------------ text and drawings

/// A built-in font, for when the system has none of the usual ones.
pub const BUILT_IN_FONT: &[u8] = epaint_default_fonts::UBUNTU_LIGHT;

/// The bytes of a font for text on a model: the family the person named, else a common
/// bold sans, else the built-in one.
pub fn font_bytes(family: &str) -> (std::sync::Arc<[u8]>, u32) {
    let catalog = craft_font_catalog::Catalog::global();
    if catalog.scanned_faces().is_empty() {
        catalog.rescan();
    }
    let wanted = [family, "DejaVu Sans", "Noto Sans", "Liberation Sans", "Arial", "Helvetica", "Ubuntu"];
    for name in wanted.iter().filter(|n| !n.is_empty()) {
        for style in ["Bold", "Regular"] {
            if let Some((face, _)) = catalog.resolve(name, style) {
                if let Ok(data) = catalog.load(&face) {
                    return (data.bytes, data.index);
                }
            }
        }
    }
    (std::sync::Arc::from(BUILT_IN_FONT), 0)
}

/// Turns a glyph's curves into closed loops of points.
struct Flatten {
    loops: Vec<Vec<DVec2>>,
    at: DVec2,
    steps: usize,
}

impl skrifa::outline::OutlinePen for Flatten {
    fn move_to(&mut self, x: f32, y: f32) {
        self.at = DVec2::new(x as f64, y as f64);
        self.loops.push(vec![self.at]);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.at = DVec2::new(x as f64, y as f64);
        if let Some(l) = self.loops.last_mut() {
            l.push(self.at);
        }
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (p0, p1, p2) = (self.at, DVec2::new(x1 as f64, y1 as f64), DVec2::new(x as f64, y as f64));
        for i in 1..=self.steps {
            let t = i as f64 / self.steps as f64;
            let p = p0 * (1.0 - t) * (1.0 - t) + p1 * 2.0 * t * (1.0 - t) + p2 * t * t;
            if let Some(l) = self.loops.last_mut() {
                l.push(p);
            }
        }
        self.at = p2;
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (p0, p1, p2, p3) = (self.at, DVec2::new(x1 as f64, y1 as f64), DVec2::new(x2 as f64, y2 as f64), DVec2::new(x as f64, y as f64));
        for i in 1..=self.steps {
            let t = i as f64 / self.steps as f64;
            let s = 1.0 - t;
            let p = p0 * s * s * s + p1 * 3.0 * s * s * t + p2 * 3.0 * s * t * t + p3 * t * t * t;
            if let Some(l) = self.loops.last_mut() {
                l.push(p);
            }
        }
        self.at = p3;
    }
    fn close(&mut self) {}
}

/// The outline of `text` in a font, capital letters `height` mm tall, centred on the
/// origin. Lines split at line breaks.
pub fn text_region(text: &str, font: &[u8], index: u32, height: f64) -> Result<Region, String> {
    use skrifa::instance::{LocationRef, Size};
    use skrifa::outline::DrawSettings;
    use skrifa::MetadataProvider;
    let font = skrifa::FontRef::from_index(font, index).map_err(|_| "That font can't be read.".to_string())?;
    let size = Size::unscaled();
    let metrics = font.metrics(size, LocationRef::default());
    let charmap = font.charmap();
    let advance = font.glyph_metrics(size, LocationRef::default());
    let glyphs = font.outline_glyphs();
    let draw = |gid: skrifa::GlyphId, steps: usize| -> Vec<Vec<DVec2>> {
        let mut pen = Flatten { loops: Vec::new(), at: DVec2::ZERO, steps };
        if let Some(g) = glyphs.get(gid) {
            let _ = g.draw(DrawSettings::unhinted(size, LocationRef::default()), &mut pen);
        }
        pen.loops
    };
    // Capital height: from the font, else measured on an H.
    let cap = metrics.cap_height.filter(|c| *c > 0.0).map(|c| c as f64).or_else(|| {
        let gid = charmap.map('H')?;
        let ys: Vec<f64> = draw(gid, 2).into_iter().flatten().map(|p| p.y).collect();
        let top = ys.iter().copied().fold(f64::MIN, f64::max);
        (top > 0.0).then_some(top)
    });
    let em = metrics.units_per_em.max(1) as f64;
    let scale = height / cap.unwrap_or(em * 0.7);
    // Enough points on a curve for a smooth edge at this size, not more.
    let steps = ((height / 2.0).ceil() as usize + 3).clamp(4, 12);
    let line_gap = (metrics.ascent - metrics.descent + metrics.leading) as f64;
    let line_gap = if line_gap > 0.0 { line_gap } else { em * 1.2 };
    let mut paths: Region = Vec::new();
    for (row, line) in text.lines().enumerate() {
        let mut x = 0.0;
        let y = -(row as f64) * line_gap;
        for ch in line.chars() {
            let Some(gid) = charmap.map(ch) else {
                x += em * 0.5;
                continue;
            };
            for l in draw(gid, steps) {
                if l.len() >= 3 {
                    paths.push(l.iter().map(|p| geom::pt(DVec2::new(p.x + x, p.y + y) * scale)).collect());
                }
            }
            x += advance.advance_width(gid).unwrap_or(em as f32 * 0.5) as f64;
        }
    }
    let r = geom::union(&paths);
    if r.is_empty() {
        return Err("There's no text to put on the model.".into());
    }
    Ok(centred(r))
}

fn centred(r: Region) -> Region {
    let Some((lo, hi)) = geom::bbox(&r) else { return r };
    let c = (lo + hi) * 0.5;
    let (dx, dy) = (geom::to_i(c.x), geom::to_i(c.y));
    r.into_iter().map(|p| p.into_iter().map(|q| clipper2_rust::Point64::new(q.x - dx, q.y - dy)).collect()).collect()
}

#[derive(Clone, Default)]
struct Drawing;
impl craft_svg::paths::Kind for Drawing {
    fn of(_: &craft_svg::paths::StyleMap, _: &str) -> Option<Self> {
        None
    }
}

/// The filled shapes of an SVG drawing, `height` mm tall (0 keeps the drawing's own size),
/// centred on the origin.
pub fn svg_region(svg: &str, height: f64) -> Result<Region, String> {
    let doc = craft_svg::paths::import::<Drawing>(svg, "drawing").map_err(|e| format!("That SVG file can't be read: {e}"))?;
    let mut all: Region = Vec::new();
    for shape in doc.shapes.iter().filter(|s| s.has_fill) {
        let path = if shape.clips.is_empty() { shape.path.clone() } else { doc.clipped_path(shape).unwrap_or_else(|_| shape.path.clone()) };
        let mut loops: Region = Vec::new();
        let mut cur: Vec<DVec2> = Vec::new();
        kurbo::flatten(path.iter(), 0.02, |el| match el {
            kurbo::PathEl::MoveTo(p) => {
                if cur.len() >= 3 {
                    loops.push(cur.iter().map(|q| geom::pt(*q)).collect());
                }
                cur = vec![DVec2::new(p.x, -p.y)];
            }
            kurbo::PathEl::LineTo(p) => cur.push(DVec2::new(p.x, -p.y)),
            kurbo::PathEl::ClosePath => {
                if cur.len() >= 3 {
                    loops.push(cur.iter().map(|q| geom::pt(*q)).collect());
                }
                cur.clear();
            }
            _ => {}
        });
        if cur.len() >= 3 {
            loops.push(cur.iter().map(|q| geom::pt(*q)).collect());
        }
        let rule = match shape.fill_rule {
            craft_svg::paths::FillRule::EvenOdd => clipper2_rust::FillRule::EvenOdd,
            _ => clipper2_rust::FillRule::NonZero,
        };
        // SVG's y runs down; flipping it turns every loop around, which the fill rules don't mind.
        if !loops.is_empty() {
            all = geom::union2(&all, &clipper2_rust::union_subjects_64(&loops, rule));
        }
    }
    if all.is_empty() {
        return Err("The drawing has no filled shapes. Outlines (strokes) alone can't be raised or cut.".into());
    }
    let (lo, hi) = geom::bbox(&all).ok_or("The drawing is empty.")?;
    let all = if height > 0.0 && hi.y - lo.y > 1e-6 {
        let s = height / (hi.y - lo.y);
        all.into_iter().map(|p| p.into_iter().map(|q| geom::pt(geom::from_pt(&q) * s)).collect()).collect()
    } else {
        all
    };
    Ok(centred(all))
}

/// The face of a model a drawing goes on: its outward direction and the right and up of
/// someone looking at it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Face {
    #[default]
    Top,
    Front,
    Back,
    Left,
    Right,
}

impl Face {
    pub const ALL: [Face; 5] = [Face::Top, Face::Front, Face::Back, Face::Left, Face::Right];
    pub fn label(self) -> &'static str {
        match self {
            Face::Top => "Top",
            Face::Front => "Front",
            Face::Back => "Back",
            Face::Left => "Left",
            Face::Right => "Right",
        }
    }
    /// (outward, right, up), with right × up = outward.
    fn axes(self) -> (Vec3, Vec3, Vec3) {
        match self {
            Face::Top => (Vec3::Z, Vec3::X, Vec3::Y),
            Face::Front => (-Vec3::Y, Vec3::X, Vec3::Z),
            Face::Back => (Vec3::Y, -Vec3::X, Vec3::Z),
            Face::Left => (-Vec3::X, -Vec3::Y, Vec3::Z),
            Face::Right => (Vec3::X, Vec3::Y, Vec3::Z),
        }
    }
}

/// A solid of `shape` standing on `face` of `model` (in plate coordinates): its corners
/// follow the surface underneath, from `below` mm under it to `above` mm over it.
pub fn shape_on(model: &Mesh, shape: &Region, face: Face, below: f32, above: f32) -> Mesh {
    let (n, u, v) = face.axes();
    let (lo, hi) = model.bounds();
    let centre = (lo + hi) * 0.5;
    let reach = (hi - lo).length() + 1.0;
    // The face of the model's box, where a corner goes when no surface is under it.
    let plane = centre + n * (hi - lo).dot(n.abs()) * 0.5;
    let bvh = Bvh::new(model);
    let surface = |p: DVec2| -> Vec3 {
        let flat = plane + u * p.x as f32 + v * p.y as f32;
        if let Some(hit) = bvh.cast(flat + n * reach, -n, reach * 2.0) {
            return hit.point;
        }
        // Past the model's edge: the height of the surface found nearer the middle of the
        // shape, so letters hanging over a rounded edge don't stand up to the box's face.
        for k in 1..=16 {
            let q = p * (1.0 - k as f64 / 16.0);
            let near = plane + u * q.x as f32 + v * q.y as f32;
            if let Some(hit) = bvh.cast(near + n * reach, -n, reach * 2.0) {
                return flat + n * (hit.point - flat).dot(n);
            }
        }
        flat
    };
    extrude(shape, |p, top| surface(p) + n * if top { above } else { -below })
}

/// A flat solid of `shape`, `depth` mm thick, lying on the plate.
pub fn flat_shape(shape: &Region, depth: f32) -> Mesh {
    extrude(shape, |p, top| Vec3::new(p.x as f32, p.y as f32, if top { depth } else { 0.0 }))
}

/// A closed solid from a flat shape: `place` gives each corner's top and bottom point.
/// Long edges are cut into pieces of at most a millimetre, so a curved surface is followed.
fn extrude(shape: &Region, place: impl Fn(DVec2, bool) -> Vec3) -> Mesh {
    let mut m = Mesh::default();
    for island in geom::islands(shape) {
        let island = Island { outer: densify(&island.outer), holes: island.holes.iter().map(densify).collect() };
        let (pts, tris) = crate::mesh::triangulate(&island);
        let base = m.v.len() as u32;
        let tops: Vec<Vec3> = pts.iter().map(|p| place(*p, true)).collect();
        let bottoms: Vec<Vec3> = pts.iter().map(|p| place(*p, false)).collect();
        m.v.extend(&tops);
        m.v.extend(&bottoms);
        let n = pts.len() as u32;
        for t in &tris {
            // The triangulation's own turn decides which way round the caps go.
            let a = (pts[t[1] as usize] - pts[t[0] as usize]).perp_dot(pts[t[2] as usize] - pts[t[0] as usize]);
            let t = if a >= 0.0 { *t } else { [t[0], t[2], t[1]] };
            m.t.push([base + t[0], base + t[1], base + t[2]]);
            m.t.push([base + n + t[0], base + n + t[2], base + n + t[1]]);
        }
        // Walls along every loop, outward.
        for ring in std::iter::once(&island.outer).chain(island.holes.iter()) {
            let ring: Vec<DVec2> = ring.iter().map(geom::from_pt).collect();
            let start = m.v.len() as u32;
            for p in &ring {
                m.v.push(place(*p, true));
                m.v.push(place(*p, false));
            }
            let area: f64 = (0..ring.len()).map(|i| ring[i].perp_dot(ring[(i + 1) % ring.len()])).sum();
            let k = ring.len() as u32;
            for i in 0..k {
                let j = (i + 1) % k;
                let (ta, ba, tb, bb) = (start + 2 * i, start + 2 * i + 1, start + 2 * j, start + 2 * j + 1);
                // Outer loops run anticlockwise and holes clockwise; either way the wall faces
                // away from the solid when it follows the loop's turn.
                if area > 0.0 {
                    m.t.push([ba, bb, tb]);
                    m.t.push([ba, tb, ta]);
                } else {
                    m.t.push([ba, tb, bb]);
                    m.t.push([ba, ta, tb]);
                }
            }
        }
    }
    m.weld(1e-5);
    m.orient_consistently();
    if m.volume() < 0.0 {
        for t in &mut m.t {
            t.swap(1, 2);
        }
    }
    m
}

fn densify(path: &clipper2_rust::Path64) -> clipper2_rust::Path64 {
    let max = geom::to_i(1.0) as f64;
    let mut out = Vec::with_capacity(path.len());
    for i in 0..path.len() {
        let (a, b) = (path[i], path[(i + 1) % path.len()]);
        out.push(a);
        let len = (((b.x - a.x) as f64).powi(2) + ((b.y - a.y) as f64).powi(2)).sqrt();
        let pieces = (len / max).ceil() as i64;
        for k in 1..pieces {
            out.push(clipper2_rust::Point64::new(a.x + (b.x - a.x) * k / pieces, a.y + (b.y - a.y) * k / pieces));
        }
    }
    out
}

// ------------------------------------------------------------------ repair

/// Remove what doesn't belong to the print: tiny loose pieces (crumbs of a scan or an
/// export), and shells sitting wholly inside another shell that faces the same way (a
/// copy of a part inside itself). A shell inside another and turned inward is a hollow
/// and stays. Returns how many of each were removed.
pub fn remove_stray_and_inner_shells(m: &mut Mesh) -> (usize, usize) {
    let shells = m.split_shells();
    if shells.len() < 2 {
        return (0, 0);
    }
    let volumes: Vec<f32> = shells.iter().map(|s| s.volume()).collect();
    let largest = volumes.iter().fold(0.0f32, |a, v| a.max(v.abs()));
    let bounds: Vec<(Vec3, Vec3)> = shells.iter().map(|s| s.bounds()).collect();
    let mut keep = vec![true; shells.len()];
    let mut stray = 0;
    for i in 0..shells.len() {
        let size = (bounds[i].1 - bounds[i].0).length();
        if size < 0.2 || (volumes[i].abs() < 1e-3 * largest && volumes[i].abs() < 1.0) {
            keep[i] = false;
            stray += 1;
        }
    }
    let mut inner = 0;
    for i in 0..shells.len() {
        if !keep[i] || volumes[i] <= 0.0 {
            continue;
        }
        let holder = (0..shells.len()).find(|&j| {
            j != i && keep[j] && volumes[j] > volumes[i] && bounds[j].0.cmple(bounds[i].0).all() && bounds[i].1.cmple(bounds[j].1).all() && {
                let bvh = Bvh::new(&shells[j]);
                let s = &shells[i];
                [0, s.v.len() / 2, s.v.len() - 1].iter().all(|&k| inside(&bvh, s.v[k]))
            }
        });
        // Only when nothing turned inward sits between them, or a hollow's lining would go.
        if let Some(j) = holder {
            let between = (0..shells.len()).any(|k| k != i && k != j && keep[k] && volumes[k] < 0.0 && bounds[k].0.cmple(bounds[i].0).all() && bounds[i].1.cmple(bounds[k].1).all());
            if !between {
                keep[i] = false;
                inner += 1;
            }
        }
    }
    if stray + inner > 0 {
        let mut out = Mesh::default();
        for (s, k) in shells.iter().zip(&keep) {
            if *k {
                out.append(s);
            }
        }
        *m = out;
    }
    (stray, inner)
}

/// The full repair: what [`Mesh::repair`] does, then gaps closed by joining corners that
/// nearly touch, cut edges stitched, and stray and doubled shells removed.
pub fn repair_full(m: &mut Mesh) -> Vec<String> {
    let mut notes = m.repair();
    if !m.report().is_clean() {
        let before = m.report().open_edges;
        m.weld(0.01);
        let stitched = fix_t_junctions(m);
        m.orient_consistently();
        let filled = m.fill_holes();
        let after = m.report().open_edges;
        if after < before || stitched > 0 || filled > 0 {
            notes.push(format!("closed gaps along {} open edges", before.saturating_sub(after)));
        }
    }
    let (stray, inner) = remove_stray_and_inner_shells(m);
    if stray > 0 {
        notes.push(format!("removed {stray} loose crumbs"));
    }
    if inner > 0 {
        notes.push(format!("removed {inner} parts hidden inside others"));
    }
    if m.volume() < 0.0 {
        for t in &mut m.t {
            t.swap(1, 2);
        }
        notes.push("turned the model right side out".to_string());
    }
    m.compact();
    notes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::{make_box, make_sphere};

    fn moved(mut m: Mesh, by: Vec3) -> Mesh {
        for v in &mut m.v {
            *v += by;
        }
        m
    }

    #[test]
    fn booleans_of_two_boxes_have_the_right_volume() {
        let a = make_box(Vec3::splat(20.0));
        let b = moved(make_box(Vec3::splat(20.0)), Vec3::new(10.0, 10.0, 10.0));
        for (op, want) in [(BoolOp::Join, 8000.0 * 2.0 - 1000.0), (BoolOp::Subtract, 8000.0 - 1000.0), (BoolOp::Intersect, 1000.0)] {
            let m = boolean(&a, &b, op);
            assert!((m.volume() - want).abs() < want * 1e-3, "{op:?}: {} against {want}", m.volume());
            assert!(m.report().is_clean(), "{op:?}: {:?}", m.report());
        }
        // Faces lying on each other: a box on top of another joins into one block.
        let top = moved(make_box(Vec3::splat(20.0)), Vec3::new(0.0, 0.0, 20.0));
        let m = boolean(&a, &top, BoolOp::Join);
        assert!((m.volume() - 16000.0).abs() < 1.0, "{}", m.volume());
        assert!(m.report().is_clean() && m.split_shells().len() == 1, "{:?}", m.report());
    }

    /// The volume two solids share, by counting points of a fine grid.
    fn intersect_volume(a: &Mesh, b: &Mesh) -> f32 {
        let (ba, bb) = (Bvh::new(a), Bvh::new(b));
        let (lo, hi) = b.bounds();
        let step = 0.25;
        let mut n = 0;
        let mut z = lo.z + step / 2.0;
        while z < hi.z {
            let mut y = lo.y + step / 2.0;
            while y < hi.y {
                let mut x = lo.x + step / 2.0;
                while x < hi.x {
                    let p = Vec3::new(x, y, z);
                    if inside(&bb, p) && inside(&ba, p) {
                        n += 1;
                    }
                    x += step;
                }
                y += step;
            }
            z += step;
        }
        n as f32 * step * step * step
    }

    #[test]
    fn a_ball_cut_out_of_a_box_leaves_the_difference() {
        let a = make_box(Vec3::splat(30.0));
        let ball = make_sphere(Vec3::new(29.3, 28.7, 29.1), 10.0, 48, 24);
        let m = boolean(&a, &ball, BoolOp::Subtract);
        let want = 27000.0 - intersect_volume(&a, &ball);
        assert!((m.volume() - want).abs() < want * 2e-3, "{} against {want}", m.volume());
        assert!(m.report().is_clean(), "{:?}", m.report());
    }

    #[test]
    fn hard_cases_still_close() {
        // A ball centred on the box's corner: its rings lie in the box's faces.
        let a = make_box(Vec3::splat(30.0));
        let ball = make_sphere(Vec3::splat(30.0), 10.0, 48, 24);
        let m = boolean(&a, &ball, BoolOp::Subtract);
        assert!((m.volume() - (27000.0 - ball.volume() / 8.0)).abs() < 0.5, "{}", m.volume());
        assert!(m.report().is_clean(), "{:?}", m.report());
        // Text on a curved surface, raised and cut.
        let big = make_sphere(Vec3::ZERO, 40.0, 64, 32);
        let word = text_region("Hello 42", BUILT_IN_FONT, 0, 8.0).unwrap();
        for (face, op) in [(Face::Front, BoolOp::Join), (Face::Top, BoolOp::Subtract), (Face::Left, BoolOp::Join)] {
            let letters = shape_on(&big, &word, face, 1.0, 1.0);
            assert!(letters.report().is_clean());
            let m = boolean(&big, &letters, op);
            assert!(m.report().is_clean(), "{face:?} {op:?}: {:?}", m.report());
            let grew = m.volume() - big.volume();
            assert!(if op == BoolOp::Join { grew > 0.0 } else { grew < 0.0 }, "{face:?}: {grew}");
        }
    }

    #[test]
    fn simplifying_a_ball_stays_within_the_error() {
        let r = 20.0;
        let ball = make_sphere(Vec3::ZERO, r, 128, 64);
        let err = 0.05;
        let s = simplify(&ball, err);
        assert!(s.t.len() < ball.t.len() / 2, "{} of {}", s.t.len(), ball.t.len());
        assert!(s.report().is_clean(), "{:?}", s.report());
        // Corners stay on the ball within the error, allowing for the flat faces the ball
        // already had (their middle sits a little under the true sphere).
        let sag = r * (1.0 - (std::f32::consts::PI / 64.0).cos());
        for v in &s.v {
            assert!((v.length() - r).abs() <= err + sag, "{}", v.length() - r);
        }
        assert!((s.volume() - ball.volume()).abs() < ball.volume() * 0.01);
        // A box has nothing to lose.
        let b = simplify(&make_box(Vec3::splat(10.0)), err);
        assert_eq!(b.t.len(), 12);
        assert!((b.volume() - 1000.0).abs() < 1e-3);
    }

    #[test]
    fn text_is_as_tall_as_set() {
        let r = text_region("H", BUILT_IN_FONT, 0, 10.0).unwrap();
        let (lo, hi) = geom::bbox(&r).unwrap();
        assert!((hi.y - lo.y - 10.0).abs() < 0.05, "{}", hi.y - lo.y);
        // A raised word on a box: the box grows by the letters, and stays one closed solid.
        let word = text_region("HI", BUILT_IN_FONT, 0, 8.0).unwrap();
        let area = geom::region_area(&word);
        let block = make_box(Vec3::new(40.0, 20.0, 10.0));
        let letters = shape_on(&block, &word, Face::Top, 0.5, 1.0);
        let joined = boolean(&block, &letters, BoolOp::Join);
        assert!((joined.volume() - (8000.0 + area as f32)).abs() < area as f32 * 0.02, "{} against {}", joined.volume(), 8000.0 + area);
        assert!(joined.report().is_clean(), "{:?}", joined.report());
        // Cut in, 1 mm deep.
        let cut = boolean(&block, &shape_on(&block, &word, Face::Front, 1.0, 0.5), BoolOp::Subtract);
        assert!((cut.volume() - (8000.0 - area as f32)).abs() < area as f32 * 0.02, "{}", cut.volume());
        let (lo, hi) = letters.bounds();
        assert!((lo.z - 9.5).abs() < 1e-3 && (hi.z - 11.0).abs() < 1e-3);
        // Wider than a small ball: corners past its edge stay at the height found further in,
        // nowhere higher than the top of the ball plus the depth.
        let ball = make_sphere(Vec3::ZERO, 12.0, 48, 24);
        let wide = text_region("HSC", BUILT_IN_FONT, 0, 8.0).unwrap();
        let on = shape_on(&ball, &wide, Face::Top, 0.5, 1.0);
        assert!(on.bounds().1.z <= 12.0 + 1.0 + 1e-3, "{}", on.bounds().1.z);
        assert!(boolean(&ball, &on, BoolOp::Join).report().is_clean());
    }

    #[test]
    fn svg_shapes_keep_their_holes_and_size() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40mm" height="20mm" viewBox="0 0 40 20">
            <path fill-rule="evenodd" d="M0 0 H40 V20 H0 Z M10 5 H30 V15 H10 Z"/></svg>"#;
        let r = svg_region(svg, 0.0).unwrap();
        assert!((geom::region_area(&r) - (800.0 - 200.0)).abs() < 0.5, "{}", geom::region_area(&r));
        let r = svg_region(svg, 10.0).unwrap();
        let (lo, hi) = geom::bbox(&r).unwrap();
        assert!((hi.y - lo.y - 10.0).abs() < 1e-3 && (hi.x - lo.x - 20.0).abs() < 1e-3);
        let solid = flat_shape(&r, 2.0);
        assert!((solid.volume() - 2.0 * 150.0).abs() < 0.5, "{}", solid.volume());
        assert!(solid.report().is_clean());
    }

    #[test]
    fn full_repair_removes_crumbs_and_hidden_copies_but_keeps_hollows() {
        let mut m = make_box(Vec3::splat(20.0));
        m.append(&moved(make_box(Vec3::splat(5.0)), Vec3::splat(5.0)));
        m.append(&moved(make_box(Vec3::splat(0.05)), Vec3::splat(40.0)));
        let notes = repair_full(&mut m);
        assert_eq!(m.split_shells().len(), 1, "{notes:?}");
        assert!((m.volume() - 8000.0).abs() < 1e-2);
        // A hollow (an inner box turned inward) stays.
        let mut hollow = make_box(Vec3::splat(20.0));
        let mut cavity = moved(make_box(Vec3::splat(10.0)), Vec3::splat(5.0));
        for t in &mut cavity.t {
            t.swap(1, 2);
        }
        hollow.append(&cavity);
        repair_full(&mut hollow);
        assert!((hollow.volume() - 7000.0).abs() < 1e-2, "{}", hollow.volume());
        // A gap: one face's corners moved a hair apart are joined again.
        let mut gap = make_box(Vec3::splat(10.0));
        let n = gap.v.len();
        let extra: Vec<Vec3> = gap.v.iter().map(|v| *v + Vec3::splat(0.002)).collect();
        gap.v.extend(extra);
        gap.t[2] = [gap.t[2][0] + n as u32, gap.t[2][1] + n as u32, gap.t[2][2] + n as u32];
        assert!(!gap.report().is_clean());
        repair_full(&mut gap);
        assert!(gap.report().is_clean(), "{:?}", gap.report());
    }
}
