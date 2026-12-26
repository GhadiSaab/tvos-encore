//! Arabic, which the UI's font (Inter) doesn't have: Noto Sans Arabic,
//! built in (140 KB, SIL Open Font License, assets/fonts/). Sandboxed,
//! Encore sees none of the box's fonts, and a song named in Arabic had no
//! title.

use slint::fontique_012::{fontique, shared_collection};
use std::sync::Arc;

static ARABIC: &[u8] = include_bytes!("../assets/fonts/NotoSansArabic-Medium.ttf");

/// Have Slint take Arabic from it. Once, after the platform is set.
pub fn load() {
    let mut fonts = shared_collection();
    let families: Vec<_> = fonts.register_fonts(fontique::Blob::new(Arc::new(ARABIC)), None).into_iter().map(|f| f.0).collect();
    let arabic = fontique::FallbackKey::new(fontique::Script::from_bytes(*b"Arab"), None);
    if families.is_empty() || !fonts.append_fallbacks(arabic, families.into_iter()) {
        log::warn!("encore: the Arabic font didn't load");
    }
}
