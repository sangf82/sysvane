//! Test-only JPEG structure reader: what the panel's decoder sees (markers, tables, sampling, restarts).
//! Used to compare what TRCC sends (captured) with what the renderer emits.

pub type Sof = (u8, u8, u16, u16, Vec<(u8, u8, u8)>);

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Structure {
    /// Marker bytes in file order (the byte after 0xFF), without RSTn.
    pub order: Vec<u8>,
    /// APP0 payload (JFIF identifier, version, units, density, thumbnail size).
    pub app0: Vec<u8>,
    /// (precision and id, 64 values in stored zig-zag order)
    pub dqt: Vec<(u8, Vec<u8>)>,
    /// SOF marker (0xC0 baseline, 0xC2 progressive), precision, height, width, components (id, h<<4|v, tq).
    pub sof: Option<Sof>,
    /// (class<<4|id, the 16 code-length counts)
    pub dht: Vec<(u8, Vec<u8>)>,
    pub dri: Option<u16>,
    /// SOS payloads, one per scan.
    pub sos: Vec<Vec<u8>>,
    /// RSTn markers inside the entropy-coded data.
    pub restarts: usize,
}

pub fn parse(j: &[u8]) -> Result<Structure, String> {
    if j.len() < 4 || j[..2] != [0xff, 0xd8] {
        return Err("no SOI".into());
    }
    let mut s = Structure::default();
    let mut i = 2;
    while i + 1 < j.len() {
        if j[i] != 0xff {
            return Err(format!("expected a marker at {i}"));
        }
        let m = j[i + 1];
        i += 2;
        match m {
            0xff => {
                i -= 1; // fill byte
                continue;
            }
            0xd9 => {
                s.order.push(m);
                return Ok(s);
            }
            0x01 | 0xd0..=0xd7 => continue,
            _ => {}
        }
        let len = usize::from(u16::from_be_bytes([j[i], j[i + 1]]));
        let body = &j[i + 2..i + len];
        s.order.push(m);
        match m {
            0xe0 => s.app0 = body.to_vec(),
            0xdb => {
                let mut b = body;
                while !b.is_empty() {
                    s.dqt.push((b[0], b[1..65].to_vec()));
                    b = &b[65..];
                }
            }
            0xc0..=0xc2 => {
                let n = usize::from(body[5]);
                let comps = (0..n)
                    .map(|k| (body[6 + 3 * k], body[7 + 3 * k], body[8 + 3 * k]))
                    .collect();
                s.sof = Some((
                    m,
                    body[0],
                    u16::from_be_bytes([body[1], body[2]]),
                    u16::from_be_bytes([body[3], body[4]]),
                    comps,
                ));
            }
            0xc4 => {
                let mut b = body;
                while b.len() > 17 {
                    let total: usize = b[1..17].iter().map(|c| usize::from(*c)).sum();
                    s.dht.push((b[0], b[1..17].to_vec()));
                    b = &b[17 + total..];
                }
            }
            0xdd => s.dri = Some(u16::from_be_bytes([body[0], body[1]])),
            0xda => s.sos.push(body.to_vec()),
            _ => {}
        }
        i += len;
        if m == 0xda {
            // Entropy-coded data: skip to the next real marker, counting restarts.
            while i + 1 < j.len() {
                if j[i] == 0xff && j[i + 1] != 0x00 {
                    if (0xd0..=0xd7).contains(&j[i + 1]) {
                        s.restarts += 1;
                    } else if j[i + 1] == 0xd9 {
                        break;
                    }
                }
                i += 1;
            }
        }
    }
    // A capture is cut at its snap length, so a frame may end inside its scan: the tables are what counts.
    if s.sos.is_empty() {
        Err("no scan".into())
    } else {
        Ok(s)
    }
}

/// A readable one-block summary for the capture explorer.
pub fn describe(s: &Structure) -> String {
    let sof = s
        .sof
        .as_ref()
        .map(|(m, p, h, w, c)| format!("SOF{:x} {p}bit {w}x{h} comps(id,hv,tq)={c:?}", m & 0x0f));
    format!(
        "markers={:02x?} app0={:02x?} dqt={:?} {} dht={:?} dri={:?} scans={} restarts={}",
        s.order,
        s.app0,
        s.dqt
            .iter()
            .map(|(id, t)| format!(
                "id{id:02x} first8={:?} sum={}",
                &t[..8],
                t.iter().map(|v| u32::from(*v)).sum::<u32>()
            ))
            .collect::<Vec<_>>(),
        sof.unwrap_or_default(),
        s.dht
            .iter()
            .map(|(id, c)| format!(
                "{id:02x}:{}",
                c.iter().map(|v| usize::from(*v)).sum::<usize>()
            ))
            .collect::<Vec<_>>(),
        s.dri,
        s.sos.len(),
        s.restarts
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: [u8; 16] = [
        0x12, 0x34, 0x56, 0x78, 2, 0, 0, 0, 0x40, 0x06, 0, 0, 0xd0, 0x02, 0, 0,
    ];

    /// The JPEGs TRCC sent, cut out of a USBPcap file by their frame header.
    pub fn frames_in(path: &str) -> Vec<Vec<u8>> {
        let d = std::fs::read(path).unwrap();
        let mut out = Vec::new();
        let mut i = 0;
        while i + 64 < d.len() {
            if d[i..i + 16] == HEAD {
                let len = u32::from_le_bytes(d[i + 60..i + 64].try_into().unwrap()) as usize;
                let end = (i + 64 + len).min(d.len());
                let j = &d[i + 64..end];
                if j.starts_with(&[0xff, 0xd8]) {
                    out.push(j.to_vec());
                    i = end;
                    continue;
                }
            }
            i += 1;
        }
        out
    }

    /// `cargo test -p sysvane-core capture_structure -- --ignored --nocapture`
    #[test]
    #[ignore = "reads the owner's captures"]
    fn capture_structure() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../captures/lcd/");
        for name in ["theme", "startup", "gif", "idle30s", "brightness"] {
            let frames = frames_in(&format!("{dir}{name}.pcap"));
            let mut groups: Vec<(Structure, usize, usize)> = Vec::new();
            for f in &frames {
                let s = parse(f).unwrap();
                match groups.iter_mut().find(|g| g.0 == s) {
                    Some(g) => g.1 += 1,
                    None => groups.push((s, 1, f.len())),
                }
            }
            println!(
                "== {name}: {} frames, {} distinct structures",
                frames.len(),
                groups.len()
            );
            for (s, n, size) in groups.iter().take(3) {
                println!("  x{n} (first {size} bytes): {}", describe(s));
                if name == "theme" {
                    println!("  DQT {:?}", s.dqt);
                }
            }
        }
    }
}
