//! The faces a terminal is drawn in: the renderer's catalogue, the faces
//! imported into it, and the one Settings chose (`TerminalFonts`), which
//! the terminal view is handed.

use std::path::Path;
use std::sync::OnceLock;

use cordis_desktop_core::appearance;
use cordis_desktop_core::appearance_menu::Face;
use cordis_desktop_core::quick::Preferences;
use cordis_view::Fonts;
use cordis_view::render;

/// The faces Settings chose, as the renderer names them. The faces
/// imported on an earlier launch are in its catalogue first.
pub(super) fn chosen() -> Fonts {
    prepare();
    let (primary, wide) = Preferences::load().fonts.render_names();
    let (primary, wide) = render::resolve_fonts(primary, wide);
    Fonts { primary, wide }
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
                eprintln!("cordis-desktop: imported fonts: {error}");
                return;
            }
        };
        for file in files {
            let registered = std::fs::read(&file)
                .map_err(|error| error.to_string())
                .and_then(|data| render::register_font(data).map_err(|e| e.to_string()));
            if let Err(error) = registered {
                eprintln!("cordis-desktop: imported font {}: {error}", file.display());
            }
        }
    });
}

/// Every face the terminal can be drawn in.
pub(crate) fn faces() -> Vec<Face> {
    prepare();
    render::font_faces().into_iter().map(|face| Face { id: face.id, name: face.name }).collect()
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
    let faces = render::register_font(data.clone()).map_err(|e| e.to_string())?;
    let first = faces.into_iter().next().ok_or("The file has no font faces.")?;
    cordis_desktop_core::storage::write_atomically(&dir.join(name), &data)
        .map_err(|error| error.to_string())?;
    Ok(Face { id: first.id, name: first.name })
}
