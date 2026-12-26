// EXIF для панели «сведения» (только чтение): камера, когда снято, выдержка/диафрагма/ISO/фокус.
// Разбирает блок TIFF, который отдаёт декодер; битые смещения и обрывы дают «ничего», а не панику.

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Exif {
    pub camera: String,
    pub taken: String,
    /// «1/250 s · f/2.8 · ISO 100» (единицы — обозначения, не переводятся)
    pub shot: String,
    /// «24 mm»
    pub focal: String,
}

#[cfg(test)]
impl Exif {
    pub fn is_empty(&self) -> bool {
        self.camera.is_empty() && self.taken.is_empty() && self.shot.is_empty() && self.focal.is_empty()
    }
}

struct T<'a> {
    d: &'a [u8],
    le: bool,
}

impl T<'_> {
    fn u16(&self, o: usize) -> Option<u16> {
        let b: [u8; 2] = self.d.get(o..o.checked_add(2)?)?.try_into().ok()?;
        Some(if self.le { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) })
    }
    fn u32(&self, o: usize) -> Option<u32> {
        let b: [u8; 4] = self.d.get(o..o.checked_add(4)?)?.try_into().ok()?;
        Some(if self.le { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) })
    }
    /// записи каталога: (тег, тип, число, где лежит значение)
    fn ifd(&self, off: usize) -> Vec<(u16, u16, u32, usize)> {
        let Some(n) = self.u16(off) else { return vec![] };
        (0..n as usize)
            .filter_map(|i| {
                let e = off.checked_add(2 + i * 12)?;
                let (tag, ty, cnt) = (self.u16(e)?, self.u16(e + 2)?, self.u32(e + 4)?);
                let size = match ty {
                    1 | 2 | 6 | 7 => 1usize,
                    3 | 8 => 2,
                    4 | 9 | 11 => 4,
                    5 | 10 | 12 => 8,
                    _ => return None,
                };
                let total = size.checked_mul(cnt as usize)?;
                let at = if total <= 4 { e + 8 } else { self.u32(e + 8)? as usize };
                (at.checked_add(total)? <= self.d.len()).then_some((tag, ty, cnt, at))
            })
            .collect()
    }
    fn text(&self, at: usize, cnt: u32) -> String {
        let b = self.d.get(at..at + cnt as usize).unwrap_or(&[]);
        let b = b.split(|&c| c == 0).next().unwrap_or(&[]);
        String::from_utf8_lossy(b).trim().to_string()
    }
    fn rational(&self, at: usize) -> Option<(u32, u32)> {
        Some((self.u32(at)?, self.u32(at + 4)?)).filter(|r| r.1 != 0)
    }
}

fn fmt_num(v: f64) -> String {
    let s = format!("{v:.1}");
    s.strip_suffix(".0").map(str::to_string).unwrap_or(s)
}

pub fn parse(data: &[u8]) -> Exif {
    let data = data.strip_prefix(b"Exif\0\0").unwrap_or(data);
    let le = match data.get(..2) {
        Some(b"II") => true,
        Some(b"MM") => false,
        _ => return Exif::default(),
    };
    let t = T { d: data, le };
    if t.u16(2) != Some(42) {
        return Exif::default();
    }
    let Some(first) = t.u32(4) else { return Exif::default() };
    let (mut make, mut model, mut sub) = (String::new(), String::new(), None);
    for (tag, ty, cnt, at) in t.ifd(first as usize) {
        match (tag, ty) {
            (0x010F, 2) => make = t.text(at, cnt),
            (0x0110, 2) => model = t.text(at, cnt),
            (0x8769, 4) => sub = t.u32(at),
            _ => {}
        }
    }
    // «Canon Canon EOS 5D» — производитель в модели уже есть
    let camera = if model.is_empty() || (!make.is_empty() && model.to_lowercase().starts_with(&make.to_lowercase())) { if model.is_empty() { make } else { model } } else if make.is_empty() { model } else { format!("{make} {model}") };
    let mut out = Exif { camera, ..Exif::default() };
    let mut parts: Vec<String> = vec![];
    if let Some(off) = sub {
        let (mut exp, mut f, mut iso, mut focal) = (None, None, None, None);
        for (tag, ty, cnt, at) in t.ifd(off as usize) {
            match (tag, ty) {
                (0x9003, 2) => out.taken = t.text(at, cnt).replacen(':', ".", 2).replacen(' ', "  ", 1),
                (0x829A, 5) => exp = t.rational(at),
                (0x829D, 5) => f = t.rational(at),
                (0x8827, 3) => iso = t.u16(at),
                (0x920A, 5) => focal = t.rational(at),
                _ => {}
            }
        }
        if let Some((n, d)) = exp {
            parts.push(if n == 0 { "0 s".into() } else if n >= d { format!("{} s", fmt_num(n as f64 / d as f64)) } else { format!("1/{} s", (d as f64 / n as f64).round() as u64) });
        }
        if let Some((n, d)) = f {
            parts.push(format!("f/{}", fmt_num(n as f64 / d as f64)));
        }
        if let Some(i) = iso {
            parts.push(format!("ISO {i}"));
        }
        if let Some((n, d)) = focal {
            out.focal = format!("{} mm", fmt_num(n as f64 / d as f64));
        }
    }
    out.shot = parts.join(" · ");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn le16(v: u16) -> [u8; 2] {
        v.to_le_bytes()
    }
    fn le32(v: u32) -> [u8; 4] {
        v.to_le_bytes()
    }
    fn entry(tag: u16, ty: u16, cnt: u32, val: [u8; 4]) -> Vec<u8> {
        let mut v = le16(tag).to_vec();
        v.extend(le16(ty));
        v.extend(le32(cnt));
        v.extend(val);
        v
    }

    /// маленький настоящий блок TIFF: камера в основном каталоге, съёмка в Exif-каталоге
    fn sample() -> Vec<u8> {
        let make = b"Canon\0\0\0";
        let model = b"Canon EOS R5\0\0\0\0";
        let date = b"2026:12:09 10:20:30\0";
        // раскладка: заголовок 8, IFD0 (3 записи) на 8, данные после
        let ifd0_len = 2 + 3 * 12 + 4;
        let sub_at = 8 + ifd0_len;
        let sub_len = 2 + 5 * 12 + 4;
        let mut data_at = sub_at + sub_len;
        let (make_at, model_at, date_at, exp_at, f_at, focal_at) = {
            let m = data_at;
            data_at += make.len();
            let mo = data_at;
            data_at += model.len();
            let d = data_at;
            data_at += date.len();
            let e = data_at;
            data_at += 8;
            let f = data_at;
            data_at += 8;
            let fo = data_at;
            (m, mo, d, e, f, fo)
        };
        let mut t = b"II".to_vec();
        t.extend(le16(42));
        t.extend(le32(8));
        t.extend(le16(3));
        t.extend(entry(0x010F, 2, make.len() as u32, le32(make_at as u32)));
        t.extend(entry(0x0110, 2, model.len() as u32, le32(model_at as u32)));
        t.extend(entry(0x8769, 4, 1, le32(sub_at as u32)));
        t.extend(le32(0));
        t.extend(le16(5));
        t.extend(entry(0x829A, 5, 1, le32(exp_at as u32)));
        t.extend(entry(0x829D, 5, 1, le32(f_at as u32)));
        t.extend(entry(0x8827, 3, 1, [100, 0, 0, 0]));
        t.extend(entry(0x9003, 2, date.len() as u32, le32(date_at as u32)));
        t.extend(entry(0x920A, 5, 1, le32(focal_at as u32)));
        t.extend(le32(0));
        t.extend(make);
        t.extend(model);
        t.extend(date);
        for (n, d) in [(1u32, 250u32), (28, 10), (24, 1)] {
            t.extend(le32(n));
            t.extend(le32(d));
        }
        t
    }

    #[test]
    fn camera_time_and_exposure_are_read_from_a_real_block() {
        let e = parse(&sample());
        assert_eq!(e.camera, "Canon EOS R5", "the maker is not repeated");
        assert_eq!(e.taken, "2026.12.09  10:20:30");
        assert_eq!(e.shot, "1/250 s · f/2.8 · ISO 100");
        assert_eq!(e.focal, "24 mm");
        let mut with_prefix = b"Exif\0\0".to_vec();
        with_prefix.extend(sample());
        assert_eq!(parse(&with_prefix), e, "the Exif header is accepted");
    }

    #[test]
    fn garbage_and_cut_blocks_give_nothing_and_never_panic() {
        assert!(parse(b"").is_empty());
        assert!(parse(b"II").is_empty());
        assert!(parse(b"not exif at all, just text").is_empty());
        assert!(parse(b"MM\0\x2A\xFF\xFF\xFF\xFF").is_empty(), "an offset past the end");
        let s = sample();
        for n in 0..s.len() {
            let _ = parse(&s[..n]);
        }
        // каждый байт испорчен по очереди: разбор живёт
        for i in 0..s.len() {
            let mut b = s.clone();
            b[i] = 0xFF;
            let _ = parse(&b);
        }
        // деление на ноль в выдержке
        let mut z = s.clone();
        let at = z.len() - 24;
        z[at + 4..at + 8].copy_from_slice(&[0, 0, 0, 0]);
        assert!(!parse(&z).shot.contains("1/"));
    }
}
