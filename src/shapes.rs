//! Ready-made models: the starter figure, simple shapes and calibration tests.

use crate::fdm::ZChange;
use crate::mesh::{make_box, make_cylinder, make_sphere, Mesh};
use crate::profiles::Filament;
use crate::resin::hollow::surface_from_field;
use glam::{Mat4, Vec3};

fn smin(a: f32, b: f32, k: f32) -> f32 {
    let h = (0.5 + 0.5 * (b - a) / k).clamp(0.0, 1.0);
    b + (a - b) * h - k * h * (1.0 - h)
}

fn smax(a: f32, b: f32, k: f32) -> f32 {
    -smin(-a, -b, k)
}

fn sphere(p: Vec3, c: Vec3, r: f32) -> f32 {
    (p - c).length() - r
}

fn ellipsoid(p: Vec3, c: Vec3, r: Vec3) -> f32 {
    let q = (p - c) / r;
    let k0 = q.length();
    let k1 = (q / r).length();
    if k1 < 1e-6 {
        return -r.min_element();
    }
    k0 * (k0 - 1.0) / k1
}

fn capsule(p: Vec3, a: Vec3, b: Vec3, r: f32) -> f32 {
    let pa = p - a;
    let ba = b - a;
    let h = (pa.dot(ba) / ba.length_squared()).clamp(0.0, 1.0);
    (pa - ba * h).length() - r
}

/// A small seated bear: rounded shapes, overhangs under the arms and chin, and
/// a flat base. A good first thing to try both print types on.
fn bear_field(p: Vec3) -> f32 {
    let mirrored = Vec3::new(p.x.abs(), p.y, p.z);
    let body = ellipsoid(p, Vec3::new(0.0, 0.0, 15.0), Vec3::new(13.0, 11.0, 15.0));
    let head = sphere(p, Vec3::new(0.0, -2.0, 37.0), 11.5);
    let snout = ellipsoid(p, Vec3::new(0.0, -11.0, 34.5), Vec3::new(5.0, 4.0, 3.8));
    let ear = sphere(mirrored, Vec3::new(9.0, -1.0, 47.0), 4.2);
    let ear_cup = sphere(mirrored, Vec3::new(9.3, -3.2, 47.2), 2.4);
    let arm = capsule(mirrored, Vec3::new(11.0, -3.0, 24.0), Vec3::new(15.5, -9.0, 13.5), 4.2);
    let leg = capsule(mirrored, Vec3::new(9.0, -6.0, 5.0), Vec3::new(13.0, -15.0, 5.0), 5.0);
    let tummy = ellipsoid(p, Vec3::new(0.0, -9.0, 15.0), Vec3::new(8.0, 3.2, 9.0));
    let mut d = smin(body, head, 2.5);
    d = smin(d, snout, 1.5);
    d = smin(d, ear, 1.0);
    // Smoothly carved so the rim has no sharp, jagged lip.
    d = smax(d, -ear_cup, 1.2);
    d = smin(d, arm, 1.8);
    d = smin(d, leg, 1.8);
    d = smin(d, tummy, 1.0);
    let nose = ellipsoid(p, Vec3::new(0.0, -15.0, 36.0), Vec3::new(1.6, 1.0, 1.1));
    d = smin(d, nose, 0.4);
    let eye = sphere(mirrored, Vec3::new(4.3, -12.0, 40.0), 1.15);
    d = smin(d, eye, 0.3);
    // A flat underside so it stands on the plate.
    d.max(-p.z)
}

pub fn starter_bear(voxel: f32) -> Mesh {
    let lo = Vec3::new(-22.0, -24.0, -1.0);
    let hi = Vec3::new(22.0, 14.0, 54.0);
    surface_from_field(lo, hi, voxel, |p| -bear_field(p))
}

pub fn cube(size: f32) -> Mesh {
    make_box(Vec3::splat(size))
}

pub fn cylinder(r: f32, h: f32) -> Mesh {
    make_cylinder(r, h, 96)
}

pub fn sphere_mesh(r: f32) -> Mesh {
    make_sphere(Vec3::new(0.0, 0.0, r), r, 64, 32)
}

/// What a calibration test needs besides its shape.
pub struct Calibration {
    pub name: &'static str,
    pub parts: Vec<CalPart>,
    pub z_changes: Vec<(f32, ZChange)>,
    pub note: String,
    /// The parts stand where their meshes put them, as one group in the middle of the
    /// plate, so the printed pieces can be read in order. Otherwise they are arranged.
    pub fixed_layout: bool,
}

pub struct CalPart {
    pub name: String,
    pub mesh: Mesh,
    pub flow: f32,
    pub walls: Option<u32>,
    pub infill: Option<f32>,
    /// Pressure advance for this part alone.
    pub pressure_advance: Option<f32>,
}

fn part(name: impl Into<String>, mesh: Mesh) -> CalPart {
    CalPart {
        name: name.into(),
        mesh,
        flow: 1.0,
        walls: None,
        infill: None,
        pressure_advance: None,
    }
}

/// The values from `start` to `end` in steps of `step`, both ends included, at most `most`.
pub fn range(start: f32, end: f32, step: f32, most: usize) -> Vec<f32> {
    let step = if end >= start { step.abs().max(1e-4) } else { -step.abs().max(1e-4) };
    let count = (((end - start) / step + 1e-3).floor() as i64 + 1).clamp(1, most as i64) as usize;
    (0..count).map(|i| start + step * i as f32).collect()
}

/// A small square that marks where a row of test pieces starts.
fn marker(x: f32, y: f32, h: f32) -> CalPart {
    let mut m = part("Start marker", at(make_box(Vec3::new(3.0, 3.0, h)), x, y, 0.0));
    m.walls = Some(2);
    m
}

fn at(mesh: Mesh, x: f32, y: f32, z: f32) -> Mesh {
    mesh.transformed(&Mat4::from_translation(Vec3::new(x, y, z)))
}

/// One block per temperature. Overhang and bridge features show the difference.
pub fn temperature_tower(f: &Filament) -> Calibration {
    let start = (f.nozzle + 15.0).round();
    let step = 5.0;
    let blocks = 7usize;
    let block_h = 8.0;
    let mut mesh = make_box(Vec3::new(50.0, 14.0, 1.0));
    let mut changes = Vec::new();
    let mut lines = Vec::new();
    for i in 0..blocks {
        let z = 1.0 + i as f32 * block_h;
        let temp = start - i as f32 * step;
        let body = at(make_box(Vec3::new(28.0, 10.0, block_h - 0.4)), 11.0, 2.0, z);
        mesh.append(&body);
        // A little overhanging shelf on each block.
        let shelf = at(make_box(Vec3::new(8.0, 10.0, 1.6)), 39.0, 2.0, z + block_h - 2.0);
        mesh.append(&shelf);
        let post = at(make_box(Vec3::new(2.0, 10.0, block_h - 0.4)), 45.0, 2.0, z);
        mesh.append(&post);
        changes.push((z, ZChange::Temperature(temp)));
        lines.push(format!("Block {} from the bottom: {:.0} °C", i + 1, temp));
    }
    Calibration {
        name: "Temperature tower",
        parts: vec![part("Temperature tower", mesh)],
        z_changes: changes,
        note: format!("Pick the block with the cleanest surface and best overhang.\n{}", lines.join("\n")),
        fixed_layout: false,
    }
}

/// Two posts far apart: stringing between them shows how much retraction helps.
pub fn retraction_test(start_mm: f32) -> Calibration {
    let mut mesh = make_box(Vec3::new(60.0, 10.0, 1.0));
    mesh.append(&at(make_box(Vec3::new(6.0, 6.0, 42.0)), 2.0, 2.0, 1.0));
    mesh.append(&at(make_box(Vec3::new(6.0, 6.0, 42.0)), 52.0, 2.0, 1.0));
    let mut changes = Vec::new();
    let mut lines = Vec::new();
    let step = (start_mm * 0.25).max(0.2);
    for i in 0..8 {
        let z = 3.0 + i as f32 * 5.0;
        let len = (start_mm * 0.25 + i as f32 * step).max(0.1);
        changes.push((z, ZChange::Retraction(len)));
        lines.push(format!("Height {:.0} mm and up: {:.2} mm retraction", z, len));
    }
    Calibration {
        name: "Retraction test",
        parts: vec![part("Retraction test", mesh)],
        z_changes: changes,
        note: format!("Find the lowest height with no strings between the posts.\n{}", lines.join("\n")),
        fixed_layout: false,
    }
}

/// Five small slabs from 90% to 110% flow, all printed in one go.
pub fn flow_test() -> Calibration {
    let flows: Vec<f32> = (0..5).map(|i| 0.9 + i as f32 * 0.05).collect();
    let mut c = flow_slabs(&flows, 5);
    c.name = "Flow test";
    c.note = format!(
        "The slabs stand in a row from the small square: {}. Choose the smoothest top with no gaps or ridges and multiply the filament's flow by it. For the last few percent, print the fine flow test next.",
        flows.iter().map(|f| format!("{:.0} %", f * 100.0)).collect::<Vec<_>>().join(", ")
    );
    c
}

/// The second pass of the flow test: steps of one percent around the flow found first.
pub fn flow_test_fine() -> Calibration {
    let flows: Vec<f32> = (-4..=4).map(|i| 1.0 + i as f32 * 0.01).collect();
    let mut c = flow_slabs(&flows, 3);
    c.name = "Flow test, fine";
    c.note = format!(
        "Nine slabs in rows of three, read like a book from the small square (front left): {}. Choose the smoothest top and multiply the filament's flow by it.",
        flows.iter().map(|f| format!("{:.0} %", f * 100.0)).collect::<Vec<_>>().join(", ")
    );
    c
}

/// Slabs of 20 mm in rows of `per_row`, one flow each, with a marker in front of the first.
fn flow_slabs(flows: &[f32], per_row: usize) -> Calibration {
    let mut parts = vec![marker(-6.0, 0.0, 1.0)];
    for (i, &flow) in flows.iter().enumerate() {
        let (col, row) = ((i % per_row) as f32, (i / per_row) as f32);
        let mut p = part(format!("Flow {:.0}%", flow * 100.0), at(make_box(Vec3::new(20.0, 20.0, 3.0)), col * 25.0, row * 25.0, 0.0));
        p.flow = flow;
        parts.push(p);
    }
    Calibration { name: "Flow test", parts, z_changes: Vec::new(), note: String::new(), fixed_layout: true }
}

/// Pressure advance as straight lines, one value each, side by side. Where the line starts
/// and stops shows the effect: a blob or a thin end means the value is off.
pub fn pressure_advance_lines(values: &[f32]) -> Calibration {
    let mut parts = vec![marker(-6.0, 0.0, 0.6)];
    for (i, &k) in values.iter().enumerate() {
        let mut p = part(format!("Pressure advance {k:.3}"), at(make_box(Vec3::new(70.0, 1.0, 0.6)), 0.0, i as f32 * 4.0, 0.0));
        p.walls = Some(1);
        p.infill = Some(0.0);
        p.pressure_advance = Some(k);
        parts.push(p);
    }
    Calibration {
        name: "Pressure advance lines",
        note: format!(
            "Lines from the small square towards the back: {}. Choose the line that is even from end to end, with no blob where it starts and no thin tail where it stops, and set its value as the filament's pressure advance.",
            values.iter().map(|k| format!("{k:.3}")).collect::<Vec<_>>().join(", ")
        ),
        parts,
        z_changes: Vec::new(),
        fixed_layout: true,
    }
}

/// Pressure advance as nested chevrons, one value each. The sharp bend shows it best:
/// too little leaves a bulge at the corner, too much a gap after it.
pub fn pressure_advance_pattern(values: &[f32]) -> Calibration {
    let arm = 25.0;
    let width = 2.0;
    let height = 1.0;
    let mut parts = vec![marker(-8.0, -1.5, height)];
    for (i, &k) in values.iter().enumerate() {
        let x = i as f32 * 6.0;
        // Two arms at ±45° from a corner at (x, 0), opening towards +X.
        let bar = make_box(Vec3::new(arm, width, height)).transformed(&Mat4::from_translation(Vec3::new(0.0, -width / 2.0, 0.0)));
        let mut mesh = bar.transformed(&(Mat4::from_translation(Vec3::new(x, 0.0, 0.0)) * Mat4::from_rotation_z(std::f32::consts::FRAC_PI_4)));
        mesh.append(&bar.transformed(&(Mat4::from_translation(Vec3::new(x, 0.0, 0.0)) * Mat4::from_rotation_z(-std::f32::consts::FRAC_PI_4))));
        let mut p = part(format!("Pressure advance {k:.3}"), mesh);
        p.walls = Some(2);
        p.infill = Some(0.0);
        p.pressure_advance = Some(k);
        parts.push(p);
    }
    Calibration {
        name: "Pressure advance pattern",
        note: format!(
            "Chevrons from the small square to the right: {}. Look at the corners: choose the sharpest one with no bulge at the bend and no gap after it, and set its value as the filament's pressure advance.",
            values.iter().map(|k| format!("{k:.3}")).collect::<Vec<_>>().join(", ")
        ),
        parts,
        z_changes: Vec::new(),
        fixed_layout: true,
    }
}

/// A thin hollow square tower; corners sharpen then bulge as pressure advance rises.
pub fn pressure_advance_tower(top_k: f32) -> Calibration {
    let mut mesh = at(make_box(Vec3::new(50.0, 50.0, 1.0)), 0.0, 0.0, 0.0);
    mesh.append(&at(make_box(Vec3::new(50.0, 1.0, 40.0)), 0.0, 0.0, 1.0));
    mesh.append(&at(make_box(Vec3::new(50.0, 1.0, 40.0)), 0.0, 49.0, 1.0));
    mesh.append(&at(make_box(Vec3::new(1.0, 50.0, 40.0)), 0.0, 0.0, 1.0));
    mesh.append(&at(make_box(Vec3::new(1.0, 50.0, 40.0)), 49.0, 0.0, 1.0));
    let steps = 40;
    let changes: Vec<(f32, ZChange)> = (0..steps)
        .map(|i| (1.0 + i as f32, ZChange::PressureAdvance(top_k * i as f32 / (steps - 1) as f32)))
        .collect();
    let mut p = part("Pressure advance tower", mesh);
    p.walls = Some(1);
    p.infill = Some(0.0);
    Calibration {
        name: "Pressure advance tower",
        parts: vec![p],
        z_changes: changes,
        note: format!(
            "Measure the height (above the 1 mm base) where corners look sharpest. Pressure advance = that height ÷ 39 × {top_k:.2}."
        ),
        fixed_layout: false,
    }
}

/// A thin-walled box in steps; each step prints at a higher flow rate.
pub fn max_volumetric_tower(start: f32) -> Calibration {
    let steps = 10usize;
    let step = 1.5;
    let (mesh, changes, lines) = stepped_box(steps, |i| {
        let v = start + i as f32 * step;
        (ZChange::Volumetric(v), format!("Step {} from the bottom: {v:.1} mm³/s", i + 1))
    });
    let mut p = part("Max flow tower", mesh);
    p.walls = Some(1);
    p.infill = Some(0.0);
    Calibration {
        name: "Max flow tower",
        parts: vec![p],
        z_changes: changes,
        note: format!(
            "Find the step where the walls turn rough or gappy; the step just below is the most your nozzle can melt. Set it as the filament's maximum flow.\n{}",
            lines.join("\n")
        ),
        fixed_layout: false,
    }
}

/// The same box, stepping through print speeds to show vertical fine artifacts (ripples).
pub fn speed_ripple_tower(start: f32) -> Calibration {
    speed_ripple_steps(&range(start, start + 180.0, 20.0, 10))
}

/// The speed ripple (vertical fine artifacts) tower over the speeds given, one step each.
pub fn speed_ripple_steps(speeds: &[f32]) -> Calibration {
    let (mesh, changes, lines) = stepped_box(speeds.len(), |i| {
        let v = speeds[i];
        (ZChange::Speed(v), format!("Step {} from the bottom: {v:.0} mm/s", i + 1))
    });
    let mut p = part("Speed ripple tower", mesh);
    p.walls = Some(1);
    p.infill = Some(0.0);
    Calibration {
        name: "Speed ripple tower",
        parts: vec![p],
        z_changes: changes,
        note: format!(
            "Look for the speeds where fine vertical ripples show on the walls and avoid them.\n{}",
            lines.join("\n")
        ),
        fixed_layout: false,
    }
}

/// A tower that rings: thin walls printed fast, one input shaper frequency per step.
/// The step with the least ringing after the corners has the right frequency.
pub fn shaper_frequency_tower(freqs: &[f32], speed: f32) -> Calibration {
    let (mesh, mut changes, lines) = stepped_box(freqs.len(), |i| (ZChange::ShaperFrequency(freqs[i]), format!("Step {} from the bottom: {:.0} Hz", i + 1, freqs[i])));
    changes.insert(0, (1.0, ZChange::Speed(speed)));
    shaper_tower("Input shaper frequency tower", mesh, changes, format!(
        "Printed at {speed:.0} mm/s. Look at the walls just after each corner: choose the step with the least ringing (repeated faint waves) and set its frequency as the printer's input shaper frequency, for X on the walls along X and for Y on the others.\n{}",
        lines.join("\n")
    ))
}

/// The same tower at one frequency, one damping ratio per step.
pub fn shaper_damping_tower(dampings: &[f32], freq: f32, speed: f32) -> Calibration {
    let (mesh, mut changes, lines) = stepped_box(dampings.len(), |i| (ZChange::ShaperDamping(dampings[i]), format!("Step {} from the bottom: damping {:.3}", i + 1, dampings[i])));
    changes.insert(0, (1.0, ZChange::ShaperFrequency(freq)));
    changes.insert(0, (1.0, ZChange::Speed(speed)));
    shaper_tower("Input shaper damping tower", mesh, changes, format!(
        "Printed at {speed:.0} mm/s with the input shaper at {freq:.0} Hz. Choose the step with the least ringing after the corners and set its damping ratio on the printer.\n{}",
        lines.join("\n")
    ))
}

fn shaper_tower(name: &'static str, mesh: Mesh, z_changes: Vec<(f32, ZChange)>, note: String) -> Calibration {
    let mut p = part(name, mesh);
    p.walls = Some(1);
    p.infill = Some(0.0);
    Calibration { name, parts: vec![p], z_changes, note, fixed_layout: false }
}

/// One cornering limit (jerk, junction deviation or square corner velocity, as the
/// firmware calls it) per step, printed fast so the corners show it.
pub fn cornering_tower(values: &[f32], speed: f32) -> Calibration {
    let (mesh, mut changes, lines) = stepped_box(values.len(), |i| (ZChange::Cornering(values[i]), format!("Step {} from the bottom: {:.1} mm/s", i + 1, values[i])));
    changes.insert(0, (1.0, ZChange::Speed(speed)));
    shaper_tower("Cornering tower", mesh, changes, format!(
        "Printed at {speed:.0} mm/s. Higher steps take corners faster. Choose the highest step whose corners are still crisp, with no ringing or bulging, and set its value as the printer's corner speed (Edit printer).\n{}",
        lines.join("\n")
    ))
}

/// A hollow square tower of equal steps, 4 mm each, over a thin base.
fn stepped_box(steps: usize, change: impl Fn(usize) -> (ZChange, String)) -> (Mesh, Vec<(f32, ZChange)>, Vec<String>) {
    let height = steps as f32 * 4.0;
    let mut mesh = make_box(Vec3::new(30.0, 30.0, 1.0));
    mesh.append(&at(make_box(Vec3::new(30.0, 1.0, height)), 0.0, 0.0, 1.0));
    mesh.append(&at(make_box(Vec3::new(30.0, 1.0, height)), 0.0, 29.0, 1.0));
    mesh.append(&at(make_box(Vec3::new(1.0, 30.0, height)), 0.0, 0.0, 1.0));
    mesh.append(&at(make_box(Vec3::new(1.0, 30.0, height)), 29.0, 0.0, 1.0));
    let mut changes = Vec::new();
    let mut lines = Vec::new();
    for i in 0..steps {
        let (c, l) = change(i);
        changes.push((1.0 + i as f32 * 4.0, c));
        lines.push(l);
    }
    (mesh, changes, lines)
}

/// Five thin patches around the plate to judge nozzle height.
pub fn first_layer_test() -> Calibration {
    let parts = (0..5)
        .map(|i| part(format!("First-layer patch {}", i + 1), make_box(Vec3::new(30.0, 30.0, 0.4))))
        .collect();
    Calibration {
        name: "First layer test",
        parts,
        z_changes: Vec::new(),
        note: "Each patch should be flat and smooth, with lines joined. Rough or bumpy: nozzle too low. Gaps between lines: nozzle too high.".into(),
        fixed_layout: false,
    }
}

/// Resin test piece with thin pins, thin walls, small holes and overhangs.
/// Print at several exposures and keep the one showing the finest features.
pub fn resin_exposure_test() -> Calibration {
    let mut mesh = make_box(Vec3::new(40.0, 30.0, 2.0));
    // Pins from 0.3 mm to 1.5 mm.
    for (i, r) in [0.15f32, 0.2, 0.25, 0.3, 0.4, 0.5, 0.75].iter().enumerate() {
        mesh.append(&at(make_cylinder(*r, 6.0, 20), 4.0 + i as f32 * 5.0, 5.0, 1.9));
    }
    // Thin walls from 0.2 mm to 1 mm.
    for (i, w) in [0.2f32, 0.3, 0.4, 0.6, 0.8, 1.0].iter().enumerate() {
        mesh.append(&at(make_box(Vec3::new(*w, 6.0, 6.0)), 4.0 + i as f32 * 5.0, 10.0, 1.9));
    }
    // Overhanging fins, the longest about 8 mm.
    for (i, l) in [2.0f32, 3.0, 4.0, 5.0, 6.0, 8.0].iter().enumerate() {
        let x = 4.0 + i as f32 * 5.0;
        mesh.append(&at(make_box(Vec3::new(1.2, 2.0, 6.0)), x, 19.0, 1.9));
        mesh.append(&at(make_box(Vec3::new(1.2, *l, 1.0)), x, 21.0 - 0.01, 6.9));
    }
    Calibration {
        name: "Resin exposure test",
        parts: vec![part("Resin exposure test", mesh)],
        z_changes: Vec::new(),
        note: "Print at your resin's listed exposure, then again 15% higher and 15% lower. Keep the print where the finest pins and walls survive without the fins growing thick.".into(),
        fixed_layout: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bear_is_a_closed_solid() {
        let m = starter_bear(0.8);
        let r = m.report();
        assert!(r.open_edges == 0, "{r:?}");
        assert!(r.volume > 5_000.0 && r.volume < 60_000.0, "{r:?}");
        let (a, b) = m.bounds();
        assert!(a.z.abs() < 0.6, "{a:?}");
        assert!(b.z > 45.0, "{b:?}");
    }

    #[test]
    fn calibrations_build() {
        let f = Filament::default();
        for c in [
            temperature_tower(&f),
            retraction_test(0.8),
            flow_test(),
            pressure_advance_tower(0.1),
            first_layer_test(),
            max_volumetric_tower(5.0),
            speed_ripple_tower(60.0),
            resin_exposure_test(),
        ] {
            assert!(!c.parts.is_empty(), "{}", c.name);
            assert!(!c.note.is_empty());
            for p in &c.parts {
                assert!(!p.mesh.is_empty());
            }
        }
    }
}

/// A calibration print with a range of values to try: which test, where the range starts
/// and ends, how big the steps are, and the speed or frequency some of them print at.
#[derive(Clone, Debug, PartialEq)]
pub struct CalSetup {
    pub test: CalTest,
    pub start: f32,
    pub end: f32,
    pub step: f32,
    pub speed: f32,
    pub freq: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalTest {
    PressureAdvanceLines,
    PressureAdvancePattern,
    SpeedRipple,
    ShaperFrequency,
    ShaperDamping,
    Cornering,
}

impl CalTest {
    pub fn title(self) -> &'static str {
        match self {
            CalTest::PressureAdvanceLines => "Pressure advance lines",
            CalTest::PressureAdvancePattern => "Pressure advance pattern",
            CalTest::SpeedRipple => "Speed ripple tower",
            CalTest::ShaperFrequency => "Input shaper frequency tower",
            CalTest::ShaperDamping => "Input shaper damping tower",
            CalTest::Cornering => "Cornering tower",
        }
    }

    /// The unit of the values, how many decimals they need, and the most steps the piece has room for.
    pub fn unit(self) -> (&'static str, usize, usize) {
        match self {
            CalTest::PressureAdvanceLines => ("", 3, 20),
            CalTest::PressureAdvancePattern => ("", 3, 15),
            CalTest::SpeedRipple => ("mm/s", 0, 20),
            CalTest::ShaperFrequency => ("Hz", 0, 20),
            CalTest::ShaperDamping => ("", 3, 20),
            CalTest::Cornering => ("mm/s", 1, 20),
        }
    }

    /// Whether the piece prints at a speed of its own, and whether at a set shaper frequency.
    pub fn needs(self) -> (bool, bool) {
        match self {
            CalTest::ShaperFrequency | CalTest::Cornering => (true, false),
            CalTest::ShaperDamping => (true, true),
            _ => (false, false),
        }
    }

    /// A sensible range for this printer.
    pub fn setup(self, printer: &crate::profiles::FdmPrinter) -> CalSetup {
        let speed = (printer.max_speed * 0.6).clamp(80.0, 300.0).round();
        let freq = if printer.shaper_freq_x > 0.0 { printer.shaper_freq_x } else { 50.0 };
        let (start, end, step) = match self {
            CalTest::PressureAdvanceLines | CalTest::PressureAdvancePattern => (0.0, 0.1, 0.01),
            CalTest::SpeedRipple => (60.0, 240.0, 20.0),
            CalTest::ShaperFrequency => (20.0, 80.0, 5.0),
            CalTest::ShaperDamping => (0.02, 0.2, 0.02),
            CalTest::Cornering => (2.0, 20.0, 2.0),
        };
        CalSetup { test: self, start, end, step, speed, freq }
    }
}

impl CalSetup {
    /// The values the piece will try, in order.
    pub fn values(&self) -> Vec<f32> {
        range(self.start, self.end, self.step, self.test.unit().2)
    }

    pub fn build(&self) -> Calibration {
        let v = self.values();
        match self.test {
            CalTest::PressureAdvanceLines => pressure_advance_lines(&v),
            CalTest::PressureAdvancePattern => pressure_advance_pattern(&v),
            CalTest::SpeedRipple => speed_ripple_steps(&v),
            CalTest::ShaperFrequency => shaper_frequency_tower(&v, self.speed),
            CalTest::ShaperDamping => shaper_damping_tower(&v, self.freq, self.speed),
            CalTest::Cornering => cornering_tower(&v, self.speed),
        }
    }
}

#[cfg(test)]
mod range_tests {
    use super::*;

    #[test]
    fn a_range_includes_both_ends_and_stops_at_the_most() {
        assert_eq!(range(0.0, 0.1, 0.02, 20).len(), 6);
        assert!((range(0.0, 0.1, 0.02, 20)[5] - 0.1).abs() < 1e-6);
        assert_eq!(range(20.0, 80.0, 5.0, 20), (0..13).map(|i| 20.0 + 5.0 * i as f32).collect::<Vec<_>>());
        assert_eq!(range(0.0, 1.0, 0.01, 15).len(), 15);
        assert_eq!(range(5.0, 1.0, 1.0, 20), vec![5.0, 4.0, 3.0, 2.0, 1.0]);
        assert_eq!(range(3.0, 3.0, 0.0, 20), vec![3.0]);
    }

    #[test]
    fn the_old_speed_ripple_tower_is_unchanged() {
        let c = speed_ripple_tower(60.0);
        assert_eq!(c.z_changes.len(), 10);
        assert!(matches!(c.z_changes[9], (z, ZChange::Speed(v)) if (z - 37.0).abs() < 1e-4 && (v - 240.0).abs() < 1e-4));
    }

    #[test]
    fn a_fixed_layout_keeps_its_order() {
        let c = CalTest::PressureAdvanceLines.setup(&Default::default()).build();
        assert!(c.fixed_layout);
        // The marker, then one line per value, each further back than the one before.
        assert_eq!(c.parts.len(), 12);
        let ys: Vec<f32> = c.parts[1..].iter().map(|p| p.mesh.bounds().0.y).collect();
        assert!(ys.windows(2).all(|w| w[1] > w[0] + 2.0), "{ys:?}");
        assert_eq!(c.parts[3].pressure_advance, Some(0.02));
    }
}

#[cfg(test)]
mod website_tests {
    use super::*;

    /// Writes the starter bear, coarser, for the plate on the website's start page
    /// (website/src/bear.bin, read by website/src/site.js). Run it again when the bear changes:
    ///
    ///     cargo test website_bear -- --ignored
    ///
    /// The file: the counts of corners and triangles (u32 each), then each corner as x, y, z
    /// (f32, mm, the bear standing on z = 0), then each triangle as three corner numbers (u16).
    /// Everything little-endian.
    #[test]
    #[ignore]
    fn website_bear() {
        let voxel: f32 = std::env::var("BEAR_VOXEL").ok().and_then(|v| v.parse().ok()).unwrap_or(2.0);
        let m = starter_bear(voxel);
        let lo = m.bounds().0;
        assert!(m.v.len() < 65536, "too many corners for u16: {}", m.v.len());
        let mut out = Vec::new();
        out.extend((m.v.len() as u32).to_le_bytes());
        out.extend((m.t.len() as u32).to_le_bytes());
        for p in &m.v {
            for c in [p.x, p.y, p.z - lo.z] {
                out.extend(c.to_le_bytes());
            }
        }
        for t in &m.t {
            for i in t {
                out.extend((*i as u16).to_le_bytes());
            }
        }
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("website/src/bear.bin");
        std::fs::write(&path, &out).unwrap();
        let (a, b) = m.bounds();
        println!("{} corners, {} triangles, {} bytes, size {:?}", m.v.len(), m.t.len(), out.len(), b - a);
    }
}
