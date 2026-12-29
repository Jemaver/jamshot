//! Стан оверлею (виділення, інструменти, фігури), розкладка панелі, рендер і експорт.
//! Усі координати — у пікселях буфера конкретного монітора.

use crate::gfx::{self, circle, paint, rrect, Fonts, Icon, Rgba};
use crate::theme::Theme;
use resvg::tiny_skia::{
    FillRule, FilterQuality, LineCap, LineJoin, Paint, PathBuilder, Pattern, Pixmap, PixmapMut, Rect, SpreadMode,
    Stroke, Transform,
};
use std::collections::HashMap;

pub const PALETTE: [Rgba; 8] = [
    [0xFF, 0x5A, 0x5F, 255],
    [0xFF, 0x9F, 0x43, 255],
    [0xFF, 0xD2, 0x3F, 255],
    [0x3D, 0xDC, 0x84, 255],
    [0x63, 0xD0, 0xDF, 255],
    [0x7C, 0x8C, 0xFF, 255],
    [0xFF, 0xFF, 0xFF, 255],
    [0x1B, 0x1D, 0x21, 255],
];
pub const WIDTHS: [f32; 3] = [2.0, 4.0, 7.0];
const TEXT_SIZES: [f32; 3] = [18.0, 26.0, 38.0];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Move,
    Pen,
    Line,
    Arrow,
    Rect,
    Marker,
    Text,
    Pixel,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Item {
    Tool(Tool),
    Color,
    Undo,
    Save,
    Copy,
    Close,
    Sep,
}

pub const ITEMS: &[Item] = &[
    Item::Tool(Tool::Move),
    Item::Sep,
    Item::Tool(Tool::Pen),
    Item::Tool(Tool::Line),
    Item::Tool(Tool::Arrow),
    Item::Tool(Tool::Rect),
    Item::Tool(Tool::Marker),
    Item::Tool(Tool::Text),
    Item::Tool(Tool::Pixel),
    Item::Sep,
    Item::Color,
    Item::Undo,
    Item::Sep,
    Item::Save,
    Item::Copy,
    Item::Close,
];

fn item_icon(it: Item) -> Option<Icon> {
    Some(match it {
        Item::Tool(Tool::Move) => Icon::Move,
        Item::Tool(Tool::Pen) => Icon::Pen,
        Item::Tool(Tool::Line) => Icon::Line,
        Item::Tool(Tool::Arrow) => Icon::Arrow,
        Item::Tool(Tool::Rect) => Icon::Rect,
        Item::Tool(Tool::Marker) => Icon::Marker,
        Item::Tool(Tool::Text) => Icon::Text,
        Item::Tool(Tool::Pixel) => Icon::Pixel,
        Item::Undo => Icon::Undo,
        Item::Save => Icon::Save,
        Item::Copy => Icon::Copy,
        Item::Close => Icon::Close,
        _ => return None,
    })
}

/// Мова інтерфейсу: `JAMSHOT_LANG`, інакше `~/.config/jamshot/lang` (uk/en), інакше `LANG`.
pub fn ukrainian() -> bool {
    static UK: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *UK.get_or_init(|| {
        let lang = std::env::var("JAMSHOT_LANG")
            .ok()
            .or_else(|| std::fs::read_to_string(crate::output::config_dir().join("jamshot/lang")).ok())
            .or_else(|| std::env::var("LC_ALL").ok().filter(|v| !v.is_empty()))
            .or_else(|| std::env::var("LANG").ok())
            .unwrap_or_default();
        lang.trim().starts_with("uk")
    })
}

fn item_tip(it: Item) -> (&'static str, &'static str) {
    let uk = ukrainian();
    let t = |u: &'static str, e: &'static str| if uk { u } else { e };
    match it {
        Item::Tool(Tool::Move) => (t("Перемістити рамку", "Move selection"), "V"),
        Item::Tool(Tool::Pen) => (t("Олівець", "Pen"), "P"),
        Item::Tool(Tool::Line) => (t("Лінія", "Line"), "L"),
        Item::Tool(Tool::Arrow) => (t("Стрілка", "Arrow"), "A"),
        Item::Tool(Tool::Rect) => (t("Рамка", "Rectangle"), "R"),
        Item::Tool(Tool::Marker) => (t("Маркер", "Highlighter"), "M"),
        Item::Tool(Tool::Text) => (t("Текст", "Text"), "T"),
        Item::Tool(Tool::Pixel) => (t("Пікселі", "Pixelate"), "B"),
        Item::Color => (t("Колір і товщина", "Color & size"), "C"),
        Item::Undo => (t("Скасувати", "Undo"), "Ctrl Z"),
        Item::Save => (t("Зберегти", "Save"), "Ctrl S"),
        Item::Copy => (t("Копіювати", "Copy"), "Ctrl C"),
        Item::Close => (t("Закрити", "Close"), "Esc"),
        Item::Sep => ("", ""),
    }
}

pub type P = (f32, f32);

/// Як `f32::clamp`, але не панікує, коли місця замало (`lo > hi`): тоді перемагає `lo`.
fn fit(v: f32, lo: f32, hi: f32) -> f32 {
    v.min(hi).max(lo)
}

#[derive(Clone, Debug)]
pub enum Shape {
    Pen { pts: Vec<P>, c: Rgba, w: f32 },
    Marker { pts: Vec<P>, c: Rgba, w: f32 },
    Line { a: P, b: P, c: Rgba, w: f32 },
    Arrow { a: P, b: P, c: Rgba, w: f32 },
    Rect { a: P, b: P, c: Rgba, w: f32 },
    Text { pos: P, text: String, c: Rgba, size: f32 },
    Pixel { a: P, b: P, block: f32 },
}

#[derive(Clone, Copy, Debug)]
pub struct R {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl R {
    pub fn norm(&self) -> R {
        R { x0: self.x0.min(self.x1), y0: self.y0.min(self.y1), x1: self.x0.max(self.x1), y1: self.y0.max(self.y1) }
    }
    pub fn w(&self) -> f32 {
        self.x1 - self.x0
    }
    pub fn h(&self) -> f32 {
        self.y1 - self.y0
    }
    pub fn contains(&self, p: P) -> bool {
        p.0 >= self.x0 && p.0 <= self.x1 && p.1 >= self.y0 && p.1 <= self.y1
    }
    fn handles(&self) -> [P; 8] {
        let (cx, cy) = ((self.x0 + self.x1) / 2.0, (self.y0 + self.y1) / 2.0);
        [
            (self.x0, self.y0),
            (cx, self.y0),
            (self.x1, self.y0),
            (self.x1, cy),
            (self.x1, self.y1),
            (cx, self.y1),
            (self.x0, self.y1),
            (self.x0, cy),
        ]
    }
}

/// Прямокутник у цілих пікселях, `x1`/`y1` не включно.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Px {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl Px {
    fn around(r: &R, pad: f32, w: i32, h: i32) -> Px {
        Px {
            x0: ((r.x0 - pad).floor() as i32).clamp(0, w),
            y0: ((r.y0 - pad).floor() as i32).clamp(0, h),
            x1: ((r.x1 + pad).ceil() as i32).clamp(0, w),
            y1: ((r.y1 + pad).ceil() as i32).clamp(0, h),
        }
    }
    fn is_empty(&self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0
    }
    fn union(&self, o: &Px) -> Px {
        Px { x0: self.x0.min(o.x0), y0: self.y0.min(o.y0), x1: self.x1.max(o.x1), y1: self.y1.max(o.y1) }
    }
}

/// Що саме намальовано в кадрі. Порівнявши два таких описи, можна оновити лише змінені ділянки.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Painted {
    sel: Option<Px>,
    /// Версія «запечених» фігур: (ревізія, кількість).
    shapes: (u64, usize),
    /// Ділянки поверх основи: рамка, панель, підказки, фігура, яку саме малюють.
    over: Vec<Px>,
}

impl Painted {
    /// Нічого, крім затемненого знімка.
    pub fn is_blank(&self) -> bool {
        self.sel.is_none() && self.over.is_empty()
    }
    /// Ділянки, де основа кадру `self` відрізняється від `next` або закрита накладками.
    fn stale(&self, next: &Painted) -> Vec<Px> {
        let mut v = self.over.clone();
        if self.sel != next.sel || self.shapes != next.shapes {
            match (self.sel, next.sel) {
                (Some(a), Some(b)) => v.push(a.union(&b)),
                (a, b) => v.extend(a.or(b)),
            }
        }
        v
    }
    /// Пошкоджені ділянки при переході від кадру `self` до `next`.
    pub fn damage(&self, next: &Painted) -> Vec<Px> {
        let mut v = self.stale(next);
        v.extend(&next.over);
        v.retain(|r| !r.is_empty());
        v
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Drag {
    None,
    Selecting,
    Moving { dx: f32, dy: f32 },
    Resizing { h: usize },
    Drawing,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    None,
    Copy,
    Save,
    Exit,
    Redraw,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cursor {
    Crosshair,
    Default,
    Move,
    Text,
    Resize(usize),
}

pub struct Screen {
    pub orig: Pixmap,
    pub dimmed: Pixmap,
    pub blur: Pixmap,
    /// Знімок із завершеними фігурами; без фігур не створюється.
    baked: Option<Pixmap>,
    baked_ver: (u64, usize),
    /// Масштаб інтерфейсу (пікселі буфера на логічний піксель).
    pub k: f32,
}

impl Screen {
    pub fn new(orig: Pixmap, k: f32) -> Screen {
        let (dimmed, blur) = std::thread::scope(|s| {
            let blur = s.spawn(|| gfx::blur_small(&orig, 8));
            (gfx::dim(&orig), blur.join().unwrap())
        });
        Screen { orig, dimmed, blur, baked: None, baked_ver: (0, 0), k }
    }

    /// Домальовує нові фігури на копію знімка; після скасування збирає її наново.
    pub fn bake(&mut self, scene: &Scene, fonts: &Fonts) {
        let ver = (scene.rev, scene.shapes.len());
        if self.baked_ver == ver {
            return;
        }
        if ver.1 > 0 {
            let fresh = self.baked_ver.0 != ver.0 || self.baked_ver.1 == 0;
            let pm = match &mut self.baked {
                Some(pm) if fresh => {
                    pm.data_mut().copy_from_slice(self.orig.data());
                    pm
                }
                b => b.get_or_insert_with(|| self.orig.clone()),
            };
            for s in &scene.shapes[if fresh { 0 } else { self.baked_ver.1 }..] {
                draw_shape(&mut pm.as_mut(), s, &self.orig, fonts);
            }
        }
        self.baked_ver = ver;
    }

    /// Вміст виділення: знімок разом із завершеними фігурами.
    fn bright(&self) -> &Pixmap {
        match &self.baked {
            Some(pm) if self.baked_ver.1 > 0 => pm,
            _ => &self.orig,
        }
    }

    /// Повертає в `frame` основу кадру в межах `r`: усередині виділення яскраву, зовні затемнену.
    fn restore(&self, frame: &mut PixmapMut, r: Px, sel: Option<Px>, inside: bool) {
        if r.is_empty() {
            return;
        }
        let row = self.orig.width() as usize * 4;
        let (dim, bright) = (self.dimmed.data(), self.bright().data());
        let dst = frame.data_mut();
        for y in r.y0..r.y1 {
            let base = y as usize * row;
            let mut copy = |src: &[u8], a: i32, b: i32| {
                if b > a {
                    let (a, b) = (base + a as usize * 4, base + b as usize * 4);
                    dst[a..b].copy_from_slice(&src[a..b]);
                }
            };
            match sel.filter(|s| y >= s.y0 && y < s.y1) {
                Some(s) => {
                    copy(dim, r.x0, r.x1.min(s.x0));
                    if inside {
                        copy(bright, r.x0.max(s.x0), r.x1.min(s.x1));
                    }
                    copy(dim, r.x0.max(s.x1), r.x1);
                }
                None => copy(dim, r.x0, r.x1),
            }
        }
    }
    pub fn w(&self) -> f32 {
        self.orig.width() as f32
    }
    pub fn h(&self) -> f32 {
        self.orig.height() as f32
    }
}

pub struct Layout {
    pub bar: R,
    pub items: Vec<(Item, f32, f32)>, // item, x, width
    pub btn: f32,
    pub pop: Option<R>,
    pub bar_below: bool,
}

pub struct Icons {
    cache: HashMap<(Icon, u8), Pixmap>,
}

impl Icons {
    pub fn for_scale(theme: &Theme, k: f32) -> Icons {
        let size = (18.0 * k).round().max(1.0) as u32;
        let mut cache = HashMap::new();
        let all = [
            Icon::Move, Icon::Pen, Icon::Line, Icon::Arrow, Icon::Rect, Icon::Marker, Icon::Text, Icon::Pixel,
            Icon::Undo, Icon::Save, Icon::Copy, Icon::Close,
        ];
        for i in all {
            cache.insert((i, 0), gfx::render_icon(i, size, theme.ink_dim()));
            cache.insert((i, 1), gfx::render_icon(i, size, theme.ink()));
            cache.insert((i, 2), gfx::render_icon(i, size, theme.on_accent()));
        }
        Icons { cache }
    }
    fn get(&self, i: Icon, v: u8) -> &Pixmap {
        &self.cache[&(i, v)]
    }
}

pub struct TextEdit {
    pub pos: P,
    pub text: String,
    /// Масштаб монітора, на якому набирають текст.
    k: f32,
}

/// Стан до початку нового виділення: випадковий клік повз рамку не має нічого стирати.
struct Backup {
    sel: Option<R>,
    sel_out: usize,
    tool: Tool,
    shapes: Vec<Shape>,
    redo: Vec<Shape>,
}

pub struct Scene {
    pub sel: Option<R>,
    pub sel_out: usize,
    pub tool: Tool,
    pub color: usize,
    pub width: usize,
    pub shapes: Vec<Shape>,
    redo: Vec<Shape>,
    /// Зростає, коли зі списку фігур щось зникає або список підмінюють.
    rev: u64,
    backup: Option<Backup>,
    /// Затиснутий Shift вирівнює лінії до 45° і робить прямокутники квадратними.
    pub shift: bool,
    scroll_acc: f64,
    pop_hover: Option<usize>,
    pub drawing: Option<Shape>,
    pub text_edit: Option<TextEdit>,
    pub drag: Drag,
    pub popover: bool,
    pub hover: Option<usize>,
    pub tooltip: bool,
    pub cursor_out: usize,
}

impl Scene {
    pub fn new() -> Scene {
        Scene {
            sel: None,
            sel_out: 0,
            tool: Tool::Move,
            color: 0,
            width: 1,
            shapes: vec![],
            redo: vec![],
            rev: 0,
            backup: None,
            shift: false,
            scroll_acc: 0.0,
            pop_hover: None,
            drawing: None,
            text_edit: None,
            drag: Drag::None,
            popover: false,
            hover: None,
            tooltip: false,
            cursor_out: 0,
        }
    }

    fn col(&self) -> Rgba {
        PALETTE[self.color]
    }

    fn text_size(&self, k: f32) -> f32 {
        TEXT_SIZES[self.width] * k
    }

    // ---------- розкладка ----------

    pub fn layout(&self, sw: f32, sh: f32, k: f32) -> Option<Layout> {
        let sel = self.sel?.norm();
        let (btn, gap, pad, sep) = (36.0 * k, 2.0 * k, 5.0 * k, 11.0 * k);
        let mut items = vec![];
        let mut x = pad;
        for (i, it) in ITEMS.iter().enumerate() {
            if i > 0 {
                x += gap;
            }
            let w = if *it == Item::Sep { sep } else { btn };
            items.push((*it, x, w));
            x += w;
        }
        let bw = x + pad;
        let bh = btn + pad * 2.0;
        let m = 8.0 * k;
        let off = 12.0 * k;
        let bx = fit(sel.x1 - bw, m, sw - bw - m);
        let mut by = sel.y1 + off;
        let mut below = true;
        if by + bh > sh - m {
            by = sel.y0 - off - bh;
            below = false;
            if by < m {
                by = sel.y1 - bh - off;
            }
        }
        for it in items.iter_mut() {
            it.1 += bx;
        }
        let bar = R { x0: bx, y0: by, x1: bx + bw, y1: by + bh };
        let pop = if self.popover {
            let cx = items.iter().find(|i| i.0 == Item::Color).map(|i| i.1).unwrap_or(bx);
            let (pw, ph) = (236.0 * k, 90.0 * k);
            let px = fit(cx - 10.0 * k, m, sw - pw - m);
            let mut py = bar.y1 + 8.0 * k;
            if py + ph > sh - m {
                py = bar.y0 - 8.0 * k - ph;
            }
            Some(R { x0: px, y0: py, x1: px + pw, y1: py + ph })
        } else {
            None
        };
        Some(Layout { bar, items, btn, pop, bar_below: below })
    }

    fn pop_targets(pop: &R, k: f32) -> (Vec<R>, Vec<R>) {
        let mut sw = vec![];
        for i in 0..8 {
            let x = pop.x0 + 10.0 * k + i as f32 * 28.0 * k;
            sw.push(R { x0: x, y0: pop.y0 + 10.0 * k, x1: x + 20.0 * k, y1: pop.y0 + 30.0 * k });
        }
        let mut wd = vec![];
        let cw = (pop.w() - 20.0 * k - 12.0 * k) / 3.0;
        for i in 0..3 {
            let x = pop.x0 + 10.0 * k + i as f32 * (cw + 6.0 * k);
            wd.push(R { x0: x, y0: pop.y0 + 46.0 * k, x1: x + cw, y1: pop.y0 + 80.0 * k });
        }
        (sw, wd)
    }

    fn hit_handle(&self, p: P, k: f32) -> Option<usize> {
        let s = self.sel?.norm();
        s.handles().iter().position(|h| (h.0 - p.0).hypot(h.1 - p.1) <= 9.0 * k)
    }

    fn toolbar_visible(&self) -> bool {
        self.sel.is_some() && !matches!(self.drag, Drag::Selecting)
    }

    pub fn hit_toolbar(&self, o: usize, p: P, sw: f32, sh: f32, k: f32) -> Option<usize> {
        if o != self.sel_out || !self.toolbar_visible() {
            return None;
        }
        let l = self.layout(sw, sh, k)?;
        if !l.bar.contains(p) {
            return None;
        }
        l.items.iter().position(|(it, x, w)| *it != Item::Sep && p.0 >= *x && p.0 <= x + w)
    }

    fn on_bar(&self, o: usize, p: P, sw: f32, sh: f32, k: f32) -> bool {
        o == self.sel_out && self.toolbar_visible() && self.layout(sw, sh, k).is_some_and(|l| l.bar.contains(p))
    }

    pub fn cursor_kind(&self, o: usize, p: P, sw: f32, sh: f32, k: f32) -> Cursor {
        if o == self.sel_out && self.toolbar_visible() {
            if let Some(l) = self.layout(sw, sh, k) {
                if l.bar.contains(p) || l.pop.is_some_and(|r| r.contains(p)) {
                    return Cursor::Default;
                }
            }
        }
        match self.drag {
            Drag::Moving { .. } => return Cursor::Move,
            Drag::Resizing { h } => return Cursor::Resize(h),
            Drag::Selecting | Drag::Drawing => return Cursor::Crosshair,
            Drag::None => {}
        }
        if o == self.sel_out {
            if let Some(h) = self.hit_handle(p, k) {
                return Cursor::Resize(h);
            }
            if let Some(s) = self.sel {
                if s.norm().contains(p) {
                    return match self.tool {
                        Tool::Move => Cursor::Move,
                        Tool::Text => Cursor::Text,
                        _ => Cursor::Crosshair,
                    };
                }
            }
        }
        Cursor::Crosshair
    }

    // ---------- дії ----------

    /// Чи набирають зараз текст.
    pub fn editing(&mut self) -> Option<&mut String> {
        self.text_edit.as_mut().map(|t| &mut t.text)
    }

    fn add_shape(&mut self, s: Shape) {
        self.redo.clear();
        self.shapes.push(s);
    }

    pub fn commit_text(&mut self) {
        if let Some(t) = self.text_edit.take() {
            if !t.text.trim().is_empty() {
                self.add_shape(Shape::Text { pos: t.pos, text: t.text, c: self.col(), size: self.text_size(t.k) });
            }
        }
    }

    pub fn undo(&mut self) {
        if self.text_edit.take().is_none() {
            if let Some(s) = self.shapes.pop() {
                self.redo.push(s);
                self.rev += 1;
            }
        }
    }

    pub fn redo(&mut self) {
        self.shapes.extend(self.redo.pop());
    }

    pub fn set_tool(&mut self, t: Tool) {
        self.commit_text();
        self.tool = t;
    }

    /// Курсор пішов із поверхні: підсвічування та підказка більше не потрібні.
    pub fn leave(&mut self) -> Action {
        self.tooltip = false;
        if self.hover.take().is_some() | self.pop_hover.take().is_some() { Action::Redraw } else { Action::None }
    }

    pub fn press(&mut self, o: usize, p: P, sw: f32, sh: f32, k: f32) -> Action {
        self.cursor_out = o;
        self.tooltip = false;
        if !matches!(self.drag, Drag::None) {
            return Action::None;
        }
        // поповер кольору
        if self.popover && o == self.sel_out {
            if let Some(pop) = self.layout(sw, sh, k).and_then(|l| l.pop) {
                if pop.contains(p) {
                    let (sws, wds) = Self::pop_targets(&pop, k);
                    if let Some(i) = sws.iter().position(|r| r.contains(p)) {
                        self.color = i;
                    }
                    if let Some(i) = wds.iter().position(|r| r.contains(p)) {
                        self.width = i;
                    }
                    return Action::Redraw;
                }
            }
        }
        // панель
        if let Some(i) = self.hit_toolbar(o, p, sw, sh, k) {
            let it = ITEMS[i];
            if it != Item::Color {
                self.popover = false;
            }
            return match it {
                Item::Tool(t) => {
                    self.set_tool(t);
                    Action::Redraw
                }
                Item::Color => {
                    self.popover = !self.popover;
                    Action::Redraw
                }
                Item::Undo => {
                    self.undo();
                    Action::Redraw
                }
                Item::Save => Action::Save,
                Item::Copy => Action::Copy,
                Item::Close => Action::Exit,
                Item::Sep => Action::None,
            };
        }
        if self.popover {
            self.popover = false;
            return Action::Redraw;
        }
        // проміжки між кнопками — теж панель, а не місце для малювання
        if self.on_bar(o, p, sw, sh, k) {
            return Action::None;
        }
        self.commit_text();

        let same = self.sel.is_some() && o == self.sel_out;
        if same {
            if let Some(h) = self.hit_handle(p, k) {
                self.sel = self.sel.map(|s| s.norm());
                self.drag = Drag::Resizing { h };
                return Action::Redraw;
            }
            let s = self.sel.unwrap().norm();
            match self.tool {
                Tool::Move => {
                    if s.contains(p) {
                        self.drag = Drag::Moving { dx: p.0 - s.x0, dy: p.1 - s.y0 };
                        return Action::Redraw;
                    }
                }
                Tool::Text => {
                    if s.contains(p) {
                        self.text_edit = Some(TextEdit { pos: p, text: String::new(), k });
                    }
                    return Action::Redraw;
                }
                t => {
                    let (c, w) = (self.col(), WIDTHS[self.width] * k);
                    self.drawing = Some(match t {
                        Tool::Pen => Shape::Pen { pts: vec![p], c, w },
                        Tool::Marker => Shape::Marker { pts: vec![p], c, w: w * 3.0 + 10.0 * k },
                        Tool::Line => Shape::Line { a: p, b: p, c, w },
                        Tool::Arrow => Shape::Arrow { a: p, b: p, c, w },
                        Tool::Rect => Shape::Rect { a: p, b: p, c, w },
                        _ => Shape::Pixel { a: p, b: p, block: (12.0 * k).round().max(4.0) },
                    });
                    self.drag = Drag::Drawing;
                    return Action::Redraw;
                }
            }
        }
        // нове виділення
        let mut old = Backup { sel: self.sel, sel_out: self.sel_out, tool: self.tool, shapes: vec![], redo: vec![] };
        if !same {
            old.shapes = std::mem::take(&mut self.shapes);
            old.redo = std::mem::take(&mut self.redo);
            self.rev += 1;
            self.tool = Tool::Move;
        }
        self.backup = Some(old);
        self.sel = Some(R { x0: p.0, y0: p.1, x1: p.0, y1: p.1 });
        self.sel_out = o;
        self.drag = Drag::Selecting;
        Action::Redraw
    }

    pub fn motion(&mut self, o: usize, p: P, sw: f32, sh: f32, k: f32) -> Action {
        self.cursor_out = o;
        let cl = |p: P| (p.0.clamp(0.0, sw), p.1.clamp(0.0, sh));
        match self.drag {
            Drag::Selecting if o == self.sel_out => {
                let q = cl(p);
                if let Some(s) = self.sel.as_mut() {
                    s.x1 = q.0;
                    s.y1 = q.1;
                }
                Action::Redraw
            }
            Drag::Moving { dx, dy } if o == self.sel_out => {
                if let Some(s) = self.sel.as_mut() {
                    let (w, h) = (s.w(), s.h());
                    s.x0 = fit(p.0 - dx, 0.0, sw - w);
                    s.y0 = fit(p.1 - dy, 0.0, sh - h);
                    s.x1 = s.x0 + w;
                    s.y1 = s.y0 + h;
                }
                Action::Redraw
            }
            Drag::Resizing { h } if o == self.sel_out => {
                let q = cl(p);
                if let Some(s) = self.sel.as_mut() {
                    if matches!(h, 0 | 6 | 7) {
                        s.x0 = q.0;
                    }
                    if matches!(h, 2..=4) {
                        s.x1 = q.0;
                    }
                    if matches!(h, 0..=2) {
                        s.y0 = q.1;
                    }
                    if matches!(h, 4..=6) {
                        s.y1 = q.1;
                    }
                }
                Action::Redraw
            }
            Drag::Drawing if o == self.sel_out => {
                let shift = self.shift;
                match self.drawing.as_mut() {
                    Some(Shape::Pen { pts, .. }) | Some(Shape::Marker { pts, .. }) => {
                        let l = *pts.last().unwrap();
                        if (l.0 - p.0).hypot(l.1 - p.1) >= 1.0 {
                            pts.push(p);
                        }
                    }
                    Some(Shape::Line { a, b, .. }) | Some(Shape::Arrow { a, b, .. }) => {
                        *b = if shift { snap_angle(*a, p) } else { p }
                    }
                    Some(Shape::Rect { a, b, .. }) | Some(Shape::Pixel { a, b, .. }) => {
                        *b = if shift { snap_square(*a, p) } else { p }
                    }
                    _ => {}
                }
                Action::Redraw
            }
            _ => {
                let hv = self.hit_toolbar(o, p, sw, sh, k);
                let pop = if o == self.sel_out && self.popover { self.layout(sw, sh, k).and_then(|l| l.pop) } else { None };
                let ph = pop.and_then(|r| Self::pop_targets(&r, k).1.iter().position(|w| w.contains(p)));
                if hv != self.hover || ph != self.pop_hover {
                    if hv != self.hover {
                        self.tooltip = false;
                    }
                    self.hover = hv;
                    self.pop_hover = ph;
                    Action::Redraw
                } else {
                    Action::None
                }
            }
        }
    }

    pub fn release(&mut self, k: f32) -> Action {
        let drag = std::mem::replace(&mut self.drag, Drag::None);
        match drag {
            Drag::Selecting => {
                let old = self.backup.take();
                self.sel = self.sel.map(|s| s.norm()).filter(|s| s.w() >= 3.0 * k && s.h() >= 3.0 * k);
                if let (None, Some(old)) = (self.sel, old) {
                    if old.sel_out != self.sel_out {
                        self.shapes = old.shapes;
                        self.redo = old.redo;
                        self.rev += 1;
                    }
                    self.sel = old.sel;
                    self.sel_out = old.sel_out;
                    self.tool = old.tool;
                }
            }
            Drag::Moving { .. } | Drag::Resizing { .. } => self.sel = self.sel.map(|s| s.norm()),
            Drag::Drawing => {
                if let Some(sh) = self.drawing.take() {
                    let keep = match &sh {
                        Shape::Line { a, b, .. } | Shape::Arrow { a, b, .. } => (a.0 - b.0).hypot(a.1 - b.1) > 3.0,
                        Shape::Rect { a, b, .. } | Shape::Pixel { a, b, .. } => {
                            (a.0 - b.0).abs() > 2.0 && (a.1 - b.1).abs() > 2.0
                        }
                        _ => true,
                    };
                    // фігура цілком поза рамкою не потрапить у знімок, тож не засмічує історію
                    let seen = self.sel.is_some_and(|s| overlaps(&s.norm(), &shape_bounds(&sh, None)));
                    if keep && seen {
                        self.add_shape(sh);
                    }
                }
            }
            Drag::None => return Action::None,
        }
        Action::Redraw
    }

    /// Прокрутка в «клацаннях» колеса; дробові кроки тачпада накопичуються.
    pub fn scroll(&mut self, steps: f64) -> Action {
        if self.sel.is_none() || steps == 0.0 {
            return Action::None;
        }
        if self.scroll_acc * steps < 0.0 {
            self.scroll_acc = 0.0;
        }
        self.scroll_acc += steps;
        let n = self.scroll_acc.trunc();
        self.scroll_acc -= n;
        let width = (self.width as f64 - n).clamp(0.0, (WIDTHS.len() - 1) as f64) as usize;
        if width == self.width {
            return Action::None;
        }
        self.width = width;
        Action::Redraw
    }

    // ---------- рендер ----------

    /// Малює кадр поверх `prev` — опису того, що вже лежить у цьому буфері (`None` — буфер порожній).
    /// Перед викликом фігури мають бути запечені через [`Screen::bake`].
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &self,
        o: usize,
        scr: &Screen,
        theme: &Theme,
        icons: &Icons,
        fonts: &Fonts,
        frame: &mut PixmapMut,
        prev: Option<&Painted>,
    ) -> Painted {
        let k = scr.k;
        let (sw, sh) = (scr.w(), scr.h());
        let (iw, ih) = (sw as i32, sh as i32);
        let sel = self.sel.filter(|_| o == self.sel_out).map(|s| s.norm());
        let area = sel.map(|s| Px {
            x0: (s.x0.round() as i32).clamp(0, iw),
            y0: (s.y0.round() as i32).clamp(0, ih),
            x1: (s.x1.round() as i32).clamp(0, iw),
            y1: (s.y1.round() as i32).clamp(0, ih),
        });
        let mut out = Painted { sel: area, shapes: if sel.is_some() { scr.baked_ver } else { (0, 0) }, over: vec![] };
        match prev {
            Some(p) => p.stale(&out).into_iter().for_each(|r| scr.restore(frame, r, area, true)),
            None => scr.restore(frame, Px { x0: 0, y0: 0, x1: iw, y1: ih }, area, true),
        }
        let Some(sel) = sel else { return out };
        let mut over = |r: &R, pad: f32| {
            let r = Px::around(r, pad, iw, ih);
            out.over.push(r);
            r
        };
        // незавершена фігура: малюється вільно, а зайве за рамкою повертається до затемненого
        if let Some(s) = &self.drawing {
            draw_shape(frame, s, &scr.orig, fonts);
            let r = over(&shape_bounds(s, Some(fonts)), 0.0);
            scr.restore(frame, r, area, false);
        }
        if let Some(t) = &self.text_edit {
            let size = self.text_size(t.k);
            let s = Shape::Text { pos: t.pos, text: t.text.clone(), c: self.col(), size };
            draw_shape(frame, &s, &scr.orig, fonts);
            let r = over(&shape_bounds(&s, Some(fonts)), 0.0);
            scr.restore(frame, r, area, false);
            // курсор тексту
            let last = t.text.split('\n').next_back().unwrap_or("");
            let lines = t.text.split('\n').count() as f32;
            let cx = t.pos.0 + gfx::text_width(&fonts.medium, size, last) + 2.0 * k;
            let cy = t.pos.1 + (lines - 1.0) * size * 1.2;
            let caret = R { x0: cx, y0: cy, x1: cx + (1.5 * k).max(1.0), y1: cy + size * 1.1 };
            if let Some(r) = Rect::from_ltrb(caret.x0, caret.y0, caret.x1, caret.y1) {
                frame.fill_rect(r, &paint(theme.accent), Transform::identity(), None);
                over(&caret, 1.0);
            }
        }
        let pm = frame;
        // рамка виділення
        let bw = 1.5 * k;
        let mut st = Stroke { width: bw + 2.0 * k, ..Default::default() };
        let rect = rrect(sel.x0, sel.y0, sel.w(), sel.h(), 0.0);
        pm.stroke_path(&rect, &paint([0, 0, 0, 70]), &st, Transform::identity(), None);
        st.width = bw;
        pm.stroke_path(&rect, &paint(theme.accent), &st, Transform::identity(), None);
        for (a, b) in [(0, 2), (2, 4), (4, 6), (6, 0)] {
            let h = sel.handles();
            over(&R { x0: h[a].0, y0: h[a].1, x1: h[b].0, y1: h[b].1 }.norm(), 10.0 * k);
        }
        // ручки
        for h in sel.handles() {
            pm.fill_path(&circle(h.0, h.1 + 0.5 * k, 7.5 * k), &paint([0, 0, 0, 60]), FillRule::Winding, Transform::identity(), None);
            pm.fill_path(&circle(h.0, h.1, 6.5 * k), &paint(theme.accent), FillRule::Winding, Transform::identity(), None);
            pm.fill_path(&circle(h.0, h.1, 4.5 * k), &paint([255, 255, 255, 255]), FillRule::Winding, Transform::identity(), None);
        }
        // підпис розміру
        let label = format!("{} × {}", sel.w().round() as i32, sel.h().round() as i32);
        let fs = 13.0 * k;
        let tw = gfx::text_width(&fonts.medium, fs, &label);
        let (lw, lh) = (tw + 18.0 * k, 24.0 * k);
        let lx = fit(sel.x0, 8.0 * k, sw - lw - 8.0 * k);
        let mut ly = sel.y0 - lh - 8.0 * k;
        if ly < 8.0 * k {
            ly = sel.y0 + 8.0 * k;
        }
        let tag = R { x0: lx, y0: ly, x1: lx + lw, y1: ly + lh };
        glass(pm, scr, theme, tag, 8.0 * k, k, false);
        over(&tag, 2.0 * k);
        gfx::draw_text(pm, &fonts.medium, fs, lx + 9.0 * k, ly + 16.5 * k, theme.ink(), &label);

        if !self.toolbar_visible() {
            return out;
        }
        let Some(l) = self.layout(sw, sh, k) else { return out };
        glass(pm, scr, theme, l.bar, 14.0 * k, k, true);
        over(&l.bar, SHADOW * k);
        let by = l.bar.y0 + 5.0 * k;
        for (i, (it, x, w)) in l.items.iter().enumerate() {
            if *it == Item::Sep {
                if let Some(r) = Rect::from_xywh(x + w / 2.0 - 0.5 * k, by + l.btn / 2.0 - 10.0 * k, k.max(1.0), 20.0 * k) {
                    pm.fill_rect(r, &paint(theme.edge()), Transform::identity(), None);
                }
                continue;
            }
            let active = matches!(it, Item::Tool(t) if *t == self.tool) || (*it == Item::Color && self.popover);
            let hovered = self.hover == Some(i);
            let btn = rrect(*x, by, *w, l.btn, 10.0 * k);
            let variant = if active && *it != Item::Color {
                pm.fill_path(&btn, &paint(theme.accent), FillRule::Winding, Transform::identity(), None);
                2
            } else {
                if hovered || active {
                    pm.fill_path(&btn, &paint(theme.hover()), FillRule::Winding, Transform::identity(), None);
                }
                if hovered || matches!(it, Item::Save | Item::Copy) { 1 } else { 0 }
            };
            let (cx, cy) = (x + w / 2.0, by + l.btn / 2.0);
            if *it == Item::Color {
                pm.fill_path(&circle(cx, cy, 10.0 * k), &paint([255, 255, 255, 220]), FillRule::Winding, Transform::identity(), None);
                pm.fill_path(&circle(cx, cy, 8.0 * k), &paint(self.col()), FillRule::Winding, Transform::identity(), None);
            } else if let Some(ic) = item_icon(*it) {
                let p = icons.get(ic, variant);
                let s = p.width() as f32;
                pm.draw_pixmap(
                    (cx - s / 2.0).round() as i32,
                    (cy - s / 2.0).round() as i32,
                    p.as_ref(),
                    &Default::default(),
                    Transform::identity(),
                    None,
                );
            }
        }
        // поповер
        if let Some(pop) = l.pop {
            glass(pm, scr, theme, pop, 14.0 * k, k, true);
            over(&pop, SHADOW * k);
            let (sws, wds) = Self::pop_targets(&pop, k);
            for (i, r) in sws.iter().enumerate() {
                let (cx, cy) = ((r.x0 + r.x1) / 2.0, (r.y0 + r.y1) / 2.0);
                if i == self.color {
                    pm.fill_path(&circle(cx, cy, 14.0 * k), &paint([255, 255, 255, 255]), FillRule::Winding, Transform::identity(), None);
                    pm.fill_path(&circle(cx, cy, 12.0 * k), &paint([30, 32, 36, 255]), FillRule::Winding, Transform::identity(), None);
                }
                pm.fill_path(&circle(cx, cy, 10.0 * k), &paint(PALETTE[i]), FillRule::Winding, Transform::identity(), None);
                if i == 7 {
                    let s = Stroke { width: k, ..Default::default() };
                    pm.stroke_path(&circle(cx, cy, 10.0 * k), &paint([255, 255, 255, 80]), &s, Transform::identity(), None);
                }
            }
            for (i, r) in wds.iter().enumerate() {
                let hv = self.pop_hover == Some(i);
                if i == self.width || hv {
                    let c = if i == self.width { theme.selected_bg() } else { theme.hover() };
                    pm.fill_path(&rrect(r.x0, r.y0, r.w(), r.h(), 8.0 * k), &paint(c), FillRule::Winding, Transform::identity(), None);
                }
                let t = WIDTHS[i] * k;
                let (cx, cy) = ((r.x0 + r.x1) / 2.0, (r.y0 + r.y1) / 2.0);
                pm.fill_path(&rrect(cx - 12.0 * k, cy - t / 2.0, 24.0 * k, t, t / 2.0), &paint(theme.ink()), FillRule::Winding, Transform::identity(), None);
            }
        }
        // підказка
        if let (true, Some(i)) = (self.tooltip, self.hover) {
            if let Some((it, x, w)) = l.items.get(i) {
                let (name, key) = item_tip(*it);
                let fs = 12.5 * k;
                let gap = 8.0 * k;
                let tw1 = gfx::text_width(&fonts.regular, fs, name);
                let tw2 = gfx::text_width(&fonts.regular, fs, key);
                let (tw, th) = (tw1 + gap + tw2 + 18.0 * k, 26.0 * k);
                let tx = fit(x + w / 2.0 - tw / 2.0, 4.0 * k, sw - tw - 4.0 * k);
                let ty = if l.bar_below && l.pop.is_none() { l.bar.y1 + 8.0 * k } else { l.bar.y0 - th - 8.0 * k };
                let ty = if ty + th > sh { l.bar.y0 - th - 8.0 * k } else { ty };
                pm.fill_path(&rrect(tx, ty, tw, th, 8.0 * k), &paint(theme.tip_bg()), FillRule::Winding, Transform::identity(), None);
                over(&R { x0: tx, y0: ty, x1: tx + tw, y1: ty + th }, 1.0);
                let bl = ty + 17.5 * k;
                gfx::draw_text(pm, &fonts.regular, fs, tx + 9.0 * k, bl, theme.ink(), name);
                gfx::draw_text(pm, &fonts.regular, fs, tx + 9.0 * k + tw1 + gap, bl, theme.ink_dim(), key);
            }
        }
        out
    }

    /// Готове зображення: виділення (або весь монітор `o`) з анотаціями.
    pub fn export(&self, o: usize, scr: &mut Screen, fonts: &Fonts) -> Pixmap {
        let mine = o == self.sel_out;
        if mine {
            scr.bake(self, fonts);
        }
        let full = R { x0: 0.0, y0: 0.0, x1: scr.w(), y1: scr.h() };
        let s = self.sel.filter(|_| mine).map(|s| s.norm()).unwrap_or(full);
        let edge = |v: f32, max: f32| v.round().clamp(0.0, max) as usize;
        let (x0, y0) = (edge(s.x0, scr.w() - 1.0), edge(s.y0, scr.h() - 1.0));
        let (w, h) = ((edge(s.x1, scr.w()).max(x0 + 1)) - x0, (edge(s.y1, scr.h()).max(y0 + 1)) - y0);
        let mut out = Pixmap::new(w as u32, h as u32).unwrap();
        let src = if mine { scr.bright() } else { &scr.orig };
        let fw = src.width() as usize;
        for (y, row) in out.data_mut().chunks_exact_mut(w * 4).enumerate() {
            let a = ((y0 + y) * fw + x0) * 4;
            row.copy_from_slice(&src.data()[a..a + w * 4]);
        }
        out
    }
}

/// Наскільки тінь панелі виходить за її межі (логічні пікселі).
const SHADOW: f32 = 20.0;

/// Найближча до `p` точка на промені з кроком 45° від `a`.
fn snap_angle(a: P, p: P) -> P {
    let (dx, dy) = (p.0 - a.0, p.1 - a.1);
    let step = std::f32::consts::FRAC_PI_4;
    let (sin, cos) = ((dy.atan2(dx) / step).round() * step).sin_cos();
    let len = dx * cos + dy * sin;
    (a.0 + cos * len, a.1 + sin * len)
}

fn snap_square(a: P, p: P) -> P {
    let (dx, dy) = (p.0 - a.0, p.1 - a.1);
    let d = dx.abs().max(dy.abs());
    (a.0 + d.copysign(dx), a.1 + d.copysign(dy))
}

fn overlaps(a: &R, b: &R) -> bool {
    a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1
}

/// Прямокутник, за який фігура гарантовано не виходить. Ширина тексту відома лише зі шрифтами.
fn shape_bounds(s: &Shape, fonts: Option<&Fonts>) -> R {
    let hull = |pts: &[P], pad: f32| {
        let mut r = R { x0: f32::MAX, y0: f32::MAX, x1: f32::MIN, y1: f32::MIN };
        for p in pts {
            r = R { x0: r.x0.min(p.0), y0: r.y0.min(p.1), x1: r.x1.max(p.0), y1: r.y1.max(p.1) };
        }
        R { x0: r.x0 - pad, y0: r.y0 - pad, x1: r.x1 + pad, y1: r.y1 + pad }
    };
    match s {
        Shape::Pen { pts, w, .. } | Shape::Marker { pts, w, .. } => hull(pts, w * 0.75 + 2.0),
        Shape::Line { a, b, w, .. } | Shape::Rect { a, b, w, .. } => hull(&[*a, *b], w * 0.75 + 2.0),
        // вістря ширше за саму лінію
        Shape::Arrow { a, b, w, .. } => hull(&[*a, *b], w * 3.0 + 10.0),
        Shape::Pixel { a, b, .. } => hull(&[*a, *b], 1.0),
        Shape::Text { pos, text, size, .. } => {
            let w = fonts.map_or(0.0, |f| text.split('\n').map(|l| gfx::text_width(&f.medium, *size, l)).fold(0.0, f32::max));
            let h = text.split('\n').count() as f32 * size * 1.2;
            R { x0: pos.0 - size, y0: pos.1 - size, x1: pos.0 + w + size, y1: pos.1 + h + size }
        }
    }
}

/// Панель зі «скла»: розмита копія екрана + тонування + тонка грань.
fn glass(pm: &mut PixmapMut, scr: &Screen, theme: &Theme, r: R, rad: f32, k: f32, shadow: bool) {
    if shadow {
        for i in 1..=8 {
            let f = i as f32 * 1.5 * k;
            let a = (16 - i * 2).max(1) as u8;
            let p = rrect(r.x0 - f, r.y0 - f + 6.0 * k, r.w() + 2.0 * f, r.h() + 2.0 * f, rad + f);
            pm.fill_path(&p, &paint([0, 0, 0, a]), FillRule::Winding, Transform::identity(), None);
        }
    }
    let path = rrect(r.x0, r.y0, r.w(), r.h(), rad);
    let f = scr.w() / scr.blur.width() as f32;
    let pat = Pattern::new(scr.blur.as_ref(), SpreadMode::Pad, FilterQuality::Bilinear, 1.0, Transform::from_scale(f, f));
    let p = Paint { shader: pat, anti_alias: true, ..Default::default() };
    pm.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
    pm.fill_path(&path, &paint(theme.glass()), FillRule::Winding, Transform::identity(), None);
    let st = Stroke { width: k.max(1.0), ..Default::default() };
    let inner = rrect(r.x0 + 0.5 * k, r.y0 + 0.5 * k, r.w() - k, r.h() - k, rad - 0.5 * k);
    pm.stroke_path(&inner, &paint(theme.edge()), &st, Transform::identity(), None);
}

fn stroke(w: f32) -> Stroke {
    Stroke { width: w, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Default::default() }
}

fn poly(pts: &[P]) -> Option<resvg::tiny_skia::Path> {
    let mut pb = PathBuilder::new();
    pb.move_to(pts[0].0, pts[0].1);
    if pts.len() == 1 {
        pb.line_to(pts[0].0 + 0.01, pts[0].1);
    }
    for p in &pts[1..] {
        pb.line_to(p.0, p.1);
    }
    pb.finish()
}

/// Малює фігуру в координатах монітора; `orig` потрібен пікселізації.
fn draw_shape(pm: &mut PixmapMut, s: &Shape, orig: &Pixmap, fonts: &Fonts) {
    let id = Transform::identity();
    match s {
        Shape::Pen { pts, c, w } => {
            if let Some(p) = poly(pts) {
                pm.stroke_path(&p, &paint(*c), &stroke(*w), id, None);
            }
        }
        Shape::Marker { pts, c, w } => {
            if let Some(p) = poly(pts) {
                let mut s = stroke(*w);
                s.line_cap = LineCap::Square;
                pm.stroke_path(&p, &paint([c[0], c[1], c[2], 105]), &s, id, None);
            }
        }
        Shape::Line { a, b, c, w } => {
            if let Some(p) = poly(&[*a, *b]) {
                pm.stroke_path(&p, &paint(*c), &stroke(*w), id, None);
            }
        }
        Shape::Rect { a, b, c, w } => {
            let r = R { x0: a.0, y0: a.1, x1: b.0, y1: b.1 }.norm();
            let p = rrect(r.x0, r.y0, r.w(), r.h(), w * 0.8);
            pm.stroke_path(&p, &paint(*c), &stroke(*w), id, None);
        }
        Shape::Arrow { a, b, c, w } => {
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let len = dx.hypot(dy);
            if len < 1.0 {
                return;
            }
            let (ux, uy) = (dx / len, dy / len);
            let hl = (w * 3.2 + 10.0).min(len * 0.6);
            let hw = hl * 0.6;
            let base = (b.0 - ux * hl, b.1 - uy * hl);
            if let Some(p) = poly(&[*a, (base.0 + ux * 1.5, base.1 + uy * 1.5)]) {
                pm.stroke_path(&p, &paint(*c), &stroke(*w), id, None);
            }
            let mut pb = PathBuilder::new();
            pb.move_to(b.0, b.1);
            pb.line_to(base.0 - uy * hw, base.1 + ux * hw);
            pb.line_to(base.0 + uy * hw, base.1 - ux * hw);
            pb.close();
            if let Some(p) = pb.finish() {
                pm.fill_path(&p, &paint(*c), FillRule::Winding, id, None);
                let mut s = stroke(w * 0.6);
                s.line_join = LineJoin::Round;
                pm.stroke_path(&p, &paint(*c), &s, id, None);
            }
        }
        Shape::Text { pos, text, c, size } => {
            for (i, line) in text.split('\n').enumerate() {
                let y = pos.1 + size * 0.9 + i as f32 * size * 1.2;
                // легка тінь для читабельності на будь-якому фоні
                let sh = if c[0] as u32 + c[1] as u32 + c[2] as u32 > 380 { [0, 0, 0, 120] } else { [255, 255, 255, 110] };
                let x = pos.0;
                let mut tmp = |dx: f32, dy: f32, col| {
                    gfx::draw_text(pm, &fonts.medium, *size, x + dx, y + dy, col, line);
                };
                tmp(0.0, size * 0.05, sh);
                tmp(0.0, 0.0, *c);
            }
        }
        Shape::Pixel { a, b, block } => {
            let r = R { x0: a.0, y0: a.1, x1: b.0, y1: b.1 }.norm();
            let (ow, oh) = (orig.width() as i32, orig.height() as i32);
            let x0 = (r.x0.round() as i32).max(0);
            let y0 = (r.y0.round() as i32).max(0);
            let x1 = (r.x1.round() as i32).min(ow);
            let y1 = (r.y1.round() as i32).min(oh);
            if x1 <= x0 || y1 <= y0 {
                return;
            }
            let bs = *block as i32;
            let src = orig.data();
            let dst = pm.data_mut();
            let mut by = (y0 / bs) * bs;
            while by < y1 {
                let mut bx = (x0 / bs) * bs;
                while bx < x1 {
                    let (cx0, cy0) = (bx.max(x0), by.max(y0));
                    let (cx1, cy1) = ((bx + bs).min(x1), (by + bs).min(y1));
                    let mut acc = [0u32; 3];
                    let mut n = 0u32;
                    for y in by.max(0)..(by + bs).min(oh) {
                        for x in bx.max(0)..(bx + bs).min(ow) {
                            let i = ((y * ow + x) * 4) as usize;
                            acc[0] += src[i] as u32;
                            acc[1] += src[i + 1] as u32;
                            acc[2] += src[i + 2] as u32;
                            n += 1;
                        }
                    }
                    let n = n.max(1);
                    let c = [(acc[0] / n) as u8, (acc[1] / n) as u8, (acc[2] / n) as u8, 255];
                    for y in cy0..cy1 {
                        let row = (y * ow) as usize * 4;
                        for px in dst[row + cx0 as usize * 4..row + cx1 as usize * 4].chunks_exact_mut(4) {
                            px.copy_from_slice(&c);
                        }
                    }
                    bx += bs;
                }
                by += bs;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: f32 = 900.0;
    const H: f32 = 700.0;

    fn screen(k: f32) -> Screen {
        let mut pm = Pixmap::new(W as u32, H as u32).unwrap();
        for (i, px) in pm.data_mut().chunks_exact_mut(4).enumerate() {
            px.copy_from_slice(&[(i % 251) as u8, (i / 900 % 253) as u8, (i * 7 % 255) as u8, 255]);
        }
        Screen::new(pm, k)
    }

    fn drag(s: &mut Scene, o: usize, a: P, b: P) {
        s.press(o, a, W, H, 1.0);
        s.motion(o, b, W, H, 1.0);
        s.release(1.0);
    }

    /// Буфер, оновлений частково, має збігатися з кадром, намальованим з нуля, а змінені пікселі —
    /// лежати в межах оголошених пошкоджених ділянок.
    #[test]
    fn partial_redraw_matches_full_redraw() {
        for k in [1.0, 1.25, 2.0] {
            let theme = Theme { accent: [0x63, 0xD0, 0xDF, 255], dark: true };
            let (fonts, icons) = (Fonts::load(), Icons::for_scale(&theme, k));
            let mut scr = screen(k);
            let mut s = Scene::new();
            // два буфери по черзі, як у композитора
            let mut bufs = [(Pixmap::new(900, 700).unwrap(), None), (Pixmap::new(900, 700).unwrap(), None)];
            let mut shown: Option<(Pixmap, Painted)> = None;
            let mut seed = 12345u32;
            let mut rnd = |n: u32| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                (seed >> 8) % n
            };
            for step in 0..250 {
                let p = (rnd(900) as f32, rnd(700) as f32);
                match rnd(12) {
                    0..=2 => drop(s.press(0, p, W, H, k)),
                    3..=6 => drop(s.motion(0, p, W, H, k)),
                    7 | 8 => drop(s.release(k)),
                    9 => {
                        let tools = [Tool::Move, Tool::Pen, Tool::Line, Tool::Arrow, Tool::Rect, Tool::Marker, Tool::Text, Tool::Pixel];
                        s.set_tool(tools[rnd(8) as usize]);
                    }
                    10 => match rnd(4) {
                        0 => s.undo(),
                        1 => s.redo(),
                        2 => s.popover = !s.popover,
                        _ => s.tooltip = true,
                    },
                    _ => {
                        if let Some(t) = s.editing() {
                            t.push_str("Їжак\nj");
                        }
                    }
                }
                scr.bake(&s, &fonts);
                let (buf, prev) = &mut bufs[step % 2];
                let next = s.render(0, &scr, &theme, &icons, &fonts, &mut buf.as_mut(), prev.as_ref());
                *prev = Some(next.clone());
                let mut full = Pixmap::new(900, 700).unwrap();
                s.render(0, &scr, &theme, &icons, &fonts, &mut full.as_mut(), None);
                assert!(buf.data() == full.data(), "k {k}, step {step}: stale pixels");
                if let Some((old, painted)) = &shown {
                    let dmg = painted.damage(&next);
                    for (i, (a, b)) in old.pixels().iter().zip(full.pixels()).enumerate() {
                        let (x, y) = (i as i32 % 900, i as i32 / 900);
                        assert!(
                            a == b || dmg.iter().any(|r| x >= r.x0 && x < r.x1 && y >= r.y0 && y < r.y1),
                            "k {k}, step {step}: undamaged change at {x},{y}"
                        );
                    }
                }
                shown = Some((full, next));
            }
        }
    }

    #[test]
    fn stray_click_keeps_selection_and_shapes() {
        let mut s = Scene::new();
        drag(&mut s, 0, (100.0, 100.0), (400.0, 300.0));
        s.set_tool(Tool::Line);
        drag(&mut s, 0, (150.0, 150.0), (250.0, 200.0));
        s.set_tool(Tool::Move);
        for o in [0, 1] {
            drag(&mut s, o, (700.0, 60.0), (700.0, 60.0));
            assert_eq!((s.sel_out, s.sel.unwrap().x1, s.shapes.len()), (0, 400.0, 1));
        }
        // справжнє виділення на іншому моніторі починає все спочатку
        drag(&mut s, 1, (10.0, 10.0), (200.0, 200.0));
        assert_eq!((s.sel_out, s.shapes.len()), (1, 0));
    }

    #[test]
    fn undo_and_redo() {
        let mut s = Scene::new();
        drag(&mut s, 0, (100.0, 100.0), (400.0, 300.0));
        s.set_tool(Tool::Rect);
        drag(&mut s, 0, (150.0, 150.0), (200.0, 200.0));
        drag(&mut s, 0, (210.0, 150.0), (260.0, 200.0));
        s.undo();
        s.undo();
        s.undo();
        s.redo();
        assert_eq!(s.shapes.len(), 1);
        drag(&mut s, 0, (300.0, 150.0), (350.0, 200.0));
        s.redo();
        assert_eq!(s.shapes.len(), 2, "a new shape drops the redo history");
        // поза рамкою фігури не лишаються
        drag(&mut s, 0, (600.0, 10.0), (650.0, 60.0));
        assert_eq!(s.shapes.len(), 2);
    }

    #[test]
    fn bar_gaps_do_not_start_a_selection() {
        let mut s = Scene::new();
        drag(&mut s, 0, (100.0, 100.0), (700.0, 300.0));
        let l = s.layout(W, H, 1.0).unwrap();
        let sep = l.items.iter().find(|i| i.0 == Item::Sep).unwrap();
        assert_eq!(s.press(0, (sep.1 + 5.0, l.bar.y0 + 20.0), W, H, 1.0), Action::None);
        assert!(matches!(s.drag, Drag::None));
    }

    #[test]
    fn touchpad_scroll_accumulates() {
        let mut s = Scene::new();
        s.sel = Some(R { x0: 0.0, y0: 0.0, x1: 50.0, y1: 50.0 });
        assert_eq!(s.scroll(-0.4), Action::None);
        assert_eq!(s.scroll(-0.4), Action::None);
        assert_eq!(s.scroll(-0.4), Action::Redraw);
        assert_eq!(s.width, 2);
    }

    #[test]
    fn shift_constrains_shapes() {
        let b = snap_angle((0.0, 0.0), (100.0, 8.0));
        assert!((b.0 - 100.0).abs() < 0.1 && b.1.abs() < 0.1);
        assert_eq!(snap_square((10.0, 10.0), (0.0, 40.0)), (-20.0, 40.0));
    }

    #[test]
    fn export_matches_what_was_selected() {
        let fonts = Fonts::load();
        let mut scr = screen(1.0);
        let mut s = Scene::new();
        assert_eq!(s.export(0, &mut scr, &fonts).data(), scr.orig.data());
        drag(&mut s, 0, (100.0, 100.0), (400.0, 300.0));
        s.set_tool(Tool::Rect);
        drag(&mut s, 0, (150.0, 150.0), (250.0, 200.0));
        let img = s.export(0, &mut scr, &fonts);
        assert_eq!((img.width(), img.height()), (300, 200));
        assert_eq!(img.data()[(50 * 300 + 100) * 4..][..3], PALETTE[0][..3]);
        s.undo();
        let img = s.export(0, &mut scr, &fonts);
        assert_eq!(img.data()[(50 * 300 + 100) * 4..][..4], scr.orig.data()[(150 * 900 + 200) * 4..][..4]);
    }

    #[test]
    fn icons_fill_their_box() {
        // подвійне масштабування робило іконки замалими на 100 % і обрізаними на 200 %
        for size in [18, 36] {
            let pm = gfx::render_icon(Icon::Rect, size, [255; 4]);
            let row = |y: u32| (0..size).any(|x| pm.pixel(x, y).unwrap().alpha() > 128);
            let last = (0..size).rev().find(|&y| row(y)).unwrap();
            let first = (0..size).find(|&y| row(y)).unwrap();
            assert!((first as i32 - (size - 1 - last) as i32).abs() <= 1, "{size}: {first}..{last}");
        }
    }
}
