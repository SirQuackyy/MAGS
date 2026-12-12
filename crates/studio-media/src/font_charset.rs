//! Character coverage of TrueType / OpenType fonts (`cmap` formats 4 and 12), for the
//! localization visual QA: which characters of a translation a font cannot draw.
//!
//! Only the `cmap` table is read (no outlines). TrueType collections (`ttcf`) use their first
//! font. Codepoints that map to glyph 0 (`.notdef`) count as missing.

use anyhow::{bail, Context, Result};
use std::collections::BTreeSet;
use std::path::Path;

/// Codepoint ranges a font covers (inclusive, sorted, merged).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Charset {
    ranges: Vec<(u32, u32)>,
}

impl Charset {
    pub fn from_ranges(mut r: Vec<(u32, u32)>) -> Self {
        r.sort();
        let mut out: Vec<(u32, u32)> = vec![];
        for (a, b) in r {
            match out.last_mut() {
                Some(last) if a <= last.1.saturating_add(1) => last.1 = last.1.max(b),
                _ => out.push((a, b)),
            }
        }
        Self { ranges: out }
    }

    pub fn contains(&self, c: char) -> bool {
        let cp = c as u32;
        let i = self.ranges.partition_point(|&(_, b)| b < cp);
        self.ranges.get(i).is_some_and(|&(a, b)| a <= cp && cp <= b)
    }

    /// Distinct characters of `text` the font cannot draw (whitespace and control characters are
    /// ignored: renderers never need a glyph for them).
    pub fn missing(&self, text: &str) -> Vec<char> {
        let mut seen = BTreeSet::new();
        text.chars().filter(|c| !c.is_whitespace() && !c.is_control() && !is_invisible(*c)).filter(|c| !self.contains(*c) && seen.insert(*c)).collect()
    }

    pub fn len(&self) -> u64 {
        self.ranges.iter().map(|&(a, b)| (b - a + 1) as u64).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }
}

/// Zero-width / formatting characters that a font does not need to contain.
fn is_invisible(c: char) -> bool {
    matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2064}' | '\u{FEFF}' | '\u{00AD}')
}

pub fn load(path: &Path) -> Result<Charset> {
    let bytes = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
    parse(&bytes).with_context(|| format!("font {}", path.display()))
}

fn u16_at(b: &[u8], o: usize) -> Result<u16> {
    b.get(o..o + 2).map(|s| u16::from_be_bytes([s[0], s[1]])).context("truncated font")
}

fn u32_at(b: &[u8], o: usize) -> Result<u32> {
    b.get(o..o + 4).map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]])).context("truncated font")
}

/// Parse the `cmap` of a TrueType/OpenType font (or the first font of a collection).
pub fn parse(b: &[u8]) -> Result<Charset> {
    let mut base = 0usize;
    if b.get(0..4) == Some(b"ttcf") {
        base = u32_at(b, 12)? as usize;
    }
    let version = u32_at(b, base)?;
    if !matches!(version, 0x0001_0000 | 0x4F54_544F /* OTTO */ | 0x7472_7565 /* true */) {
        bail!("not a TrueType/OpenType font");
    }
    let num_tables = u16_at(b, base + 4)? as usize;
    let mut cmap = None;
    for i in 0..num_tables.min(256) {
        let rec = base + 12 + i * 16;
        if b.get(rec..rec + 4) == Some(b"cmap") {
            cmap = Some(u32_at(b, rec + 8)? as usize);
            break;
        }
    }
    let cmap = cmap.context("font has no cmap table")?;
    let n = u16_at(b, cmap + 2)? as usize;
    // Prefer full Unicode (format 12), then BMP (format 4).
    let mut best: Option<(u8, usize)> = None;
    for i in 0..n.min(64) {
        let rec = cmap + 4 + i * 8;
        let (platform, encoding) = (u16_at(b, rec)?, u16_at(b, rec + 2)?);
        let off = cmap + u32_at(b, rec + 4)? as usize;
        let format = u16_at(b, off)?;
        let unicode = platform == 0 || (platform == 3 && (encoding == 1 || encoding == 10));
        if !unicode {
            continue;
        }
        let rank = match format {
            12 => 2,
            4 => 1,
            _ => 0,
        };
        if rank > 0 && best.is_none_or(|(r, _)| rank > r) {
            best = Some((rank, off));
        }
    }
    let (rank, off) = best.context("no Unicode cmap subtable (format 4 or 12)")?;
    if rank == 2 { format12(b, off) } else { format4(b, off) }
}

fn format12(b: &[u8], off: usize) -> Result<Charset> {
    let groups = u32_at(b, off + 12)? as usize;
    if groups > 1_000_000 {
        bail!("implausible cmap group count");
    }
    let mut r = vec![];
    for g in 0..groups {
        let p = off + 16 + g * 12;
        let (start, end, glyph) = (u32_at(b, p)?, u32_at(b, p + 4)?, u32_at(b, p + 8)?);
        if end < start || end > 0x10FFFF {
            continue;
        }
        // a group starting at glyph 0 maps its first code to .notdef
        let first = if glyph == 0 { start + 1 } else { start };
        if first <= end {
            r.push((first, end));
        }
    }
    Ok(Charset::from_ranges(r))
}

fn format4(b: &[u8], off: usize) -> Result<Charset> {
    let seg_x2 = u16_at(b, off + 6)? as usize;
    let segs = seg_x2 / 2;
    let ends = off + 14;
    let starts = ends + seg_x2 + 2;
    let deltas = starts + seg_x2;
    let range_offsets = deltas + seg_x2;
    let mut r = vec![];
    for s in 0..segs {
        let end = u16_at(b, ends + s * 2)? as u32;
        let start = u16_at(b, starts + s * 2)? as u32;
        let delta = u16_at(b, deltas + s * 2)?;
        let ro_pos = range_offsets + s * 2;
        let ro = u16_at(b, ro_pos)? as usize;
        if start > end || start == 0xFFFF {
            continue;
        }
        if ro == 0 {
            // glyph = (c + delta) mod 65536; only the code that lands on 0 is .notdef
            let mut run_start: Option<u32> = None;
            for c in start..=end {
                let glyph = (c as u16).wrapping_add(delta);
                if glyph != 0 {
                    run_start.get_or_insert(c);
                } else if let Some(a) = run_start.take() {
                    r.push((a, c - 1));
                }
            }
            if let Some(a) = run_start {
                r.push((a, end));
            }
        } else {
            let mut run_start: Option<u32> = None;
            for c in start..=end {
                let addr = ro_pos + ro + (c - start) as usize * 2;
                let g = u16_at(b, addr).unwrap_or(0);
                let glyph = if g == 0 { 0 } else { g.wrapping_add(delta) };
                if glyph != 0 {
                    run_start.get_or_insert(c);
                } else if let Some(a) = run_start.take() {
                    r.push((a, c - 1));
                }
            }
            if let Some(a) = run_start {
                r.push((a, end));
            }
        }
    }
    Ok(Charset::from_ranges(r))
}

/// Test/fixture helper: a minimal font binary with only a `cmap` table holding a format-4
/// subtable (`bmp` ranges, delta-mapped) and a format-12 subtable (`full` ranges).
pub fn synthetic_font(bmp: &[(u16, u16)], full: &[(u32, u32)]) -> Vec<u8> {
    // format 4
    let mut segs: Vec<(u16, u16)> = bmp.to_vec();
    segs.push((0xFFFF, 0xFFFF));
    let seg_x2 = (segs.len() * 2) as u16;
    let mut f4 = vec![];
    let len4 = 16 + segs.len() * 8;
    for v in [4u16, len4 as u16, 0, seg_x2, 0, 0, 0] {
        f4.extend_from_slice(&v.to_be_bytes());
    }
    for (_, e) in &segs {
        f4.extend_from_slice(&e.to_be_bytes());
    }
    f4.extend_from_slice(&0u16.to_be_bytes());
    for (s, _) in &segs {
        f4.extend_from_slice(&s.to_be_bytes());
    }
    for (s, _) in &segs {
        // map every code to glyph (code - start + 1): delta = 1 - start
        let delta = if *s == 0xFFFF { 1u16 } else { 1u16.wrapping_sub(*s) };
        f4.extend_from_slice(&delta.to_be_bytes());
    }
    for _ in &segs {
        f4.extend_from_slice(&0u16.to_be_bytes());
    }
    // format 12
    let mut f12 = vec![];
    f12.extend_from_slice(&12u16.to_be_bytes());
    f12.extend_from_slice(&0u16.to_be_bytes());
    f12.extend_from_slice(&((16 + full.len() * 12) as u32).to_be_bytes());
    f12.extend_from_slice(&0u32.to_be_bytes());
    f12.extend_from_slice(&(full.len() as u32).to_be_bytes());
    for (s, e) in full {
        f12.extend_from_slice(&s.to_be_bytes());
        f12.extend_from_slice(&e.to_be_bytes());
        f12.extend_from_slice(&1u32.to_be_bytes());
    }
    let subtables: Vec<(u16, u16, Vec<u8>)> = if full.is_empty() { vec![(3, 1, f4)] } else { vec![(3, 1, f4), (3, 10, f12)] };
    let mut cmap = vec![];
    cmap.extend_from_slice(&0u16.to_be_bytes());
    cmap.extend_from_slice(&(subtables.len() as u16).to_be_bytes());
    let mut offset = 4 + subtables.len() * 8;
    for (p, e, data) in &subtables {
        cmap.extend_from_slice(&p.to_be_bytes());
        cmap.extend_from_slice(&e.to_be_bytes());
        cmap.extend_from_slice(&(offset as u32).to_be_bytes());
        offset += data.len();
    }
    for (_, _, data) in &subtables {
        cmap.extend_from_slice(data);
    }
    let mut font = vec![];
    font.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    for v in [1u16, 16, 0, 0] {
        font.extend_from_slice(&v.to_be_bytes());
    }
    font.extend_from_slice(b"cmap");
    font.extend_from_slice(&0u32.to_be_bytes());
    font.extend_from_slice(&(12u32 + 16).to_be_bytes());
    font.extend_from_slice(&(cmap.len() as u32).to_be_bytes());
    font.extend_from_slice(&cmap);
    font
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format4_latin_font_misses_greek_and_cjk() {
        let font = synthetic_font(&[(0x20, 0x7E), (0xC0, 0xFF)], &[]);
        let cs = parse(&font).unwrap();
        assert!(cs.contains('A') && cs.contains('é') && cs.contains('~'));
        assert!(!cs.contains('Ω') && !cs.contains('日'));
        assert_eq!(cs.missing("Café — Ωmega 日本 Ω"), vec!['—', 'Ω', '日', '本']);
        assert!(cs.missing("plain ascii\ttext\n").is_empty(), "whitespace never needs a glyph");
        assert!(cs.missing("soft\u{00AD}hyphen\u{200B}").is_empty(), "invisible formatting characters are ignored");
        assert_eq!(cs.len(), 95 + 64);
    }

    #[test]
    fn format12_is_preferred_and_covers_astral_planes() {
        let font = synthetic_font(&[(0x20, 0x7E)], &[(0x20, 0x7E), (0x3040, 0x30FF), (0x1F600, 0x1F64F)]);
        let cs = parse(&font).unwrap();
        assert!(cs.contains('あ') && cs.contains('カ') && cs.contains('😀'));
        assert_eq!(cs.missing("こんにちは世界"), vec!['世', '界']);
    }

    #[test]
    fn rejects_non_fonts_and_merges_ranges() {
        assert!(parse(b"not a font at all, definitely not").is_err());
        assert!(parse(&[0, 1, 0, 0, 0, 0]).is_err(), "truncated");
        let cs = Charset::from_ranges(vec![(10, 20), (21, 30), (5, 12), (40, 41)]);
        assert_eq!(cs.ranges, vec![(5, 30), (40, 41)]);
    }
}
