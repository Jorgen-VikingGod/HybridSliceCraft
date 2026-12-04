//! Pictures of the plate written into the G-code, so a printer's screen can show what a file
//! will print. The printer setting lists the sizes and formats it wants, for example
//! `48x48/PNG, 300x300/PNG`: PNG, JPG and QOI go in as base64 blocks that Klipper, Prusa
//! and others read; BTT TFT is the touch screens' own format, rows of RGB565 in hex at the
//! very start of the file.

use std::fmt::Write as _;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThumbFormat {
    Png,
    Jpg,
    Qoi,
    /// BigTreeTech's touch screens: 16-bit colours as hex text.
    BttTft,
}

/// One picture a printer asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThumbSpec {
    pub width: u32,
    pub height: u32,
    pub format: ThumbFormat,
}

/// A picture of the plate at one of those sizes, as 8-bit RGB, ready to be encoded.
#[derive(Clone, Debug)]
pub struct Thumbnail {
    pub width: u32,
    pub height: u32,
    pub format: ThumbFormat,
    pub rgb: Vec<u8>,
}

/// The pictures a printer setting asks for. Sizes from 16 to 1024 pixels; a size without a
/// format is a PNG; anything unreadable is passed over. At most eight.
pub fn parse_specs(text: &str) -> Vec<ThumbSpec> {
    text.split([',', ';'])
        .filter_map(|item| {
            let item = item.trim();
            let (size, fmt) = item.split_once('/').unwrap_or((item, "PNG"));
            let (w, h) = size.trim().split_once(['x', 'X'])?;
            let (width, height): (u32, u32) = (w.trim().parse().ok()?, h.trim().parse().ok()?);
            if !(16..=1024).contains(&width) || !(16..=1024).contains(&height) {
                return None;
            }
            let format = match fmt.trim().to_ascii_uppercase().as_str() {
                "PNG" | "" => ThumbFormat::Png,
                "JPG" | "JPEG" => ThumbFormat::Jpg,
                "QOI" => ThumbFormat::Qoi,
                "BTT" | "BTT_TFT" | "BTTTFT" | "BTT TFT" => ThumbFormat::BttTft,
                _ => return None,
            };
            Some(ThumbSpec { width, height, format })
        })
        .take(8)
        .collect()
}

/// The text a picture adds to the file: a base64 block, or BTT's rows of hex.
pub fn gcode_block(t: &Thumbnail) -> Option<String> {
    let (tag, bytes) = match t.format {
        ThumbFormat::Png => ("thumbnail", crate::resin::export::encode_png(t.width, t.height, &t.rgb, craft_png::Layout::Rgb).ok()?),
        ThumbFormat::Jpg => ("thumbnail_JPG", craft_jpeg::encode_baseline(&t.rgb, t.width as usize, t.height as usize, 3, 90, craft_jpeg::ChromaSubsampling::S420, &[]).ok()?),
        ThumbFormat::Qoi => ("thumbnail_QOI", encode_qoi(t.width, t.height, &t.rgb)),
        ThumbFormat::BttTft => return Some(btt_tft(t)),
    };
    let b64 = super::gcode::base64(&bytes);
    let mut out = String::with_capacity(b64.len() + b64.len() / 76 * 3 + 64);
    let _ = writeln!(out, ";\n; {tag} begin {}x{} {}", t.width, t.height, b64.len());
    for line in b64.as_bytes().chunks(76) {
        out.push_str("; ");
        out.push_str(std::str::from_utf8(line).unwrap_or(""));
        out.push('\n');
    }
    let _ = writeln!(out, "; {tag} end\n;");
    Some(out)
}

/// BTT TFT screens read the picture from the top of the file: its width and height as four hex
/// digits each, then one line per row of 16-bit colours (5 bits red, 6 green, 5 blue) in hex.
fn btt_tft(t: &Thumbnail) -> String {
    let (w, h) = (t.width as usize, t.height as usize);
    let mut out = String::with_capacity(w * h * 4 + h * 3 + 64);
    let _ = write!(out, ";{:04x}{:04x}\r\n", w, h);
    for row in t.rgb.chunks(w * 3).take(h) {
        out.push(';');
        for p in row.chunks(3) {
            let c = (u16::from(p[0] >> 3) << 11) | (u16::from(p[1] >> 2) << 5) | u16::from(p[2] >> 3);
            let _ = write!(out, "{c:04x}");
        }
        out.push_str("\r\n");
    }
    out.push_str("; bigtree thumbnail end\r\n\r\n");
    out
}

/// "Quite OK Image" encoding of 8-bit RGB, from the format's published specification.
pub fn encode_qoi(width: u32, height: u32, rgb: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgb.len() / 2 + 32);
    out.extend_from_slice(b"qoif");
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&[3, 0]);
    let mut seen = [[0u8; 4]; 64];
    let mut prev = [0u8, 0, 0, 255];
    let mut run = 0u8;
    let pixels = (width as usize * height as usize).min(rgb.len() / 3);
    for i in 0..pixels {
        let px = [rgb[i * 3], rgb[i * 3 + 1], rgb[i * 3 + 2], 255];
        if px == prev {
            run += 1;
            if run == 62 || i == pixels - 1 {
                out.push(0xC0 | (run - 1));
                run = 0;
            }
            continue;
        }
        if run > 0 {
            out.push(0xC0 | (run - 1));
            run = 0;
        }
        let slot = (px[0] as usize * 3 + px[1] as usize * 5 + px[2] as usize * 7 + px[3] as usize * 11) % 64;
        if seen[slot] == px {
            out.push(slot as u8);
        } else {
            seen[slot] = px;
            let dr = px[0].wrapping_sub(prev[0]) as i8;
            let dg = px[1].wrapping_sub(prev[1]) as i8;
            let db = px[2].wrapping_sub(prev[2]) as i8;
            let (dr_dg, db_dg) = (dr.wrapping_sub(dg), db.wrapping_sub(dg));
            if (-2..=1).contains(&dr) && (-2..=1).contains(&dg) && (-2..=1).contains(&db) {
                out.push(0x40 | (((dr + 2) as u8) << 4) | (((dg + 2) as u8) << 2) | (db + 2) as u8);
            } else if (-32..=31).contains(&dg) && (-8..=7).contains(&dr_dg) && (-8..=7).contains(&db_dg) {
                out.push(0x80 | (dg + 32) as u8);
                out.push((((dr_dg + 8) as u8) << 4) | (db_dg + 8) as u8);
            } else {
                out.extend_from_slice(&[0xFE, px[0], px[1], px[2]]);
            }
        }
        prev = px;
    }
    out.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 1]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture with flat areas, gradients and noise, so every QOI operation is used.
    fn picture(w: u32, h: u32) -> Vec<u8> {
        let mut seed = 7u32;
        let mut out = Vec::new();
        for y in 0..h {
            for x in 0..w {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                let px = if x < w / 3 { [200, 80, 40] } else if x < 2 * w / 3 { [(x * 3) as u8, (y * 2) as u8, 128] } else { [(seed >> 16) as u8, (seed >> 8) as u8, seed as u8] };
                out.extend_from_slice(&px);
            }
        }
        out
    }

    /// QOI decoding written from the specification, to check the encoder against.
    fn decode_qoi(b: &[u8]) -> (u32, u32, Vec<u8>) {
        assert_eq!(&b[..4], b"qoif");
        let w = u32::from_be_bytes(b[4..8].try_into().unwrap());
        let h = u32::from_be_bytes(b[8..12].try_into().unwrap());
        let (mut i, mut px, mut seen) = (14usize, [0u8, 0, 0, 255], [[0u8; 4]; 64]);
        let mut out = Vec::new();
        while out.len() < (w * h * 3) as usize {
            let op = b[i];
            i += 1;
            let mut repeat = 1;
            match op {
                0xFE => {
                    px[..3].copy_from_slice(&b[i..i + 3]);
                    i += 3;
                }
                0xFF => {
                    px.copy_from_slice(&b[i..i + 4]);
                    i += 4;
                }
                _ => match op >> 6 {
                    0 => px = seen[op as usize],
                    1 => {
                        px[0] = px[0].wrapping_add(((op >> 4) & 3).wrapping_sub(2));
                        px[1] = px[1].wrapping_add(((op >> 2) & 3).wrapping_sub(2));
                        px[2] = px[2].wrapping_add((op & 3).wrapping_sub(2));
                    }
                    2 => {
                        let dg = (op & 63).wrapping_sub(32);
                        let n = b[i];
                        i += 1;
                        px[0] = px[0].wrapping_add(dg.wrapping_add((n >> 4).wrapping_sub(8)));
                        px[1] = px[1].wrapping_add(dg);
                        px[2] = px[2].wrapping_add(dg.wrapping_add((n & 15).wrapping_sub(8)));
                    }
                    _ => repeat = (op & 63) as usize + 1,
                },
            }
            seen[(px[0] as usize * 3 + px[1] as usize * 5 + px[2] as usize * 7 + px[3] as usize * 11) % 64] = px;
            for _ in 0..repeat {
                out.extend_from_slice(&px[..3]);
            }
        }
        assert_eq!(&b[i..], &[0, 0, 0, 0, 0, 0, 0, 1]);
        (w, h, out)
    }

    fn unbase64(text: &str) -> Vec<u8> {
        const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = Vec::new();
        for c in text.as_bytes().chunks(4) {
            let v: Vec<u32> = c.iter().filter(|&&b| b != b'=').map(|b| T.iter().position(|t| t == b).unwrap() as u32).collect();
            let n = v.iter().enumerate().fold(0u32, |n, (i, x)| n | x << (18 - 6 * i));
            out.extend(n.to_be_bytes()[1..].iter().take(v.len() - 1));
        }
        out
    }

    fn block_bytes(text: &str, tag: &str) -> (u32, u32, Vec<u8>) {
        let start = text.find(&format!("; {tag} begin ")).expect("block");
        let head = text[start..].lines().next().unwrap();
        let mut it = head.split_whitespace().skip(3);
        let (w, h) = it.next().unwrap().split_once('x').unwrap();
        let len: usize = it.next().unwrap().parse().unwrap();
        let body: String = text[start..].lines().skip(1).take_while(|l| !l.contains(" end")).map(|l| l.trim_start_matches("; ")).collect();
        assert_eq!(body.len(), len);
        (w.parse().unwrap(), h.parse().unwrap(), unbase64(&body))
    }

    #[test]
    fn the_setting_lists_sizes_and_formats() {
        let s = parse_specs("48x48/PNG, 300x300/jpg; 96x64/QOI,160x120/BTT_TFT, 32x32, 5x5/PNG, 64x64/GIF");
        assert_eq!(
            s,
            vec![
                ThumbSpec { width: 48, height: 48, format: ThumbFormat::Png },
                ThumbSpec { width: 300, height: 300, format: ThumbFormat::Jpg },
                ThumbSpec { width: 96, height: 64, format: ThumbFormat::Qoi },
                ThumbSpec { width: 160, height: 120, format: ThumbFormat::BttTft },
                ThumbSpec { width: 32, height: 32, format: ThumbFormat::Png },
            ]
        );
        assert!(parse_specs("").is_empty());
    }

    #[test]
    fn each_format_reads_back_as_the_picture() {
        let (w, h) = (40u32, 30u32);
        let rgb = picture(w, h);
        let thumb = |format| Thumbnail { width: w, height: h, format, rgb: rgb.clone() };

        let (bw, bh, png) = block_bytes(&gcode_block(&thumb(ThumbFormat::Png)).unwrap(), "thumbnail");
        assert_eq!((bw, bh), (w, h));
        let mut reader = png::Decoder::new(std::io::Cursor::new(png)).read_info().unwrap();
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        reader.next_frame(&mut buf).unwrap();
        assert_eq!(&buf[..rgb.len()], &rgb[..]);

        let (_, _, qoi) = block_bytes(&gcode_block(&thumb(ThumbFormat::Qoi)).unwrap(), "thumbnail_QOI");
        assert_eq!(decode_qoi(&qoi), (w, h, rgb.clone()));

        let (_, _, jpg) = block_bytes(&gcode_block(&thumb(ThumbFormat::Jpg)).unwrap(), "thumbnail_JPG");
        let d = craft_jpeg::decode(&jpg, &craft_jpeg::Limits::default(), None).unwrap();
        assert_eq!((d.width as u32, d.height as u32), (w, h));
        // The flat left third survives JPEG's losses within a few levels.
        let craft_jpeg::Samples::U8(data) = &d.samples else { panic!("8-bit") };
        let px = |x: usize, y: usize| &data[(y * w as usize + x) * 3..][..3];
        for (x, y) in [(2usize, 2usize), (5, 20), (10, 10)] {
            let got = px(x, y);
            assert!(got.iter().zip([200u8, 80, 40]).all(|(a, b)| (*a as i32 - b as i32).abs() <= 6), "{got:?}");
        }

        let btt = gcode_block(&thumb(ThumbFormat::BttTft)).unwrap();
        let mut lines = btt.lines();
        assert_eq!(lines.next(), Some(";0028001e"));
        let rows: Vec<&str> = lines.take(h as usize).collect();
        assert!(rows.iter().all(|r| r.len() == 1 + 4 * w as usize));
        // The first pixel, 200/80/40 in RGB565.
        let c = u16::from_str_radix(&rows[0][1..5], 16).unwrap();
        assert_eq!((c >> 11, (c >> 5) & 63, c & 31), (200 >> 3, 80 >> 2, 40 >> 3));
        assert!(btt.contains("; bigtree thumbnail end"));
    }
}
