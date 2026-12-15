//! The desktop registers its existing catalogs with the shared translation API
//! (`alcor_view_logic::catalog`, which embeds them).
pub use alcor_view_logic::catalog::register;

/// Sets the language of all text. The component library keeps a catalog of
/// its own for what it draws itself (accessibility labels, the touch edit
/// menu): it follows the same tag, and falls back to English for the
/// languages it lacks.
pub fn set_locale(locale: alcor_core::i18n::Locale) {
    alcor_core::i18n::set_locale(locale);
    gpui_kit::component::set_locale(locale.tag());
}
