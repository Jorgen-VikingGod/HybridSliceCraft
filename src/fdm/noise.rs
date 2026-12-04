//! Noise for fuzzy skin: smooth hills, ridges, cells and ripples. Each is read at a point in
//! space, so the pattern carries on from one layer to the next.

use crate::profiles::FuzzyNoise;
use glam::DVec3;
use std::f64::consts::TAU;

/// A noise to read at points: its kind, the size of its features in mm, and how many finer
/// copies (octaves) are added on top, each `persistence` times as strong as the one before.
#[derive(Clone, Copy, Debug)]
pub struct Noise {
    pub kind: FuzzyNoise,
    pub scale: f64,
    pub octaves: u32,
    pub persistence: f64,
    pub seed: u64,
}

fn mix(mut x: u64) -> u64 {
    // A well-spread hash of a whole number (splitmix64's finaliser).
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

fn hash(x: i64, y: i64, z: i64, seed: u64) -> u64 {
    mix(seed ^ mix((x as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ mix((y as u64).wrapping_mul(0xc2b2_ae3d_27d4_eb4f) ^ mix(z as u64))))
}

/// A number from 0 to 1 out of some bits of a hash.
fn unit(h: u64, part: u32) -> f64 {
    ((h >> (part * 16)) & 0xffff) as f64 / 65535.0
}

/// Gradient noise: random slopes at the corners of a unit grid, blended smoothly between them.
/// About -1 to 1, and 0 at every grid corner.
fn gradient(p: DVec3, seed: u64) -> f64 {
    let base = p.floor();
    let f = p - base;
    let fade = |t: f64| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    let (u, v, w) = (fade(f.x), fade(f.y), fade(f.z));
    let (ix, iy, iz) = (base.x as i64, base.y as i64, base.z as i64);
    let corner = |dx: i64, dy: i64, dz: i64| -> f64 {
        let h = hash(ix + dx, iy + dy, iz + dz, seed);
        // A direction spread evenly over the sphere.
        let z = unit(h, 0) * 2.0 - 1.0;
        let a = unit(h, 1) * TAU;
        let r = (1.0 - z * z).max(0.0).sqrt();
        let g = DVec3::new(r * a.cos(), r * a.sin(), z);
        g.dot(f - DVec3::new(dx as f64, dy as f64, dz as f64))
    };
    let lerp = |a: f64, b: f64, t: f64| a + (b - a) * t;
    let x00 = lerp(corner(0, 0, 0), corner(1, 0, 0), u);
    let x10 = lerp(corner(0, 1, 0), corner(1, 1, 0), u);
    let x01 = lerp(corner(0, 0, 1), corner(1, 0, 1), u);
    let x11 = lerp(corner(0, 1, 1), corner(1, 1, 1), u);
    // A blend of unit slopes seldom goes past ±0.5, so it is stretched to use the full
    // thickness; the rare peaks beyond are cut off.
    (lerp(lerp(x00, x10, v), lerp(x01, x11, v), w) * 2.0).clamp(-1.0, 1.0)
}

/// Cells: the distance to the nearest of one random point per unit cell, from -1 (on a point)
/// to 1 (far from every point).
fn cells(p: DVec3, seed: u64) -> f64 {
    let base = p.floor();
    let mut nearest = f64::MAX;
    for dx in -1..=1 {
        for dy in -1..=1 {
            for dz in -1..=1 {
                let c = base + DVec3::new(dx as f64, dy as f64, dz as f64);
                let h = hash(c.x as i64, c.y as i64, c.z as i64, seed);
                let q = c + DVec3::new(unit(h, 0), unit(h, 1), unit(h, 2));
                nearest = nearest.min(q.distance_squared(p));
            }
        }
    }
    (nearest.sqrt() * 2.0 - 1.0).clamp(-1.0, 1.0)
}

impl Noise {
    /// The noise at a point, from -1 to 1.
    pub fn at(&self, p: DVec3) -> f64 {
        let q = p / self.scale.max(0.01);
        let layered = |f: &dyn Fn(DVec3, u64) -> f64| {
            let (mut sum, mut weight, mut amp, mut freq) = (0.0, 0.0, 1.0, 1.0);
            for k in 0..self.octaves.clamp(1, 8) {
                sum += amp * f(q * freq, self.seed.wrapping_add(k as u64));
                weight += amp;
                amp *= self.persistence.clamp(0.0, 1.0);
                freq *= 2.0;
            }
            (sum / weight.max(1e-9)).clamp(-1.0, 1.0)
        };
        match self.kind {
            FuzzyNoise::Classic | FuzzyNoise::Smooth => layered(&gradient),
            // Sharp crests where the smooth noise crosses zero.
            FuzzyNoise::Ridged => layered(&|p, s| 1.0 - 2.0 * gradient(p, s).abs()),
            FuzzyNoise::Cells => layered(&cells),
            // Even waves running round the part and rising slowly, bent a little by smooth noise.
            FuzzyNoise::Ripples => (TAU * (q.x * 0.7071 + q.y * 0.7071 + q.z * 0.25) + 1.5 * layered(&gradient)).sin(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_noise_stays_between_minus_one_and_one_and_repeats() {
        for kind in [FuzzyNoise::Smooth, FuzzyNoise::Ridged, FuzzyNoise::Cells, FuzzyNoise::Ripples] {
            let n = Noise { kind, scale: 0.8, octaves: 4, persistence: 0.5, seed: 7 };
            let mut lo: f64 = 1.0;
            let mut hi: f64 = -1.0;
            for i in 0..4000 {
                let p = DVec3::new((i as f64 * 0.137).sin() * 20.0, (i as f64 * 0.071).cos() * 20.0, i as f64 * 0.01);
                let v = n.at(p);
                assert!((-1.0..=1.0).contains(&v), "{kind:?} gave {v}");
                assert_eq!(v, n.at(p));
                lo = lo.min(v);
                hi = hi.max(v);
            }
            // It really varies.
            assert!(hi - lo > 0.8, "{kind:?} only spans {lo}..{hi}");
        }
    }

    #[test]
    fn smooth_noise_is_smooth_and_follows_its_scale() {
        let n = Noise { kind: FuzzyNoise::Smooth, scale: 2.0, octaves: 1, persistence: 0.5, seed: 1 };
        // Neighbouring points a twentieth of the scale apart differ only a little.
        let worst = (0..1000).map(|i| DVec3::new(i as f64 * 0.1, 3.3, 1.7)).map(|p| (n.at(p) - n.at(p + DVec3::X * 0.1)).abs()).fold(0.0, f64::max);
        assert!(worst < 0.25, "{worst}");
        // Another seed gives another pattern.
        let m = Noise { seed: 2, ..n };
        assert!((0..50).any(|i| (n.at(DVec3::splat(i as f64 * 0.7)) - m.at(DVec3::splat(i as f64 * 0.7))).abs() > 0.1));
    }
}
