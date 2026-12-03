//! A small PDF writer for catalogues: pages of text, filled boxes and JPEG photos.
//!
//! Text uses an embedded font (a cut of DejaVu Sans with Latin letters and the rupee sign, see
//! `assets/`), so "₹" prints on every phone and printer. Photos are the JPEG copies the browser
//! already made; they go into the file as they are (no decoding). Coordinates are PDF points
//! from the bottom left of an A4 page.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::Write as _;

use flate2::Compression;
use flate2::write::ZlibEncoder;
use ttf_parser::{Face, GlyphId};

pub const A4: (f32, f32) = (595.28, 841.89);

static REGULAR: &[u8] = include_bytes!("../assets/VkSans.ttf");
static BOLD: &[u8] = include_bytes!("../assets/VkSans-Bold.ttf");

pub type Rgb = (f32, f32, f32);

/// "#24458F" -> (0.14, 0.27, 0.56)
pub fn hex(c: &str) -> Rgb {
    let v = u32::from_str_radix(c.trim_start_matches('#'), 16).unwrap_or(0);
    (
        ((v >> 16) & 255) as f32 / 255.0,
        ((v >> 8) & 255) as f32 / 255.0,
        (v & 255) as f32 / 255.0,
    )
}

struct FontUse {
    bytes: &'static [u8],
    face: Face<'static>,
    name: &'static str,
    used: BTreeMap<u16, char>,
}

impl FontUse {
    fn new(bytes: &'static [u8], name: &'static str) -> Self {
        let face = Face::parse(bytes, 0).expect("the embedded font is a valid TrueType font");
        Self {
            bytes,
            face,
            name,
            used: BTreeMap::new(),
        }
    }

    fn glyph(&self, c: char) -> Option<GlyphId> {
        let c = match c {
            '\u{00A0}' | '\t' => ' ',
            c => c,
        };
        self.face.glyph_index(c).filter(|g| g.0 != 0)
    }

    /// Width of text in points at `size`.
    fn width(&self, s: &str, size: f32) -> f32 {
        let upm = self.face.units_per_em() as f32;
        s.chars()
            .filter_map(|c| self.glyph(c))
            .map(|g| self.face.glyph_hor_advance(g).unwrap_or(0) as f32)
            .sum::<f32>()
            * size
            / upm
    }

    fn scale(&self, v: i16) -> i64 {
        (v as f32 * 1000.0 / self.face.units_per_em() as f32).round() as i64
    }
}

struct Image {
    data: Vec<u8>,
    w: u32,
    h: u32,
    comps: u8,
}

/// Width, height and colour channels of a JPEG, read from its frame header.
pub fn jpeg_size(b: &[u8]) -> Option<(u32, u32, u8)> {
    if b.len() < 4 || b[0] != 0xFF || b[1] != 0xD8 {
        return None;
    }
    let mut i = 2;
    while i + 9 < b.len() {
        if b[i] != 0xFF {
            i += 1;
            continue;
        }
        let m = b[i + 1];
        if m == 0xFF {
            i += 1;
            continue;
        }
        if matches!(m, 0xD8 | 0x01 | 0xD0..=0xD7) {
            i += 2;
            continue;
        }
        let len = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
        if matches!(m, 0xC0..=0xCF) && !matches!(m, 0xC4 | 0xC8 | 0xCC) {
            let h = u16::from_be_bytes([b[i + 5], b[i + 6]]) as u32;
            let w = u16::from_be_bytes([b[i + 7], b[i + 8]]) as u32;
            let comps = b[i + 9];
            return (w > 0 && h > 0 && matches!(comps, 1 | 3 | 4)).then_some((w, h, comps));
        }
        i += 2 + len;
    }
    None
}

#[derive(Default)]
struct Page {
    ops: String,
    images: Vec<usize>,
}

pub struct Pdf {
    fonts: [FontUse; 2],
    images: Vec<Image>,
    pages: Vec<Page>,
}

impl Default for Pdf {
    fn default() -> Self {
        Self::new()
    }
}

impl Pdf {
    pub fn new() -> Self {
        Self {
            fonts: [
                FontUse::new(REGULAR, "VkSans"),
                FontUse::new(BOLD, "VkSans-Bold"),
            ],
            images: Vec::new(),
            pages: Vec::new(),
        }
    }

    pub fn new_page(&mut self) {
        self.pages.push(Page::default());
    }

    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    fn page(&mut self) -> &mut Page {
        if self.pages.is_empty() {
            self.new_page();
        }
        self.pages.last_mut().expect("a page")
    }

    /// Adds a JPEG once; returns its number for `image`. None when it is not a JPEG.
    pub fn add_jpeg(&mut self, data: Vec<u8>) -> Option<usize> {
        let (w, h, comps) = jpeg_size(&data)?;
        self.images.push(Image { data, w, h, comps });
        Some(self.images.len() - 1)
    }

    /// Size of an added image in pixels.
    pub fn image_size(&self, n: usize) -> (u32, u32) {
        self.images.get(n).map(|i| (i.w, i.h)).unwrap_or((1, 1))
    }

    pub fn width(&self, s: &str, size: f32, bold: bool) -> f32 {
        self.fonts[bold as usize].width(s, size)
    }

    /// Text on one line, starting at (x, y) on its baseline.
    pub fn text(&mut self, x: f32, y: f32, size: f32, bold: bool, color: Rgb, s: &str) {
        let f = &mut self.fonts[bold as usize];
        let mut hexs = String::new();
        for c in s.chars() {
            if let Some(g) = f.glyph(c) {
                f.used
                    .entry(g.0)
                    .or_insert(if c == '\u{00A0}' || c == '\t' { ' ' } else { c });
                let _ = write!(hexs, "{:04X}", g.0);
            }
        }
        if hexs.is_empty() {
            return;
        }
        let font = if bold { "F2" } else { "F1" };
        let op = format!(
            "BT /{font} {size:.2} Tf {:.3} {:.3} {:.3} rg {x:.2} {y:.2} Td <{hexs}> Tj ET\n",
            color.0, color.1, color.2
        );
        self.page().ops.push_str(&op);
    }

    /// Text ending at `right`.
    pub fn text_right(&mut self, right: f32, y: f32, size: f32, bold: bool, color: Rgb, s: &str) {
        let w = self.width(s, size, bold);
        self.text(right - w, y, size, bold, color, s);
    }

    /// Text cut to fit `max` points, with "…" when cut.
    pub fn fit(&self, s: &str, size: f32, bold: bool, max: f32) -> String {
        if self.width(s, size, bold) <= max {
            return s.to_string();
        }
        let mut out = String::new();
        for c in s.chars() {
            if self.width(&format!("{out}{c}…"), size, bold) > max {
                break;
            }
            out.push(c);
        }
        format!("{}…", out.trim_end())
    }

    /// Words wrapped to lines of at most `max` points; at most `lines` lines (the last is cut).
    pub fn wrap(&self, s: &str, size: f32, bold: bool, max: f32, lines: usize) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut cur = String::new();
        for word in s.split_whitespace() {
            let next = if cur.is_empty() {
                word.to_string()
            } else {
                format!("{cur} {word}")
            };
            if self.width(&next, size, bold) <= max || cur.is_empty() {
                cur = next;
            } else {
                out.push(std::mem::take(&mut cur));
                cur = word.to_string();
            }
        }
        if !cur.is_empty() {
            out.push(cur);
        }
        if out.len() > lines {
            let rest = out[lines - 1..].join(" ");
            out.truncate(lines - 1);
            out.push(rest);
        }
        out.into_iter()
            .map(|l| self.fit(&l, size, bold, max))
            .collect()
    }

    pub fn rect(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        fill: Option<Rgb>,
        stroke: Option<(Rgb, f32)>,
    ) {
        let mut op = String::new();
        if let Some(f) = fill {
            let _ = write!(op, "{:.3} {:.3} {:.3} rg ", f.0, f.1, f.2);
        }
        if let Some((s, lw)) = stroke {
            let _ = write!(op, "{:.3} {:.3} {:.3} RG {lw:.2} w ", s.0, s.1, s.2);
        }
        let paint = match (fill.is_some(), stroke.is_some()) {
            (true, true) => "B",
            (true, false) => "f",
            (false, true) => "S",
            (false, false) => "n",
        };
        let _ = writeln!(op, "{x:.2} {y:.2} {w:.2} {h:.2} re {paint}");
        self.page().ops.push_str(&op);
    }

    /// Image `n` drawn into the box, keeping its shape, centred.
    pub fn image(&mut self, n: usize, x: f32, y: f32, w: f32, h: f32) {
        let Some(img) = self.images.get(n) else {
            return;
        };
        let s = (w / img.w as f32).min(h / img.h as f32);
        let (dw, dh) = (img.w as f32 * s, img.h as f32 * s);
        let (dx, dy) = (x + (w - dw) / 2.0, y + (h - dh) / 2.0);
        let page = self.page();
        if !page.images.contains(&n) {
            page.images.push(n);
        }
        let _ = writeln!(
            page.ops,
            "q {dw:.2} 0 0 {dh:.2} {dx:.2} {dy:.2} cm /Im{n} Do Q"
        );
    }

    /// The finished file.
    pub fn finish(mut self, title: &str) -> Vec<u8> {
        if self.pages.is_empty() {
            self.new_page();
        }
        let mut objs: Vec<Vec<u8>> = Vec::new();
        // 1 catalog, 2 pages: filled at the end.
        objs.push(Vec::new());
        objs.push(Vec::new());
        let add = |objs: &mut Vec<Vec<u8>>, body: Vec<u8>| -> usize {
            objs.push(body);
            objs.len()
        };
        let mut font_refs = Vec::new();
        for f in &self.fonts {
            let file = add(
                &mut objs,
                stream(&format!("/Length1 {}", f.bytes.len()), f.bytes, true),
            );
            let bb = f.face.global_bounding_box();
            let desc = add(
                &mut objs,
                format!(
                    "<< /Type /FontDescriptor /FontName /{} /Flags 32 /FontBBox [{} {} {} {}] /ItalicAngle 0 /Ascent {} /Descent {} /CapHeight {} /StemV 80 /FontFile2 {file} 0 R >>",
                    f.name, f.scale(bb.x_min), f.scale(bb.y_min), f.scale(bb.x_max), f.scale(bb.y_max),
                    f.scale(f.face.ascender()), f.scale(f.face.descender()), f.scale(f.face.capital_height().unwrap_or(f.face.ascender())),
                )
                .into_bytes(),
            );
            let mut w = String::new();
            for g in f.used.keys() {
                let adv = f.face.glyph_hor_advance(GlyphId(*g)).unwrap_or(0) as i64 * 1000
                    / f.face.units_per_em() as i64;
                let _ = write!(w, "{g} [{adv}] ");
            }
            let cid = add(
                &mut objs,
                format!(
                    "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /{} /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor {desc} 0 R /CIDToGIDMap /Identity /DW 500 /W [{w}] >>",
                    f.name
                )
                .into_bytes(),
            );
            let mut cmap = String::from(
                "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n/CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n",
            );
            let used: Vec<_> = f.used.iter().collect();
            for chunk in used.chunks(100) {
                let _ = writeln!(cmap, "{} beginbfchar", chunk.len());
                for (g, c) in chunk {
                    let mut u = [0u16; 2];
                    let units: String = c
                        .encode_utf16(&mut u)
                        .iter()
                        .map(|x| format!("{x:04X}"))
                        .collect();
                    let _ = writeln!(cmap, "<{g:04X}> <{units}>");
                }
                cmap.push_str("endbfchar\n");
            }
            cmap.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
            let to_uni = add(&mut objs, stream("", cmap.as_bytes(), true));
            font_refs.push(add(
                &mut objs,
                format!("<< /Type /Font /Subtype /Type0 /BaseFont /{} /Encoding /Identity-H /DescendantFonts [{cid} 0 R] /ToUnicode {to_uni} 0 R >>", f.name)
                    .into_bytes(),
            ));
        }
        let mut image_refs = Vec::new();
        for img in &self.images {
            let cs = match img.comps {
                1 => "/DeviceGray",
                4 => "/DeviceCMYK /Decode [1 0 1 0 1 0 1 0]",
                _ => "/DeviceRGB",
            };
            image_refs.push(add(
                &mut objs,
                stream(
                    &format!("/Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace {cs} /BitsPerComponent 8 /Filter /DCTDecode", img.w, img.h),
                    &img.data,
                    false,
                ),
            ));
        }
        let mut page_refs = Vec::new();
        for p in &self.pages {
            let content = add(&mut objs, stream("", p.ops.as_bytes(), true));
            let xo: String = p
                .images
                .iter()
                .map(|n| format!("/Im{n} {} 0 R ", image_refs[*n]))
                .collect();
            page_refs.push(add(
                &mut objs,
                format!(
                    "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {:.2} {:.2}] /Resources << /Font << /F1 {} 0 R /F2 {} 0 R >> /XObject << {xo}>> >> /Contents {content} 0 R >>",
                    A4.0, A4.1, font_refs[0], font_refs[1]
                )
                .into_bytes(),
            ));
        }
        objs[0] = b"<< /Type /Catalog /Pages 2 0 R >>".to_vec();
        objs[1] = format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            page_refs
                .iter()
                .map(|r| format!("{r} 0 R"))
                .collect::<Vec<_>>()
                .join(" "),
            page_refs.len()
        )
        .into_bytes();
        let info = add(
            &mut objs,
            format!("<< /Title {} /Producer (Vahikosha) >>", utf16_text(title)).into_bytes(),
        );

        let mut out: Vec<u8> = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec();
        let mut offsets = Vec::with_capacity(objs.len());
        for (i, o) in objs.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
            out.extend_from_slice(o);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
        let mut x = format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1);
        for off in offsets {
            let _ = writeln!(x, "{off:010} 00000 n ");
        }
        let _ = write!(
            x,
            "trailer\n<< /Size {} /Root 1 0 R /Info {info} 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objs.len() + 1
        );
        out.extend_from_slice(x.as_bytes());
        out
    }
}

fn stream(dict: &str, data: &[u8], compress: bool) -> Vec<u8> {
    let (body, filter) = if compress {
        let mut z = ZlibEncoder::new(Vec::new(), Compression::default());
        let _ = z.write_all(data);
        (z.finish().unwrap_or_default(), " /Filter /FlateDecode")
    } else {
        (data.to_vec(), "")
    };
    let mut out = format!("<< {dict}{filter} /Length {} >>\nstream\n", body.len()).into_bytes();
    out.extend_from_slice(&body);
    out.extend_from_slice(b"\nendstream");
    out
}

/// A PDF text string in UTF-16 (any language in the document title).
fn utf16_text(s: &str) -> String {
    let mut h = String::from("<FEFF");
    for u in s.encode_utf16() {
        let _ = write!(h, "{u:04X}");
    }
    h.push('>');
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rupee_sign_is_in_the_font_and_text_measures() {
        let p = Pdf::new();
        assert!(p.fonts[0].glyph('₹').is_some());
        assert!(p.fonts[1].glyph('₹').is_some());
        assert!(p.width("₹1,250.00", 12.0, false) > 40.0);
        assert!(p.width("Wide", 12.0, true) > p.width("Wide", 12.0, false));
        let lines = p.wrap(
            "Asian Paints Royale Luxury Emulsion Interior Shade 4 Litre",
            11.0,
            true,
            120.0,
            2,
        );
        assert_eq!(lines.len(), 2);
        assert!(lines[1].ends_with('…'));
    }

    #[test]
    fn jpeg_frame_header() {
        // SOI, APP0 (length 16), SOF0 8-bit 20x10, 3 channels.
        let mut j = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
        j.extend_from_slice(&[0; 14]);
        j.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x11, 0x08, 0x00, 0x0A, 0x00, 0x14, 0x03]);
        j.extend_from_slice(&[0; 12]);
        assert_eq!(jpeg_size(&j), Some((20, 10, 3)));
        assert_eq!(jpeg_size(b"\x89PNG\r\n"), None);
    }

    #[test]
    fn a_file_with_text_and_a_photo_is_a_pdf() {
        let mut p = Pdf::new();
        p.new_page();
        p.text(
            40.0,
            800.0,
            18.0,
            true,
            hex("#14234B"),
            "Catalogue ₹ 1,250.00",
        );
        p.rect(
            40.0,
            700.0,
            100.0,
            50.0,
            Some(hex("#FFF5DF")),
            Some((hex("#24458F"), 0.5)),
        );
        let mut j = vec![
            0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x11, 0x08, 0x00, 0x02, 0x00, 0x02, 0x03,
        ];
        j.extend_from_slice(&[0; 20]);
        let n = p.add_jpeg(j).unwrap();
        p.image(n, 40.0, 600.0, 80.0, 80.0);
        let out = p.finish("Test");
        assert!(out.starts_with(b"%PDF-1.7"));
        assert!(out.ends_with(b"%%EOF\n"));
        let s = String::from_utf8_lossy(&out);
        assert!(
            s.contains("/Subtype /Type0") && s.contains("/DCTDecode") && s.contains("/Count 1")
        );
    }
}
