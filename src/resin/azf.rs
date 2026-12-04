//! Anycubic's newer zip-based print files (the "AZF" family: `.pm7m`, `.pwsz`, `.pm7`,
//! `.pm4u`, `.pp1`, `.pp1m`), read by the Photon Mono M7 range, the Mono 4 Ultra and the P1.
//!
//! The file is a zip. Its entries come in the order Photon Workshop writes them: a JSON file
//! with the machine and the resin, a print summary, a software note, three preview pictures,
//! a JSON list with every layer's exposure and lift, a fixed display note, then each layer as a
//! run-length packed picture (the same PW0 coding as the older binary files), and last a small
//! binary scene file with every layer's height and lit area.
//!
//! The printer's firmware is strict about number types: a value it reads as a decimal number
//! must be written with a decimal point, even when it is whole (`46.0`, not `46`). The writer
//! below keeps that rule and writes every JSON object in a fixed key order.
//!
//! The layout follows the Open Resin Alliance's Anycubic plugin for DragonFruit (MIT), used as
//! a description of the format; the code here is our own.

use super::export::{encode_png, Thumbnail};
use super::{ResinJob, ResinResult};
use crate::slicing::Progress;
use craft_zip::Compression::Deflated;
use rayon::prelude::*;
use std::io::Write;
use std::path::Path;

/// Fixed facts about one printer model that its firmware checks in the file.
pub struct Machine {
    /// The file extension, which the format also calls the machine's key.
    pub suffix: &'static str,
    /// The model's name exactly as Photon Workshop writes it.
    pub name: &'static str,
    picture: &'static str,
    /// The printer turns every layer by this much (degrees) before showing it.
    rotate_z: f32,
    raster_segments: u32,
    max_file_version: u32,
    preview: [u32; 2],
    preview2: [u32; 2],
}

const MACHINES: &[Machine] = &[
    Machine { suffix: "pm7m", name: "Anycubic Photon Mono M7 Max", picture: "Anycubic_Photon_Mono_M7Max.png", rotate_z: 0.0, raster_segments: 0, max_file_version: 518, preview: [224, 168], preview2: [336, 252] },
    Machine { suffix: "pwsz", name: "Anycubic Photon Mono M7 Pro", picture: "Anycubic_Photon_Mono_M7Pro.png", rotate_z: 0.0, raster_segments: 100_000, max_file_version: 518, preview: [224, 168], preview2: [336, 252] },
    Machine { suffix: "pm7", name: "Anycubic Photon Mono M7", picture: "Anycubic_Photon_Mono_M7.png", rotate_z: 0.0, raster_segments: 100_000, max_file_version: 518, preview: [168, 126], preview2: [168, 126] },
    Machine { suffix: "pm4u", name: "Anycubic Photon Mono 4 Ultra", picture: "Anycubic_Photon_Mono_M4Ultra.png", rotate_z: 180.0, raster_segments: 100_000, max_file_version: 518, preview: [168, 126], preview2: [168, 126] },
    Machine { suffix: "pp1", name: "Anycubic Photon P1", picture: "Anycubic_Photon_P1.png", rotate_z: 0.0, raster_segments: 100_000, max_file_version: 519, preview: [224, 168], preview2: [336, 252] },
    Machine { suffix: "pp1m", name: "Anycubic Photon P1 Max", picture: "Anycubic_Photon_P1Max.png", rotate_z: 0.0, raster_segments: 100_000, max_file_version: 519, preview: [224, 168], preview2: [336, 252] },
];

/// The large preview shown in Anycubic's app and cloud.
const CLOUD_PREVIEW: [u32; 2] = [800, 600];
/// The Z axis acceleration the firmware uses to work out the print time.
const ACCEL_Z: u32 = 20;
const SCENE_MAGIC: &[u8; 16] = b"ANYCUBIC-PWSZ\0\0\0";

/// The newer type for an extension (`pm7m`, ...), or for `azf` with the printer's name:
/// printers saved by older versions only said `azf`.
pub fn machine_for(format: &str, printer_name: &str) -> Option<&'static Machine> {
    let f = format.trim_start_matches('.').to_lowercase();
    if let Some(m) = MACHINES.iter().find(|m| m.suffix == f) {
        return Some(m);
    }
    if f != "azf" {
        return None;
    }
    // Longer names first, so "M7 Max" doesn't end up as the plain M7.
    let name = printer_name.to_lowercase();
    let mut by_length: Vec<&Machine> = MACHINES.iter().collect();
    by_length.sort_by_key(|m| std::cmp::Reverse(m.name.len()));
    let found = by_length.into_iter().find(|m| name.contains(&m.name.to_lowercase().replace("anycubic ", "")));
    Some(found.unwrap_or(&MACHINES[0]))
}

pub fn is_known(ext: &str) -> bool {
    ext == "azf" || MACHINES.iter().any(|m| m.suffix == ext)
}

#[cfg(test)]
pub fn extensions() -> impl Iterator<Item = &'static str> {
    MACHINES.iter().map(|m| m.suffix)
}

// ------------------------------------------------------------------- JSON

/// A decimal number as the firmware wants it: always with a decimal point.
fn num(v: f32) -> String {
    let v = if v.is_finite() { v } else { 0.0 };
    let s = v.to_string();
    if s.contains('.') { s } else { format!("{s}.0") }
}

fn text(s: &str) -> String {
    serde_json::Value::from(s).to_string()
}

/// A JSON object with its keys in the order given.
fn obj(fields: &[(&str, String)]) -> String {
    let body: Vec<String> = fields.iter().map(|(k, v)| format!("{}:{v}", text(k))).collect();
    format!("{{{}}}", body.join(","))
}

fn list(items: impl IntoIterator<Item = String>) -> String {
    format!("[{}]", items.into_iter().collect::<Vec<_>>().join(","))
}

fn nums(v: &[f32]) -> String {
    list(v.iter().map(|&x| num(x)))
}

fn ints(v: &[u32]) -> String {
    list(v.iter().map(|x| x.to_string()))
}

/// Speeds in the file are mm per second; ours are mm per minute.
fn per_s(v: f32) -> f32 {
    v / 60.0
}

/// The resin's full name as Photon Workshop builds it: brand, resin, film, setting.
fn resin_key(job: &ResinJob) -> String {
    // A tested resin's name carries its printer to keep it apart in the list; the file needs only the resin.
    let m = &job.material;
    let short = m.printers.first().map_or(m.name.as_str(), |p| m.short_name(p));
    let name: String = short.chars().map(|c| if c == '@' { ' ' } else { c }).collect();
    format!("Generic@{name}@ACF@default")
}

fn settings(job: &ResinJob, m: &Machine) -> String {
    let pr = &job.printer;
    let p = &job.process;
    let mat = &job.material;
    let (bm, nm) = (p.layer_move(true), p.layer_move(false));
    let two_stage = bm.two_stage() || nm.two_stage();
    let stage = |h: f32, up: f32, down: f32| obj(&[("height", num(h)), ("up_speed", num(per_s(up))), ("down_speed", num(per_s(down)))]);
    // The second part: the extra lift and the slow speed for the last stretch down.
    let second = |mv: crate::profiles::LayerMove| {
        if two_stage {
            stage(mv.lift2, if mv.lift2 > 0.0 { mv.lift_speed2 } else { mv.lift_speed }, if mv.retract2 > 0.0 { mv.retract_speed2 } else { mv.retract_speed })
        } else {
            stage(0.0, 0.0, 0.0)
        }
    };
    let pixel_um = |size: f32, res: u32| (size / res.max(1) as f32 * 1000.0 * 100.0).round() / 100.0;
    let machine_type = obj(&[
        ("version", text("3")),
        ("name", text(m.name)),
        ("key_suffix", text(m.suffix)),
        ("key_image_format", text("pwszImg")),
        ("res_x", pr.res_x.to_string()),
        ("res_y", pr.res_y.to_string()),
        ("xy_pixel", num(pixel_um(pr.size_x, pr.res_x))),
        ("xy_pixel_y", num(pixel_um(pr.size_y, pr.res_y))),
        ("rotate_z", num(m.rotate_z)),
        ("max_samples", "16".into()),
        ("property", "119".into()),
        ("print_xsize", num(pr.size_x)),
        ("print_ysize", num(pr.size_y)),
        ("print_zsize", num(pr.height)),
        ("max_file_version", m.max_file_version.to_string()),
        ("prev_back_color", nums(&[0.0078125, 0.28125, 0.390625])),
        ("prev_model_color", nums(&[0.8046875, 0.8046875, 0.8046875])),
        ("prev_supports_color", nums(&[0.07421875, 0.92578125, 0.9296875])),
        ("prev_image_size", ints(&m.preview)),
        ("child_screen", list([obj(&[("x", "0".into()), ("y", "0".into()), ("width", pr.res_x.to_string()), ("height", pr.res_y.to_string())])])),
        ("prev2_back_color", nums(&[0.07843, 0.10588, 0.16078])),
        ("prev2_image_size", ints(&m.preview2)),
        ("raster_segments_capacity", m.raster_segments.to_string()),
        ("raster_antialiasing", p.aa_samples(pr).clamp(1, 16).to_string()),
        ("cloudprev_back_color", nums(&[0.93333, 0.94118, 0.96471])),
        ("cloudprev_imag_size", ints(&CLOUD_PREVIEW)),
    ]);
    let key = resin_key(job);
    let resin = obj(&[
        ("version", text("2")),
        (
            "property",
            obj(&[
                ("version", text("4")),
                ("code", text("10")),
                ("currency", text("€")),
                ("name", text(&key)),
                ("price", num(mat.cost_per_litre)),
                ("type", text("Standard resin")),
                ("volume", num(1000.0)),
                ("subfunc_code", "0".into()),
                ("density", num(mat.density)),
                ("target_temperature", num(25.0)),
                ("brand_name", text("Generic")),
                ("resin_name", text(key.split('@').nth(1).unwrap_or(""))),
                ("film_name", text("ACF")),
                ("setting_name", text("default")),
            ]),
        ),
        (
            "depth_penetration_curve",
            obj(&[
                ("zthick_min", num(0.01)),
                ("zthick_max", num(0.2)),
                ("light_intensity", num(9000.0)),
                ("safety_coefficient", num(1.6)),
                ("current_tempcurve_selector", "-1".into()),
                ("temperature_coefficients", "[]".into()),
            ]),
        ),
        (
            "slice_extpara",
            obj(&[
                ("version", text("3")),
                ("multi_state_used", (two_stage as u32).to_string()),
                ("transition_layercount", p.transition_layers.to_string()),
                ("transition_type", "0".into()),
                (
                    "multi_state_paras",
                    obj(&[
                        ("bott_0", stage(bm.lift, bm.lift_speed, bm.retract_speed)),
                        ("bott_1", second(bm)),
                        ("normal_0", stage(nm.lift, nm.lift_speed, nm.retract_speed)),
                        ("normal_1", second(nm)),
                    ]),
                ),
                ("exposure_compensate", num(0.0)),
                ("intelli_mode", "0".into()),
                ("max_acceleration", ACCEL_Z.to_string()),
                ("separate_support_exposure_delayed", num(0.0)),
            ]),
        ),
        (
            "slicepara",
            obj(&[
                ("anti_count", "1".into()),
                ("blur_level", "0".into()),
                ("bott_layers", p.bottom_layers.to_string()),
                ("bott_time", num(mat.bottom_exposure)),
                ("exposure_time", num(mat.exposure)),
                ("gray_level", "0".into()),
                ("off_time", num(p.light_off)),
                ("use_indivi_layerpara", "0".into()),
                ("use_random_erode", "0".into()),
                ("zthick", num(p.layer_height)),
                ("zup_height", num(nm.lift_total())),
                ("zup_speed", num(per_s(p.lift_speed))),
                ("zdown_speed", num(per_s(p.retract_speed))),
            ]),
        ),
    ]);
    let time_paras = obj(&[
        ("version", text("2")),
        ("MACHINE_AXIS_STEPS_PER_UNIT", nums(&[100.0, 100.0, 3200.0, 94.0])),
        ("MACHINE_BLOCK_BUFFER_SIZE", "32".into()),
        ("MACHINE_DEFAULT_ACCELERATION", num(1000.0)),
        ("MACHINE_DEFAULT_MINSEGMENTTIME", "20000".into()),
        ("MACHINE_DEFAULT_XYJERK", num(20.0)),
        ("MACHINE_DEFAULT_ZJERK", num(0.2)),
        ("MACHINE_GENERATE_FRAME_TIME", num(450.0)),
        ("MACHINE_MAX_ACCELERATION", ints(&[1000, 1000, ACCEL_Z, 1000])),
        ("MACHINE_MAX_FEEDRATE", nums(&[200.0, 200.0, 20.0, 45.0])),
        ("MACHINE_MAX_STEP_FREQUENCY", "256000".into()),
        ("MACHINE_MINIMUM_PLANNER_SPEED", num(0.05)),
        ("MACHINE_NOR_LAYER_DOWN_HEIGHT_DIV", num(0.25)),
        ("MACHINE_NOR_LAYER_DOWN_SPEED_DIV", num(0.5)),
        ("MACHINE_NOR_LAYER_UP_HEIGHT_DIV", num(0.25)),
        ("MACHINE_NOR_LAYER_UP_SPEED_DIV", num(0.5)),
        ("MACHINE_STEP_MUL", "1".into()),
        ("MACHINE_TIME_COMPENSATE", num(0.0)),
        ("MACHINE_TIM_PRES", num(30.0)),
        ("MACHINE_TIM_RCC_CLK", num(60.0)),
        ("FUNCTION", "1".into()),
        ("MACHINE_MODE_ACCELERATION", ints(&[0, 0, 0, 0])),
        ("LAYER_COMPENSATE", ints(&[0, 0, 0, 0])),
        ("HEIGHT_COMPENSATE", ints(&[0, 0, 0, 0])),
        ("TIMES_COMPENSATE", ints(&[0, 0, 0, 0])),
    ]);
    let exp_paras = obj(&[
        ("precision_range_branch", nums(&[0.0, 5.0, 25.0])),
        ("precision_per_volume", num(5.0)),
        ("precision_coeff_value", nums(&[0.024, 0.01, -0.2])),
        ("energy_coeff", num(0.0)),
        ("machine_exposure_ton", num(0.4)),
    ]);
    let machine_extern = obj(&[
        ("version", text("3")),
        ("alias", text(m.name)),
        ("picture", text(m.picture)),
        ("cloud_property", "0".into()),
        ("device_cn_code", text("")),
        ("factory_resins", "[]".into()),
        ("user_resins", list([resin])),
        ("active_resins", list([text(&key)])),
        ("firmware_calc_print_time", "1".into()),
        ("firmware_calc_print_time_paras", time_paras),
        ("firmware_calc_exp_time_paras", exp_paras),
    ]);
    obj(&[("version", text("3")), ("machine_type", machine_type), ("machine_extern", machine_extern)])
}

/// Every layer's exposure and lift. Exposure comes from the slice, so the
/// transition from bottom to normal layers is exactly what was worked out there.
fn layers_controller(job: &ResinJob, res: &ResinResult) -> String {
    let p = &job.process;
    let paras = (0..res.layers.len()).map(|i| {
        let bottom = (i as u32) < p.bottom_layers;
        let exposure = res.stats.get(i).map(|s| s.exposure).unwrap_or(if bottom { job.material.bottom_exposure } else { job.material.exposure });
        obj(&[
            ("exposure_time", num(exposure)),
            ("layer_index", i.to_string()),
            ("layer_minheight", format!("{:.4}", i as f32 * p.layer_height)),
            ("layer_thickness", num(p.layer_height)),
            ("zup_height", num(if bottom { p.bottom_lift_height } else { p.lift_height })),
            ("zup_speed", num(per_s(if bottom { p.bottom_lift_speed } else { p.lift_speed }))),
        ])
    });
    obj(&[("count", res.layers.len().to_string()), ("paras", list(paras))])
}

fn print_info(res: &ResinResult) -> String {
    obj(&[("cost", num(res.cost)), ("currency", text("€")), ("print_time", num(res.total_time)), ("volume", num(res.volume_ml)), ("weight", num(res.weight_g))])
}

fn software_info() -> String {
    obj(&[
        ("mark", text("ANYCUBIC-PC")),
        ("opengl", text("3.3-CoreProfile")),
        ("os", text("win-x64multi_machines_scene")),
        ("version", text("4.0.02025-11-28 11:12:09")),
    ])
}

fn lcd_function() -> String {
    obj(&[
        (
            "models_processed_info",
            obj(&[
                ("models", "[]".into()),
                ("scene_models_from", "0".into()),
                ("slice_paras_process", "1".into()),
                ("software_version", text("AnycubicPhotonWorkshop_V4.0.0_20251226173139")),
            ]),
        ),
        (
            "rerf_function",
            obj(&[
                ("enable", "false".into()),
                ("model_name", text("")),
                ("model_type", "1".into()),
                ("partition_exposure_array", "[]".into()),
                ("partition_num", "0".into()),
            ]),
        ),
    ])
}

// ------------------------------------------------------------- pictures

/// The thumbnail fitted into a w x h picture, keeping its shape, on a dark background.
fn preview_png(thumb: Option<&Thumbnail>, w: u32, h: u32) -> Result<Vec<u8>, String> {
    const BACK: [u8; 3] = [40, 44, 52];
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        for x in 0..w {
            let px = match thumb {
                Some((tw, th, src)) if *tw > 0 && *th > 0 && src.len() >= (*tw * *th * 3) as usize => {
                    let s = (w as f32 / *tw as f32).min(h as f32 / *th as f32);
                    let fx = (x as f32 - (w as f32 - *tw as f32 * s) / 2.0) / s;
                    let fy = (y as f32 - (h as f32 - *th as f32 * s) / 2.0) / s;
                    if fx >= 0.0 && fy >= 0.0 && fx < *tw as f32 && fy < *th as f32 {
                        let i = (fx as usize + fy as usize * *tw as usize) * 3;
                        [src[i], src[i + 1], src[i + 2]]
                    } else {
                        BACK
                    }
                }
                _ => BACK,
            };
            rgb.extend_from_slice(&px);
        }
    }
    encode_png(w, h, &rgb, craft_png::Layout::Rgb)
}

/// The binary scene file: a header with the print's extent, then each layer's
/// height and lit area. The outline is the whole screen, as we don't keep
/// each layer's bounding box.
fn scene(job: &ResinJob, res: &ResinResult) -> Vec<u8> {
    let n = res.layers.len() as u32;
    let lh = job.process.layer_height;
    let (hw, hh) = (job.printer.size_x / 2.0, job.printer.size_y / 2.0);
    let mut out = Vec::with_capacity(400 + n as usize * 64);
    let u32 = |out: &mut Vec<u8>, v: u32| out.extend_from_slice(&v.to_le_bytes());
    let f32 = |out: &mut Vec<u8>, v: f32| out.extend_from_slice(&v.to_le_bytes());
    out.extend_from_slice(SCENE_MAGIC);
    let mut software = [0u8; 64];
    let name = b"HybridSliceCraft";
    software[..name.len()].copy_from_slice(name);
    out.extend_from_slice(&software);
    for v in [3, 2, 0, 0] {
        u32(&mut out, v); // binary type, version, slice type, unit (mm)
    }
    f32(&mut out, 1.0); // point ratio
    u32(&mut out, n);
    for v in [-hw, -hh, 0.0, hw, hh, lh * n as f32] {
        f32(&mut out, v);
    }
    u32(&mut out, 0);
    out.extend_from_slice(&[0u8; 64 * 4]);
    out.extend_from_slice(b"<---");
    u32(&mut out, n);
    for i in 0..n as usize {
        let area = res.stats.get(i).map(|s| s.area_mm2).unwrap_or(0.0);
        f32(&mut out, (i + 1) as f32 * lh);
        f32(&mut out, area);
        for v in [-hw, -hh, hw, hh] {
            f32(&mut out, v);
        }
        u32(&mut out, (area > 0.0) as u32);
        f32(&mut out, area);
        out.extend_from_slice(&[0u8; 8 * 4]);
    }
    out.extend_from_slice(b"--->");
    out
}

// ------------------------------------------------------------------ write

pub fn write(path: &Path, job: &ResinJob, res: &ResinResult, thumb: Option<&Thumbnail>, progress: &Progress) -> Result<(), String> {
    let spec = res.spec.ok_or("Slice the plate first.")?;
    let m = machine_for(&job.printer.format, &job.printer.name).unwrap_or(&MACHINES[0]);
    let total = spec.width as u64 * spec.height as u64;
    let mut head: Vec<(String, Vec<u8>)> = vec![
        ("anycubic_photon_resins.pwsp".into(), settings(job, m).into_bytes()),
        ("print_info.json".into(), print_info(res).into_bytes()),
        ("software_info.conf".into(), software_info().into_bytes()),
    ];
    for (i, [w, h]) in [m.preview, m.preview2, CLOUD_PREVIEW].into_iter().enumerate() {
        head.push((format!("preview_images/preview_{i}.png"), preview_png(thumb, w, h)?));
    }
    head.push(("layers_controller.conf".into(), layers_controller(job, res).into_bytes()));
    head.push(("lcd_function.json".into(), lcd_function().into_bytes()));

    crate::save::write_with(path, |file| {
        let mut zip = craft_zip::Writer::to_writer(std::io::BufWriter::new(file));
        for (name, bytes) in &head {
            zip.add(name, bytes, Deflated).map_err(|e| e.to_string())?;
        }
        let n = res.layers.len();
        for start in (0..n).step_by(64) {
            if progress.cancelled() {
                return Err(crate::save::CANCELLED.into());
            }
            let end = (start + 64).min(n);
            let packed: Vec<Vec<u8>> = (start..end).into_par_iter().map(|i| super::anycubic::encode_pw0(&res.layers[i], total)).collect();
            for (k, bytes) in packed.into_iter().enumerate() {
                zip.add(&format!("layer_images/layer_{}.pw0Img", start + k), &bytes, Deflated).map_err(|e| e.to_string())?;
            }
            progress.set(end as f32 / n as f32 * 0.95, "Saving layers");
        }
        zip.add("scene.slice", &scene(job, res), Deflated).map_err(|e| e.to_string())?;
        zip.finish_into().map_err(|e| e.to_string())?.flush().map_err(|e| e.to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::{make_box, Mesh};
    use crate::profiles::Catalogue;
    use crate::resin::slice;
    use glam::{Mat4, Vec3};
    use std::sync::Arc;

    fn sliced(printer: &str) -> (ResinJob, ResinResult) {
        let cat = Catalogue::builtin();
        let printer = cat.resin_printers.iter().find(|p| p.name == printer).unwrap().clone();
        let m = make_box(Vec3::new(10.0, 8.0, 1.0)).transformed(&Mat4::from_translation(Vec3::new(30.0, 30.0, 0.0)));
        let job = ResinJob {
            solid: Arc::new(m),
            negative: Arc::new(Mesh::default()),
            printer,
            material: cat.resins[0].clone(),
            process: crate::profiles::ResinProcess { layer_height: 0.05, bottom_layers: 3, ..Default::default() },
            name: "Test part".into(),
        };
        let r = slice(&job, None, &Progress::default()).unwrap();
        (job, r)
    }

    #[test]
    fn numbers_always_carry_a_decimal_point() {
        assert_eq!(num(46.0), "46.0");
        assert_eq!(num(16.8), "16.8");
        assert_eq!(num(-0.5), "-0.5");
        assert_eq!(num(f32::NAN), "0.0");
        assert_eq!(obj(&[("b", num(1.0)), ("a", "2".into())]), r#"{"b":1.0,"a":2}"#);
    }

    #[test]
    fn old_azf_printers_find_their_model_by_name() {
        assert_eq!(machine_for("azf", "Anycubic Photon Mono M7 Max").unwrap().suffix, "pm7m");
        assert_eq!(machine_for("azf", "Anycubic Photon Mono M7 Pro").unwrap().suffix, "pwsz");
        assert_eq!(machine_for("azf", "Anycubic Photon Mono M7").unwrap().suffix, "pm7");
        assert_eq!(machine_for("azf", "My Photon P1 Max copy").unwrap().suffix, "pp1m");
        assert_eq!(machine_for("azf", "Anycubic Photon P1").unwrap().suffix, "pp1");
        assert_eq!(machine_for(".PM4U", "").unwrap().suffix, "pm4u");
        assert!(machine_for("pwmx", "Anycubic Photon Mono M7").is_none());
    }

    #[test]
    fn azf_settings_carry_both_parts_of_the_move() {
        let (mut job, _) = sliced("Anycubic Photon P1");
        let p = &mut job.process;
        p.light_off = 2.0;
        p.lift_height = 1.5;
        p.lift_speed = 60.0;
        p.lift_height2 = 4.5;
        p.lift_speed2 = 240.0;
        p.retract_speed = 300.0;
        p.retract_height2 = 1.0;
        p.retract_speed2 = 30.0;
        let s: serde_json::Value = serde_json::from_str(&settings(&job, machine_for("pp1", "").unwrap())).unwrap();
        let resin = &s["machine_extern"]["user_resins"][0];
        assert_eq!(resin["slice_extpara"]["multi_state_used"], 1);
        let normal = &resin["slice_extpara"]["multi_state_paras"];
        assert_eq!(normal["normal_0"]["height"], 1.5);
        assert_eq!(normal["normal_0"]["up_speed"], 1.0);
        assert_eq!(normal["normal_1"]["height"], 4.5);
        assert_eq!(normal["normal_1"]["up_speed"], 4.0);
        assert_eq!(normal["normal_1"]["down_speed"], 0.5);
        assert_eq!(resin["slicepara"]["zup_height"], 6.0);
        assert_eq!(resin["slicepara"]["off_time"], 2.0);
    }

    #[test]
    fn azf_holds_settings_previews_layers_and_scene_in_order() {
        let (job, res) = sliced("Anycubic Photon Mono M7 Pro");
        assert_eq!(job.printer.format, "pwsz");
        let dir = std::env::temp_dir().join(format!("hsc_azf_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.pwsz");
        let format = super::super::export::ResinFormat::from_extension("pwsz").unwrap();
        super::super::export::export(&path, format, &job, &res, Some(&(4, 2, vec![200; 24])), &Progress::default()).unwrap();
        let file = std::fs::read(&path).unwrap();
        let mut zip = craft_zip::Archive::open(&file, craft_zip::Limits { max_entries: 10_000, max_total_bytes: 1 << 31 }).unwrap();
        let n = res.layers.len();
        assert!(n > 10);
        assert_eq!(zip.len(), 9 + n);
        let names: Vec<String> = (0..zip.len()).map(|i| zip.entry_name(i).unwrap().unwrap()).collect();
        assert_eq!(names[0], "anycubic_photon_resins.pwsp");
        assert_eq!(names[3], "preview_images/preview_0.png");
        assert_eq!(names[6], "layers_controller.conf");
        assert_eq!(names[8], "layer_images/layer_0.pw0Img");
        assert_eq!(names[n + 8], "scene.slice");

        // The settings name the model the firmware expects and keep floats as floats.
        let raw = String::from_utf8(zip.read("anycubic_photon_resins.pwsp", 1 << 20).unwrap().unwrap()).unwrap();
        assert!(raw.contains(r#""print_zsize":230.0"#), "{raw}");
        let s: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(s["machine_type"]["key_suffix"], "pwsz");
        assert_eq!(s["machine_type"]["name"], "Anycubic Photon Mono M7 Pro");
        assert_eq!(s["machine_type"]["res_x"], 13312);
        assert!((s["machine_type"]["xy_pixel"].as_f64().unwrap() - 16.8).abs() < 0.05);
        let slicepara = &s["machine_extern"]["user_resins"][0]["slicepara"];
        assert_eq!(slicepara["bott_layers"], 3);
        assert!((slicepara["zthick"].as_f64().unwrap() - 0.05).abs() < 1e-6);

        // One entry per layer, with bottom layers exposed longer.
        let lc: serde_json::Value = serde_json::from_slice(&zip.read("layers_controller.conf", 1 << 24).unwrap().unwrap()).unwrap();
        assert_eq!(lc["count"], n);
        let paras = lc["paras"].as_array().unwrap();
        assert!(paras[0]["exposure_time"].as_f64().unwrap() > paras[n - 1]["exposure_time"].as_f64().unwrap());
        assert_eq!(paras[n - 1]["layer_index"], n - 1);

        // A layer picture decodes to the same lit pixels as the slice.
        let spec = res.spec.unwrap();
        let px = (spec.width * spec.height) as usize;
        let packed = zip.read("layer_images/layer_5.pw0Img", 1 << 28).unwrap().unwrap();
        let mut got = vec![0u8; px];
        super::super::anycubic::decode_pw0(&packed, &mut got);
        let mut want = vec![0u8; px];
        res.layers[5].decode(&mut want);
        assert!(want.iter().any(|&v| v > 0));
        assert!(got.iter().zip(&want).all(|(a, b)| a >> 4 == b >> 4));

        // The preview has the size the model asks for.
        let png = zip.read("preview_images/preview_0.png", 1 << 24).unwrap().unwrap();
        let info = png::Decoder::new(std::io::Cursor::new(png)).read_info().unwrap();
        assert_eq!((info.info().width, info.info().height), (224, 168));

        // The scene file: magic, layer count, and the lit area of a middle layer (10 x 8 mm).
        let sc = zip.read("scene.slice", 1 << 24).unwrap().unwrap();
        assert_eq!(&sc[..16], SCENE_MAGIC);
        let u32_at = |o: usize| u32::from_le_bytes(sc[o..o + 4].try_into().unwrap());
        let f32_at = |o: usize| f32::from_le_bytes(sc[o..o + 4].try_into().unwrap());
        assert_eq!(u32_at(100), n as u32);
        let table = 16 + 64 + 24 + 24 + 4 + 256 + 4;
        assert_eq!(u32_at(table), n as u32);
        let layer = table + 4 + 10 * 64;
        assert!((f32_at(layer) - 11.0 * 0.05).abs() < 1e-4);
        assert!((f32_at(layer + 4) - 80.0).abs() < 4.0, "area {}", f32_at(layer + 4));
        assert_eq!(&sc[sc.len() - 4..], b"--->");
        assert_eq!(sc.len(), table + 4 + n * 64 + 4);
        std::fs::remove_dir_all(dir).ok();
    }
}
