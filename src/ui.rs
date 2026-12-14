//! Interfaz: inicio con tarjetas, lista de archivos, árbol de carpetas y duplicados.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, text::LayoutJob, Align, Align2, Color32, ColorImage, CornerRadius, CursorIcon, FontFamily, FontId, Galley,
    Id, Key, Layout, Margin, Painter, Pos2, Rect, Response, RichText, ScrollArea, Sense, Shape, Stroke, TextEdit,
    TextFormat, TextureHandle, TextureOptions, Ui, Vec2,
};

use crate::engine::{self as E, basename, fmt, num, Data, Dups, Filter, Kind, Scan, Sort, BUCKETS, CATEGORIES, MB, NONE};
use crate::win;

// ------------------------------------------------------------------ colores

const fn rgb(c: u32) -> Color32 {
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}
pub const BG: Color32 = rgb(0x0f0f10);
pub const CARD: Color32 = rgb(0x1b1b1d);
pub const CARD2: Color32 = rgb(0x232326);
pub const LINE: Color32 = rgb(0x2c2c30);
pub const HOVER: Color32 = rgb(0x26262a);
pub const TEXT: Color32 = rgb(0xf4f4f5);
pub const MUTED: Color32 = rgb(0x9a9aa1);
pub const DIM: Color32 = rgb(0x6b6b72);
pub const ACCENT: Color32 = rgb(0x5ab0ff);
pub const DANGER: Color32 = rgb(0xff6b5e);
const FREE: Color32 = rgb(0x2e1517);
const REST: Color32 = rgb(0x3a4a66);
pub const FOLDER: Color32 = rgb(0xe6b85c);
const TRACK: Color32 = rgb(0x29292d);
const SELECTED: Color32 = rgb(0x1d2a3a);
const TEAL: Color32 = rgb(0x56b8bd);

fn cat_color(c: u8) -> Color32 {
    rgb(CATEGORIES[c as usize].1)
}

// ------------------------------------------------------------------ texto

fn font(size: f32, bold: bool) -> FontId {
    FontId::new(size, if bold { FontFamily::Name("bold".into()) } else { FontFamily::Proportional })
}

fn rt(s: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(s).size(size).color(color)
}

fn bold(s: impl Into<String>, size: f32, color: Color32) -> RichText {
    rt(s, size, color).family(FontFamily::Name("bold".into()))
}

/// Texto en una sola línea, recortado con «…» si no cabe en `max_w`.
fn galley(p: &Painter, s: &str, f: FontId, color: Color32, max_w: f32) -> Arc<Galley> {
    let mut job = LayoutJob::single_section(s.to_owned(), TextFormat::simple(f, color));
    job.wrap.max_width = max_w.max(10.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    p.layout_job(job)
}

fn text(p: &Painter, pos: Pos2, anchor: Align2, s: &str, f: FontId, color: Color32, max_w: f32) -> Rect {
    let g = galley(p, s, f, color, max_w);
    let r = anchor.anchor_size(pos, g.size());
    p.galley(r.min, g, color);
    r
}

/// Recorta por el medio («C:\Users\…\carpeta») para que se vea el principio y el final de una ruta.
fn elide_middle(p: &Painter, s: &str, f: &FontId, max_w: f32) -> String {
    let w = |t: &str| p.layout_no_wrap(t.to_owned(), f.clone(), TEXT).size().x;
    if w(s) <= max_w {
        return s.to_owned();
    }
    let chars: Vec<char> = s.chars().collect();
    let (mut lo, mut hi) = (0usize, chars.len());
    while lo < hi {
        let keep = (lo + hi + 1) / 2;
        let a: String = chars[..keep / 2].iter().collect();
        let b: String = chars[chars.len() - (keep - keep / 2)..].iter().collect();
        if w(&format!("{a}…{b}")) <= max_w {
            lo = keep;
        } else {
            hi = keep - 1;
        }
    }
    let a: String = chars[..lo / 2].iter().collect();
    let b: String = chars[chars.len() - (lo - lo / 2)..].iter().collect();
    format!("{a}…{b}")
}

// ------------------------------------------------------------------ dibujo

/// Barra redondeada con degradado horizontal.
fn grad_bar(p: &Painter, r: Rect, c1: Color32, c2: Color32) {
    let rad = r.height() / 2.0;
    if r.width() <= r.height() {
        p.rect_filled(r, rad, c1);
        return;
    }
    p.circle_filled(Pos2::new(r.left() + rad, r.center().y), rad, c1);
    p.circle_filled(Pos2::new(r.right() - rad, r.center().y), rad, c2);
    let mid = Rect::from_min_max(Pos2::new(r.left() + rad, r.top()), Pos2::new(r.right() - rad, r.bottom()));
    let mut m = egui::Mesh::default();
    m.colored_vertex(mid.left_top(), c1);
    m.colored_vertex(mid.right_top(), c2);
    m.colored_vertex(mid.right_bottom(), c2);
    m.colored_vertex(mid.left_bottom(), c1);
    m.add_triangle(0, 1, 2);
    m.add_triangle(0, 2, 3);
    p.add(Shape::mesh(m));
}

fn mini_bar(p: &Painter, r: Rect, frac: f32, color: Option<Color32>) {
    p.rect_filled(r, r.height() / 2.0, TRACK);
    if frac > 0.0 {
        let w = (r.width() * frac.min(1.0)).max(r.height());
        let f = Rect::from_min_size(r.min, Vec2::new(w, r.height()));
        match color {
            Some(c) => {
                p.rect_filled(f, r.height() / 2.0, c);
            }
            None => grad_bar(p, f, ACCENT, TEAL),
        }
    }
}

/// Barra segmentada del almacenamiento (como la del celular).
fn seg_bar(p: &Painter, r: Rect, segs: &[(f32, Color32)]) {
    let rad = r.height() / 2.0;
    p.rect_filled(r, rad, FREE);
    let mut x = r.left();
    for (k, (frac, c)) in segs.iter().enumerate() {
        let w = frac * r.width();
        if w <= 0.0 {
            continue;
        }
        let end = (x + w).min(r.right());
        let seg = Rect::from_min_max(Pos2::new(x, r.top()), Pos2::new(end + 0.5, r.bottom()));
        let first = k == 0;
        let last = end >= r.right() - 0.5;
        let cr = CornerRadius {
            nw: if first { rad as u8 } else { 0 },
            sw: if first { rad as u8 } else { 0 },
            ne: if last { rad as u8 } else { 0 },
            se: if last { rad as u8 } else { 0 },
        };
        p.rect_filled(seg, cr, *c);
        x = end;
    }
}

fn chevron(p: &Painter, right: Pos2, color: Color32) {
    let c = Pos2::new(right.x - 8.0, right.y);
    p.line(vec![Pos2::new(c.x - 3.5, c.y - 7.0), Pos2::new(c.x + 3.5, c.y), Pos2::new(c.x - 3.5, c.y + 7.0)], Stroke::new(2.0, color));
}

/// Casilla: 0 = vacía, 1 = marcada, 2 = parcial.
fn checkbox(p: &Painter, r: Rect, state: u8, hovered: bool) {
    if state == 0 {
        p.rect(r, 4.0, CARD, Stroke::new(1.5, if hovered { ACCENT } else { rgb(0x77777f) }), egui::StrokeKind::Inside);
        return;
    }
    p.rect_filled(r, 4.0, ACCENT);
    let ink = Stroke::new(2.2, rgb(0x06192b));
    let (x, y, s) = (r.left(), r.top(), r.width() / 36.0);
    if state == 1 {
        p.line(vec![Pos2::new(x + 9.0 * s, y + 19.0 * s), Pos2::new(x + 15.0 * s, y + 25.0 * s), Pos2::new(x + 27.0 * s, y + 11.0 * s)], ink);
    } else {
        p.line_segment([Pos2::new(x + 10.0 * s, y + 18.0 * s), Pos2::new(x + 26.0 * s, y + 18.0 * s)], ink);
    }
}

/// Hoja de papel genérica (archivos de teléfonos o de la nube, que no se leen).
fn paper(p: &Painter, r: Rect, color: Color32) {
    let r = Rect::from_center_size(r.center(), Vec2::new(r.width() * 0.7, r.height() * 0.9));
    p.rect(r, 3.0, Color32::TRANSPARENT, Stroke::new(1.5, color), egui::StrokeKind::Inside);
    for k in 1..4 {
        let y = r.top() + r.height() * k as f32 / 4.5 + 2.0;
        p.line_segment([Pos2::new(r.left() + 4.0, y), Pos2::new(r.right() - 4.0, y)], Stroke::new(1.0, color));
    }
}

fn src_icon(p: &Painter, r: Rect, kind: Kind) {
    let c = r.center();
    match kind {
        Kind::Phone => {
            let b = Rect::from_center_size(c, Vec2::new(r.width() * 0.46, r.height() * 0.85));
            p.rect(b, 4.0, Color32::TRANSPARENT, Stroke::new(2.0, rgb(0x8ab4ff)), egui::StrokeKind::Inside);
            p.line_segment([Pos2::new(c.x - 3.0, b.bottom() - 5.0), Pos2::new(c.x + 3.0, b.bottom() - 5.0)], Stroke::new(2.0, rgb(0x8ab4ff)));
        }
        Kind::Cloud => {
            let col = rgb(0x8ab4ff);
            let s = r.width() / 26.0;
            p.circle_filled(c + Vec2::new(-5.0, 2.0) * s, 5.0 * s, col);
            p.circle_filled(c + Vec2::new(1.0, -2.0) * s, 7.0 * s, col);
            p.circle_filled(c + Vec2::new(7.0, 2.0) * s, 5.0 * s, col);
            p.rect_filled(Rect::from_min_max(c + Vec2::new(-5.0, 2.0) * s, c + Vec2::new(7.0, 7.0) * s), 0.0, col);
        }
        _ => {
            let b = Rect::from_center_size(c, Vec2::new(r.width() * 0.9, r.height() * 0.5));
            p.rect(b, 4.0, rgb(0x3a3a40), Stroke::new(1.5, MUTED), egui::StrokeKind::Inside);
            p.circle_filled(Pos2::new(b.right() - 6.0, c.y), 2.0, rgb(0xa6d63f));
        }
    }
}

// ------------------------------------------------------------------ iconos y miniaturas

/// Pide iconos y miniaturas al Explorador en un hilo aparte (con caché).
struct Thumbs {
    tx: Sender<(String, String, i32, bool)>,
    rx: Receiver<(String, Option<(usize, usize, Vec<u8>)>)>,
    tex: HashMap<String, Option<TextureHandle>>,
}

impl Thumbs {
    fn new(ctx: egui::Context) -> Self {
        let (tx, wrx) = channel::<(String, String, i32, bool)>();
        let (wtx, rx) = channel();
        std::thread::spawn(move || {
            win::init_com();
            while let Ok(first) = wrx.recv() {
                let mut batch = vec![first];
                batch.extend(wrx.try_iter());
                // lo último pedido es lo que está en pantalla ahora
                for (key, path, size, icon) in batch.into_iter().rev() {
                    let img = win::shell_image(&path, size, icon);
                    if wtx.send((key, img)).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            }
        });
        Thumbs { tx, rx, tex: HashMap::new() }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        while let Ok((k, img)) = self.rx.try_recv() {
            let t = img.map(|(w, h, px)| {
                ctx.load_texture(&k, ColorImage::from_rgba_premultiplied([w, h], &px), TextureOptions::LINEAR)
            });
            self.tex.insert(k, t);
        }
    }

    fn get(&mut self, key: String, path: &str, size: i32, icon: bool) -> Option<TextureHandle> {
        if let Some(t) = self.tex.get(&key) {
            return t.clone();
        }
        self.tex.insert(key.clone(), None);
        let _ = self.tx.send((key, path.to_owned(), size, icon));
        None
    }

    fn file_icon(&mut self, path: &str, touch: bool) -> Option<TextureHandle> {
        let ext = E::ext_of(path);
        if matches!(ext.as_str(), "exe" | "lnk" | "ico" | "") {
            if !touch {
                return None;
            }
            return self.get(format!("i:{path}"), path, 32, true);
        }
        self.get(format!("e:{ext}"), path, 32, true)
    }

    fn folder_icon(&mut self) -> Option<TextureHandle> {
        let p = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        self.get("folder".into(), &p, 32, true)
    }

    fn clear_files(&mut self) {
        self.tex.retain(|k, _| !k.starts_with("t:"));
    }
}

fn draw_tex(p: &Painter, r: Rect, t: &TextureHandle) {
    let s = t.resolution_vec2();
    let k = (r.width() / s.x).min(r.height() / s.y);
    let rr = Rect::from_center_size(r.center(), s * k);
    p.image(t.id(), rr, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
}

// ------------------------------------------------------------------ estado

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Home,
    List,
    Folders,
}

enum Act {
    Scan(String),
    Browse,
    CancelScan,
    StartDups,
    CancelDups,
    OpenList(String, Filter),
    OpenDups,
    OpenFolders(Option<u32>),
    Back,
    Open(String),
    Reveal(String),
    Copy(String),
    AskTrash(Vec<u32>),
    Trash(Vec<u32>),
    Check(Vec<u32>, bool),
    ToggleGroup(usize),
    MarkCopies,
    FoldToggle(u32),
    FoldReveal(u32),
    Refill,
}

struct Group {
    title: String,
    right: String,
    items: Vec<u32>,
    more: usize,
}

#[derive(Clone, Copy)]
enum Row {
    Group(usize),
    Leaf(u32),
    More(usize),
}

#[derive(Clone, Copy)]
enum FRow {
    Dir { d: u32, depth: u16, frac: f32, has: bool },
    Files { d: u32, depth: u16, frac: f32 },
}

struct ListState {
    dups: bool,
    title: String,
    flt: Filter,
    search: String,
    edited: Option<Instant>,
    sort: Sort,
    grouped: bool,
    groups: Vec<Group>,
    collapsed: HashSet<usize>,
    rows: Vec<Row>,
    checked: HashSet<u32>,
    sub: String,
    selected: Option<u32>,
    back: Page,
}

struct FoldState {
    flat: bool,
    search: String,
    edited: Option<Instant>,
    expanded: HashSet<u32>,
    rows: Vec<FRow>,
    sub: String,
    selected: Option<u32>,
    scroll_to: Option<usize>,
    built_for: Option<u64>,
}

pub struct App {
    data: Option<Data>,
    next_id: u64,
    scan: Option<Scan>,
    dups: Option<Dups>,
    dup_groups: Option<Vec<(u64, Vec<u32>)>>,
    page: Page,
    path_in: String,
    include_phones: bool,
    drives: Vec<(String, u64, u64, u64)>,
    places: Vec<(&'static str, String)>,
    thumbs: Thumbs,
    list: ListState,
    fold: FoldState,
    confirm: Option<Vec<u32>>,
    info: Option<String>,
    toast: Option<(String, Instant)>,
}

fn settings_path() -> std::path::PathBuf {
    let base = std::env::var("APPDATA").unwrap_or_else(|_| E::home());
    std::path::Path::new(&base).join("MisArchivos").join("ajustes.txt")
}

impl App {
    pub fn new(ctx: &egui::Context, start: Option<String>) -> Self {
        let include_phones =
            std::fs::read_to_string(settings_path()).map(|s| s.contains("include_phones=1")).unwrap_or(false);
        let mut app = App {
            data: None,
            next_id: 1,
            scan: None,
            dups: None,
            dup_groups: None,
            page: Page::Home,
            path_in: String::new(),
            include_phones,
            drives: win::drives(),
            places: E::places(),
            thumbs: Thumbs::new(ctx.clone()),
            list: ListState {
                dups: false,
                title: String::new(),
                flt: Filter::default(),
                search: String::new(),
                edited: None,
                sort: Sort::SizeDesc,
                grouped: true,
                groups: vec![],
                collapsed: HashSet::new(),
                rows: vec![],
                checked: HashSet::new(),
                sub: String::new(),
                selected: None,
                back: Page::Home,
            },
            fold: FoldState {
                flat: false,
                search: String::new(),
                edited: None,
                expanded: HashSet::new(),
                rows: vec![],
                sub: String::new(),
                selected: None,
                scroll_to: None,
                built_for: None,
            },
            confirm: None,
            info: None,
            toast: None,
        };
        if let Some(p) = start {
            app.start_scan(ctx, &p);
        }
        app
    }

    fn save_settings(&self) {
        let p = settings_path();
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        let _ = std::fs::write(p, format!("include_phones={}\n", self.include_phones as u8));
    }

    fn start_scan(&mut self, ctx: &egui::Context, path: &str) {
        match E::normalize(path) {
            Err(e) => self.info = Some(e),
            Ok(root) => {
                if let Some(s) = &self.scan {
                    s.prog.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                if let Some(d) = &self.dups {
                    d.prog.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                self.path_in = root.clone();
                self.page = Page::Home;
                self.next_id += 1;
                self.scan = Some(E::start_scan(root, self.next_id, self.include_phones, ctx.clone()));
            }
        }
    }

    // ------------------------------------------------------------ acciones

    fn apply(&mut self, ctx: &egui::Context, acts: Vec<Act>) {
        for a in acts {
            match a {
                Act::Scan(p) => self.start_scan(ctx, &p),
                Act::Browse => {
                    let start = if self.path_in.trim().is_empty() { E::home() } else { self.path_in.clone() };
                    if let Some(p) = win::pick_folder(&start) {
                        self.start_scan(ctx, &p);
                    }
                }
                Act::CancelScan => {
                    if let Some(s) = self.scan.take() {
                        s.prog.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                }
                Act::StartDups => {
                    if let Some(d) = &self.data {
                        self.dups = Some(E::start_dups(d, ctx.clone()));
                    }
                }
                Act::CancelDups => {
                    if let Some(d) = self.dups.take() {
                        d.prog.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                }
                Act::OpenList(title, flt) => {
                    let l = &mut self.list;
                    if self.page != Page::List {
                        l.back = self.page;
                    }
                    l.dups = false;
                    l.title = title;
                    l.flt = flt;
                    l.search.clear();
                    l.collapsed.clear();
                    l.checked.clear();
                    l.selected = None;
                    self.page = Page::List;
                    self.fill_list();
                }
                Act::OpenDups => {
                    if self.dup_groups.as_ref().map_or(true, |g| g.is_empty()) {
                        continue;
                    }
                    let l = &mut self.list;
                    if self.page != Page::List {
                        l.back = self.page;
                    }
                    l.dups = true;
                    l.title = "Archivos duplicados".into();
                    l.flt = Filter::default();
                    l.collapsed.clear();
                    l.checked.clear();
                    l.selected = None;
                    self.page = Page::List;
                    self.fill_list();
                }
                Act::OpenFolders(target) => {
                    if self.data.is_none() {
                        continue;
                    }
                    self.page = Page::Folders;
                    let id = self.data.as_ref().map(|d| d.id);
                    if self.fold.built_for != id || !self.fold.search.is_empty() {
                        self.fold.search.clear();
                        self.fold.expanded = [0].into();
                        self.fold.selected = None;
                    }
                    if let Some(t) = target {
                        self.fold.flat = false;
                        self.reveal_folder(t);
                    }
                    self.fill_folders();
                }
                Act::Back => {
                    self.page = if self.page == Page::List { self.list.back } else { Page::Home };
                    if self.page == Page::Folders {
                        self.fill_folders(); // tamaños nuevos si se borró algo
                    }
                }
                Act::Open(p) => {
                    if !win::open(&p) {
                        self.info = Some(format!("No se pudo abrir:\n{p}"));
                    }
                }
                Act::Reveal(p) => win::reveal(&p),
                Act::Copy(s) => {
                    ctx.copy_text(s);
                    self.toast = Some(("Ruta copiada".into(), Instant::now()));
                }
                Act::AskTrash(v) => {
                    if !v.is_empty() {
                        self.confirm = Some(v);
                    }
                }
                Act::Trash(v) => self.trash(v),
                Act::Check(v, on) => {
                    for i in v {
                        if on {
                            self.list.checked.insert(i);
                        } else {
                            self.list.checked.remove(&i);
                        }
                    }
                }
                Act::ToggleGroup(g) => {
                    if !self.list.collapsed.remove(&g) {
                        self.list.collapsed.insert(g);
                    }
                    self.rebuild_rows();
                }
                Act::MarkCopies => {
                    let l = &mut self.list;
                    for g in &l.groups {
                        for (k, &i) in g.items.iter().enumerate() {
                            if k > 0 {
                                l.checked.insert(i);
                            } else {
                                l.checked.remove(&i);
                            }
                        }
                    }
                }
                Act::FoldToggle(d) => {
                    if !self.fold.expanded.remove(&d) {
                        self.fold.expanded.insert(d);
                    }
                    self.fill_folders();
                }
                Act::FoldReveal(d) => {
                    self.fold.flat = false;
                    self.fold.search.clear();
                    self.reveal_folder(d);
                    self.fill_folders();
                }
                Act::Refill => {
                    if self.page == Page::List {
                        self.fill_list();
                    } else {
                        self.fill_folders();
                    }
                }
            }
        }
    }

    fn trash(&mut self, v: Vec<u32>) {
        let Some(data) = self.data.as_mut() else { return };
        let paths: Vec<String> = v.iter().map(|&i| data.path(i)).collect();
        let moved: HashSet<String> = win::trash(&paths).into_iter().collect();
        let ok: HashSet<u32> = v.iter().zip(&paths).filter(|(_, p)| moved.contains(*p)).map(|(&i, _)| i).collect();
        let freed: u64 = ok.iter().map(|&i| data.files[i as usize].size).sum();
        data.remove(&ok, &mut self.dup_groups);
        for i in &ok {
            self.list.checked.remove(i);
        }
        let failed = v.len() - ok.len();
        let mut msg = format!("{} archivos movidos a la papelera ({}).", num(ok.len()), fmt(freed));
        if failed > 0 {
            msg += &format!("\n{} no se pudieron mover (en uso o sin permiso).", num(failed));
            self.info = Some(msg.clone());
        }
        self.toast = Some((msg.replace('\n', "  "), Instant::now()));
        self.thumbs.clear_files();
        self.fold.built_for = None;
        if self.page == Page::List {
            self.fill_list();
        }
    }

    fn fill_list(&mut self) {
        let l = &mut self.list;
        l.groups.clear();
        if l.dups {
            let g = self.dup_groups.as_deref().unwrap_or(&[]);
            let wasted: u64 = g.iter().map(|(s, v)| s * (v.len() as u64 - 1)).sum();
            l.sub = format!("{} grupos · {} recuperables", num(g.len()), fmt(wasted));
            for (s, v) in g.iter().take(1500) {
                l.groups.push(Group {
                    title: format!("{} copias  ·  {} cada una", v.len(), fmt(*s)),
                    right: format!("libera {}", fmt(s * (v.len() as u64 - 1))),
                    items: v.clone(),
                    more: 0,
                });
            }
            l.grouped = true;
        } else if let Some(data) = self.data.as_mut() {
            let idx = data.query(&l.flt, &l.search, l.sort);
            let size = |v: &[u32]| v.iter().map(|&i| data.files[i as usize].size).sum::<u64>();
            l.sub = format!("{} archivos · {}", num(idx.len()), fmt(size(&idx)));
            let by_size = matches!(l.sort, Sort::SizeDesc | Sort::SizeAsc);
            if l.grouped && by_size {
                let mut by: Vec<Vec<u32>> = vec![vec![]; 7];
                for &i in &idx {
                    by[data.files[i as usize].bkt as usize].push(i);
                }
                let order: Vec<usize> = if l.sort == Sort::SizeAsc { (0..7).rev().collect() } else { (0..7).collect() };
                for b in order {
                    let v = std::mem::take(&mut by[b]);
                    if v.is_empty() {
                        continue;
                    }
                    let more = v.len().saturating_sub(2000);
                    l.groups.push(Group {
                        title: format!("{}  ·  {}", BUCKETS[b].0, BUCKETS[b].1),
                        right: format!("{} archivos · {}", num(v.len()), fmt(size(&v))),
                        items: v.into_iter().take(2000).collect(),
                        more,
                    });
                }
            } else {
                let more = idx.len().saturating_sub(5000);
                l.groups.push(Group { title: String::new(), right: String::new(), items: idx.into_iter().take(5000).collect(), more });
            }
        }
        self.rebuild_rows();
    }

    fn rebuild_rows(&mut self) {
        let l = &mut self.list;
        let grouped = l.dups || (l.grouped && matches!(l.sort, Sort::SizeDesc | Sort::SizeAsc));
        l.rows.clear();
        for (k, g) in l.groups.iter().enumerate() {
            if grouped {
                l.rows.push(Row::Group(k));
                if l.collapsed.contains(&k) {
                    continue;
                }
            }
            l.rows.extend(g.items.iter().map(|&i| Row::Leaf(i)));
            if g.more > 0 {
                l.rows.push(Row::More(g.more));
            }
        }
    }

    fn reveal_folder(&mut self, target: u32) {
        let Some(data) = &self.data else { return };
        let mut d = target;
        while d != NONE {
            self.fold.expanded.insert(d);
            d = data.dirs[d as usize].parent;
        }
        self.fold.expanded.remove(&target);
        self.fold.expanded.insert(target);
        self.fold.selected = Some(target);
        self.fold.scroll_to = Some(usize::MAX); // se calcula al rehacer las filas
    }

    fn fill_folders(&mut self) {
        let Some(data) = &self.data else { return };
        let f = &mut self.fold;
        f.built_for = Some(data.id);
        f.rows.clear();
        let (root_b, _) = data.root_total();
        let total = root_b.max(1) as f32;
        if f.flat || !f.search.trim().is_empty() {
            let (v, count) = data.folder_flat(&f.search, 3000);
            for d in v {
                f.rows.push(FRow::Dir { d, depth: 0, frac: data.dirs[d as usize].own_b as f32 / total, has: false });
            }
            f.sub = format!(
                "{} carpetas con archivos · ordenadas por lo que pesan sus archivos propios (sin subcarpetas){}",
                num(count),
                if count > 3000 { " · se muestran 3.000" } else { "" }
            );
        } else {
            fn walk(data: &Data, exp: &HashSet<u32>, d: u32, depth: u16, frac: f32, out: &mut Vec<FRow>) {
                let has = !data.children(d).is_empty();
                out.push(FRow::Dir { d, depth, frac, has: has || data.dirs[d as usize].own_b > 0 });
                if !exp.contains(&d) {
                    return;
                }
                let pt = data.dirs[d as usize].tot_b.max(1) as f32;
                let mut kids: Vec<(u64, Option<u32>)> =
                    data.children(d).into_iter().map(|c| (data.dirs[c as usize].tot_b, Some(c))).collect();
                let own = data.dirs[d as usize].own_b;
                if own > 0 && has {
                    kids.push((own, None));
                }
                kids.sort_by_key(|k| std::cmp::Reverse(k.0));
                for (b, k) in kids.into_iter().take(3000) {
                    match k {
                        Some(c) => walk(data, exp, c, depth + 1, b as f32 / pt, out),
                        None => out.push(FRow::Files { d, depth: depth + 1, frac: b as f32 / pt }),
                    }
                }
            }
            walk(data, &f.expanded, 0, 0, 1.0, &mut f.rows);
            f.sub = format!("{} · {} en {} carpetas", data.root, fmt(root_b), num(data.folder_count()));
        }
        if f.scroll_to == Some(usize::MAX) {
            f.scroll_to = f.selected.and_then(|s| f.rows.iter().position(|r| matches!(r, FRow::Dir { d, .. } if *d == s)));
        }
    }
}

// ------------------------------------------------------------------ piezas de interfaz

#[derive(Clone, Copy, PartialEq)]
enum Btn {
    Normal,
    Primary,
    Danger,
    Chip,
    Flat,
}

fn button(ui: &mut Ui, label: &str, kind: Btn) -> Response {
    let (fill, stroke, color) = match kind {
        Btn::Normal => (CARD2, LINE, TEXT),
        Btn::Primary => (ACCENT, ACCENT, rgb(0x06192b)),
        Btn::Danger => (DANGER, DANGER, rgb(0x2a0702)),
        Btn::Chip => (CARD, LINE, MUTED),
        Btn::Flat => (Color32::TRANSPARENT, Color32::TRANSPARENT, MUTED),
    };
    let txt = if matches!(kind, Btn::Chip) { rt(label, 14.0, color) } else { bold(label, 14.0, color) };
    let txt = if kind == Btn::Flat { rt(label, 24.0, color) } else { txt };
    let r = ui.add(
        egui::Button::new(txt)
            .fill(fill)
            .stroke(Stroke::new(1.0, stroke))
            .corner_radius(if kind == Btn::Chip || kind == Btn::Flat { 18 } else { 12 })
            .min_size(Vec2::new(0.0, 36.0)),
    );
    r.on_hover_cursor(CursorIcon::PointingHand)
}

/// Fila clicable de altura fija. Devuelve (rect interior, respuesta).
fn row(ui: &mut Ui, h: f32, enabled: bool) -> (Rect, Response) {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), h), if enabled { Sense::click() } else { Sense::hover() });
    if enabled && resp.hovered() {
        ui.painter().rect_filled(rect, 12.0, HOVER);
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    (rect.shrink2(Vec2::new(8.0, 0.0)), resp)
}

/// Valor alineado a la derecha: tamaño en negrita y, debajo, el número de archivos.
fn value_box(p: &Painter, right: Pos2, main: &str, small: &str) {
    if small.is_empty() {
        text(p, right, Align2::RIGHT_CENTER, main, font(14.0, true), TEXT, 110.0);
        return;
    }
    text(p, right + Vec2::new(0.0, -9.0), Align2::RIGHT_CENTER, main, font(14.0, true), TEXT, 110.0);
    text(p, right + Vec2::new(0.0, 10.0), Align2::RIGHT_CENTER, small, font(12.0, false), DIM, 110.0);
}

/// Tarjeta con título y subtítulo. Devuelve true si se hizo clic en el encabezado.
fn card(ui: &mut Ui, title: &str, sub: &str, header_click: bool, body: impl FnOnce(&mut Ui)) -> bool {
    let mut clicked = false;
    egui::Frame::new()
        .fill(CARD)
        .corner_radius(20)
        .inner_margin(Margin { left: 26, right: 26, top: 22, bottom: 22 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let head = ui
                .vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(rt(title, 21.0, TEXT));
                    if !sub.is_empty() {
                        ui.add(egui::Label::new(rt(sub, 13.0, MUTED)).wrap());
                    }
                })
                .response
                .rect;
            if header_click {
                let r = ui.interact(head, ui.scope_id().with(("head", title)), Sense::click());
                if r.hovered() {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }
                chevron(ui.painter(), Pos2::new(ui.max_rect().right(), head.top() + 14.0), MUTED);
                clicked = r.clicked();
            }
            ui.add_space(12.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            body(ui);
        });
    ui.add_space(18.0);
    clicked
}

fn progress_bar(ui: &mut Ui, frac: Option<f32>, h: f32) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), h), Sense::hover());
    let p = ui.painter();
    p.rect_filled(r, h / 2.0, TRACK);
    match frac {
        Some(f) => {
            if f > 0.0 {
                p.rect_filled(Rect::from_min_size(r.min, Vec2::new(r.width() * f.min(1.0), h)), h / 2.0, ACCENT);
            }
        }
        None => {
            // indeterminada: un tramo que recorre la barra
            let t = ui.input(|i| i.time) as f32;
            let w = r.width() * 0.25;
            let x = r.left() + ((t * 0.6).fract() * (r.width() + w)) - w;
            let seg = Rect::from_min_max(Pos2::new(x.max(r.left()), r.top()), Pos2::new((x + w).min(r.right()), r.bottom()));
            if seg.width() > 0.0 {
                p.rect_filled(seg, h / 2.0, ACCENT);
            }
            ui.ctx().request_repaint();
        }
    }
}

const TILE: f32 = 116.0;

/// Mosaico de archivo con miniatura (o icono), nombre y tamaño; o el de «Ver más».
fn tile(ui: &mut Ui, th: &mut Thumbs, file: Option<(&str, u64)>, more: Option<&str>) -> Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::splat(TILE), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    let p = ui.painter().with_clip_rect(r);
    p.rect_filled(r, 8.0, if resp.hovered() { rgb(0x2f2f33) } else { CARD2 });
    if let Some((path, size)) = file {
        match th.get(format!("t:{path}"), path, 232, false) {
            Some(t) => {
                // recorte que llena el cuadro
                let s = t.resolution_vec2();
                let k = (TILE / s.x).max(TILE / s.y);
                let img = Rect::from_center_size(r.center(), s * k);
                p.image(t.id(), img, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
            }
            None => paper(&p, Rect::from_center_size(r.center() - Vec2::new(0.0, 10.0), Vec2::splat(44.0)), MUTED),
        }
        let cap = Rect::from_min_max(Pos2::new(r.left(), r.bottom() - 26.0), r.max);
        p.rect_filled(cap, CornerRadius { nw: 0, ne: 0, sw: 8, se: 8 }, Color32::from_black_alpha(150));
        text(&p, Pos2::new(r.left() + 6.0, cap.center().y), Align2::LEFT_CENTER, basename(path), font(11.5, false), TEXT, TILE - 12.0);
        let badge = fmt(size);
        let g = galley(&p, &badge, font(11.5, false), rgb(0xdddddd), 100.0);
        let br = Rect::from_min_size(Pos2::new(r.right() - g.size().x - 18.0, r.top() + 6.0), Vec2::new(g.size().x + 12.0, 20.0));
        p.rect_filled(br, 8.0, Color32::from_black_alpha(160));
        p.galley(br.center() - g.size() / 2.0, g, TEXT);
        resp.clone().on_hover_text(format!("{path}\n{}", fmt(size)))
    } else {
        let label = more.unwrap_or("Ver");
        let g = galley(&p, label, font(19.0, false), rgb(0xeeeeee), 200.0);
        let pill = Rect::from_center_size(r.center(), Vec2::new(g.size().x + 40.0, 36.0));
        p.rect(pill, 18.0, Color32::from_black_alpha(90), Stroke::new(2.0, rgb(0xeeeeee)), egui::StrokeKind::Inside);
        p.galley(pill.center() - g.size() / 2.0, g, TEXT);
        resp
    }
}

// ------------------------------------------------------------------ páginas

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.thumbs.poll(&ctx);

        // resultados de los hilos
        if let Some(s) = &self.scan {
            if let Ok(d) = s.rx.try_recv() {
                self.data = Some(d);
                self.scan = None;
                self.dup_groups = None;
                self.dups = None;
                self.thumbs.clear_files();
                self.fold.built_for = None;
                self.fold.expanded = [0].into();
            } else {
                ctx.request_repaint_after(Duration::from_millis(250));
            }
        }
        if let Some(d) = &self.dups {
            if let Ok(g) = d.rx.try_recv() {
                if self.data.as_ref().map(|x| x.id) == Some(d.scan_id) {
                    self.dup_groups = Some(g);
                }
                self.dups = None;
            } else {
                ctx.request_repaint_after(Duration::from_millis(250));
            }
        }
        // búsquedas con un pequeño retardo mientras se escribe
        let mut acts = Vec::new();
        for edited in [&mut self.list.edited, &mut self.fold.edited] {
            if let Some(t) = *edited {
                if t.elapsed() >= Duration::from_millis(280) {
                    *edited = None;
                    acts.push(Act::Refill);
                } else {
                    ctx.request_repaint_after(Duration::from_millis(280) - t.elapsed());
                }
            }
        }
        if self.page != Page::Home && ctx.input(|i| i.key_pressed(Key::Escape)) && self.confirm.is_none() {
            acts.push(Act::Back);
        }

        egui::Frame::new().fill(BG).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            match self.page {
                Page::Home => self.home(ui, &mut acts),
                Page::List => self.list_page(ui, &mut acts),
                Page::Folders => self.folders_page(ui, &mut acts),
            }
        });
        self.dialogs(&ctx, &mut acts);
        self.apply(&ctx, acts);
    }
}

impl App {
    fn dialogs(&mut self, ctx: &egui::Context, acts: &mut Vec<Act>) {
        if let Some(v) = &self.confirm {
            let (n, total) = match &self.data {
                Some(d) => (v.len(), v.iter().map(|&i| d.files[i as usize].size).sum::<u64>()),
                None => (0, 0),
            };
            let mut close = false;
            egui::Modal::new(Id::unique("confirm")).show(ctx, |ui| {
                ui.set_width(420.0);
                ui.label(rt("Mover a la papelera", 19.0, TEXT));
                ui.add_space(8.0);
                ui.add(
                    egui::Label::new(rt(
                        format!(
                            "¿Mover {} {} ({}) a la Papelera de reciclaje?\n\nPodrás restaurarlos desde la Papelera. El espacio se libera al vaciarla.",
                            num(n),
                            if n == 1 { "archivo" } else { "archivos" },
                            fmt(total)
                        ),
                        14.0,
                        MUTED,
                    ))
                    .wrap(),
                );
                ui.add_space(14.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if button(ui, "Mover a la papelera", Btn::Danger).clicked() {
                        acts.push(Act::Trash(v.clone()));
                        close = true;
                    }
                    if button(ui, "Cancelar", Btn::Normal).clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                        close = true;
                    }
                });
            });
            if close {
                self.confirm = None;
            }
        }
        if let Some(msg) = &self.info {
            let mut close = false;
            egui::Modal::new(Id::unique("info")).show(ctx, |ui| {
                ui.set_width(420.0);
                ui.label(rt("Mis Archivos", 19.0, TEXT));
                ui.add_space(8.0);
                ui.add(egui::Label::new(rt(msg, 14.0, MUTED)).wrap());
                ui.add_space(14.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if button(ui, "Aceptar", Btn::Primary).clicked() || ui.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Escape)) {
                        close = true;
                    }
                });
            });
            if close {
                self.info = None;
            }
        }
        if let Some((msg, t)) = &self.toast {
            if t.elapsed() > Duration::from_secs(8) {
                self.toast = None;
            } else {
                let screen = ctx.content_rect();
                egui::Area::new(Id::unique("toast"))
                    .fixed_pos(Pos2::new(screen.left() + 20.0, screen.bottom() - 52.0))
                    .show(ctx, |ui| {
                        egui::Frame::new().fill(CARD2).stroke(Stroke::new(1.0, LINE)).corner_radius(12).inner_margin(Margin::symmetric(14, 9)).show(ui, |ui| {
                            ui.label(rt(msg.as_str(), 13.5, TEXT));
                        });
                    });
                ctx.request_repaint_after(Duration::from_secs(1));
            }
        }
    }

    // ------------------------------------------------------------ inicio

    fn home(&mut self, ui: &mut Ui, acts: &mut Vec<Act>) {
        egui::Frame::new().inner_margin(Margin { left: 28, right: 28, top: 22, bottom: 0 }).show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(8.0, 12.0);
            ui.horizontal(|ui| {
                ui.label(rt("Mis archivos", 27.0, TEXT));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let scanning = self.scan.is_some();
                    if ui.add_enabled_ui(!scanning, |ui| button(ui, "Analizar", Btn::Primary)).inner.clicked()
                        && !self.path_in.trim().is_empty()
                    {
                        acts.push(Act::Scan(self.path_in.clone()));
                    }
                    if button(ui, "Examinar…", Btn::Normal).clicked() {
                        acts.push(Act::Browse);
                    }
                    let dl = self.places.iter().find(|p| p.0 == "Descargas").or(self.places.first()).map(|p| p.1.clone()).unwrap_or_default();
                    let te = ui.add(
                        TextEdit::singleline(&mut self.path_in)
                            .hint_text(rt(format!("Ruta a analizar, p. ej. {dl}"), 14.0, DIM))
                            .desired_width(ui.available_width().clamp(200.0, 520.0) - 170.0)
                            .margin(Margin::symmetric(12, 8)),
                    );
                    if te.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) && !self.path_in.trim().is_empty() {
                        acts.push(Act::Scan(self.path_in.clone()));
                    }
                    let cb = ui
                        .checkbox(&mut self.include_phones, rt("Incluir teléfonos", 14.0, MUTED))
                        .on_hover_text("Teléfonos conectados por Vínculo móvil (carpeta CrossDevice).\nSi se incluyen, aparecen aparte en «Fuera de este disco» y nunca\nse suman al almacenamiento del PC.");
                    if cb.changed() {
                        self.save_settings();
                    }
                });
            });
            ui.horizontal_wrapped(|ui| {
                for (root, total, used, free) in &self.drives {
                    let r = button(ui, &format!("{}  ·  {} libres", &root[..2], fmt(*free)), Btn::Chip).on_hover_text(format!(
                        "{} libres de {} ({}% en uso)",
                        fmt(*free),
                        fmt(*total),
                        (*used as f64 / *total as f64 * 100.0).round()
                    ));
                    if r.clicked() {
                        acts.push(Act::Scan(root.clone()));
                    }
                }
                for (name, path) in &self.places {
                    if button(ui, name, Btn::Chip).on_hover_text(path.as_str()).clicked() {
                        acts.push(Act::Scan(path.clone()));
                    }
                }
            });
            ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.add_space(8.0);
                ui.spacing_mut().item_spacing.y = 0.0;
                if let Some(s) = &self.scan {
                    self.progress_card(ui, s, acts);
                }
                match &self.data {
                    None if self.scan.is_none() => {
                        card(
                            ui,
                            "Elige qué analizar",
                            "Selecciona una unidad o carpeta de arriba, escribe una ruta o usa «Examinar…». Mediré cada archivo y los agruparé por tamaño, tipo y carpeta.",
                            false,
                            |_| {},
                        );
                    }
                    Some(_) => self.summary(ui, acts),
                    None => {}
                }
                ui.add_space(10.0);
            });
        });
    }

    fn progress_card(&self, ui: &mut Ui, s: &Scan, acts: &mut Vec<Act>) {
        use std::sync::atomic::Ordering::Relaxed;
        let pg = &s.prog;
        card(ui, &format!("Analizando {}", s.root), "", false, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.label(bold(format!("{} archivos", num(pg.files.load(Relaxed))), 36.0, TEXT));
            ui.label(rt(
                format!(
                    "{} · {} en el disco · {} carpetas · {:.0} s",
                    pg.phase.lock().unwrap(),
                    fmt(pg.bytes.load(Relaxed)),
                    num(pg.dirs.load(Relaxed)),
                    s.started.elapsed().as_secs_f32()
                ),
                13.0,
                MUTED,
            ));
            progress_bar(ui, None, 8.0);
            let cur = pg.current.lock().unwrap().clone();
            let w = ui.available_width();
            let el = elide_middle(ui.painter(), &cur, &font(12.0, false), w);
            ui.label(rt(el, 12.0, DIM));
            ui.add_space(8.0);
            if button(ui, "Cancelar", Btn::Normal).clicked() {
                acts.push(Act::CancelScan);
            }
        });
    }

    fn summary(&mut self, ui: &mut Ui, acts: &mut Vec<Act>) {
        let width = ui.available_width();
        let left_w = (width - 18.0) * 21.0 / 41.0;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(18.0, 0.0);
            ui.allocate_ui_with_layout(Vec2::new(left_w, 0.0), Layout::top_down(Align::Min), |ui| {
                ui.set_width(left_w);
                self.storage_card(ui, acts);
                self.external_card(ui, acts);
            });
            let rw = ui.available_width();
            ui.allocate_ui_with_layout(Vec2::new(rw, 0.0), Layout::top_down(Align::Min), |ui| {
                ui.set_width(rw);
                self.buckets_card(ui, acts);
                self.large_card(ui, acts);
                self.dups_card(ui, acts);
                self.folders_card(ui, acts);
            });
        });
    }

    fn storage_card(&mut self, ui: &mut Ui, acts: &mut Vec<Act>) {
        let d = self.data.as_ref().unwrap();
        let s = &d.summary;
        card(ui, "Almacenamiento", &d.root, false, |ui| {
            let mut cats: Vec<&(u8, u64, usize)> = s.cats.iter().filter(|c| c.1 > 0).collect();
            cats.sort_by_key(|c| std::cmp::Reverse(c.1));
            let denom = s.disk.map_or(s.total.max(1), |x| x.0) as f32;
            let mut segs: Vec<(f32, Color32)> = cats.iter().map(|c| (c.1 as f32 / denom, cat_color(c.0))).collect();
            let (big, big_lbl) = match s.disk {
                Some((t, u, _)) => (format!("{}%", (u as f64 / t as f64 * 100.0).round()), "del disco en uso"),
                None => (fmt(s.total), "analizados"),
            };
            ui.horizontal(|ui| {
                ui.with_layout(Layout::left_to_right(Align::Max), |ui| {
                    ui.label(bold(big, 58.0, TEXT));
                    ui.add_space(4.0);
                    ui.label(rt(big_lbl, 21.0, TEXT));
                    ui.add_space(0.0);
                });
            });
            let rest = s.disk.map_or(0, |(_, u, _)| u.saturating_sub(s.total));
            if let Some((t, u, _)) = s.disk {
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.label(rt(fmt(u), 17.0, TEXT));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(rt(fmt(t), 17.0, TEXT)));
                });
                if rest > 0 {
                    segs.push((rest as f32 / t as f32, REST));
                }
            }
            ui.add_space(4.0);
            let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::hover());
            seg_bar(ui.painter(), r, &segs);
            ui.add_space(16.0);
            let legend = |ui: &mut Ui, color: Color32, name: &str, small: &str, size: String| -> bool {
                let (r, resp) = row(ui, 52.0, true);
                let p = ui.painter();
                let dot = Rect::from_min_size(Pos2::new(r.left(), r.center().y - 5.5), Vec2::new(22.0, 11.0));
                p.rect_filled(dot, 5.0, color);
                let x = r.left() + 38.0;
                text(p, Pos2::new(x, r.center().y - 9.0), Align2::LEFT_CENTER, name, font(17.0, false), TEXT, r.width() - 200.0);
                text(p, Pos2::new(x, r.center().y + 12.0), Align2::LEFT_CENTER, small, font(12.0, false), DIM, r.width() - 200.0);
                text(p, Pos2::new(r.right() - 26.0, r.center().y), Align2::RIGHT_CENTER, &size, font(17.0, true), TEXT, 140.0);
                chevron(p, Pos2::new(r.right(), r.center().y), MUTED);
                resp.clicked()
            };
            for c in &cats {
                let name = CATEGORIES[c.0 as usize].0;
                if legend(ui, cat_color(c.0), name, &format!("{} archivos", num(c.2)), fmt(c.1)) {
                    acts.push(Act::OpenList(name.into(), Filter { cat: Some(c.0), ..Default::default() }));
                }
            }
            if let Some((_, _, free)) = s.disk {
                if rest > 0 {
                    let whole = d.root.len() <= 3;
                    legend_static(ui, REST, if whole { "Sistema y sin acceso" } else { "Resto del disco" },
                        if whole { "Archivos protegidos o reservados por Windows" } else { "Fuera de la carpeta analizada" }, fmt(rest), false);
                }
                legend_static(ui, FREE, "Espacio libre", "", fmt(free), true);
            }
            ui.add_space(10.0);
            let mut info = format!("{} archivos en este disco · suman {}", num(s.count), fmt(s.total));
            if let Some((_, u, _)) = s.disk {
                info += &format!(" de los {} usados", fmt(u));
            }
            info += &format!(" · {:.1} s", d.elapsed);
            if d.denied > 0 {
                info += &format!(" · {} carpetas sin permiso", num(d.denied));
            }
            ui.add(egui::Label::new(rt(info, 12.0, DIM)).wrap());
        });
    }

    fn external_card(&mut self, ui: &mut Ui, acts: &mut Vec<Act>) {
        let d = self.data.as_ref().unwrap();
        let s = &d.summary;
        if s.external.is_empty() && d.skipped_phones.is_empty() {
            return;
        }
        card(ui, "Fuera de este disco", "No se suman al almacenamiento ni aparecen en las demás listas", false, |ui| {
            for x in &s.external {
                let (title, desc) = match x.kind {
                    Kind::Phone => (format!("Teléfono {}", x.name), "Archivos del teléfono vistos por Vínculo móvil. No ocupan espacio en el PC."),
                    Kind::Cloud => (format!("{} (solo en la nube)", x.name), "Solo en la nube: aparecen en la carpeta pero no están descargados."),
                    _ => (x.name.clone(), "El mismo archivo visto en dos carpetas de Windows; ocupa espacio una sola vez."),
                };
                let (r, resp) = row(ui, 60.0, true);
                let p = ui.painter();
                src_icon(p, Rect::from_center_size(Pos2::new(r.left() + 13.0, r.center().y), Vec2::splat(26.0)), x.kind);
                let w = r.width() - 200.0;
                text(p, Pos2::new(r.left() + 40.0, r.center().y - 10.0), Align2::LEFT_CENTER, &title, font(14.0, false), TEXT, w);
                text(p, Pos2::new(r.left() + 40.0, r.center().y + 10.0), Align2::LEFT_CENTER, desc, font(12.0, false), DIM, w);
                value_box(p, Pos2::new(r.right() - 26.0, r.center().y), &fmt(x.bytes), &format!("{} archivos", num(x.count)));
                chevron(p, Pos2::new(r.right(), r.center().y), MUTED);
                let resp = resp.on_hover_text(desc);
                if resp.clicked() {
                    acts.push(Act::OpenList(title, Filter { src: x.id, ..Default::default() }));
                }
            }
            for (name, _) in &d.skipped_phones {
                let (r, _) = row(ui, 60.0, false);
                let p = ui.painter();
                src_icon(p, Rect::from_center_size(Pos2::new(r.left() + 13.0, r.center().y), Vec2::splat(26.0)), Kind::Phone);
                text(p, Pos2::new(r.left() + 40.0, r.center().y - 10.0), Align2::LEFT_CENTER, &format!("Teléfono {name} · no incluido"), font(14.0, false), TEXT, r.width() - 50.0);
                text(p, Pos2::new(r.left() + 40.0, r.center().y + 10.0), Align2::LEFT_CENTER,
                    "Está conectado por Vínculo móvil y se ignoró. Para verlo aparte, activa «Incluir teléfonos» y vuelve a analizar.",
                    font(12.0, false), DIM, r.width() - 50.0);
            }
        });
    }

    fn buckets_card(&mut self, ui: &mut Ui, acts: &mut Vec<Act>) {
        let s = &self.data.as_ref().unwrap().summary;
        let groups = s.buckets.iter().filter(|b| b.2 > 0).count();
        let mx = s.buckets.iter().map(|b| b.1).max().unwrap_or(1).max(1) as f32;
        card(ui, "Agrupar por tamaño", &format!("{} archivos en {} grupos", num(s.count), groups), false, |ui| {
            for &(i, b, n) in &s.buckets {
                let (r, resp) = row(ui, 50.0, n > 0);
                let p = ui.painter();
                let (c1, c2) = if n > 0 { (TEXT, DIM) } else { (rgb(0x555555), rgb(0x555555)) };
                let bk = BUCKETS[i as usize];
                text(p, Pos2::new(r.left(), r.center().y - 9.0), Align2::LEFT_CENTER, bk.0, font(14.0, true), c1, 120.0);
                text(p, Pos2::new(r.left(), r.center().y + 10.0), Align2::LEFT_CENTER, bk.1, font(12.0, false), c2, 120.0);
                let bar = Rect::from_min_max(Pos2::new(r.left() + 136.0, r.center().y - 5.0), Pos2::new(r.right() - 150.0, r.center().y + 5.0));
                mini_bar(p, bar, b as f32 / mx, None);
                if n > 0 {
                    value_box(p, Pos2::new(r.right() - 26.0, r.center().y), &fmt(b), &format!("{} archivos", num(n)));
                } else {
                    text(p, Pos2::new(r.right() - 26.0, r.center().y - 9.0), Align2::RIGHT_CENTER, &fmt(b), font(14.0, true), c1, 110.0);
                    text(p, Pos2::new(r.right() - 26.0, r.center().y + 10.0), Align2::RIGHT_CENTER, "0 archivos", font(12.0, false), c2, 110.0);
                }
                chevron(p, Pos2::new(r.right(), r.center().y), if n > 0 { MUTED } else { rgb(0x444444) });
                if resp.clicked() {
                    acts.push(Act::OpenList(format!("{} · {}", bk.0, bk.1), Filter { bucket: Some(i), ..Default::default() }));
                }
            }
        });
    }

    fn large_card(&mut self, ui: &mut Ui, acts: &mut Vec<Act>) {
        let d = self.data.as_ref().unwrap();
        let s = &d.summary;
        let sub = if s.large_count > 0 {
            format!("{} en {} archivos de 100 MB o más", fmt(s.large_total), num(s.large_count))
        } else {
            "Ningún archivo supera 100 MB".into()
        };
        let th = &mut self.thumbs;
        let open_large = || Act::OpenList("Archivos grandes · 100 MB o más".into(), Filter { min_size: 100 * MB, ..Default::default() });
        if card(ui, "Archivos grandes", &sub, true, |ui| {
            if s.large.is_empty() {
                ui.label(rt("No hay archivos de 10 MB o más.", 13.0, MUTED));
                return;
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                for &i in s.large.iter().take(3) {
                    let p = d.path(i);
                    if tile(ui, th, Some((&p, d.files[i as usize].size)), None).clicked() {
                        acts.push(Act::Reveal(p));
                    }
                }
                let more = s.large_count.saturating_sub(3);
                let m = if more > 0 { format!("{}+", more) } else { "Ver".into() };
                if tile(ui, th, None, Some(&m)).clicked() {
                    acts.push(open_large());
                }
            });
        }) {
            acts.push(open_large());
        }
    }

    fn dups_card(&mut self, ui: &mut Ui, acts: &mut Vec<Act>) {
        use std::sync::atomic::Ordering::Relaxed;
        let d = self.data.as_ref().unwrap();
        let th = &mut self.thumbs;
        if let Some(x) = &self.dups {
            let (done, total) = (x.prog.done.load(Relaxed), x.prog.total.load(Relaxed));
            let sub = format!("{}… {} / {}", x.prog.phase.lock().unwrap(), num(done), num(total));
            card(ui, "Archivos duplicados", &sub, false, |ui| {
                progress_bar(ui, Some(done as f32 / total.max(1) as f32), 10.0);
                ui.add_space(8.0);
                if button(ui, "Cancelar", Btn::Normal).clicked() {
                    acts.push(Act::CancelDups);
                }
            });
            return;
        }
        match &self.dup_groups {
            None => {
                card(ui, "Archivos duplicados", "Compara el contenido real de los archivos, no solo el nombre", false, |ui| {
                    if button(ui, "Buscar duplicados", Btn::Primary).clicked() {
                        acts.push(Act::StartDups);
                    }
                });
            }
            Some(g) if g.is_empty() => {
                card(ui, "Archivos duplicados", "No se encontraron duplicados", false, |_| {});
            }
            Some(g) => {
                let wasted: u64 = g.iter().map(|(s, v)| s * (v.len() as u64 - 1)).sum();
                let files: usize = g.iter().map(|(_, v)| v.len()).sum();
                let sub = format!("{} recuperables · {} archivos en {} grupos", fmt(wasted), num(files), num(g.len()));
                if card(ui, "Archivos duplicados", &sub, true, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let idx: Vec<u32> = g.iter().flat_map(|(_, v)| v.iter().take(2).copied()).take(3).collect();
                        for i in idx {
                            let p = d.path(i);
                            if tile(ui, th, Some((&p, d.files[i as usize].size)), None).clicked() {
                                acts.push(Act::OpenDups);
                            }
                        }
                        let more = files.saturating_sub(3);
                        let m = if more > 0 { format!("{more}+") } else { "Ver".into() };
                        if tile(ui, th, None, Some(&m)).clicked() {
                            acts.push(Act::OpenDups);
                        }
                    });
                }) {
                    acts.push(Act::OpenDups);
                }
            }
        }
    }

    fn folders_card(&mut self, ui: &mut Ui, acts: &mut Vec<Act>) {
        let d = self.data.as_ref().unwrap();
        let s = &d.summary;
        let th = &mut self.thumbs;
        let fmx = s.folders.iter().map(|f| f.1).max().unwrap_or(1).max(1) as f32;
        if card(ui, "Carpetas más pesadas", &format!("Dentro de {}", d.root), true, |ui| {
            for &(dir, b, n) in &s.folders {
                let (r, resp) = row(ui, 48.0, true);
                let p = ui.painter();
                let ic = Rect::from_center_size(Pos2::new(r.left() + 12.0, r.center().y), Vec2::splat(24.0));
                let name = if dir == NONE { "(archivos sueltos en la raíz)".to_string() } else { basename(d.dir_path(dir)).to_string() };
                let tex = if dir == NONE { None } else { th.get(format!("d:{}", d.dir_path(dir)), d.dir_path(dir), 32, true) };
                match tex {
                    Some(t) => draw_tex(p, ic, &t),
                    None => paper(p, ic, MUTED),
                }
                let x = r.left() + 36.0;
                let w = r.width() - 36.0 - 150.0;
                text(p, Pos2::new(x, r.center().y - 7.0), Align2::LEFT_CENTER, &name, font(14.0, false), TEXT, w);
                mini_bar(p, Rect::from_min_size(Pos2::new(x, r.center().y + 8.0), Vec2::new(w, 5.0)), b as f32 / fmx, Some(FOLDER));
                value_box(p, Pos2::new(r.right() - 26.0, r.center().y), &fmt(b), &format!("{} archivos", num(n)));
                chevron(p, Pos2::new(r.right(), r.center().y), MUTED);
                if resp.clicked() {
                    acts.push(if dir == NONE {
                        Act::OpenList("Archivos sueltos en la raíz".into(), Filter { folder: Some(0), direct: true, ..Default::default() })
                    } else {
                        Act::OpenFolders(Some(dir))
                    });
                }
            }
            ui.add_space(8.0);
            if button(ui, "Ver todas las carpetas", Btn::Normal).clicked() {
                acts.push(Act::OpenFolders(None));
            }
        }) {
            acts.push(Act::OpenFolders(None));
        }
    }

    // ------------------------------------------------------------ lista de archivos

    fn header(ui: &mut Ui, title: &str, sub: &str, acts: &mut Vec<Act>) {
        ui.horizontal(|ui| {
            if button(ui, "‹", Btn::Flat).on_hover_text("Volver (Esc)").clicked() {
                acts.push(Act::Back);
            }
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.label(rt(title, 21.0, TEXT));
                ui.label(rt(sub, 13.0, MUTED));
            });
        });
    }

    fn list_page(&mut self, ui: &mut Ui, acts: &mut Vec<Act>) {
        let Some(data) = self.data.as_ref() else { return };
        let l = &mut self.list;
        let th = &mut self.thumbs;
        let external = l.flt.src != 0;
        egui::Frame::new().inner_margin(Margin::symmetric(20, 16)).show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(8.0, 10.0);
            App::header(ui, &l.title, &l.sub, acts);
            if l.dups {
                if button(ui, "Marcar copias (conservar la más antigua)", Btn::Normal).clicked() {
                    acts.push(Act::MarkCopies);
                }
            } else {
                ui.horizontal(|ui| {
                    let mut changed = false;
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        changed |= ui.checkbox(&mut l.grouped, rt("Agrupar por tamaño", 14.0, MUTED)).changed();
                        let names = [
                            (Sort::SizeDesc, "Más pesados primero"),
                            (Sort::SizeAsc, "Más livianos primero"),
                            (Sort::DateDesc, "Más recientes"),
                            (Sort::DateAsc, "Más antiguos"),
                            (Sort::Name, "Nombre (A–Z)"),
                        ];
                        let cur = names.iter().find(|n| n.0 == l.sort).unwrap().1;
                        egui::ComboBox::from_id_salt("sort").selected_text(cur).width(190.0).show_ui(ui, |ui| {
                            for (k, n) in names {
                                changed |= ui.selectable_value(&mut l.sort, k, n).changed();
                            }
                        });
                        let te = ui.add(
                            TextEdit::singleline(&mut l.search)
                                .hint_text(rt("Buscar por nombre o ruta…", 14.0, DIM))
                                .desired_width(ui.available_width())
                                .margin(Margin::symmetric(12, 8)),
                        );
                        if te.changed() {
                            l.edited = Some(Instant::now());
                        }
                    });
                    if changed {
                        acts.push(Act::Refill);
                    }
                });
            }

            let reserve = if l.checked.is_empty() { 0.0 } else { 70.0 };
            let w = ui.available_width();
            let cols = list_cols(w);
            // encabezado de columnas
            let (hr, _) = ui.allocate_exact_size(Vec2::new(w, 28.0), Sense::hover());
            {
                let p = ui.painter();
                for (k, name) in ["Nombre", "Tamaño", "Modificado", "Carpeta"].iter().enumerate() {
                    let x = hr.left() + cols[k];
                    let (pos, al) = if k == 1 { (Pos2::new(hr.left() + cols[2] - 16.0, hr.center().y), Align2::RIGHT_CENTER) } else { (Pos2::new(x + 4.0, hr.center().y), Align2::LEFT_CENTER) };
                    text(p, pos, al, name, font(13.0, false), DIM, 200.0);
                }
                p.line_segment([hr.left_bottom(), hr.right_bottom()], Stroke::new(1.0, LINE));
            }
            let h = (ui.available_height() - reserve).max(100.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            let row_h = 32.0;
            ScrollArea::vertical().id_salt("list").max_height(h).auto_shrink([false, false]).show_rows(ui, row_h, l.rows.len(), |ui, range| {
                for k in range {
                    let rw = l.rows[k];
                    let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), row_h), Sense::click());
                    let p = ui.painter();
                    let cb = Rect::from_center_size(Pos2::new(r.left() + 14.0, r.center().y), Vec2::splat(16.0));
                    let pointer_in_cb = resp.hover_pos().is_some_and(|q| cb.expand(4.0).contains(q));
                    match rw {
                        Row::Group(g) => {
                            let grp = &l.groups[g];
                            let nchk = grp.items.iter().filter(|i| l.checked.contains(i)).count();
                            let st = if nchk == 0 { 0 } else if nchk == grp.items.len() { 1 } else { 2 };
                            if resp.hovered() {
                                p.rect_filled(r, 0.0, CARD);
                            }
                            checkbox(p, cb, st, pointer_in_cb);
                            let open = !l.collapsed.contains(&g);
                            let tri = Pos2::new(r.left() + 36.0, r.center().y);
                            let pts = if open {
                                vec![tri + Vec2::new(-4.0, -2.5), tri + Vec2::new(4.0, -2.5), tri + Vec2::new(0.0, 3.0)]
                            } else {
                                vec![tri + Vec2::new(-2.5, -4.0), tri + Vec2::new(3.0, 0.0), tri + Vec2::new(-2.5, 4.0)]
                            };
                            p.add(Shape::convex_polygon(pts, MUTED, Stroke::NONE));
                            text(p, Pos2::new(r.left() + 48.0, r.center().y), Align2::LEFT_CENTER, &grp.title, font(14.0, true), TEXT, cols[2] - 60.0);
                            text(p, Pos2::new(r.right() - 8.0, r.center().y), Align2::RIGHT_CENTER, &grp.right, font(14.0, true), TEXT, 360.0);
                            if resp.clicked() {
                                if pointer_in_cb {
                                    acts.push(Act::Check(grp.items.clone(), st != 1));
                                } else {
                                    acts.push(Act::ToggleGroup(g));
                                }
                            }
                        }
                        Row::More(n) => {
                            text(p, Pos2::new(r.left() + 48.0, r.center().y), Align2::LEFT_CENTER,
                                &format!("… y {} archivos más. Usa la búsqueda para filtrarlos.", num(n)), font(13.0, false), DIM, r.width());
                        }
                        Row::Leaf(i) => {
                            let f = &data.files[i as usize];
                            let path = data.path(i);
                            let sel = l.selected == Some(i);
                            if sel {
                                p.rect_filled(r, 0.0, SELECTED);
                            } else if resp.hovered() {
                                p.rect_filled(r, 0.0, CARD);
                            }
                            let on = l.checked.contains(&i);
                            checkbox(p, cb, on as u8, pointer_in_cb);
                            let ic = Rect::from_center_size(Pos2::new(r.left() + 48.0, r.center().y), Vec2::splat(20.0));
                            match th.file_icon(&path, !external) {
                                Some(t) => draw_tex(p, ic, &t),
                                None => paper(p, ic, cat_color(f.cat)),
                            }
                            let x0 = r.left();
                            text(p, Pos2::new(x0 + 64.0, r.center().y), Align2::LEFT_CENTER, &f.name, font(14.0, false), TEXT, cols[1] - 70.0);
                            text(p, Pos2::new(x0 + cols[2] - 16.0, r.center().y), Align2::RIGHT_CENTER, &fmt(f.size), font(14.0, false), TEXT, cols[2] - cols[1]);
                            text(p, Pos2::new(x0 + cols[2] + 4.0, r.center().y), Align2::LEFT_CENTER, &win::date_str(f.mtime), font(13.0, false), MUTED, cols[3] - cols[2]);
                            let dir = data.dir_path(f.dir);
                            text(p, Pos2::new(x0 + cols[3] + 4.0, r.center().y), Align2::LEFT_CENTER, dir, font(13.0, false), DIM, r.width() - cols[3] - 8.0);
                            if resp.double_clicked() {
                                acts.push(Act::Open(path.clone()));
                            } else if resp.clicked() {
                                if pointer_in_cb {
                                    acts.push(Act::Check(vec![i], !on));
                                } else {
                                    l.selected = Some(i);
                                }
                            }
                            let resp = resp.on_hover_text_at_pointer(&path);
                            resp.context_menu(|ui| {
                                if ui.button("Abrir").clicked() {
                                    acts.push(Act::Open(path.clone()));
                                }
                                if ui.button("Mostrar en la carpeta").clicked() {
                                    acts.push(Act::Reveal(path.clone()));
                                }
                                if ui.button("Copiar ruta").clicked() {
                                    acts.push(Act::Copy(path.clone()));
                                }
                                ui.separator();
                                if ui.button(if on { "Desmarcar" } else { "Marcar" }).clicked() {
                                    acts.push(Act::Check(vec![i], !on));
                                }
                                if !external {
                                    // nunca borrar desde aquí archivos del teléfono o de la nube
                                    ui.separator();
                                    if ui.button("Mover a la papelera").clicked() {
                                        acts.push(Act::AskTrash(vec![i]));
                                    }
                                }
                            });
                        }
                    }
                }
            });
            // barra de acciones de lo marcado
            if !l.checked.is_empty() {
                ui.add_space(10.0);
                let total: u64 = l.checked.iter().map(|&i| data.files[i as usize].size).sum();
                egui::Frame::new().fill(rgb(0x2a2a2e)).stroke(Stroke::new(1.0, rgb(0x3a3a40))).corner_radius(16).inner_margin(Margin { left: 18, right: 10, top: 10, bottom: 10 }).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(bold(format!("{} seleccionados · {}", num(l.checked.len()), fmt(total)), 14.0, TEXT));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if !external && button(ui, "Mover a la papelera", Btn::Danger).clicked() {
                                let mut v: Vec<u32> = l.checked.iter().copied().collect();
                                v.sort_unstable();
                                acts.push(Act::AskTrash(v));
                            }
                            if button(ui, "Mostrar en carpeta", Btn::Normal).clicked() {
                                if let Some(&i) = l.checked.iter().next() {
                                    acts.push(Act::Reveal(data.path(i)));
                                }
                            }
                            if button(ui, "Quitar selección", Btn::Normal).clicked() {
                                acts.push(Act::Check(l.checked.iter().copied().collect(), false));
                            }
                        });
                    });
                });
            }
        });
    }

    // ------------------------------------------------------------ carpetas

    fn folders_page(&mut self, ui: &mut Ui, acts: &mut Vec<Act>) {
        let Some(data) = self.data.as_ref() else { return };
        let f = &mut self.fold;
        let th = &mut self.thumbs;
        egui::Frame::new().inner_margin(Margin::symmetric(20, 16)).show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(8.0, 10.0);
            App::header(ui, "Carpetas más pesadas", &f.sub, acts);
            ui.horizontal(|ui| {
                let modes = [(false, "Árbol · cada carpeta con todo lo que contiene"), (true, "Lista · dónde están realmente los archivos (sin contar subcarpetas)")];
                let cur = modes[f.flat as usize].1;
                let mut changed = false;
                egui::ComboBox::from_id_salt("fmode").selected_text(cur).width(470.0).show_ui(ui, |ui| {
                    for (k, n) in modes {
                        changed |= ui.selectable_value(&mut f.flat, k, n).changed();
                    }
                });
                if changed {
                    acts.push(Act::Refill);
                }
                let te = ui.add(
                    TextEdit::singleline(&mut f.search)
                        .hint_text(rt("Filtrar carpetas por nombre o ruta…", 14.0, DIM))
                        .desired_width(ui.available_width())
                        .margin(Margin::symmetric(12, 8)),
                );
                if te.changed() {
                    f.edited = Some(Instant::now());
                }
            });
            let flat = f.flat || !f.search.trim().is_empty();
            let w = ui.available_width();
            let c = fold_cols(w, flat);
            let (hr, _) = ui.allocate_exact_size(Vec2::new(w, 28.0), Sense::hover());
            {
                let p = ui.painter();
                let heads = [
                    "Carpeta",
                    if flat { "Tamaño propio" } else { "Tamaño" },
                    "Proporción",
                    if flat { "Archivos propios" } else { "Archivos" },
                    "Ubicación",
                ];
                for k in 0..if flat { 5 } else { 4 } {
                    let (pos, al) = match k {
                        1 => (Pos2::new(hr.left() + c[2] - 12.0, hr.center().y), Align2::RIGHT_CENTER),
                        3 => (Pos2::new(hr.left() + c[4] - 12.0, hr.center().y), Align2::RIGHT_CENTER),
                        _ => (Pos2::new(hr.left() + c[k] + 4.0, hr.center().y), Align2::LEFT_CENTER),
                    };
                    text(p, pos, al, heads[k], font(13.0, false), DIM, 200.0);
                }
                p.line_segment([hr.left_bottom(), hr.right_bottom()], Stroke::new(1.0, LINE));
            }
            let row_h = 32.0;
            let h = (ui.available_height() - 30.0).max(100.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut sa = ScrollArea::vertical().id_salt("folders").max_height(h).auto_shrink([false, false]);
            if let Some(k) = f.scroll_to.take() {
                sa = sa.vertical_scroll_offset(k as f32 * row_h);
            }
            let folder_tex = th.folder_icon();
            sa.show_rows(ui, row_h, f.rows.len(), |ui, range| {
                for k in range {
                    let fr = f.rows[k];
                    let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), row_h), Sense::click());
                    let p = ui.painter();
                    let (d, depth, frac, files_row, has) = match fr {
                        FRow::Dir { d, depth, frac, has } => (d, depth, frac, false, has),
                        FRow::Files { d, depth, frac } => (d, depth, frac, true, false),
                    };
                    let dir = &data.dirs[d as usize];
                    let sel = !files_row && f.selected == Some(d);
                    if sel {
                        p.rect_filled(r, 0.0, SELECTED);
                    } else if resp.hovered() {
                        p.rect_filled(r, 0.0, CARD);
                    }
                    let x = r.left() + 6.0 + depth as f32 * 20.0;
                    let tri = Pos2::new(x + 6.0, r.center().y);
                    let open = f.expanded.contains(&d);
                    if has && !flat {
                        let pts = if open {
                            vec![tri + Vec2::new(-4.0, -2.5), tri + Vec2::new(4.0, -2.5), tri + Vec2::new(0.0, 3.0)]
                        } else {
                            vec![tri + Vec2::new(-2.5, -4.0), tri + Vec2::new(3.0, 0.0), tri + Vec2::new(-2.5, 4.0)]
                        };
                        p.add(Shape::convex_polygon(pts, MUTED, Stroke::NONE));
                    }
                    let ic = Rect::from_center_size(Pos2::new(x + 26.0, r.center().y), Vec2::splat(20.0));
                    let (name, bytes, n) = if files_row {
                        paper(p, ic, MUTED);
                        ("(archivos en esta carpeta)".to_string(), dir.own_b, dir.own_n)
                    } else {
                        match &folder_tex {
                            Some(t) => draw_tex(p, ic, t),
                            None => {
                                p.rect_filled(ic.shrink(2.0), 3.0, FOLDER);
                            }
                        }
                        let nm = if d == 0 { dir.path.to_string() } else { basename(&dir.path).to_string() };
                        if flat { (nm, dir.own_b, dir.own_n) } else { (nm, dir.tot_b, dir.tot_n) }
                    };
                    text(p, Pos2::new(x + 42.0, r.center().y), Align2::LEFT_CENTER, &name, font(14.0, false), if files_row { MUTED } else { TEXT }, c[1] - (x - r.left()) - 48.0);
                    text(p, Pos2::new(r.left() + c[2] - 12.0, r.center().y), Align2::RIGHT_CENTER, &fmt(bytes), font(14.0, false), TEXT, c[2] - c[1]);
                    // proporción
                    let bar = Rect::from_min_max(Pos2::new(r.left() + c[2] + 4.0, r.center().y - 4.0), Pos2::new(r.left() + c[3] - 52.0, r.center().y + 4.0));
                    p.rect_filled(bar, 4.0, TRACK);
                    if frac > 0.0 {
                        grad_bar(p, Rect::from_min_size(bar.min, Vec2::new((bar.width() * frac.min(1.0)).max(8.0), 8.0)), FOLDER, rgb(0xf0a35c));
                    }
                    let pct = frac * 100.0;
                    let pct_s = if pct >= 1.0 || pct == 0.0 { format!("{pct:.0} %") } else { "<1 %".into() };
                    text(p, Pos2::new(r.left() + c[3] - 6.0, r.center().y), Align2::RIGHT_CENTER, &pct_s, font(13.0, false), MUTED, 50.0);
                    text(p, Pos2::new(r.left() + c[4] - 12.0, r.center().y), Align2::RIGHT_CENTER, &num(n as usize), font(13.0, false), MUTED, c[4] - c[3]);
                    if flat {
                        let parent = if dir.parent == NONE { "" } else { data.dir_path(dir.parent) };
                        text(p, Pos2::new(r.left() + c[4] + 4.0, r.center().y), Align2::LEFT_CENTER, parent, font(13.0, false), DIM, r.width() - c[4] - 8.0);
                    }
                    let disp = dir.path.to_string();
                    let title = if d == 0 { disp.clone() } else { basename(&disp).to_string() };
                    if resp.double_clicked() {
                        acts.push(if files_row {
                            Act::OpenList(format!("Archivos sueltos en {title}"), Filter { folder: Some(d), direct: true, ..Default::default() })
                        } else {
                            Act::OpenList(title.clone(), Filter { folder: Some(d), ..Default::default() })
                        });
                    } else if resp.clicked() && !files_row {
                        f.selected = Some(d);
                        let on_tri = resp.interact_pointer_pos().is_some_and(|q| (q.x - tri.x).abs() < 12.0);
                        if has && !flat && (on_tri || !open) {
                            acts.push(Act::FoldToggle(d));
                        }
                    }
                    let resp = if files_row { resp } else { resp.on_hover_text_at_pointer(&disp) };
                    resp.context_menu(|ui| {
                        if ui.button("Ver todos sus archivos (más pesados primero)").clicked() {
                            acts.push(Act::OpenList(title.clone(), Filter { folder: Some(d), ..Default::default() }));
                        }
                        if ui.button("Ver solo los archivos sueltos de esta carpeta").clicked() {
                            acts.push(Act::OpenList(format!("Archivos sueltos en {title}"), Filter { folder: Some(d), direct: true, ..Default::default() }));
                        }
                        ui.separator();
                        if ui.button("Abrir en el Explorador").clicked() {
                            acts.push(Act::Open(disp.clone()));
                        }
                        if !files_row && flat && ui.button("Mostrar en el árbol").clicked() {
                            acts.push(Act::FoldReveal(d));
                        }
                        if ui.button("Copiar ruta").clicked() {
                            acts.push(Act::Copy(disp.clone()));
                        }
                    });
                }
            });
            ui.add_space(8.0);
            ui.label(rt(
                "Clic: desplegar · Doble clic: ver los archivos de la carpeta, de más pesado a más liviano · Clic derecho: más opciones",
                12.0,
                DIM,
            ));
        });
    }
}

fn legend_static(ui: &mut Ui, color: Color32, name: &str, small: &str, size: String, outline: bool) {
    let (r, _) = row(ui, 52.0, false);
    let p = ui.painter();
    let dot = Rect::from_min_size(Pos2::new(r.left(), r.center().y - 5.5), Vec2::new(22.0, 11.0));
    p.rect(dot, 5.0, color, Stroke::new(if outline { 1.0 } else { 0.0 }, rgb(0x5a3034)), egui::StrokeKind::Inside);
    let x = r.left() + 38.0;
    if small.is_empty() {
        text(p, Pos2::new(x, r.center().y), Align2::LEFT_CENTER, name, font(17.0, false), TEXT, r.width() - 200.0);
    } else {
        text(p, Pos2::new(x, r.center().y - 9.0), Align2::LEFT_CENTER, name, font(17.0, false), TEXT, r.width() - 200.0);
        text(p, Pos2::new(x, r.center().y + 12.0), Align2::LEFT_CENTER, small, font(12.0, false), DIM, r.width() - 200.0);
    }
    text(p, Pos2::new(r.right() - 26.0, r.center().y), Align2::RIGHT_CENTER, &size, font(17.0, true), TEXT, 140.0);
}

/// Posición x de cada columna de la lista: nombre, tamaño, modificado, carpeta.
fn list_cols(w: f32) -> [f32; 4] {
    let name = (w * 0.40).clamp(300.0, 560.0);
    [0.0, name, name + 130.0, name + 130.0 + 110.0]
}

/// Columnas del árbol: carpeta, tamaño, proporción, archivos, ubicación.
fn fold_cols(w: f32, flat: bool) -> [f32; 5] {
    let name = if flat { (w * 0.30).clamp(260.0, 420.0) } else { (w - 430.0).max(300.0) };
    [0.0, name, name + 110.0, name + 300.0, name + 410.0]
}
