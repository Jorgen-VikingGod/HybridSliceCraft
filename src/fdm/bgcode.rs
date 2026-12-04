//! Binary G-code (`.bgcode`), as Prusa's newer printers read it: a short file header,
//! then blocks of metadata, the plate pictures and the G-code itself, each with a CRC32.
//! Written from Prusa's published description of the format (libbgcode's
//! `doc/specifications.md`). Blocks are stored without compression, which the format
//! allows and every reader takes; the G-code inside is the same text a `.gcode` file holds,
//! without the picture comments, which become blocks of their own.

const MAGIC: &[u8; 4] = b"GCDE";
const VERSION: u32 = 1;
const CRC32: u16 = 1;

const FILE_META: u16 = 0;
const GCODE: u16 = 1;
const SLICER_META: u16 = 2;
const PRINTER_META: u16 = 3;
const PRINT_META: u16 = 4;
const THUMBNAIL: u16 = 5;

/// G-code goes into blocks of about this many bytes, cut at line ends.
const GCODE_BLOCK: usize = 65_536;

fn block(out: &mut Vec<u8>, kind: u16, params: &[u8], data: &[u8]) {
    let start = out.len();
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // no compression
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(params);
    out.extend_from_slice(data);
    let crc = crc32fast::hash(&out[start..]);
    out.extend_from_slice(&crc.to_le_bytes());
}

/// Key-value metadata in the format's INI form.
fn ini(out: &mut Vec<u8>, kind: u16, pairs: &[(String, String)]) {
    let mut text = String::new();
    for (k, v) in pairs {
        text.push_str(k);
        text.push('=');
        text.push_str(v);
        text.push('\n');
    }
    block(out, kind, &0u16.to_le_bytes(), text.as_bytes());
}

/// The value of a `; key = value` or `; key: value` line of the file's header.
fn header_value<'a>(gcode: &'a str, key: &str) -> Option<&'a str> {
    gcode.lines().take_while(|l| l.starts_with(';') || l.trim().is_empty()).find_map(|l| {
        let rest = l.trim_start_matches(';').trim_start().strip_prefix(key)?;
        let rest = rest.trim_start();
        Some(rest.strip_prefix('=').or_else(|| rest.strip_prefix(':'))?.trim())
    })
}

/// What Prusa's firmware calls the printer, from its name.
fn printer_model(name: &str) -> String {
    let n = name.to_ascii_uppercase().replace("PRUSA", "");
    let n = n.trim();
    if n.starts_with("CORE ONE") {
        "COREONE".into()
    } else if n.starts_with("MINI") {
        "MINI".into()
    } else {
        n.split_whitespace().next().unwrap_or("").to_string()
    }
}

/// Pull the picture blocks out of the text: (format, width, height, image bytes), and the
/// text without them.
fn take_thumbnails(gcode: &str) -> (Vec<(u16, u16, u16, Vec<u8>)>, String) {
    let mut pictures = Vec::new();
    let mut text = String::with_capacity(gcode.len());
    let mut current: Option<(u16, u16, u16, String)> = None;
    for line in gcode.split_inclusive('\n') {
        let body = line.trim_end().trim_start_matches(';').trim();
        if let Some((fmt, w, h, mut b64)) = current.take() {
            if body.ends_with(" end") && body.starts_with("thumbnail") {
                b64.retain(|c| !c.is_whitespace());
                if let Some(bytes) = base64_decode(&b64) {
                    pictures.push((fmt, w, h, bytes));
                }
            } else {
                b64.push_str(body);
                current = Some((fmt, w, h, b64));
            }
            continue;
        }
        let begin = [("thumbnail begin ", 0u16), ("thumbnail_JPG begin ", 1), ("thumbnail_QOI begin ", 2)].into_iter().find_map(|(tag, f)| body.strip_prefix(tag).map(|rest| (f, rest)));
        if let Some((fmt, rest)) = begin {
            let size = rest.split_whitespace().next().unwrap_or("");
            if let Some((w, h)) = size.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))) {
                current = Some((fmt, w, h, String::new()));
                continue;
            }
        }
        text.push_str(line);
    }
    // A lone ";" was written around each picture; drop the empty pairs left behind.
    (pictures, text.replace(";\n;\n", ""))
}

fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    for chunk in s.trim_end_matches('=').as_bytes().chunks(4) {
        let mut n = 0u32;
        for (i, &c) in chunk.iter().enumerate() {
            n |= val(c)? << (18 - 6 * i);
        }
        let bytes = n.to_be_bytes();
        out.extend_from_slice(&bytes[1..chunk.len()]);
    }
    Some(out)
}

/// The binary file for a finished G-code text.
pub fn encode(gcode: &str) -> Vec<u8> {
    let (pictures, text) = take_thumbnails(gcode);
    let get = |k: &str| header_value(&text, k).unwrap_or("").to_string();
    let mut out = Vec::with_capacity(text.len() + 4096);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(&CRC32.to_le_bytes());

    ini(&mut out, FILE_META, &[("Producer".into(), format!("HybridSliceCraft {}", env!("CARGO_PKG_VERSION")))]);
    let printer = get("printer");
    ini(&mut out, PRINTER_META, &[
        ("printer_model".into(), printer_model(&printer)),
        ("nozzle_diameter".into(), get("nozzle_diameter")),
        ("layer_height".into(), get("layer_height")),
        ("filament used [mm]".into(), get("filament used [mm]")),
        ("filament used [g]".into(), get("filament used [g]")),
        ("estimated printing time (normal mode)".into(), get("estimated printing time")),
    ]);
    for (fmt, w, h, bytes) in &pictures {
        let mut params = Vec::with_capacity(6);
        params.extend_from_slice(&fmt.to_le_bytes());
        params.extend_from_slice(&w.to_le_bytes());
        params.extend_from_slice(&h.to_le_bytes());
        block(&mut out, THUMBNAIL, &params, bytes);
    }
    ini(&mut out, PRINT_META, &[
        ("filament used [mm]".into(), get("filament used [mm]")),
        ("filament used [g]".into(), get("filament used [g]")),
        ("estimated printing time (normal mode)".into(), get("estimated printing time")),
    ]);
    ini(&mut out, SLICER_META, &[("printer".into(), printer), ("process".into(), get("process")), ("filament".into(), get("filament"))]);

    let bytes = text.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        let mut end = (at + GCODE_BLOCK).min(bytes.len());
        if end < bytes.len() {
            end = bytes[at..end].iter().rposition(|&b| b == b'\n').map(|i| at + i + 1).unwrap_or(end);
        }
        block(&mut out, GCODE, &0u16.to_le_bytes(), &bytes[at..end]);
        at = end;
    }
    out
}

/// Read a file back: every block's (type, parameters, data), checking each CRC.
#[cfg(test)]
pub fn decode(file: &[u8]) -> Result<Vec<(u16, Vec<u8>, Vec<u8>)>, String> {
    if file.len() < 10 || &file[0..4] != MAGIC {
        return Err("not a binary G-code file".into());
    }
    let crc = u16::from_le_bytes([file[8], file[9]]) == CRC32;
    let mut at = 10;
    let mut blocks = Vec::new();
    while at < file.len() {
        let start = at;
        let kind = u16::from_le_bytes([file[at], file[at + 1]]);
        let compression = u16::from_le_bytes([file[at + 2], file[at + 3]]);
        let size = u32::from_le_bytes(file[at + 4..at + 8].try_into().unwrap()) as usize;
        if compression != 0 {
            return Err("compressed block".into());
        }
        at += 8;
        let params = if kind == THUMBNAIL { 6 } else { 2 };
        let p = file[at..at + params].to_vec();
        at += params;
        let data = file[at..at + size].to_vec();
        at += size;
        if crc {
            let want = u32::from_le_bytes(file[at..at + 4].try_into().unwrap());
            if crc32fast::hash(&file[start..at]) != want {
                return Err(format!("block at {start}: CRC differs"));
            }
            at += 4;
        }
        blocks.push((kind, p, data));
    }
    Ok(blocks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trips() {
        for n in 0..10usize {
            let bytes: Vec<u8> = (0..n as u8).map(|i| i.wrapping_mul(37)).collect();
            assert_eq!(base64_decode(&crate::fdm::gcode::base64(&bytes)).unwrap(), bytes);
        }
    }

    #[test]
    fn printer_models_read_as_prusa_names_them() {
        assert_eq!(printer_model("Prusa MK4S"), "MK4S");
        assert_eq!(printer_model("Prusa Core One"), "COREONE");
        assert_eq!(printer_model("Prusa MINI+"), "MINI");
    }
}
