// neri-view — просмотрщик картинок шелла neri: мгновенно открывается, листает папку, честные
// пиксели при увеличении, поворот/отражение/кадрирование, сохранение через диалог neri-files.
//
//   neri-view [ФАЙЛ|ПАПКА…]
//   neri-view shot [-o ПАПКА] [--lang en]    снимки окна в PNG без Wayland

mod setup;
mod app;
mod i18n;
mod exif;
mod pic;
mod strip;
mod view;

pub use neri_px::{font, gfx, icons, look, paths, theme, ui};

use std::path::PathBuf;

fn main() {
    neri_px::paths::migrate_legacy();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(c) = neri_px::install::dispatch(&setup::SPEC, &args) {
        std::process::exit(c);
    }
    match args.first().map(|s| s.as_str()) {
        Some("--version") => {
            println!("neri-view {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        Some("-h") | Some("--help") => {
            println!("neri-view [FILE|DIR…] | install | uninstall | deps | shot [-o DIR] [--lang en]");
            return;
        }
        Some("shot") => std::process::exit(shot(&args[1..])),
        _ => {}
    }
    // через 15 с старт позади и окно открыто: код старта — из памяти (neri_px::shed_code)
    neri_px::shed_code_later(15);
    let look = look::Look::load("view");
    neri_px::motion::set_enabled(look.motion.enabled);
    i18n::set(&look.lang);
    let paths: Vec<PathBuf> = args.iter().filter(|a| !a.starts_with('-')).map(|a| icons::uri_path(a).unwrap_or_else(|| PathBuf::from(a))).map(|p| if p.is_relative() { std::env::current_dir().unwrap_or_default().join(p) } else { p }).collect();
    // несколько файлов — листаем их; один — его папку; папка — её картинки
    let (list, idx) = match paths.len() {
        0 => (pic::siblings(&std::env::current_dir().unwrap_or_default()), 0),
        1 => {
            let p = &paths[0];
            let l = pic::siblings(p);
            if p.is_dir() {
                (l, 0)
            } else {
                let i = l.iter().position(|x| x == p);
                match i {
                    Some(i) => (l, i),
                    None => (vec![p.clone()], 0),
                }
            }
        }
        _ => (paths.clone(), 0),
    };
    app::run(view::V::new(look, list, idx));
}

/// offscreen-снимки: шахматка-картинка, панели, кадрирование, сведения
fn shot(args: &[String]) -> i32 {
    let mut out = PathBuf::from("shots");
    let mut lang = String::new();
    let mut mode: Option<bool> = None;
    let mut scale = 1.0f32;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-o" => out = it.next().map(PathBuf::from).unwrap_or(out),
            "--lang" => lang = it.next().cloned().unwrap_or_default(),
            "--theme" => mode = it.next().map(|m| m == "light"),
            "--scale" => scale = it.next().and_then(|v| v.parse().ok()).unwrap_or(1.0),
            _ => {}
        }
    }
    let mut look = look::Look::load_mode("view", mode);
    std::env::set_var("NERI_FROZEN_NOW", "1");
    look.animations = false;
    look.motion = neri_px::motion::Motion::off();
    neri_px::motion::set_enabled(false);
    if !lang.is_empty() {
        look.lang = lang.clone();
    }
    i18n::set(&look.lang);
    // русская надпись без перевода — ошибка на любом языке, кроме русского; `--fit`: надписи, которым тесно
    let audit = !matches!(neri_px::i18n::normalize(&lang), "ru" | "");
    i18n::audit(audit);
    neri_px::gfx::watch_text(args.iter().any(|a| a == "--fit"));
    let _ = std::fs::create_dir_all(&out);
    let dir = std::env::temp_dir().join(format!("neri-view-shot-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    // картинка: пиксель-арт 48×32 в палитре
    let t = look.theme;
    let mut img = image::RgbaImage::new(48, 32);
    for (x, y, p) in img.enumerate_pixels_mut() {
        let c = if (x / 6 + y / 6) % 2 == 0 { t.red } else { t.surface_hi };
        let c = if (x as i32 - 24).pow(2) + (y as i32 - 16).pow(2) < 80 { t.ember } else { c };
        *p = image::Rgba([(c.0 >> 16) as u8, (c.0 >> 8) as u8, c.0 as u8, 255]);
    }
    let f = dir.join("pixel-art.png");
    let _ = img.save(&f);
    let _ = img.save(dir.join("second.png"));
    // ещё несколько для ленты: разные пропорции
    for (i, (w, h)) in [(80u32, 40u32), (30, 50), (64, 64), (100, 30), (48, 32)].iter().enumerate() {
        let mut im = image::RgbaImage::new(*w, *h);
        for (x, y, p) in im.enumerate_pixels_mut() {
            let c = if (x / 5 + y / 5) % 2 == 0 { t.ember } else { t.surface_hi };
            *p = image::Rgba([(c.0 >> 16) as u8, (c.0 >> 8) as u8, c.0 as u8, 255]);
        }
        let _ = im.save(dir.join(format!("more{i}.png")));
    }
    let mut fonts = font::Fonts::with(look.font("view"));
    let mut ic = icons::Icons::new("");
    let mut bad = 0;
    for target in ["view", "zoom", "crop", "info", "strip", "compare", "empty", "error", "loading", "confirm"] {
        let list = if target == "empty" { vec![] } else { pic::siblings(&f) };
        let mut v = view::V::new(look.clone(), list, 0);
        v.idx = v.list.iter().position(|x| x == &f).unwrap_or(0);
        if target == "error" {
            v.errs.insert(f.clone(), "картинка повреждена или обрезана".into());
        }
        if let (false, Ok(mut p)) = (matches!(target, "empty" | "error" | "loading"), pic::load(&f)) {
            p.edited = target == "confirm";
            if target == "info" {
                // самая длинная подпись из тех, что бывают, — чтобы `--fit` проверил ширину
                p.exif = exif::Exif { camera: "Canon EOS R5 Mark II".into(), taken: "2026.12.09  10:20:30".into(), shot: "1/8000 s · f/22 · ISO 12800".into(), focal: "200 mm".into() };
            }
            v.cache.insert(f.clone(), std::rc::Rc::new(p));
        }
        v.w = 1000;
        v.h = 640;
        v.reset_view();
        v.ptr = Some((500.0, 600.0));
        match target {
            "zoom" => v.set_zoom(24.0),
            "crop" => {
                v.cropping = true;
                v.crop = Some((8.0, 6.0, 40.0, 26.0));
            }
            "info" => v.info = true,
            "confirm" => {
                v.btn("save");
            }
            "compare" => {
                v.cmp = true;
                if let Ok(p) = pic::load(&v.list[(v.idx + 1) % v.list.len()]) {
                    let k = v.list[(v.idx + 1) % v.list.len()].clone();
                    v.cache.insert(k, std::rc::Rc::new(p));
                }
            }
            "strip" => {
                v.strip = true;
                v.thumbs_wanted().into_iter().for_each(|p| {
                    let _ = v.thumbs.request(&p);
                    v.on_thumb(p.clone(), pic::thumb(&p, strip::TH as u32).ok());
                });
            }
            _ => {}
        }
        let (w, h) = (v.w, v.h);
        let (pw, ph) = neri_px::gfx::phys(w, h, scale as f64);
        let mut buf = vec![0u32; (pw * ph) as usize];
        {
            let mut ui = view::Ui { cv: gfx::Canvas::scaled(&mut buf, w, h, scale), f: &mut fonts, ic: &mut ic, t: look.theme, zones: vec![], ptr: v.ptr, down: false, anim: false, blink: true, tr: i18n::tr };
            view::draw(&mut ui, &v, w, h);
        }
        let mut rgba = Vec::with_capacity(buf.len() * 4);
        for p in &buf {
            rgba.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, *p as u8, 255]);
        }
        let path = out.join(format!("{target}.png"));
        let _ = image::save_buffer(&path, &rgba, pw as u32, ph as u32, image::ColorType::Rgba8);
        println!("{}", path.display());
        for p in neri_px::gfx::fit_report() {
            println!("  layout [{target}]: {p}");
            bad = 1;
        }
        if audit {
            for m in i18n::take_missed() {
                println!("  untranslated [{target}]: {m}");
                bad = 1;
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    bad
}
