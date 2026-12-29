//! Низькорівнева графіка: заокруглені прямокутники, текст, іконки, розмиття.

use ab_glyph::{point, Font, FontArc, PxScale, ScaleFont};
use resvg::tiny_skia::{Paint, Path, PathBuilder, Pixmap, PixmapMut, Transform};
use std::process::Command;

pub type Rgba = [u8; 4];

pub fn paint(c: Rgba) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(c[0], c[1], c[2], c[3]);
    p.anti_alias = true;
    p
}

pub fn rrect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Path {
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    let k = 0.5523 * r;
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish().unwrap()
}

pub fn circle(cx: f32, cy: f32, r: f32) -> Path {
    PathBuilder::from_circle(cx, cy, r.max(0.1)).unwrap()
}

/// Змішування одного пікселя (premultiplied RGBA) з покриттям `a` (0..1).
#[inline]
pub fn blend_px(data: &mut [u8], idx: usize, c: Rgba, a: f32) {
    let a = (a * c[3] as f32 / 255.0).clamp(0.0, 1.0);
    if a <= 0.0 {
        return;
    }
    let inv = 1.0 - a;
    for ch in 0..3 {
        data[idx + ch] = (c[ch] as f32 * a + data[idx + ch] as f32 * inv + 0.5) as u8;
    }
    data[idx + 3] = (255.0 * a + data[idx + 3] as f32 * inv + 0.5) as u8;
}

// ---------- шрифти ----------

pub struct Fonts {
    pub regular: FontArc,
    pub medium: FontArc,
}

fn fc_file(pattern: &str) -> Option<Vec<u8>> {
    let out = Command::new("fc-match").args(["-f", "%{file}", pattern]).output().ok()?;
    let path = String::from_utf8(out.stdout).ok()?;
    std::fs::read(path.trim()).ok()
}

impl Fonts {
    pub fn load() -> Fonts {
        let load = |pats: &[&str]| -> FontArc {
            for p in pats {
                if let Some(bytes) = fc_file(p) {
                    if let Ok(f) = FontArc::try_from_vec(bytes) {
                        return f;
                    }
                }
            }
            crate::output::fail(
                "не знайдено жодного шрифту. Встановіть fontconfig і будь-який TTF/OTF-шрифт.",
                "no usable font found. Install fontconfig and any TTF/OTF font.",
            )
        };
        std::thread::scope(|s| {
            let medium = s.spawn(|| load(&["Fira Sans:style=Medium", "Fira Sans:weight=medium", "sans-serif:bold"]));
            Fonts { regular: load(&["Fira Sans:style=Regular", "sans-serif"]), medium: medium.join().unwrap() }
        })
    }
}

pub fn text_width(font: &FontArc, size: f32, s: &str) -> f32 {
    let sf = font.as_scaled(PxScale::from(size));
    let mut w = 0.0;
    let mut prev = None;
    for ch in s.chars() {
        let id = sf.glyph_id(ch);
        if let Some(p) = prev {
            w += sf.kern(p, id);
        }
        w += sf.h_advance(id);
        prev = Some(id);
    }
    w
}

/// Малює рядок тексту; `y` — базова лінія. Повертає ширину.
pub fn draw_text(pm: &mut PixmapMut, font: &FontArc, size: f32, x: f32, y: f32, c: Rgba, s: &str) -> f32 {
    let (w, h) = (pm.width() as i32, pm.height() as i32);
    let data = pm.data_mut();
    let sf = font.as_scaled(PxScale::from(size));
    let mut caret = x;
    let mut prev = None;
    for ch in s.chars() {
        let id = sf.glyph_id(ch);
        if let Some(p) = prev {
            caret += sf.kern(p, id);
        }
        let g = id.with_scale_and_position(PxScale::from(size), point(caret, y));
        if let Some(og) = font.outline_glyph(g) {
            let b = og.px_bounds();
            og.draw(|gx, gy, cov| {
                let px = b.min.x as i32 + gx as i32;
                let py = b.min.y as i32 + gy as i32;
                if px >= 0 && py >= 0 && px < w && py < h {
                    blend_px(data, ((py * w + px) * 4) as usize, c, cov);
                }
            });
        }
        caret += sf.h_advance(id);
        prev = Some(id);
    }
    caret - x
}

// ---------- іконки (Lucide, stroke 1.75) ----------

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Icon {
    Move,
    Pen,
    Line,
    Arrow,
    Rect,
    Marker,
    Text,
    Pixel,
    Undo,
    Save,
    Copy,
    Close,
}

fn icon_svg(i: Icon) -> &'static str {
    match i {
        Icon::Move => r#"<path d="M5 9l-3 3 3 3M9 5l3-3 3 3M15 19l-3 3-3-3M19 9l3 3-3 3M2 12h20M12 2v20"/>"#,
        Icon::Pen => r#"<path d="M21.174 6.812a1 1 0 0 0-3.986-3.987L3.842 16.174a2 2 0 0 0-.5.83l-1.321 4.352a.5.5 0 0 0 .623.622l4.353-1.32a2 2 0 0 0 .83-.497z"/><path d="m15 5 4 4"/>"#,
        Icon::Line => r#"<path d="M5 19 19 5"/>"#,
        Icon::Arrow => r#"<path d="M7 17 17 7"/><path d="M7 7h10v10"/>"#,
        Icon::Rect => r#"<rect width="18" height="18" x="3" y="3" rx="2"/>"#,
        Icon::Marker => r#"<path d="m9 11-6 6v3h9l3-3"/><path d="m22 12-4.6 4.6a2 2 0 0 1-2.8 0l-5.2-5.2a2 2 0 0 1 0-2.8L14 4"/>"#,
        Icon::Text => r#"<path d="M12 4v16"/><path d="M4 7V5a1 1 0 0 1 1-1h14a1 1 0 0 1 1 1v2"/><path d="M9 20h6"/>"#,
        Icon::Pixel => r#"<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M3 9h18M3 15h18M9 3v18M15 3v18"/>"#,
        Icon::Undo => r#"<path d="M9 14 4 9l5-5"/><path d="M4 9h10.5a5.5 5.5 0 0 1 5.5 5.5 5.5 5.5 0 0 1-5.5 5.5H11"/>"#,
        Icon::Save => r#"<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><path d="m7 10 5 5 5-5"/><path d="M12 15V3"/>"#,
        Icon::Copy => r#"<rect width="14" height="14" x="8" y="8" rx="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/>"#,
        Icon::Close => r#"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"#,
    }
}

pub fn render_icon(i: Icon, size: u32, c: Rgba) -> Pixmap {
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="{size}" height="{size}" fill="none" stroke="#{:02x}{:02x}{:02x}" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round">{}</svg>"##,
        c[0], c[1], c[2], icon_svg(i)
    );
    let tree = resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default()).expect("icon svg");
    // width/height у SVG уже задають потрібний розмір, додатковий масштаб не потрібен
    let mut pm = Pixmap::new(size, size).unwrap();
    resvg::render(&tree, Transform::identity(), &mut pm.as_mut());
    pm
}

// ---------- обробка зображень ----------

/// Скільки потоків варто брати для повноекранних проходів.
pub fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get()).min(8)
}

/// Ділить буфер на горизонтальні смуги й обробляє їх паралельно: `f(перший рядок, смуга)`.
pub fn par_rows<T: Send>(data: &mut [T], row: usize, f: impl Fn(usize, &mut [T]) + Sync) {
    let rows = data.len() / row;
    let step = rows.div_ceil(threads()).max(1);
    std::thread::scope(|s| {
        for (i, chunk) in data.chunks_mut(step * row).enumerate() {
            let f = &f;
            s.spawn(move || f(i * step, chunk));
        }
    });
}

/// Один прохід «коробкового» розмиття вздовж рядків ковзною сумою.
fn box_rows(src: &[[u16; 3]], dst: &mut [[u16; 3]], w: usize, h: usize, r: usize) {
    let n = (2 * r + 1) as u32;
    for y in 0..h {
        let row = &src[y * w..(y + 1) * w];
        let at = |i: isize| row[i.clamp(0, w as isize - 1) as usize];
        let mut acc = [0u32; 3];
        for d in -(r as isize)..=r as isize {
            let p = at(d);
            for c in 0..3 {
                acc[c] += p[c] as u32;
            }
        }
        for x in 0..w {
            // транспонуємо одразу: другий прохід знову піде вздовж рядків
            dst[x * h + y] = [(acc[0] / n) as u16, (acc[1] / n) as u16, (acc[2] / n) as u16];
            let (add, sub) = (at((x + r + 1) as isize), at(x as isize - r as isize));
            for c in 0..3 {
                acc[c] = acc[c] + add[c] as u32 - sub[c] as u32;
            }
        }
    }
}

/// Зменшити в `f` разів і розмити — основа «матового скла».
pub fn blur_small(src: &Pixmap, f: u32) -> Pixmap {
    let (sw, sh) = (src.width() as usize, src.height() as usize);
    let f = f as usize;
    let (w, h) = ((sw / f).max(1), (sh / f).max(1));
    let s = src.data();
    // 8 біт кольору + 8 біт дробу, щоб повторні ділення не темнили картинку
    let mut buf = vec![[0u16; 3]; w * h];
    par_rows(&mut buf, w, |y0, rows| {
        for (dy, row) in rows.chunks_exact_mut(w).enumerate() {
            let y = y0 + dy;
            for (x, out) in row.iter_mut().enumerate() {
                let (xa, xb) = (x * f, ((x + 1) * f).min(sw));
                let mut acc = [0u32; 3];
                let mut n = 0u32;
                for yy in (y * f)..((y + 1) * f).min(sh) {
                    for px in s[(yy * sw + xa) * 4..(yy * sw + xb) * 4].chunks_exact(4) {
                        acc[0] += px[0] as u32;
                        acc[1] += px[1] as u32;
                        acc[2] += px[2] as u32;
                    }
                    n += (xb - xa) as u32;
                }
                *out = acc.map(|v| (v * 256 / n.max(1)) as u16);
            }
        }
    });
    let mut tmp = buf.clone();
    for _ in 0..3 {
        box_rows(&buf, &mut tmp, w, h, 3);
        box_rows(&tmp, &mut buf, h, w, 3);
    }
    let mut out = Pixmap::new(w as u32, h as u32).unwrap();
    for (px, p) in out.data_mut().chunks_exact_mut(4).zip(&buf) {
        px.copy_from_slice(&[(p[0] >> 8) as u8, (p[1] >> 8) as u8, (p[2] >> 8) as u8, 255]);
    }
    out
}

/// Затемнена копія: 60 % яскравості.
pub fn dim(src: &Pixmap) -> Pixmap {
    let mut out = Pixmap::new(src.width(), src.height()).unwrap();
    let row = src.width() as usize * 4;
    let s = src.data();
    par_rows(out.data_mut(), row, |y, rows| {
        let from = &s[y * row..][..rows.len()];
        for (d, s) in rows.chunks_exact_mut(4).zip(from.chunks_exact(4)) {
            d[0] = ((s[0] as u16 * 154) >> 8) as u8;
            d[1] = ((s[1] as u16 * 154) >> 8) as u8;
            d[2] = ((s[2] as u16 * 154) >> 8) as u8;
            d[3] = 255;
        }
    });
    out
}

pub fn read_png(path: &str) -> Pixmap {
    let dec = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).expect("png")));
    let mut r = dec.read_info().unwrap();
    let mut buf = vec![0; r.output_buffer_size().unwrap()];
    let info = r.next_frame(&mut buf).unwrap();
    let (w, h) = (info.width, info.height);
    let mut pm = Pixmap::new(w, h).unwrap();
    let ch = info.color_type.samples();
    for (i, px) in pm.data_mut().chunks_exact_mut(4).enumerate() {
        let s = &buf[i * ch..];
        px[0] = s[0];
        px[1] = s[1];
        px[2] = s[2];
        px[3] = 255;
    }
    pm
}

/// PNG без альфа-каналу: знімок завжди непрозорий, а файл виходить меншим.
pub fn encode_png(pm: &Pixmap) -> Vec<u8> {
    let mut rgb = Vec::with_capacity(pm.data().len() / 4 * 3);
    for px in pm.data().chunks_exact(4) {
        rgb.extend_from_slice(&px[..3]);
    }
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, pm.width(), pm.height());
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::Fast);
    let mut w = enc.write_header().unwrap();
    w.write_image_data(&rgb).unwrap();
    w.finish().unwrap();
    out
}
