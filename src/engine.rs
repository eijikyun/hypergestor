//! Motor: escaneo, agrupación por tamaño/tipo/carpeta y duplicados. No depende de la interfaz:
//! el escaneo y los duplicados corren en hilos y entregan su resultado por un canal.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::win;

pub const KB: u64 = 1024;
pub const MB: u64 = 1024 * KB;
pub const GB: u64 = 1024 * MB;

/// (nombre, color, extensiones)
pub const CATEGORIES: [(&str, u32, &str); 9] = [
    ("Imágenes", 0xf0826f, "jpg jpeg png gif bmp webp heic heif tif tiff svg raw cr2 nef arw dng psd ai ico avif"),
    ("Videos", 0xc58ff0, "mp4 mkv avi mov wmv flv webm m4v mpg mpeg 3gp ts mts m2ts vob"),
    ("Archivos de audio", 0x8ab4ff, "mp3 wav flac aac ogg m4a wma opus aiff aif mid midi"),
    ("Documentos", 0xd4b483, "pdf doc docx xls xlsx ppt pptx txt rtf odt ods odp csv md epub"),
    ("Instaladores e imágenes de disco", 0xa6d63f, "msi msix msixbundle appx appxbundle iso img vhd vhdx vmdk dmg apk xapk"),
    ("Archivos comprimidos", 0x9eb1c8, "zip rar 7z tar gz tgz bz2 xz zst cab lz lzma"),
    ("Programas", 0x56b8bd, "exe dll sys ocx drv bin dat pak"),
    ("Código y proyectos", 0x4f7fb8, "py js ts jsx tsx html css scss json xml yml yaml java c cpp h hpp cs go rs php rb swift kt sql sh ps1 bat ipynb"),
    ("Otros archivos", 0x8f9aa8, ""),
];
pub const OTHER: u8 = 8;

/// (nombre, rango, mínimo incl., máximo excl.)
pub const BUCKETS: [(&str, &str, u64, u64); 7] = [
    ("Enormes", "1 GB o más", GB, u64::MAX),
    ("Muy grandes", "100 MB – 1 GB", 100 * MB, GB),
    ("Grandes", "10 – 100 MB", 10 * MB, 100 * MB),
    ("Medianos", "1 – 10 MB", MB, 10 * MB),
    ("Pequeños", "100 KB – 1 MB", 100 * KB, MB),
    ("Diminutos", "1 B – 100 KB", 1, 100 * KB),
    ("Vacíos", "0 bytes", 0, 1),
];

pub fn bucket_of(size: u64) -> u8 {
    BUCKETS.iter().position(|b| size >= b.2 && size < b.3).unwrap_or(6) as u8
}

pub fn ext_of(name: &str) -> String {
    match name.rfind('.') {
        Some(d) if d > 0 => name[d + 1..].to_lowercase(),
        _ => String::new(),
    }
}

pub fn fmt(b: u64) -> String {
    if b < 1024 {
        return format!("{b} B");
    }
    let mut v = b as f64;
    for u in ["KB", "MB", "GB", "TB"] {
        v /= 1024.0;
        if v < 1024.0 || u == "TB" {
            return if v >= 100.0 { format!("{v:.0} {u}") } else { format!("{v:.2} {u}") };
        }
    }
    unreachable!()
}

pub fn num(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push('.');
        }
        out.push(c);
    }
    out
}

pub fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('\\') {
        format!("{dir}{name}")
    } else {
        format!("{dir}\\{name}")
    }
}

pub fn basename(p: &str) -> &str {
    let t = p.trim_end_matches('\\');
    match t.rfind('\\') {
        Some(i) => &t[i + 1..],
        None => p,
    }
}

/// Si la ruta está dentro de ~\CrossDevice\<teléfono>: (teléfono, ruta del teléfono).
pub fn phone_of(path: &str) -> Option<(String, String)> {
    let parts: Vec<&str> = path.trim_end_matches('\\').split('\\').collect();
    let k = parts.iter().position(|p| p.eq_ignore_ascii_case("crossdevice"))?;
    let name = parts.get(k + 1).filter(|n| !n.is_empty())?;
    Some((name.to_string(), parts[..k + 2].join("\\")))
}

pub fn home() -> String {
    std::env::var("USERPROFILE").unwrap_or_else(|_| "C:\\".into())
}

/// Lugares frecuentes: (nombre, ruta).
pub fn places() -> Vec<(&'static str, String)> {
    let h = home();
    let mut out = vec![("Usuario", h.clone())];
    for (name, sub) in [
        ("Escritorio", "Desktop"),
        ("Descargas", "Downloads"),
        ("Documentos", "Documents"),
        ("Imágenes", "Pictures"),
        ("Videos", "Videos"),
        ("Música", "Music"),
    ] {
        for cand in [join(&h, sub), join(&join(&h, "OneDrive"), sub)] {
            if std::path::Path::new(&cand).is_dir() {
                out.push((name, cand));
                break;
            }
        }
    }
    out
}

// ------------------------------------------------------------------ datos

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Disk,
    Phone,
    Cloud,
    Link,
}

pub struct Source {
    pub kind: Kind,
    pub name: String,
    pub path: String,
}

pub struct FileRec {
    pub dir: u32,
    pub name: Box<str>,
    pub size: u64,
    pub mtime: u64,
    pub cat: u8,
    pub bkt: u8,
    pub src: u16,
    pub gone: bool,
}

pub const NONE: u32 = u32::MAX;

pub struct Dir {
    pub path: Box<str>,
    pub parent: u32,
    pub own_b: u64,
    pub own_n: u64,
    pub tot_b: u64,
    pub tot_n: u64,
    pub children: Vec<u32>,
}

pub struct Ext {
    pub id: u16,
    pub kind: Kind,
    pub name: String,
    pub bytes: u64,
    pub count: usize,
}

#[derive(Default)]
pub struct Summary {
    pub total: u64,
    pub count: usize,
    pub disk: Option<(u64, u64, u64)>,
    pub cats: Vec<(u8, u64, usize)>,
    pub buckets: Vec<(u8, u64, usize)>,
    pub large: Vec<u32>,
    pub large_count: usize,
    pub large_total: u64,
    /// (dir o NONE para los sueltos en la raíz, bytes, archivos)
    pub folders: Vec<(u32, u64, usize)>,
    pub external: Vec<Ext>,
}

pub struct Data {
    pub id: u64,
    pub root: String,
    pub files: Vec<FileRec>,
    pub dirs: Vec<Dir>,
    pub sources: Vec<Source>,
    pub skipped_phones: Vec<(String, String)>,
    pub denied: usize,
    pub elapsed: f32,
    pub summary: Summary,
    dirs_lower: Option<Vec<Box<str>>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    SizeDesc,
    SizeAsc,
    DateDesc,
    DateAsc,
    Name,
}

#[derive(Clone, Default)]
pub struct Filter {
    pub cat: Option<u8>,
    pub bucket: Option<u8>,
    pub folder: Option<u32>,
    pub direct: bool,
    pub min_size: u64,
    pub src: u16,
}

impl Data {
    pub fn path(&self, i: u32) -> String {
        let f = &self.files[i as usize];
        join(&self.dirs[f.dir as usize].path, &f.name)
    }

    pub fn dir_path(&self, d: u32) -> &str {
        &self.dirs[d as usize].path
    }

    pub fn root_total(&self) -> (u64, u64) {
        (self.dirs[0].tot_b, self.dirs[0].tot_n)
    }

    pub fn folder_count(&self) -> usize {
        self.dirs.iter().filter(|d| d.tot_n > 0).count()
    }

    fn build_summary(&mut self) {
        let nc = CATEGORIES.len();
        let (mut cat_b, mut cat_n) = (vec![0u64; nc], vec![0usize; nc]);
        let (mut bk_b, mut bk_n) = (vec![0u64; 7], vec![0usize; 7]);
        let (mut src_b, mut src_n) = (vec![0u64; self.sources.len()], vec![0usize; self.sources.len()]);
        // carpeta de primer nivel de cada carpeta (NONE = la raíz)
        let mut top = vec![NONE; self.dirs.len()];
        for d in 1..self.dirs.len() {
            let p = self.dirs[d].parent;
            top[d] = if p == 0 { d as u32 } else { top[p as usize] };
        }
        let mut folders: HashMap<u32, (u64, usize)> = HashMap::new();
        let mut s = Summary::default();
        let mut live = Vec::new();
        for (i, f) in self.files.iter().enumerate() {
            if f.gone {
                continue;
            }
            src_b[f.src as usize] += f.size;
            src_n[f.src as usize] += 1;
            if f.src != 0 {
                continue; // fuera del disco: no cuenta en el almacenamiento
            }
            live.push(i as u32);
            s.total += f.size;
            cat_b[f.cat as usize] += f.size;
            cat_n[f.cat as usize] += 1;
            bk_b[f.bkt as usize] += f.size;
            bk_n[f.bkt as usize] += 1;
            let e = folders.entry(top[f.dir as usize]).or_default();
            e.0 += f.size;
            e.1 += 1;
            if f.size >= 100 * MB {
                s.large_count += 1;
                s.large_total += f.size;
            }
        }
        s.count = live.len();
        if phone_of(&self.root).is_none() {
            s.disk = win::disk_usage(&self.root); // analizar un teléfono no dice nada del disco del PC
        }
        s.cats = (0..nc).map(|i| (i as u8, cat_b[i], cat_n[i])).collect();
        s.buckets = (0..7).map(|i| (i as u8, bk_b[i], bk_n[i])).collect();
        let mut large: Vec<u32> = live.into_iter().filter(|&i| self.files[i as usize].size >= 10 * MB).collect();
        large.sort_unstable_by_key(|&i| std::cmp::Reverse(self.files[i as usize].size));
        large.truncate(8);
        s.large = large;
        let mut fl: Vec<(u32, u64, usize)> = folders.into_iter().map(|(k, (b, n))| (k, b, n)).collect();
        fl.sort_unstable_by_key(|x| std::cmp::Reverse(x.1));
        fl.truncate(15);
        s.folders = fl;
        s.external = (1..self.sources.len())
            .filter(|&k| src_n[k] > 0)
            .map(|k| Ext {
                id: k as u16,
                kind: self.sources[k].kind,
                name: self.sources[k].name.clone(),
                bytes: src_b[k],
                count: src_n[k],
            })
            .collect();
        self.summary = s;
    }

    /// Archivos que cumplen el filtro, ordenados.
    pub fn query(&mut self, flt: &Filter, text: &str, sort: Sort) -> Vec<u32> {
        let text = text.trim().to_lowercase();
        let inside: Option<Vec<bool>> = flt.folder.filter(|_| !flt.direct).map(|f| {
            let mut v = vec![false; self.dirs.len()];
            for d in 0..self.dirs.len() {
                let p = self.dirs[d].parent;
                v[d] = d as u32 == f || (p != NONE && v[p as usize]);
            }
            v
        });
        if !text.is_empty() && self.dirs_lower.is_none() {
            self.dirs_lower = Some(self.dirs.iter().map(|d| d.path.to_lowercase().into()).collect());
        }
        let dl = self.dirs_lower.as_ref();
        let mut sel: Vec<u32> = (0..self.files.len() as u32)
            .filter(|&i| {
                let f = &self.files[i as usize];
                !f.gone
                    && f.src == flt.src
                    && f.size >= flt.min_size
                    && flt.cat.map_or(true, |c| f.cat == c)
                    && flt.bucket.map_or(true, |b| f.bkt == b)
                    && match flt.folder {
                        None => true,
                        Some(d) if flt.direct => f.dir == d,
                        Some(_) => inside.as_ref().unwrap()[f.dir as usize],
                    }
                    && (text.is_empty() || {
                        let d = &dl.unwrap()[f.dir as usize];
                        d.contains(&text) || join(d, &f.name.to_lowercase()).contains(&text)
                    })
            })
            .collect();
        let fs = &self.files;
        match sort {
            Sort::SizeDesc => sel.sort_by_key(|&i| std::cmp::Reverse(fs[i as usize].size)),
            Sort::SizeAsc => sel.sort_by_key(|&i| fs[i as usize].size),
            Sort::DateDesc => sel.sort_by_key(|&i| std::cmp::Reverse(fs[i as usize].mtime)),
            Sort::DateAsc => sel.sort_by_key(|&i| fs[i as usize].mtime),
            Sort::Name => sel.sort_by_cached_key(|&i| fs[i as usize].name.to_lowercase()),
        }
        sel
    }

    /// Subcarpetas con archivos, de la más pesada a la más liviana.
    pub fn children(&self, d: u32) -> Vec<u32> {
        let mut v: Vec<u32> =
            self.dirs[d as usize].children.iter().copied().filter(|&c| self.dirs[c as usize].tot_n > 0).collect();
        v.sort_unstable_by_key(|&c| std::cmp::Reverse(self.dirs[c as usize].tot_b));
        v
    }

    /// Carpetas ordenadas por lo que pesan sus archivos propios. Devuelve (lista recortada, total).
    pub fn folder_flat(&self, text: &str, limit: usize) -> (Vec<u32>, usize) {
        let t = text.trim().to_lowercase();
        let mut v: Vec<u32> = (0..self.dirs.len() as u32)
            .filter(|&d| {
                let x = &self.dirs[d as usize];
                x.own_b > 0 && (t.is_empty() || x.path.to_lowercase().contains(&t))
            })
            .collect();
        v.sort_unstable_by_key(|&d| std::cmp::Reverse(self.dirs[d as usize].own_b));
        let n = v.len();
        v.truncate(limit);
        (v, n)
    }

    /// Descuenta los archivos ya movidos a la papelera.
    pub fn remove(&mut self, gone: &HashSet<u32>, dups: &mut Option<Vec<(u64, Vec<u32>)>>) {
        for &i in gone {
            let f = &mut self.files[i as usize];
            if f.gone {
                continue;
            }
            f.gone = true;
            if f.src == 0 {
                let (s, mut d) = (f.size, f.dir);
                self.dirs[d as usize].own_b -= s;
                self.dirs[d as usize].own_n -= 1;
                while d != NONE {
                    let x = &mut self.dirs[d as usize];
                    x.tot_b -= s;
                    x.tot_n -= 1;
                    d = x.parent;
                }
            }
        }
        self.build_summary();
        if let Some(g) = dups {
            for (_, idx) in g.iter_mut() {
                idx.retain(|i| !self.files[*i as usize].gone);
            }
            g.retain(|(_, idx)| idx.len() > 1);
        }
    }
}

// ------------------------------------------------------------------ escaneo

#[derive(Default)]
pub struct Progress {
    pub files: AtomicUsize,
    pub bytes: AtomicU64,
    pub dirs: AtomicUsize,
    pub cancel: AtomicBool,
    pub phase: Mutex<String>,
    pub current: Mutex<String>,
}

pub struct Scan {
    pub root: String,
    pub started: Instant,
    pub prog: Arc<Progress>,
    pub rx: Receiver<Data>,
}

pub fn normalize(root: &str) -> Result<String, String> {
    let mut r = root.trim().trim_matches('"').to_string();
    if r.starts_with('~') {
        r = format!("{}{}", home(), &r[1..]);
    }
    let mut r = r.replace('/', "\\");
    if r.len() == 2 && r.ends_with(':') {
        r.push('\\');
    }
    let p = std::path::Path::new(&r);
    if !p.is_dir() {
        return Err(format!("La carpeta no existe:\n{r}"));
    }
    if r.len() > 3 {
        r = r.trim_end_matches('\\').to_string();
    }
    Ok(r)
}

pub fn start_scan(root: String, id: u64, include_phones: bool, ctx: eframe::egui::Context) -> Scan {
    let prog = Arc::new(Progress::default());
    *prog.phase.lock().unwrap() = "Midiendo archivos".into();
    let (tx, rx) = channel();
    let (p, r) = (prog.clone(), root.clone());
    let started = Instant::now();
    std::thread::spawn(move || {
        if let Some(d) = scan_worker(r, id, include_phones, &p, started) {
            let _ = tx.send(d);
            ctx.request_repaint();
        }
    });
    Scan { root, started, prog, rx }
}

fn scan_worker(root: String, id: u64, include_phones: bool, pg: &Progress, started: Instant) -> Option<Data> {
    let mut files: Vec<FileRec> = Vec::new();
    let mut dirs: Vec<Dir> = vec![Dir {
        path: root.clone().into(),
        parent: NONE,
        own_b: 0,
        own_n: 0,
        tot_b: 0,
        tot_n: 0,
        children: vec![],
    }];
    let mut sources = vec![Source { kind: Kind::Disk, name: "Este disco".into(), path: root.clone() }];
    let mut src_ix: HashMap<(u8, String), u16> = HashMap::new();
    let mut source = |sources: &mut Vec<Source>, kind: Kind, name: &str, path: &str| -> u16 {
        *src_ix.entry((kind as u8, name.to_string())).or_insert_with(|| {
            sources.push(Source { kind, name: name.into(), path: path.into() });
            (sources.len() - 1) as u16
        })
    };
    let ext_map: HashMap<&str, u8> =
        CATEGORIES.iter().enumerate().flat_map(|(i, c)| c.2.split(' ').map(move |e| (e, i as u8))).collect();
    let mut skipped = Vec::new();
    let mut denied = 0usize;

    // Si se eligió directamente la carpeta de un teléfono, se analiza como teléfono.
    let start = match phone_of(&root) {
        Some((n, p)) => (Kind::Phone, source(&mut sources, Kind::Phone, &n, &p)),
        None => (Kind::Disk, 0),
    };
    let mut stack: Vec<(u32, (Kind, u16))> = vec![(0, start)];
    let mut last = Instant::now();
    while let Some((d, (mode, msrc))) = stack.pop() {
        if pg.cancel.load(Relaxed) {
            return None;
        }
        let dpath = dirs[d as usize].path.to_string();
        let is_crossdevice = basename(&dpath).eq_ignore_ascii_case("crossdevice");
        let mut sub: Vec<(String, (Kind, u16))> = Vec::new();
        let ok = win::list_dir(&dpath, |e| {
            if e.is_link() {
                return;
            }
            let name = String::from_utf16_lossy(e.name);
            if e.is_dir() {
                pg.dirs.fetch_add(1, Relaxed);
                let full = join(&dpath, &name);
                if mode == Kind::Disk && e.attrs & win::A_REPARSE != 0 && win::is_cloud_tag(e.reparse_tag) {
                    if is_crossdevice {
                        if !include_phones {
                            skipped.push((name, full));
                            return;
                        }
                        let s = source(&mut sources, Kind::Phone, &name, &full);
                        sub.push((full, (Kind::Phone, s)));
                    } else {
                        let s = source(&mut sources, Kind::Cloud, &name, &full);
                        sub.push((full, (Kind::Cloud, s)));
                    }
                    return;
                }
                sub.push((full, (mode, msrc)));
                return;
            }
            let src = if mode == Kind::Phone {
                msrc
            } else if e.attrs & win::A_CLOUD_ONLY != 0 {
                if mode == Kind::Cloud { msrc } else { source(&mut sources, Kind::Cloud, "Archivos en la nube", &dpath) }
            } else {
                0
            };
            let cat = *ext_map.get(ext_of(&name).as_str()).unwrap_or(&OTHER);
            files.push(FileRec {
                dir: d,
                size: e.size,
                mtime: e.mtime,
                cat,
                bkt: bucket_of(e.size),
                src,
                gone: false,
                name: name.into(),
            });
            pg.files.fetch_add(1, Relaxed);
            if src == 0 {
                pg.bytes.fetch_add(e.size, Relaxed);
            }
        });
        if !ok {
            denied += 1;
        }
        for (full, m) in sub {
            dirs.push(Dir { path: full.into(), parent: d, own_b: 0, own_n: 0, tot_b: 0, tot_n: 0, children: vec![] });
            let nd = (dirs.len() - 1) as u32;
            dirs[d as usize].children.push(nd);
            stack.push((nd, m));
        }
        if last.elapsed().as_millis() > 100 {
            *pg.current.lock().unwrap() = dpath;
            last = Instant::now();
        }
    }

    // Enlaces duros de Windows: el mismo archivo aparece en WinSxS y System32 pero ocupa espacio una vez.
    let windir = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()).to_lowercase();
    let windir = windir.trim_end_matches('\\').to_string() + "\\";
    let in_win: Vec<bool> = dirs.iter().map(|d| (d.path.to_lowercase() + "\\").starts_with(&windir)).collect();
    let cand: Vec<u32> =
        (0..files.len() as u32).filter(|&i| files[i as usize].src == 0 && in_win[files[i as usize].dir as usize]).collect();
    if !cand.is_empty() {
        *pg.phase.lock().unwrap() = "Revisando enlaces de Windows".into();
        *pg.current.lock().unwrap() = windir.clone();
        let paths: Vec<String> =
            cand.iter().map(|&i| join(&dirs[files[i as usize].dir as usize].path, &files[i as usize].name)).collect();
        let ids = parallel_map(&paths, 8, pg, |p| win::hardlink_id(p));
        if pg.cancel.load(Relaxed) {
            return None;
        }
        let link_src = source(&mut sources, Kind::Link, "Enlaces duros de Windows", windir.trim_end_matches('\\'));
        let mut seen = HashSet::new();
        for (k, id) in ids.into_iter().enumerate() {
            if let Some(Some(id)) = id {
                if !seen.insert(id) {
                    let f = &mut files[cand[k] as usize];
                    f.src = link_src;
                    pg.bytes.fetch_sub(f.size, Relaxed);
                }
            }
        }
    }

    *pg.phase.lock().unwrap() = "Calculando el tamaño de las carpetas".into();
    for f in &files {
        if f.src == 0 {
            let d = &mut dirs[f.dir as usize];
            d.own_b += f.size;
            d.own_n += 1;
        }
    }
    for d in (0..dirs.len()).rev() {
        let (b, n) = (dirs[d].tot_b + dirs[d].own_b, dirs[d].tot_n + dirs[d].own_n);
        dirs[d].tot_b = b;
        dirs[d].tot_n = n;
        let p = dirs[d].parent;
        if p != NONE {
            dirs[p as usize].tot_b += b;
            dirs[p as usize].tot_n += n;
        }
    }
    let mut data = Data {
        id,
        root,
        files,
        dirs,
        sources,
        skipped_phones: skipped,
        denied,
        elapsed: started.elapsed().as_secs_f32(),
        summary: Summary::default(),
        dirs_lower: None,
    };
    data.build_summary();
    Some(data)
}

/// Aplica `f` a cada elemento con `threads` hilos, conservando el orden.
fn parallel_map<T: Sync, R: Send>(items: &[T], threads: usize, pg: &Progress, f: impl Fn(&T) -> R + Sync) -> Vec<Option<R>> {
    let next = AtomicUsize::new(0);
    let mut out: Vec<Option<R>> = (0..items.len()).map(|_| None).collect();
    let slots = Mutex::new(&mut out);
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                let mut local = Vec::new();
                loop {
                    if pg.cancel.load(Relaxed) {
                        break;
                    }
                    let i = next.fetch_add(1, Relaxed);
                    if i >= items.len() {
                        break;
                    }
                    local.push((i, f(&items[i])));
                }
                let mut o = slots.lock().unwrap();
                for (i, r) in local {
                    o[i] = Some(r);
                }
            });
        }
    });
    out
}

// ------------------------------------------------------------------ duplicados

#[derive(Default)]
pub struct DupProgress {
    pub done: AtomicUsize,
    pub total: AtomicUsize,
    pub cancel: AtomicBool,
    pub phase: Mutex<String>,
}

pub struct Dups {
    pub scan_id: u64,
    pub prog: Arc<DupProgress>,
    pub rx: Receiver<Vec<(u64, Vec<u32>)>>,
}

pub fn start_dups(data: &Data, ctx: eframe::egui::Context) -> Dups {
    let mut by_size: HashMap<u64, Vec<u32>> = HashMap::new();
    for (i, f) in data.files.iter().enumerate() {
        if f.size >= 1 && f.src == 0 && !f.gone {
            by_size.entry(f.size).or_default().push(i as u32);
        }
    }
    // (índice, ruta, tamaño, fecha)
    let items: Vec<(u32, String, u64, u64)> = by_size
        .into_values()
        .filter(|g| g.len() > 1)
        .flatten()
        .map(|i| {
            let f = &data.files[i as usize];
            (i, data.path(i), f.size, f.mtime)
        })
        .collect();
    let prog = Arc::new(DupProgress::default());
    let (tx, rx) = channel();
    let p = prog.clone();
    std::thread::spawn(move || {
        if let Some(g) = dup_worker(items, &p) {
            let _ = tx.send(g);
        }
        ctx.request_repaint();
    });
    Dups { scan_id: data.id, prog, rx }
}

fn hash_file(path: &str, limit: Option<u64>, cancel: &AtomicBool) -> Option<[u8; 32]> {
    let mut f = std::fs::File::open(path).ok()?;
    let mut h = blake3::Hasher::new();
    let mut buf = vec![0u8; MB as usize];
    let mut read = 0u64;
    loop {
        if cancel.load(Relaxed) {
            return None;
        }
        let want = limit.map_or(buf.len() as u64, |l| (l - read).min(buf.len() as u64)) as usize;
        if want == 0 {
            break;
        }
        let n = f.read(&mut buf[..want]).ok()?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        read += n as u64;
    }
    Some(*h.finalize().as_bytes())
}

fn dup_worker(items: Vec<(u32, String, u64, u64)>, pg: &DupProgress) -> Option<Vec<(u64, Vec<u32>)>> {
    let hash_all = |idx: &[usize], limit: Option<u64>| -> Vec<Vec<usize>> {
        pg.done.store(0, Relaxed);
        pg.total.store(idx.len(), Relaxed);
        let next = AtomicUsize::new(0);
        let res = Mutex::new(Vec::new());
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    let mut local = Vec::new();
                    loop {
                        let k = next.fetch_add(1, Relaxed);
                        if k >= idx.len() || pg.cancel.load(Relaxed) {
                            break;
                        }
                        let it = &items[idx[k]];
                        if let Some(h) = hash_file(&it.1, limit, &pg.cancel) {
                            local.push((idx[k], it.2, h));
                        }
                        pg.done.fetch_add(1, Relaxed);
                    }
                    res.lock().unwrap().extend(local);
                });
            }
        });
        let mut groups: HashMap<(u64, [u8; 32]), Vec<usize>> = HashMap::new();
        for (k, s, h) in res.into_inner().unwrap() {
            groups.entry((s, h)).or_default().push(k);
        }
        groups.into_values().filter(|g| g.len() > 1).collect()
    };
    *pg.phase.lock().unwrap() = "Comparando el inicio de los archivos".into();
    let all: Vec<usize> = (0..items.len()).collect();
    let stage = hash_all(&all, Some(64 * KB));
    if pg.cancel.load(Relaxed) {
        return None;
    }
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut big = Vec::new();
    for g in stage {
        if items[g[0]].2 <= 64 * KB {
            groups.push(g);
        } else {
            big.extend(g);
        }
    }
    *pg.phase.lock().unwrap() = "Verificando el contenido completo".into();
    groups.extend(hash_all(&big, None));
    if pg.cancel.load(Relaxed) {
        return None;
    }
    let mut out: Vec<(u64, Vec<u32>)> = groups
        .into_iter()
        .map(|mut g| {
            g.sort_by_key(|&k| items[k].3); // la más antigua primero
            (items[g[0]].2, g.into_iter().map(|k| items[k].0).collect::<Vec<u32>>())
        })
        .collect();
    out.sort_by_key(|(s, g)| std::cmp::Reverse(s * (g.len() as u64 - 1)));
    Some(out)
}
