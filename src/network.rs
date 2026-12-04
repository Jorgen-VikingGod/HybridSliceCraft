//! Sending a print to a printer on the network, and finding printers there.
//!
//! Uploads go over `http://` or `https://` (ureq with rustls). Each printer type has its
//! own request: OctoPrint and Moonraker (Klipper, and Creality's Klipper printers) take a
//! form upload, PrusaLink and Duet a plain one, Flashforge a form with the printer's serial
//! number and check code, and Elegoo's resin printers (SDCP) a form in pieces of 1 MB.
//!
//! Finding printers asks the local network twice at once: an mDNS question for the services
//! OctoPrint, Moonraker and printer web pages announce, and the broadcast Elegoo's resin
//! printers answer.

use crate::profiles::HostKind;
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::time::{Duration, Instant};

/// A printer address split into what the request needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Address {
    pub tls: bool,
    pub host: String,
    pub port: u16,
    /// Path the printer's web interface lives under, without a trailing slash ("" or "/octo").
    pub base: String,
}

impl Address {
    fn url(&self, path: &str) -> String {
        let scheme = if self.tls { "https" } else { "http" };
        let host = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        format!("{scheme}://{host}:{}{}{path}", self.port, self.base)
    }
}

/// The port each printer type listens on when the address names none.
fn default_port(kind: HostKind, tls: bool) -> u16 {
    match kind {
        HostKind::Creality => 7125,
        HostKind::Flashforge => 8898,
        HostKind::ElegooResin => 3030,
        _ if tls => 443,
        _ => 80,
    }
}

/// Read what the person typed: `192.168.1.50`, `printer.local:7125`, `https://octopi/octo`.
pub fn parse_address(text: &str, kind: HostKind) -> Result<Address, String> {
    let t = text.trim();
    if t.is_empty() {
        return Err("Enter the printer's network address first.".into());
    }
    let (tls, rest) = match t.split_once("://") {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("http") => (false, rest),
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("https") => (true, rest),
        Some(_) => return Err("The address must start with http:// or https://.".into()),
        None => (false, t),
    };
    let (authority, path) = match rest.find(['/', '?']) {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    // An IPv6 address sits in brackets: [fe80::1]:8080.
    let (host, port) = if let Some(inner) = authority.strip_prefix('[') {
        let (h, after) = inner.split_once(']').ok_or("That address can't be read: a bracket is missing.")?;
        (h, after.strip_prefix(':'))
    } else {
        match authority.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        }
    };
    if host.is_empty() {
        return Err("Enter the printer's network address first.".into());
    }
    let port = match port {
        Some(p) => p.parse::<u16>().map_err(|_| format!("\"{p}\" isn't a port number."))?,
        None => default_port(kind, tls),
    };
    let base = path.split('?').next().unwrap_or("").trim_end_matches('/').to_string();
    Ok(Address { tls, host: host.to_string(), port, base })
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(8)))
        .timeout_global(Some(Duration::from_secs(300)))
        .http_status_as_error(false)
        .user_agent(concat!("HybridSliceCraft/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

/// A multipart form: plain fields, then one file. Returns the body and its content type.
fn form(fields: &[(&str, String)], file_field: &str, filename: &str, content: &[u8]) -> (Vec<u8>, String) {
    let boundary = "----HybridSliceCraftUploadBoundary7a3f";
    let mut body = Vec::with_capacity(content.len() + 512);
    for (name, value) in fields {
        body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").as_bytes());
    }
    body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{file_field}\"; filename=\"{filename}\"\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes());
    body.extend_from_slice(content);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (body, format!("multipart/form-data; boundary={boundary}"))
}

fn url_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// What went wrong reaching the printer, in words for the person.
fn reach_error(e: ureq::Error, addr: &Address) -> String {
    let text = e.to_string();
    if addr.tls && (text.contains("certificate") || text.contains("Certificate") || text.contains("UnknownIssuer")) {
        return format!("The printer's https certificate isn't trusted ({text}). Use its http:// address, or give it a certificate this computer trusts.");
    }
    format!("Couldn't reach the printer at {}: {text}", addr.host)
}

/// Send one request and return the status code and the start of the answer.
fn post(agent: &ureq::Agent, method: &str, url: &str, headers: &[(&str, String)], body: &[u8], addr: &Address) -> Result<(u16, String), String> {
    let mut req = ureq::http::Request::builder().method(method).uri(url);
    for (k, v) in headers {
        req = req.header(*k, v.as_str());
    }
    let req = req.body(body.to_vec()).map_err(|e| e.to_string())?;
    let mut resp = agent.run(req).map_err(|e| reach_error(e, addr))?;
    let code = resp.status().as_u16();
    let text = resp.body_mut().with_config().limit(64 * 1024).read_to_string().unwrap_or_default();
    Ok((code, text))
}

/// Upload a print to a printer on the network.
pub fn send(kind: HostKind, host: &str, key: &str, filename: &str, content: &[u8]) -> Result<String, String> {
    let addr = parse_address(host, kind)?;
    let name: String = filename.chars().map(|c| if c == '"' || c == '\r' || c == '\n' || c == '/' || c == '\\' { '_' } else { c }).collect();
    let agent = agent();
    let with_key = |mut h: Vec<(&'static str, String)>| {
        if !key.is_empty() {
            h.push(("X-Api-Key", key.to_string()));
        }
        h
    };
    let (code, body) = match kind {
        HostKind::OctoPrint | HostKind::Creality => {
            let (body, ty) = form(&[], "file", &name, content);
            post(&agent, "POST", &addr.url("/api/files/local"), &with_key(vec![("Content-Type", ty)]), &body, &addr)?
        }
        HostKind::PrusaLink => {
            let headers = with_key(vec![("Content-Type", "application/octet-stream".into()), ("Overwrite", "?1".into()), ("Print-After-Upload", "?0".into())]);
            post(&agent, "PUT", &addr.url(&format!("/api/v1/files/usb/{}", url_encode(&name))), &headers, content, &addr)?
        }
        HostKind::Duet => {
            let url = addr.url(&format!("/rr_upload?name={}", url_encode(&format!("0:/gcodes/{name}"))));
            post(&agent, "POST", &url, &[("Content-Type", "application/octet-stream".into())], content, &addr)?
        }
        HostKind::Flashforge => {
            let (serial, check) = key.split_once(':').ok_or("For a Flashforge printer, enter the serial number and the check code as SERIAL:CODE in the key field.")?;
            let (body, ty) = form(&[], "gcodeFile", &name, content);
            let headers = vec![
                ("Content-Type", ty),
                ("serialNumber", serial.trim().to_string()),
                ("checkCode", check.trim().to_string()),
                ("fileSize", content.len().to_string()),
                ("printNow", "false".into()),
                ("levelingBeforePrint", "false".into()),
            ];
            let (code, text) = post(&agent, "POST", &addr.url("/uploadGcode"), &headers, &body, &addr)?;
            // The printer answers 200 with its own code: 0 is done.
            let ok = serde_json::from_str::<serde_json::Value>(&text).ok().and_then(|v| v["code"].as_i64()).map(|c| c == 0).unwrap_or(true);
            if code == 200 && !ok {
                return Err("The printer refused the file. Check the serial number and check code.".into());
            }
            (code, text)
        }
        HostKind::ElegooResin => return send_sdcp(&agent, &addr, &name, content),
    };
    match code {
        200..=299 => {
            // Duet answers 200 even when it could not store the file.
            if kind == HostKind::Duet && !body.contains("\"err\":0") {
                return Err("The printer could not store the file. Is there an SD card in it?".into());
            }
            Ok(format!("Sent {name} to the printer."))
        }
        401 | 403 => Err("The printer refused the upload. Check the API key.".into()),
        404 => Err("The printer doesn't accept uploads at this address. Is the printer type right?".into()),
        other => Err(format!("The printer answered with error {other}.")),
    }
}

/// Elegoo's resin printers take a file in pieces, each with the whole file's MD5.
fn send_sdcp(agent: &ureq::Agent, addr: &Address, name: &str, content: &[u8]) -> Result<String, String> {
    use md5::Digest;
    const PIECE: usize = 1 << 20;
    let sum: String = md5::Md5::digest(content).iter().map(|b| format!("{b:02x}")).collect();
    let uuid = {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let h: String = md5::Md5::digest(format!("{t}{name}{}", content.len())).iter().map(|b| format!("{b:02x}")).collect();
        format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
    };
    let mut offset = 0;
    loop {
        let end = (offset + PIECE).min(content.len());
        let fields = [("Check", "1".to_string()), ("S-File-MD5", sum.clone()), ("Offset", offset.to_string()), ("Uuid", uuid.clone()), ("TotalSize", content.len().to_string())];
        let (body, ty) = form(&fields, "File", name, &content[offset..end]);
        let (code, text) = post(agent, "POST", &addr.url("/uploadFile/upload"), &[("Content-Type", ty)], &body, addr)?;
        let ok = serde_json::from_str::<serde_json::Value>(&text).ok().map(|v| v["success"].as_bool() == Some(true) || v["code"].as_str() == Some("000000")).unwrap_or(false);
        if !(200..300).contains(&code) || !ok {
            return Err(format!("The printer stopped the upload at {} of {} bytes ({code}).", offset, content.len()));
        }
        offset = end;
        if offset >= content.len() {
            return Ok(format!("Sent {name} to the printer."));
        }
    }
}

// ------------------------------------------------------------------ finding printers

/// A printer that answered on the local network.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub name: String,
    pub address: String,
    pub kind: HostKind,
}

const MDNS: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(224, 0, 0, 251), 5353);
const SERVICES: [(&str, HostKind); 4] = [
    ("_octoprint._tcp.local", HostKind::OctoPrint),
    ("_moonraker._tcp.local", HostKind::OctoPrint),
    ("_prusa-link._tcp.local", HostKind::PrusaLink),
    ("_http._tcp.local", HostKind::OctoPrint),
];

/// One mDNS question per service, asking for answers sent straight back.
fn mdns_query() -> Vec<u8> {
    let mut q = vec![0, 0, 0, 0, 0, SERVICES.len() as u8, 0, 0, 0, 0, 0, 0];
    for (name, _) in SERVICES {
        for label in name.split('.') {
            q.push(label.len() as u8);
            q.extend_from_slice(label.as_bytes());
        }
        q.push(0);
        q.extend_from_slice(&[0, 12, 0x80, 1]); // PTR, class IN, unicast answer wanted
    }
    q
}

/// A name in a DNS message, following compression pointers. Returns the name and where
/// the name ends in the message.
fn dns_name(msg: &[u8], mut at: usize) -> Option<(String, usize)> {
    let mut parts = Vec::new();
    let mut end = None;
    for _ in 0..64 {
        let len = *msg.get(at)? as usize;
        if len == 0 {
            return Some((parts.join("."), end.unwrap_or(at + 1)));
        }
        if len & 0xC0 == 0xC0 {
            let ptr = ((len & 0x3F) << 8) | *msg.get(at + 1)? as usize;
            end.get_or_insert(at + 2);
            at = ptr;
            continue;
        }
        parts.push(String::from_utf8_lossy(msg.get(at + 1..at + 1 + len)?).into_owned());
        at += 1 + len;
    }
    None
}

/// What one mDNS answer tells: instances of services, their ports and host names, and
/// the hosts' addresses.
#[derive(Default, Debug)]
struct Heard {
    /// (service, instance)
    ptr: Vec<(String, String)>,
    /// instance -> (host name, port)
    srv: Vec<(String, String, u16)>,
    /// host name -> address
    a: Vec<(String, Ipv4Addr)>,
}

fn parse_mdns(msg: &[u8], heard: &mut Heard) -> Option<()> {
    let count = |i: usize| -> Option<usize> { Some(u16::from_be_bytes([*msg.get(i)?, *msg.get(i + 1)?]) as usize) };
    let (qd, records) = (count(4)?, count(6)? + count(8)? + count(10)?);
    let mut at = 12;
    for _ in 0..qd {
        at = dns_name(msg, at)?.1 + 4;
    }
    for _ in 0..records {
        let (name, next) = dns_name(msg, at)?;
        let kind = count(next)?;
        let len = count(next + 8)?;
        let data = next + 10;
        msg.get(data..data + len)?;
        match kind {
            12 => heard.ptr.push((name.to_ascii_lowercase(), dns_name(msg, data)?.0)),
            33 => heard.srv.push((name, dns_name(msg, data + 6)?.0, count(data + 4)? as u16)),
            1 if len == 4 => heard.a.push((name, Ipv4Addr::new(msg[data], msg[data + 1], msg[data + 2], msg[data + 3]))),
            _ => {}
        }
        at = data + len;
    }
    Some(())
}

/// Turn what was heard into printers, one per address.
fn printers_from(heard: &Heard, from: &[(Ipv4Addr, Vec<u8>)]) -> Vec<Found> {
    let mut out: Vec<Found> = Vec::new();
    for (service, instance) in &heard.ptr {
        let Some((_, kind)) = SERVICES.iter().find(|(s, _)| s.eq_ignore_ascii_case(service)) else { continue };
        let Some((_, target, port)) = heard.srv.iter().find(|(n, _, _)| n.eq_ignore_ascii_case(instance)) else { continue };
        let Some((_, ip)) = heard.a.iter().find(|(n, _)| n.eq_ignore_ascii_case(target)) else { continue };
        let name = instance.split("._").next().unwrap_or(instance).to_string();
        let address = if *port == 80 { format!("http://{ip}") } else { format!("http://{ip}:{port}") };
        // A printer's own service names it better than a plain web page does.
        match out.iter_mut().find(|f| f.address.split(':').nth(1) == address.split(':').nth(1)) {
            Some(_) if service.starts_with("_http") => {}
            Some(f) => *f = Found { name, address, kind: *kind },
            None => out.push(Found { name, address, kind: *kind }),
        }
    }
    for (ip, answer) in from {
        if let Some(f) = parse_sdcp(*ip, answer) {
            out.retain(|o| !o.address.contains(&ip.to_string()));
            out.push(f);
        }
    }
    out
}

/// Elegoo's resin printers answer the broadcast "M99999" with a short JSON note.
fn parse_sdcp(ip: Ipv4Addr, answer: &[u8]) -> Option<Found> {
    let v: serde_json::Value = serde_json::from_slice(answer).ok()?;
    let d = &v["Data"];
    let name = d["Name"].as_str().or(d["MachineName"].as_str()).unwrap_or("Elegoo resin printer").to_string();
    let ip = d["MainboardIP"].as_str().map(str::to_string).unwrap_or_else(|| ip.to_string());
    Some(Found { name, address: format!("http://{ip}:3030"), kind: HostKind::ElegooResin })
}

/// Ask the local network for printers and listen for `wait`.
pub fn find(wait: Duration) -> Result<Vec<Found>, String> {
    let mdns = UdpSocket::bind("0.0.0.0:0").map_err(|e| format!("Couldn't listen on the network: {e}"))?;
    let sdcp = UdpSocket::bind("0.0.0.0:0").map_err(|e| format!("Couldn't listen on the network: {e}"))?;
    sdcp.set_broadcast(true).ok();
    mdns.set_read_timeout(Some(Duration::from_millis(100))).ok();
    sdcp.set_read_timeout(Some(Duration::from_millis(100))).ok();
    mdns.send_to(&mdns_query(), MDNS).map_err(|e| format!("Couldn't ask the network: {e}"))?;
    let _ = sdcp.send_to(b"M99999", "255.255.255.255:3000");
    let mut heard = Heard::default();
    let mut sdcp_answers = Vec::new();
    let start = Instant::now();
    let mut buf = vec![0u8; 9000];
    while start.elapsed() < wait {
        if let Ok((n, _)) = mdns.recv_from(&mut buf) {
            parse_mdns(&buf[..n], &mut heard);
        }
        if let Ok((n, from)) = sdcp.recv_from(&mut buf) {
            if let std::net::SocketAddr::V4(a) = from {
                sdcp_answers.push((*a.ip(), buf[..n].to_vec()));
            }
        }
    }
    Ok(printers_from(&heard, &sdcp_answers))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    #[test]
    fn addresses_read_with_and_without_scheme_and_port() {
        let a = parse_address("192.168.1.50", HostKind::OctoPrint).unwrap();
        assert_eq!(a, Address { tls: false, host: "192.168.1.50".into(), port: 80, base: String::new() });
        let a = parse_address("https://octopi.local/octo/", HostKind::OctoPrint).unwrap();
        assert_eq!((a.tls, a.port, a.base.as_str()), (true, 443, "/octo"));
        assert_eq!(a.url("/api/files/local"), "https://octopi.local:443/octo/api/files/local");
        assert_eq!(parse_address("k1.local", HostKind::Creality).unwrap().port, 7125);
        assert_eq!(parse_address("k1.local:80", HostKind::Creality).unwrap().port, 80);
        assert_eq!(parse_address("10.0.0.9", HostKind::Flashforge).unwrap().port, 8898);
        assert_eq!(parse_address("10.0.0.9", HostKind::ElegooResin).unwrap().port, 3030);
        assert!(parse_address("", HostKind::Duet).is_err());
        assert!(parse_address("ftp://x", HostKind::Duet).is_err());
    }

    /// A one-shot local server: takes `n` requests, answers each with `reply`, and hands
    /// back what it received (request line, headers, body).
    fn server(n: usize, reply: &'static str) -> (String, std::thread::JoinHandle<Vec<(String, Vec<(String, String)>, Vec<u8>)>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut got = Vec::new();
            for _ in 0..n {
                let (stream, _) = listener.accept().unwrap();
                let mut r = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                let mut headers = Vec::new();
                loop {
                    let mut h = String::new();
                    r.read_line(&mut h).unwrap();
                    let h = h.trim_end().to_string();
                    if h.is_empty() {
                        break;
                    }
                    let (k, v) = h.split_once(':').unwrap();
                    headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
                }
                let len: usize = headers.iter().find(|(k, _)| k == "content-length").map(|(_, v)| v.parse().unwrap()).unwrap_or(0);
                let mut body = vec![0u8; len];
                r.read_exact(&mut body).unwrap();
                let mut s = stream;
                write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len()).unwrap();
                got.push((line.trim_end().to_string(), headers, body));
            }
            got
        });
        (addr, handle)
    }

    fn header<'a>(h: &'a [(String, String)], k: &str) -> &'a str {
        h.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str()).unwrap_or("")
    }

    #[test]
    fn each_printer_type_gets_its_own_upload() {
        let content = b"G28\nG1 X10 Y10\n".to_vec();
        let (addr, h) = server(1, "{}");
        send(HostKind::OctoPrint, &addr, "KEY1", "part.gcode", &content).unwrap();
        let got = h.join().unwrap();
        assert_eq!(got[0].0, "POST /api/files/local HTTP/1.1");
        assert_eq!(header(&got[0].1, "x-api-key"), "KEY1");
        let body = String::from_utf8_lossy(&got[0].2);
        assert!(body.contains("name=\"file\"; filename=\"part.gcode\"") && body.contains("G1 X10 Y10"));

        let (addr, h) = server(1, "");
        send(HostKind::PrusaLink, &addr, "k", "my part.bgcode", &content).unwrap();
        let got = h.join().unwrap();
        assert_eq!(got[0].0, "PUT /api/v1/files/usb/my%20part.bgcode HTTP/1.1");
        assert_eq!(got[0].2, content);

        let (addr, h) = server(1, "{\"err\":0}");
        send(HostKind::Duet, &addr, "", "a.gcode", &content).unwrap();
        assert_eq!(h.join().unwrap()[0].0, "POST /rr_upload?name=0%3A%2Fgcodes%2Fa.gcode HTTP/1.1");

        let (addr, h) = server(1, "{\"code\":0,\"message\":\"Success\"}");
        send(HostKind::Flashforge, &addr, "SNMOMC9900728:abc123", "a.gcode", &content).unwrap();
        let got = h.join().unwrap();
        assert_eq!(got[0].0, "POST /uploadGcode HTTP/1.1");
        assert_eq!((header(&got[0].1, "serialnumber"), header(&got[0].1, "checkcode")), ("SNMOMC9900728", "abc123"));
        assert_eq!(header(&got[0].1, "filesize"), content.len().to_string());
        assert!(String::from_utf8_lossy(&got[0].2).contains("name=\"gcodeFile\""));
        assert!(send(HostKind::Flashforge, &addr, "no-colon", "a.gcode", &content).is_err());
    }

    #[test]
    fn elegoo_resin_uploads_come_in_pieces_with_the_files_md5() {
        use md5::Digest;
        let content: Vec<u8> = (0..(2 * 1024 * 1024 + 100)).map(|i| (i % 251) as u8).collect();
        let (addr, h) = server(3, "{\"code\":\"000000\",\"messages\":null,\"data\":null,\"success\":true}");
        send(HostKind::ElegooResin, &addr, "", "print.goo", &content).unwrap();
        let got = h.join().unwrap();
        let sum: String = md5::Md5::digest(&content).iter().map(|b| format!("{b:02x}")).collect();
        let mut joined = Vec::new();
        for (i, (line, _, body)) in got.iter().enumerate() {
            assert_eq!(line, "POST /uploadFile/upload HTTP/1.1");
            let text = String::from_utf8_lossy(body);
            assert!(text.contains(&sum) && text.contains(&format!("\r\n\r\n{}\r\n", i << 20)), "piece {i}");
            // The file part sits between its headers and the closing boundary.
            let start = body.windows(4).position(|w| w == b"\r\n\r\n").map(|_| ()).and(text.find("application/octet-stream\r\n\r\n")).unwrap() + "application/octet-stream\r\n\r\n".len();
            let end = body.len() - "\r\n------HybridSliceCraftUploadBoundary7a3f--\r\n".len();
            joined.extend_from_slice(&body[start..end]);
        }
        assert_eq!(joined, content);
    }

    #[test]
    fn mdns_answers_become_printers() {
        // An answer as OctoPrint's announcement would look: PTR, SRV and A records,
        // with the names written out (no compression) to keep the test readable.
        fn name(out: &mut Vec<u8>, n: &str) {
            for l in n.split('.') {
                out.push(l.len() as u8);
                out.extend_from_slice(l.as_bytes());
            }
            out.push(0);
        }
        fn rr(out: &mut Vec<u8>, n: &str, kind: u16, data: &[u8]) {
            name(out, n);
            out.extend_from_slice(&kind.to_be_bytes());
            out.extend_from_slice(&[0, 1, 0, 0, 0, 120]);
            out.extend_from_slice(&(data.len() as u16).to_be_bytes());
            out.extend_from_slice(data);
        }
        let mut msg = vec![0, 0, 0x84, 0, 0, 0, 0, 3, 0, 0, 0, 0];
        let mut ptr = Vec::new();
        name(&mut ptr, "Workshop OctoPi._octoprint._tcp.local");
        rr(&mut msg, "_octoprint._tcp.local", 12, &ptr);
        let mut srv = vec![0, 0, 0, 0, 0x13, 0x88];
        name(&mut srv, "octopi.local");
        rr(&mut msg, "Workshop OctoPi._octoprint._tcp.local", 33, &srv);
        rr(&mut msg, "octopi.local", 1, &[192, 168, 1, 77]);
        let mut heard = Heard::default();
        parse_mdns(&msg, &mut heard).unwrap();
        let sdcp = br#"{"Id":"x","Data":{"Name":"Saturn 3 Ultra","MachineName":"ELEGOO Saturn 3 Ultra","MainboardIP":"192.168.1.80"}}"#;
        let found = printers_from(&heard, &[(Ipv4Addr::new(192, 168, 1, 80), sdcp.to_vec())]);
        assert_eq!(found, vec![
            Found { name: "Workshop OctoPi".into(), address: "http://192.168.1.77:5000".into(), kind: HostKind::OctoPrint },
            Found { name: "Saturn 3 Ultra".into(), address: "http://192.168.1.80:3030".into(), kind: HostKind::ElegooResin },
        ]);
        // The question itself names every service.
        let q = mdns_query();
        assert_eq!(q[5] as usize, SERVICES.len());
        assert!(q.windows(11).any(|w| w == b"\x0a_octoprint"));
    }

    #[test]
    fn dns_names_follow_pointers() {
        let mut msg = vec![0u8; 12];
        msg.extend_from_slice(b"\x05local\x00");
        msg.extend_from_slice(b"\x06octopi\xC0\x0C");
        assert_eq!(dns_name(&msg, 19).unwrap(), ("octopi.local".to_string(), 28));
    }
}
