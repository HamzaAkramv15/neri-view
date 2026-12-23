// Картинки: список в папке, декодирование в нити (с соседями наперёд), правка (поворот,
// отражение, кадр), сохранение, корзина.

use crate::gfx::Img;
use image::{AnimationDecoder, RgbaImage};
use std::path::{Path, PathBuf};

// только то, что умеет декодер (фичи image в Cargo.toml): файл из списка, который не открыть, — хуже его отсутствия
pub const EXTS: &[&str] = &["png", "jpg", "jpeg", "jpe", "gif", "webp", "bmp", "ico", "tga", "pnm", "pbm", "pgm", "ppm", "tif", "tiff"];

pub fn is_image(p: &Path) -> bool {
    p.extension().map(|e| EXTS.contains(&e.to_string_lossy().to_lowercase().as_str())).unwrap_or(false)
}

/// картинки папки по имени («естественный» порядок)
pub fn siblings(p: &Path) -> Vec<PathBuf> {
    let dir = if p.is_dir() { p.to_path_buf() } else { p.parent().map(|d| d.to_path_buf()).unwrap_or_default() };
    let mut v: Vec<PathBuf> = std::fs::read_dir(&dir).map(|r| r.flatten().map(|e| e.path()).filter(|p| p.is_file() && is_image(p)).collect()).unwrap_or_default();
    v.sort_by(|a, b| neri_px::paths::natural(&a.file_name().unwrap_or_default().to_string_lossy(), &b.file_name().unwrap_or_default().to_string_lossy()));
    v
}

pub struct Pic {
    pub path: PathBuf,
    /// кадры (у gif/webp может быть много) и их длительность, мс
    pub frames: Vec<(RgbaImage, u32)>,
    pub bytes: u64,
    pub format: String,
    pub edited: bool,
}

impl Pic {
    pub fn w(&self) -> u32 {
        self.frames.first().map(|f| f.0.width()).unwrap_or(0)
    }
    pub fn h(&self) -> u32 {
        self.frames.first().map(|f| f.0.height()).unwrap_or(0)
    }
    pub fn has_alpha(&self) -> bool {
        self.frames.first().map(|f| f.0.pixels().step_by(97).any(|p| p.0[3] < 250)).unwrap_or(false)
    }
}

/// кадры анимации с потолком: не больше 600 и 1 ГБ вместе (GIF 4000×4000 на тысячу кадров
/// иначе съел бы всю память раньше, чем мы их обрежем)
fn capped(fr: image::Frames<'_>) -> Result<Vec<image::Frame>, image::ImageError> {
    let mut out = vec![];
    let mut total = 0u64;
    for f in fr.take(600) {
        let f = f?;
        total += f.buffer().len() as u64;
        if total > 1 << 30 {
            break;
        }
        out.push(f);
    }
    Ok(out)
}

pub fn load(p: &Path) -> Result<Pic, String> {
    let bytes = std::fs::metadata(p).map(|m| m.len()).map_err(|e| e.to_string())?;
    let rd = image::ImageReader::open(p).map_err(|e| e.to_string())?.with_guessed_format().map_err(|e| e.to_string())?;
    let fmt = rd.format();
    let format = fmt.map(|f| format!("{f:?}").to_uppercase()).unwrap_or_default();
    // анимация
    let anim = |frames: Vec<image::Frame>| -> Vec<(RgbaImage, u32)> {
        frames.into_iter().take(600).map(|f| {
            let (n, d) = f.delay().numer_denom_ms();
            let ms = if d == 0 { 100 } else { (n / d).max(20) };
            (f.into_buffer(), ms)
        }).collect()
    };
    if fmt == Some(image::ImageFormat::Gif) {
        let f = std::io::BufReader::new(std::fs::File::open(p).map_err(|e| e.to_string())?);
        if let Ok(dec) = image::codecs::gif::GifDecoder::new(f) {
            if let Ok(fr) = capped(dec.into_frames()) {
                if !fr.is_empty() {
                    return Ok(Pic { path: p.into(), frames: anim(fr), bytes, format, edited: false });
                }
            }
        }
    }
    if fmt == Some(image::ImageFormat::WebP) {
        let f = std::io::BufReader::new(std::fs::File::open(p).map_err(|e| e.to_string())?);
        if let Ok(dec) = image::codecs::webp::WebPDecoder::new(f) {
            if dec.has_animation() {
                if let Ok(fr) = capped(dec.into_frames()) {
                    if !fr.is_empty() {
                        return Ok(Pic { path: p.into(), frames: anim(fr), bytes, format, edited: false });
                    }
                }
            }
        }
    }
    // AP-1: a photo from a phone is stored sideways with an EXIF tag; it is shown the way the camera meant it. The file on disk is not
    // touched (saving writes the upright pixels, and the image encoders write no tag, so nothing turns twice)
    use image::ImageDecoder;
    let mut dec = rd.into_decoder().map_err(|e| e.to_string())?;
    let mut lim = image::Limits::default();
    lim.max_alloc = Some(1 << 30);
    dec.set_limits(lim).map_err(|e| e.to_string())?;
    let orient = dec.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = image::DynamicImage::from_decoder(dec).map_err(|e| e.to_string())?;
    img.apply_orientation(orient);
    Ok(Pic { path: p.into(), frames: vec![(img.to_rgba8(), 0)], bytes, format, edited: false })
}

/// RGBA → предумноженные ARGB для холста
pub fn to_img(r: &RgbaImage) -> Img {
    crate::icons::from_rgba(r)
}

/// уменьшенная копия (сглаженная) — когда картинка больше окна
pub fn scaled(r: &RgbaImage, w: u32, h: u32) -> Img {
    to_img(&image::imageops::resize(r, w.max(1), h.max(1), image::imageops::FilterType::Triangle))
}

pub fn save(pic: &Pic, to: &Path) -> Result<(), String> {
    let f = &pic.frames.first().ok_or("пусто")?.0;
    let ext = to.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let tmp = to.with_extension(format!("{ext}.tmp~"));
    let r = if ext == "jpg" || ext == "jpeg" {
        // jpeg без альфы, качество 92
        let rgb = image::DynamicImage::ImageRgba8(f.clone()).to_rgb8();
        std::fs::File::create(&tmp).map_err(|e| e.to_string()).and_then(|file| {
            let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(std::io::BufWriter::new(file), 92);
            enc.encode_image(&rgb).map_err(|e| e.to_string())
        })
    } else {
        let fmt = image::ImageFormat::from_extension(&ext).unwrap_or(image::ImageFormat::Png);
        f.save_with_format(&tmp, fmt).map_err(|e| e.to_string())
    };
    r?;
    std::fs::rename(&tmp, to).map_err(|e| e.to_string())
}

/// в корзину freedesktop: общая с neri-files (neri_px::trash: своя корзина на чужом диске — только
/// настоящая папка 0700, запись о файле создаётся первой и атомарно)
pub fn trash(p: &Path) -> Result<(), String> {
    match neri_px::trash::put(p) {
        Ok(_) => Ok(()),
        Err(neri_px::trash::PutErr::NoTrash) => Err(crate::i18n::tr("корзина недоступна").to_string()),
        Err(neri_px::trash::PutErr::Io(e)) => Err(e.to_string()),
    }
}

pub fn human(n: u64) -> String {
    let u = if crate::i18n::translated() { ["B", "KB", "MB", "GB"] } else { ["Б", "КБ", "МБ", "ГБ"] }; // i18n-ok
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < 3 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{n} {}", u[0]) } else { format!("{v:.1} {}", u[i]) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// a JPEG with an EXIF orientation tag (1 = as stored): the tag is written by hand into a fresh JPEG, right after the start marker
    fn jpeg_with_orientation(w: u32, h: u32, o: u8) -> Vec<u8> {
        let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(w, h, |x, y| image::Rgb([x as u8 * 40, y as u8 * 40, 90])));
        let mut jpg = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut jpg), image::ImageFormat::Jpeg).unwrap();
        let mut exif: Vec<u8> = vec![0xFF, 0xE1, 0x00, 0x22];
        exif.extend_from_slice(b"Exif\0\0");
        exif.extend_from_slice(&[b'I', b'I', 0x2A, 0, 8, 0, 0, 0, 1, 0, 0x12, 0x01, 3, 0, 1, 0, 0, 0, o, 0, 0, 0, 0, 0, 0, 0]);
        let mut out = jpg[..2].to_vec();
        out.extend(exif);
        out.extend_from_slice(&jpg[2..]);
        out
    }

    // AP-1: phone photos open upright; a photo without the tag, or with "as stored", is untouched
    #[test]
    fn exif_orientation_turns_the_picture_upright() {
        let dir = std::env::temp_dir().join(format!("neri-view-exif-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let size = |o: u8| {
            let p = dir.join(format!("o{o}.jpg"));
            std::fs::write(&p, jpeg_with_orientation(8, 4, o)).unwrap();
            let pic = load(&p).unwrap_or_else(|e| panic!("orientation {o}: {e}"));
            (pic.w(), pic.h())
        };
        assert_eq!(size(1), (8, 4), "as stored");
        assert_eq!(size(3), (8, 4), "upside down keeps the shape");
        assert_eq!(size(6), (4, 8), "turned a quarter: width and height swap");
        assert_eq!(size(8), (4, 8), "turned a quarter the other way");
        // a plain JPEG with no tag at all
        let plain = dir.join("plain.jpg");
        image::DynamicImage::ImageRgb8(image::RgbImage::new(8, 4)).save(&plain).unwrap();
        let pic = load(&plain).unwrap();
        assert_eq!((pic.w(), pic.h()), (8, 4));
        let _ = std::fs::remove_dir_all(&dir);
    }

    // AP-2: bad input says what is wrong and never crashes: empty, text under a picture's name, a cut-off file, a missing file; a 1x1 picture opens
    #[test]
    fn bad_input_is_an_error_not_a_crash() {
        let dir = std::env::temp_dir().join(format!("neri-view-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let w = |name: &str, bytes: &[u8]| {
            let p = dir.join(name);
            std::fs::write(&p, bytes).unwrap();
            p
        };
        assert!(load(&w("empty.png", b"")).is_err(), "an empty file");
        assert!(load(&w("text.jpg", b"this is not a picture")).is_err(), "text under a picture's name");
        let good = jpeg_with_orientation(64, 64, 1);
        let _ = load(&w("cut.jpg", &good[..good.len() / 2])); // a cut-off file must not panic (a partial picture is allowed)
        assert!(load(&dir.join("missing.png")).is_err(), "a missing file");
        let one = dir.join("one.png");
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(1, 1, image::Rgba([1, 2, 3, 255]))).save(&one).unwrap();
        let pic = load(&one).unwrap();
        assert_eq!((pic.w(), pic.h()), (1, 1));
        // a PNG saved under a .jpg name still opens: the content decides
        let named = dir.join("png-named.jpg");
        std::fs::copy(&one, &named).unwrap();
        assert!(load(&named).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // каждое расширение из EXTS открывается: список и фичи image в Cargo.toml не расходятся
    #[test]
    fn every_listed_extension_opens() {
        let dir = std::env::temp_dir().join(format!("neri-view-ext-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(4, 4, |x, y| image::Rgb([x as u8 * 60, y as u8 * 60, 90])));
        for ext in EXTS {
            let fmt = match *ext {
                "jpe" => image::ImageFormat::Jpeg,
                e => image::ImageFormat::from_extension(e).unwrap_or_else(|| panic!("{e}: unknown to image")),
            };
            let p = dir.join(format!("t.{ext}"));
            // в настоящем ICO PNG всегда с альфой: декодер другого не берёт
            let img = if fmt == image::ImageFormat::Ico { image::DynamicImage::ImageRgba8(img.to_rgba8()) } else { img.clone() };
            img.save_with_format(&p, fmt).unwrap_or_else(|e| panic!("{ext}: {e}"));
            if let Err(e) = load(&p) { panic!("{ext} does not open: {e}") }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
