//! The faces a terminal is drawn in: the renderer's catalogue, the faces
//! imported into it, and the one Settings chose (`TerminalFonts`).

use std::path::Path;
use std::sync::{Arc, OnceLock};

use tether_desktop::appearance::{self, TerminalFonts};
use tether_desktop::appearance_menu::Face;
use tether_desktop::quick::Preferences;
use tether_ffi::{FontMetricsDto, RenderSurface};

use super::Pane;

impl Pane {
    /// Draws in `fonts` from the next measure on.
    pub(super) fn use_fonts(&mut self, fonts: TerminalFonts) {
        if fonts == self.fonts {
            return;
        }
        if let Some(surface) = &self.surface {
            apply(surface, &fonts);
        }
        self.fonts = fonts;
    }

    /// The cell at this size in the chosen faces. A face that cannot be
    /// measured — a file removed, a face the catalogue dropped — gives way
    /// to the system's, so the terminal still has a grid.
    pub(super) fn measure(&mut self, surface: &Arc<RenderSurface>) -> Option<FontMetricsDto> {
        let size = self.font_pixels();
        match surface.measure(size) {
            Ok(metrics) => return Some(metrics),
            Err(error) if self.fonts != TerminalFonts::default() => {
                eprintln!("tether-desktop: chosen font: {error}; drawing in the system's");
            }
            Err(error) => {
                eprintln!("tether-desktop: measure: {error}");
                return None;
            }
        }
        self.fonts = TerminalFonts::default();
        apply(surface, &self.fonts);
        surface.measure(size).map_err(|error| eprintln!("tether-desktop: measure: {error}")).ok()
    }
}

/// The faces Settings chose.
pub(super) fn chosen() -> TerminalFonts {
    Preferences::load().fonts
}

pub(super) fn apply(surface: &Arc<RenderSurface>, fonts: &TerminalFonts) {
    prepare();
    let (primary, wide) = fonts.render_names();
    surface.set_fonts(primary, wide);
}

/// Puts the faces imported on an earlier launch into the catalogue, once,
/// before any face is listed or measured. A file that is not a font is said
/// and left where it is.
fn prepare() {
    static PREPARED: OnceLock<()> = OnceLock::new();
    PREPARED.get_or_init(|| {
        let Some(dir) = appearance::fonts_dir() else { return };
        let files = match appearance::stored_fonts(&dir) {
            Ok(files) => files,
            Err(error) => {
                eprintln!("tether-desktop: imported fonts: {error}");
                return;
            }
        };
        for file in files {
            let registered = std::fs::read(&file)
                .map_err(|error| error.to_string())
                .and_then(|data| tether_ffi::render_register_font(data).map_err(|e| e.to_string()));
            if let Err(error) = registered {
                eprintln!("tether-desktop: imported font {}: {error}", file.display());
            }
        }
    });
}

/// Every face the terminal can be drawn in.
pub(crate) fn faces() -> Vec<Face> {
    prepare();
    tether_ffi::render_font_faces()
        .into_iter()
        .map(|face| Face { id: face.id, name: face.name })
        .collect()
}

/// Adds the font file at `path` to the catalogue and keeps a copy under
/// this host's support folder. Returns its first face.
pub(crate) fn import(path: &Path) -> Result<Face, String> {
    prepare();
    let size = std::fs::metadata(path).map_err(|error| error.to_string())?.len();
    if size > appearance::MAX_FONT_BYTES {
        return Err("The font is larger than 128 MiB.".into());
    }
    let dir = appearance::fonts_dir().ok_or("This account has no application support folder.")?;
    let data = std::fs::read(path).map_err(|error| error.to_string())?;
    let name = appearance::stored_font_name(&data);
    let faces = tether_ffi::render_register_font(data.clone()).map_err(|e| e.to_string())?;
    let first = faces.into_iter().next().ok_or("The file has no font faces.")?;
    tether_desktop::storage::write_atomically(&dir.join(name), &data)
        .map_err(|error| error.to_string())?;
    Ok(Face { id: first.id, name: first.name })
}
