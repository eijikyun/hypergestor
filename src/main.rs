//! Mis Archivos — gestor de almacenamiento nativo y ligero para Windows.
//! Mide cada archivo de una unidad o carpeta, los agrupa por tamaño, tipo y carpeta,
//! encuentra duplicados y los envía a la Papelera.
#![windows_subsystem = "windows"]

mod engine;
mod ui;
mod win;

use std::sync::Arc;

use eframe::egui::{self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Stroke, Vec2};

fn load_fonts(ctx: &egui::Context) {
    let dir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into()) + r"\Fonts\";
    let mut defs = FontDefinitions::empty();
    let mut add = |key: &str, files: &[&str]| -> bool {
        for f in files {
            if let Ok(b) = std::fs::read(format!("{dir}{f}")) {
                defs.font_data.insert(key.into(), Arc::new(FontData::from_owned(b)));
                return true;
            }
        }
        false
    };
    let regular = add("regular", &["segoeui.ttf", "arial.ttf"]);
    let semibold = add("semibold", &["seguisb.ttf", "segoeuib.ttf", "arialbd.ttf"]);
    let symbols = add("symbols", &["seguisym.ttf"]);
    let list = |main: Option<&str>| -> Vec<String> {
        let mut v: Vec<String> = Vec::new();
        if let Some(m) = main {
            v.push(m.into());
        }
        if regular && main != Some("regular") {
            v.push("regular".into());
        }
        if symbols {
            v.push("symbols".into());
        }
        v
    };
    let normal = list(regular.then_some("regular"));
    let strong = list(if semibold { Some("semibold") } else if regular { Some("regular") } else { None });
    defs.families.insert(FontFamily::Proportional, normal.clone());
    defs.families.insert(FontFamily::Monospace, normal);
    defs.families.insert(FontFamily::Name("bold".into()), strong);
    ctx.set_fonts(defs);
}

fn style(ctx: &egui::Context) {
    use ui::*;
    ctx.all_styles_mut(|s| {
        let v = &mut s.visuals;
        *v = egui::Visuals::dark();
        v.panel_fill = BG;
        v.window_fill = CARD2;
        v.window_stroke = Stroke::new(1.0, LINE);
        v.window_corner_radius = CornerRadius::same(14);
        v.menu_corner_radius = CornerRadius::same(10);
        v.extreme_bg_color = CARD;
        v.faint_bg_color = CARD;
        v.override_text_color = None;
        v.selection.bg_fill = Color32::from_rgb(0x1d, 0x3a, 0x5a);
        v.selection.stroke = Stroke::new(1.0, ACCENT);
        v.hyperlink_color = ACCENT;
        let r = CornerRadius::same(12);
        for (w, fill) in [
            (&mut v.widgets.noninteractive, CARD),
            (&mut v.widgets.inactive, CARD2),
            (&mut v.widgets.hovered, Color32::from_rgb(0x2d, 0x2d, 0x31)),
            (&mut v.widgets.active, Color32::from_rgb(0x33, 0x33, 0x38)),
            (&mut v.widgets.open, CARD2),
        ] {
            w.corner_radius = r;
            w.bg_fill = fill;
            w.weak_bg_fill = fill;
            w.bg_stroke = Stroke::new(1.0, LINE);
            w.expansion = 0.0;
        }
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
        v.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
        v.widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT);
        v.widgets.active.fg_stroke = Stroke::new(1.0, TEXT);
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, Color32::from_rgb(0x3a, 0x3a, 0x40));
        v.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);
        v.text_cursor.stroke = Stroke::new(2.0, ACCENT);
        s.spacing.button_padding = Vec2::new(16.0, 7.0);
        s.spacing.interact_size.y = 34.0;
        s.spacing.icon_width = 18.0;
        s.spacing.icon_width_inner = 10.0;
        s.spacing.menu_margin = egui::Margin::same(6);
        s.interaction.selectable_labels = false;
        s.interaction.tooltip_delay = 0.35;
        for (ts, size) in [
            (egui::TextStyle::Body, 14.0),
            (egui::TextStyle::Button, 14.0),
            (egui::TextStyle::Small, 12.0),
            (egui::TextStyle::Heading, 26.0),
            (egui::TextStyle::Monospace, 13.0),
        ] {
            if let Some(f) = s.text_styles.get_mut(&ts) {
                f.size = size;
            }
        }
    });
}

/// Icono de la ventana: una carpeta con barras de colores, dibujado aquí (igual que el original).
fn app_icon() -> egui::IconData {
    const N: usize = 64;
    let mut px = vec![0u8; N * N * 4];
    // (x, y, w, h, radio, color) en unidades de 64
    let shapes: [(f32, f32, f32, f32, f32, u32); 6] = [
        (4.0, 12.0, 26.0, 12.0, 4.0, 0xe6b85c),
        (4.0, 18.0, 56.0, 38.0, 7.0, 0xe6b85c),
        (12.0, 26.0, 8.0, 24.0, 3.0, 0xf0826f),
        (23.0, 34.0, 8.0, 16.0, 3.0, 0xc58ff0),
        (34.0, 40.0, 8.0, 10.0, 3.0, 0x56b8bd),
        (45.0, 44.0, 8.0, 6.0, 3.0, 0x5ab0ff),
    ];
    for y in 0..N {
        for x in 0..N {
            let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
            let o = (y * N + x) * 4;
            for &(rx, ry, w, h, r, c) in &shapes {
                // distancia con signo a un rectángulo redondeado
                let qx = (cx - (rx + w / 2.0)).abs() - (w / 2.0 - r);
                let qy = (cy - (ry + h / 2.0)).abs() - (h / 2.0 - r);
                let d = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r;
                let a = (0.5 - d).clamp(0.0, 1.0);
                if a <= 0.0 {
                    continue;
                }
                let src = [(c >> 16) as u8, (c >> 8) as u8, c as u8];
                let da = px[o + 3] as f32 / 255.0;
                let out_a = a + da * (1.0 - a);
                for k in 0..3 {
                    let v = (src[k] as f32 * a + px[o + k] as f32 * da * (1.0 - a)) / out_a.max(1e-6);
                    px[o + k] = v as u8;
                }
                px[o + 3] = (out_a * 255.0) as u8;
            }
        }
    }
    egui::IconData { rgba: px, width: N as u32, height: N as u32 }
}

fn main() -> eframe::Result {
    win::init_com();
    let start = std::env::args().nth(1).filter(|p| std::path::Path::new(p).is_dir());
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Mis Archivos")
            .with_inner_size([1200.0, 740.0])
            .with_min_inner_size([960.0, 580.0])
            .with_icon(app_icon()),
        ..Default::default()
    };
    eframe::run_native(
        "Mis Archivos",
        opts,
        Box::new(move |cc| {
            load_fonts(&cc.egui_ctx);
            style(&cc.egui_ctx);
            Ok(Box::new(ui::App::new(&cc.egui_ctx, start)))
        }),
    )
}
