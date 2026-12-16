![HyperGestor Banner](assets/banner.svg)

# HyperGestor · Mis Archivos (Rust)

Reescritura en Rust del gestor de almacenamiento `..\GestorArchivos` (Python + PyQt6).
Mismas funciones: mide cada archivo de una unidad o carpeta, los agrupa por tamaño, tipo y
carpeta, encuentra duplicados por contenido y los manda a la Papelera.

- **Ejecutar:** `MisArchivos.exe` (o `MisArchivos.exe "C:\una\carpeta"` para analizarla al abrir).
- **Compilar:** `cargo build --release` → `target\release\mis-archivos.exe`.

## Estructura

- `src\engine.rs` — escaneo, carpetas, resumen, consultas y duplicados (BLAKE3, 8 hilos).
- `src\win.rs` — API de Windows: listado rápido de carpetas, espacio en disco, enlaces duros,
  Papelera, diálogo de carpeta e iconos/miniaturas del Explorador.
- `src\ui.rs` — interfaz con egui (inicio, lista de archivos, árbol de carpetas, duplicados).
- `src\main.rs` — fuentes Segoe UI, tema oscuro e icono de la ventana.
- `build.rs` + `app.rc` + `app.ico` — incrusta el icono en el .exe con `rc.exe` del Windows SDK.

Los ajustes («Incluir teléfonos») se guardan en `%APPDATA%\MisArchivos\ajustes.txt`.
