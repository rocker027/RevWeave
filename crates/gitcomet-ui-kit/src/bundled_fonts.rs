use gpui::{App, Result};
use std::borrow::Cow;

pub use gitcomet_fonts::{
    BUNDLED_FONT_BYTES, FIRA_CODE_FONT_FAMILY, IBM_PLEX_SANS_FONT_FAMILY, LILEX_FONT_FAMILY,
    OPENMONO_FONT_FAMILY,
};

const FILTERED_FONT_ALIASES: &[&str] = &[
    "Fira Code SemiBold",
    "IBM Plex Sans SmBld",
    "IBM Plex Sans SemiBold",
    "Lilex Italic",
    "Lilex SemiBold",
    "Lilex SemiBold Italic",
    "OpenMono SemiBold",
];

pub fn register(cx: &mut App) -> Result<()> {
    cx.text_system().add_fonts(
        BUNDLED_FONT_BYTES
            .iter()
            .map(|bytes| Cow::Borrowed(*bytes))
            .collect(),
    )
}

pub fn load_into_fontdb(db: &mut fontdb::Database) {
    for bytes in BUNDLED_FONT_BYTES {
        db.load_font_source(fontdb::Source::Binary(std::sync::Arc::new(*bytes)));
    }
}

pub fn should_skip_font_option_alias(font_family: &str) -> bool {
    FILTERED_FONT_ALIASES.contains(&font_family)
}

/// The monospace family UI text uses (paths, hashes, shortcuts).
pub const UI_MONOSPACE_FONT_FAMILY: &str = OPENMONO_FONT_FAMILY;

#[cfg(test)]
mod tests {
    use super::*;
    use fontdb::{Database, Family, Query, Style, Weight};

    #[test]
    fn bundled_ui_and_editor_defaults_resolve_each_openmono_face_without_system_fonts() {
        let mut fonts = Database::new();
        load_into_fontdb(&mut fonts);
        let defaults = crate::font_preferences::AppFontPreferences::default();
        assert_eq!(defaults.ui_font_family, "OpenMono");
        assert_eq!(defaults.editor_font_family, defaults.ui_font_family);
        for weight in [Weight::NORMAL, Weight::SEMIBOLD, Weight::BOLD] {
            for style in [Style::Normal, Style::Italic] {
                let id = fonts
                    .query(&Query {
                        families: &[Family::Name(&defaults.ui_font_family)],
                        weight,
                        style,
                        ..Default::default()
                    })
                    .expect("the default editor family must ship with the app");
                let face = fonts.face(id).unwrap();
                assert_eq!((face.weight, face.style), (weight, style));
            }
        }
    }
}
