//! LUMEN print files (`.lumen`), the Open Resin Alliance's open format for resin
//! printers. The `lumen-format` crate, the format's reference encoder, packs and
//! compresses the layers; this file maps the print and its settings onto it.
//! Lengths are whole micrometres, speeds micrometres per minute, times milliseconds.

use super::export::{encode_png, fit_rgb, Thumbnail};
use super::{ResinJob, ResinResult};
use crate::profiles::LayerMove;
use crate::slicing::Progress;
use lumen::chunks::head::Head;
use lumen::chunks::preview::PreviewRole;
use lumen::json::{AntiAliasing, Material, Meta, Printer, Slicer, Timing};
use lumen::ree::{EncodeMode, Run};
use lumen::writer::{EncodedLayer, Encoder, Override};
use rayon::prelude::*;
use std::path::Path;

fn um(mm: f32) -> Option<u32> {
    Some((mm.max(0.0) * 1000.0).round() as u32)
}
fn ms(s: f32) -> Option<u32> {
    Some((s.max(0.0) * 1000.0).round() as u32)
}
/// A speed in mm/min as micrometres per minute; a part without a height has no speed.
fn speed(h: f32, v: f32) -> Option<u32> {
    if h > 0.0 { um(v) } else { Some(0) }
}

/// The settings every layer starts from. The reader blends bottom and normal values
/// over the transition layers the same way the slicer does.
fn timing(job: &ResinJob, bm: &LayerMove, nm: &LayerMove) -> Timing {
    let p = &job.process;
    let m = &job.material;
    Timing {
        layer_height_um: um(p.layer_height),
        normal_exposure_ms: ms(m.exposure),
        bottom_exposure_ms: ms(m.bottom_exposure),
        bottom_layer_count: Some(p.bottom_layers),
        transition_layer_count: Some(p.transition_layers),
        lift_slow_distance_um: um(nm.lift),
        lift_slow_speed_um_min: um(nm.lift_speed),
        lift_fast_distance_um: um(nm.lift2),
        lift_fast_speed_um_min: speed(nm.lift2, nm.lift_speed2),
        retract_fast_distance_um: um(nm.retract),
        retract_fast_speed_um_min: um(nm.retract_speed),
        retract_slow_distance_um: um(nm.retract2),
        retract_slow_speed_um_min: speed(nm.retract2, nm.retract_speed2),
        bottom_lift_slow_distance_um: um(bm.lift),
        bottom_lift_slow_speed_um_min: um(bm.lift_speed),
        bottom_lift_fast_distance_um: um(bm.lift2),
        bottom_lift_fast_speed_um_min: speed(bm.lift2, bm.lift_speed2),
        bottom_retract_fast_distance_um: um(bm.retract),
        bottom_retract_fast_speed_um_min: um(bm.retract_speed),
        bottom_retract_slow_distance_um: um(bm.retract2),
        bottom_retract_slow_speed_um_min: speed(bm.retract2, bm.retract_speed2),
        wait_time_before_cure_ms: ms(nm.rest_before_cure),
        wait_time_after_cure_ms: ms(nm.rest_after_cure),
        wait_time_after_lift_ms: ms(nm.rest_after_lift),
        bottom_wait_time_before_cure_ms: ms(bm.rest_before_cure),
        bottom_wait_time_after_cure_ms: ms(bm.rest_after_cure),
        bottom_wait_time_after_lift_ms: ms(bm.rest_after_lift),
        light_pwm: Some(255),
        bottom_light_pwm: Some(255),
        ..Timing::default()
    }
}

/// The movement and rests of a normal layer. The reader would blend them from the
/// bottom values over the transition layers, but the printer moves those layers like
/// any other, so each transition layer carries them as its own settings.
fn normal_move(nm: &LayerMove) -> Timing {
    Timing {
        lift_slow_distance_um: um(nm.lift),
        lift_slow_speed_um_min: um(nm.lift_speed),
        lift_fast_distance_um: um(nm.lift2),
        lift_fast_speed_um_min: speed(nm.lift2, nm.lift_speed2),
        retract_fast_distance_um: um(nm.retract),
        retract_fast_speed_um_min: um(nm.retract_speed),
        retract_slow_distance_um: um(nm.retract2),
        retract_slow_speed_um_min: speed(nm.retract2, nm.retract_speed2),
        wait_time_before_cure_ms: ms(nm.rest_before_cure),
        wait_time_after_cure_ms: ms(nm.rest_after_cure),
        wait_time_after_lift_ms: ms(nm.rest_after_lift),
        ..Timing::default()
    }
}

/// A layer's runs in the encoder's form: neighbours with the same value joined, and
/// lengths cut to what a run can hold.
fn runs(img: &super::raster::LayerImage, total: u64) -> Vec<Run> {
    let mut out: Vec<Run> = Vec::new();
    let mut left = total;
    for (v, n) in img.runs() {
        let mut n = n.min(left);
        left -= n;
        while n > 0 {
            match out.last_mut() {
                Some(r) if r.value == v && r.length < u32::MAX => {
                    let add = n.min((u32::MAX - r.length) as u64);
                    r.length += add as u32;
                    n -= add;
                }
                _ => {
                    let take = n.min(u32::MAX as u64);
                    out.push(Run::new(take as u32, v));
                    n -= take;
                }
            }
        }
    }
    if left > 0 {
        match out.last_mut() {
            Some(r) if r.value == 0 => r.length += left as u32,
            _ => out.push(Run::new(left as u32, 0)),
        }
    }
    out
}

pub fn write(path: &Path, job: &ResinJob, res: &ResinResult, thumb: Option<&Thumbnail>, progress: &Progress) -> Result<(), String> {
    let bytes = build(job, res, thumb, progress)?;
    progress.set(0.9, "Saving file");
    crate::save::write(path, &bytes)
}

pub fn build(job: &ResinJob, res: &ResinResult, thumb: Option<&Thumbnail>, progress: &Progress) -> Result<Vec<u8>, String> {
    let spec = res.spec.ok_or("Slice the plate first.")?;
    let total = spec.width as u64 * spec.height as u64;
    if total > u32::MAX as u64 {
        return Err("The screen is too large for the LUMEN format.".into());
    }
    let p = &job.process;
    let lh = p.layer_height;
    let (bm, nm) = (job.printer.file_move(p.layer_move(true), lh), job.printer.file_move(p.layer_move(false), lh));
    let head = Head {
        head_version: 1,
        encoder_name: format!("HybridSliceCraft {}", env!("CARGO_PKG_VERSION")),
        created_unix_sec: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0),
        display_width_px: spec.width,
        display_height_px: spec.height,
        build_width_um: um(spec.size_x).unwrap_or(0),
        build_depth_um: um(spec.size_y).unwrap_or(0),
        build_height_um: um(job.printer.height).unwrap_or(0),
        layer_height_um: um(lh).unwrap_or(0),
        total_layers: res.layers.len() as u32,
    };
    let m = &job.material;
    let [r, g, b] = m.color;
    let meta = Meta {
        meta_version: Some(1),
        timing: timing(job, &bm, &nm),
        materials: Some(vec![Material {
            name: m.name.clone(),
            brand: None,
            family: None,
            density_g_ml: Some(m.density as f64),
            color_rgba: Some([r, g, b, 255]),
            bottle_price: None,
            bottle_capacity_ml: None,
            extra: Default::default(),
        }]),
        printer: Some(Printer { name: Some(job.printer.name.clone()), manufacturer: (!job.printer.maker.is_empty()).then(|| job.printer.maker.clone()), display_width_px: Some(spec.width), display_height_px: Some(spec.height), ..Printer::default() }),
        anti_aliasing: Some(AntiAliasing { enabled: Some(spec.samples > 1), level: Some(spec.samples), ..AntiAliasing::default() }),
        estimated_print_time_sec: Some(res.total_time.max(0.0).round() as u32),
        estimated_resin_volume_ml: Some(res.volume_ml as f64),
        slicer: Some(Slicer { name: Some("HybridSliceCraft".into()), version: Some(env!("CARGO_PKG_VERSION").into()), ..Slicer::default() }),
        ..Meta::default()
    };

    progress.set(0.1, "Packing layers");
    let packed: Vec<Result<EncodedLayer, String>> = res.layers.par_iter().map(|img| {
        match lumen::ree::encode_runs(&runs(img, total), total as u32, EncodeMode::Auto).map_err(|e| e.to_string())? {
            None => Ok(EncodedLayer::Empty),
            Some((_, stream)) => EncodedLayer::single(stream).map_err(|e| e.to_string()),
        }
    }).collect();
    let mut enc = Encoder::new(head, meta);
    enc.set_layers_per_chunk(64);
    enc.set_zstd_level(6);
    for layer in packed {
        enc.push_encoded_layer(layer?).map_err(|e| e.to_string())?;
    }
    let n = res.layers.len() as u32;
    let overrides: Vec<Override> = (p.bottom_layers..(p.bottom_layers + p.transition_layers).min(n)).map(|layer| Override { layer, sector_id: 0, timing: normal_move(&nm) }).collect();
    if !overrides.is_empty() && bm != nm {
        enc.set_overrides(overrides).map_err(|e| e.to_string())?;
    }
    if let Some(t) = thumb {
        for (role, w, h) in [(PreviewRole::Large, 400, 300), (PreviewRole::Small, 200, 125)] {
            if let Ok(png) = encode_png(w, h, &fit_rgb(t, w, h), craft_png::Layout::Rgb) {
                enc.add_preview(role, png);
            }
        }
    }
    progress.set(0.6, "Compressing layers");
    enc.finish().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumen::reader::LumenFile;
    use lumen::validate::{validate, Level};

    #[test]
    fn a_lumen_file_passes_the_strict_check_and_reads_back() {
        let (mut job, _) = crate::resin::export::tests::two_stage_job();
        job.process.transition_layers = 3;
        let res = crate::resin::slice(&job, None, &Progress::default()).unwrap();
        let thumb: Thumbnail = (4, 2, vec![200; 24]);
        let bytes = build(&job, &res, Some(&thumb), &Progress::default()).unwrap();
        validate(&bytes, Level::Strict).unwrap_or_else(|e| panic!("{}: {}", e.check_name(), e.detail()));
        let file = LumenFile::open(&bytes, Level::Strict).unwrap();
        let spec = res.spec.unwrap();
        assert_eq!(file.layer_count() as usize, res.layers.len());
        assert_eq!(file.head().display_width_px, spec.width);
        let mut want = vec![0u8; (spec.width * spec.height) as usize];
        for (i, img) in res.layers.iter().enumerate() {
            img.decode(&mut want);
            assert_eq!(file.layer(i as u32).unwrap().pixels, want, "layer {i}");
            // Bottom, transition and normal exposure as the slicer worked them out.
            let t = file.timing_for(i as u32, 0).unwrap();
            assert!((t.exposure_ms as f32 - res.stats[i].exposure * 1000.0).abs() <= 1.0, "layer {i}: {} against {}", t.exposure_ms, res.stats[i].exposure);
            let mv = job.process.layer_move((i as u32) < job.process.bottom_layers);
            assert_eq!(t.lift_slow_distance_um, um(mv.lift).unwrap());
            assert_eq!(t.lift_fast_distance_um, um(mv.lift2).unwrap());
            assert_eq!(t.retract_slow_distance_um, um(mv.retract2).unwrap());
            assert_eq!(t.wait_time_before_cure_ms, ms(mv.rest_before_cure).unwrap());
        }
    }

    #[test]
    fn runs_cover_the_screen_and_join_neighbours() {
        let img = crate::resin::raster::LayerImage::from_rows(10, &[0, 0, 255, 255, 255, 0, 0, 0, 0, 0]);
        let r = runs(&img, 20);
        assert_eq!(r.iter().map(|r| r.length as u64).sum::<u64>(), 20);
        assert_eq!(r.len(), 3);
        assert_eq!((r[2].value, r[2].length), (0, 15));
    }
}
