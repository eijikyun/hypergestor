//! Llamadas directas a la API de Windows: listar carpetas, espacio en disco, enlaces duros,
//! abrir y mostrar archivos, Papelera, elegir carpeta e iconos/miniaturas del Explorador.

use std::ffi::c_void;
use std::os::windows::process::CommandExt;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, FILETIME, HWND, SYSTEMTIME};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HGDIOBJ,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FindClose, FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW, FindNextFileW,
    GetDiskFreeSpaceExW, GetFileInformationByHandle, GetLogicalDrives, BY_HANDLE_FILE_INFORMATION,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, FIND_FIRST_EX_LARGE_FETCH, OPEN_EXISTING, WIN32_FIND_DATAW,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::Win32::UI::Shell::{
    FileOpenDialog, IFileOpenDialog, IShellItemImageFactory, SHCreateItemFromParsingName, SHFileOperationW,
    ShellExecuteW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOS_FORCEFILESYSTEM,
    FOS_PICKFOLDERS, FO_DELETE, SHFILEOPSTRUCTW, SIGDN_FILESYSPATH, SIIGBF, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY,
    SIIGBF_RESIZETOFIT,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, SW_SHOWNORMAL};
use windows::Win32::Foundation::SIZE;

pub const A_DIRECTORY: u32 = 0x10;
pub const A_REPARSE: u32 = 0x400;
/// OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS: archivo que solo está en la nube.
pub const A_CLOUD_ONLY: u32 = 0x1000 | 0x40000 | 0x400000;
const TAG_SYMLINK: u32 = 0xA000_000C;
const TAG_MOUNT_POINT: u32 = 0xA000_0003;

/// Etiqueta de reanálisis de proveedores en la nube (OneDrive, Vínculo móvil…): CLOUD, CLOUD_1 … CLOUD_F.
pub fn is_cloud_tag(tag: u32) -> bool {
    tag & 0xFFFF_0FFF == 0x9000_001A
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Ruta con prefijo \\?\ para que funcionen las rutas de más de 260 caracteres.
fn long(path: &str) -> String {
    if path.starts_with(r"\\?\") {
        path.to_string()
    } else if let Some(unc) = path.strip_prefix(r"\\") {
        format!(r"\\?\UNC\{unc}")
    } else {
        format!(r"\\?\{path}")
    }
}

pub fn init_com() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
}

pub struct Entry<'a> {
    pub name: &'a [u16],
    pub attrs: u32,
    pub size: u64,
    pub mtime: u64,
    pub reparse_tag: u32,
}

impl Entry<'_> {
    pub fn is_dir(&self) -> bool {
        self.attrs & A_DIRECTORY != 0
    }
    /// Enlace simbólico o unión: no se sigue (igual que el Explorador al medir).
    pub fn is_link(&self) -> bool {
        self.attrs & A_REPARSE != 0 && (self.reparse_tag == TAG_SYMLINK || self.reparse_tag == TAG_MOUNT_POINT)
    }
}

/// Recorre las entradas de una carpeta con una sola llamada al sistema por lote.
/// Devuelve false si no se pudo abrir (sin permiso o desaparecida).
pub fn list_dir(dir: &str, mut f: impl FnMut(&Entry)) -> bool {
    let mut pat = long(dir);
    if !pat.ends_with('\\') {
        pat.push('\\');
    }
    pat.push('*');
    let pat = wide(&pat);
    let mut d = WIN32_FIND_DATAW::default();
    unsafe {
        let h = match FindFirstFileExW(
            PCWSTR(pat.as_ptr()),
            FindExInfoBasic,
            &mut d as *mut _ as *mut c_void,
            FindExSearchNameMatch,
            None,
            FIND_FIRST_EX_LARGE_FETCH,
        ) {
            Ok(h) => h,
            Err(_) => return false,
        };
        loop {
            let n = d.cFileName.iter().position(|&c| c == 0).unwrap_or(260);
            let name = &d.cFileName[..n];
            let dot = name == [46] || name == [46, 46];
            if !dot {
                f(&Entry {
                    name,
                    attrs: d.dwFileAttributes,
                    size: (d.nFileSizeHigh as u64) << 32 | d.nFileSizeLow as u64,
                    mtime: (d.ftLastWriteTime.dwHighDateTime as u64) << 32 | d.ftLastWriteTime.dwLowDateTime as u64,
                    reparse_tag: d.dwReserved0,
                });
            }
            if FindNextFileW(h, &mut d).is_err() {
                break;
            }
        }
        let _ = FindClose(h);
    }
    true
}

/// (total, usado, libre) de la unidad que contiene `path`.
pub fn disk_usage(path: &str) -> Option<(u64, u64, u64)> {
    let w = wide(path);
    let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
    unsafe {
        GetDiskFreeSpaceExW(PCWSTR(w.as_ptr()), Some(&mut avail), Some(&mut total), Some(&mut free)).ok()?;
    }
    (total > 0).then(|| (total, total - free, free))
}

/// Unidades con su (raíz, total, usado, libre).
pub fn drives() -> Vec<(String, u64, u64, u64)> {
    let mask = unsafe { GetLogicalDrives() };
    (0..26)
        .filter(|i| mask & (1 << i) != 0)
        .filter_map(|i| {
            let root = format!("{}:\\", (b'A' + i as u8) as char);
            disk_usage(&root).map(|(t, u, f)| (root, t, u, f))
        })
        .collect()
}

/// Identidad (volumen, índice) de un archivo con más de un enlace duro; None si solo tiene uno.
pub fn hardlink_id(path: &str) -> Option<(u32, u64)> {
    let w = wide(&long(path));
    unsafe {
        let h = CreateFileW(
            PCWSTR(w.as_ptr()),
            FILE_READ_ATTRIBUTES.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )
        .ok()?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        let ok = GetFileInformationByHandle(h, &mut info).is_ok();
        let _ = CloseHandle(h);
        (ok && info.nNumberOfLinks > 1)
            .then(|| (info.dwVolumeSerialNumber, (info.nFileIndexHigh as u64) << 32 | info.nFileIndexLow as u64))
    }
}

/// Fecha local dd/mm/aaaa de un FILETIME.
pub fn date_str(ft: u64) -> String {
    let ft = FILETIME { dwLowDateTime: ft as u32, dwHighDateTime: (ft >> 32) as u32 };
    let mut utc = SYSTEMTIME::default();
    let mut loc = SYSTEMTIME::default();
    unsafe {
        if FileTimeToSystemTime(&ft, &mut utc).is_err() {
            return String::new();
        }
        if SystemTimeToTzSpecificLocalTime(None, &utc, &mut loc).is_err() {
            loc = utc;
        }
    }
    format!("{:02}/{:02}/{}", loc.wDay, loc.wMonth, loc.wYear)
}

pub fn open(path: &str) -> bool {
    let w = wide(path);
    let r = unsafe { ShellExecuteW(None, windows::core::w!("open"), PCWSTR(w.as_ptr()), None, None, SW_SHOWNORMAL) };
    r.0 as isize > 32
}

pub fn reveal(path: &str) {
    let _ = std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{path}\"")).spawn();
}

/// Mueve los archivos a la Papelera de reciclaje. Devuelve los que ya no existen (movidos).
pub fn trash(paths: &[String]) -> Vec<String> {
    fn op(paths: &[&String]) {
        let mut buf: Vec<u16> = Vec::new();
        for p in paths {
            buf.extend(p.encode_utf16());
            buf.push(0);
        }
        buf.push(0);
        let mut s = SHFILEOPSTRUCTW {
            wFunc: FO_DELETE,
            pFrom: PCWSTR(buf.as_ptr()),
            fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI).0 as u16,
            ..Default::default()
        };
        unsafe {
            let _ = SHFileOperationW(&mut s);
        }
    }
    let exists = |p: &String| std::fs::symlink_metadata(p).is_ok();
    op(&paths.iter().collect::<Vec<_>>());
    // Si alguno falló, la operación en bloque se detiene: se reintentan uno por uno.
    let left: Vec<&String> = paths.iter().filter(|p| exists(p)).collect();
    if left.len() > 1 {
        for p in &left {
            op(&[*p]);
        }
    }
    paths.iter().filter(|p| !exists(p)).cloned().collect()
}

/// Diálogo nativo para elegir una carpeta.
pub fn pick_folder(start: &str) -> Option<String> {
    unsafe {
        let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dlg.GetOptions().ok()?;
        dlg.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).ok()?;
        let _ = dlg.SetTitle(windows::core::w!("Elige una carpeta para analizar"));
        if !start.is_empty() {
            let w = wide(start);
            if let Ok(item) = SHCreateItemFromParsingName::<_, _, windows::Win32::UI::Shell::IShellItem>(
                PCWSTR(w.as_ptr()),
                None,
            ) {
                let _ = dlg.SetFolder(&item);
            }
        }
        let owner: HWND = GetForegroundWindow();
        dlg.Show(Some(owner)).ok()?;
        let item = dlg.GetResult().ok()?;
        let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const c_void));
        s
    }
}

/// Icono o miniatura del Explorador como RGBA premultiplicado: (ancho, alto, píxeles).
pub fn shell_image(path: &str, size: i32, icon_only: bool) -> Option<(usize, usize, Vec<u8>)> {
    unsafe {
        let w = wide(path);
        let f: IShellItemImageFactory = SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None).ok()?;
        let flags = if icon_only { SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK } else { SIIGBF_RESIZETOFIT | SIIGBF_BIGGERSIZEOK };
        let hbm = f.GetImage(SIZE { cx: size, cy: size }, SIIGBF(flags.0)).ok()?;
        let obj = HGDIOBJ(hbm.0);
        let mut bm = BITMAP::default();
        GetObjectW(obj, std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut c_void));
        let (wd, ht) = (bm.bmWidth.max(0) as usize, bm.bmHeight.unsigned_abs() as usize);
        let mut px = vec![0u8; wd * ht * 4];
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: wd as i32,
                biHeight: -(ht as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let dc = CreateCompatibleDC(None);
        let lines = GetDIBits(dc, hbm, 0, ht as u32, Some(px.as_mut_ptr() as *mut c_void), &mut bi, DIB_RGB_COLORS);
        let _ = DeleteDC(dc);
        let _ = DeleteObject(obj);
        if lines == 0 || wd == 0 || ht == 0 {
            return None;
        }
        let opaque = px.chunks(4).all(|c| c[3] == 0);
        for c in px.chunks_mut(4) {
            c.swap(0, 2);
            if opaque {
                c[3] = 255;
            }
        }
        Some((wd, ht, px))
    }
}

