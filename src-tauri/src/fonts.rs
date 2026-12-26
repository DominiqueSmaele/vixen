//! The fonts Settings offers for code: the ones on this Mac whose characters are all as wide.
//! All of the `unsafe` for asking macOS (Core Text) about fonts is here.

use crate::config;
use objc2_core_foundation::{CFArray, CFRetained, CFString, CGSize};
use objc2_core_text::{CTFont, CTFontManagerCopyAvailableFontFamilyNames, CTFontOrientation};
use std::ptr::{NonNull, null};

/// Characters that differ most in width in a font that isn't for code.
const MEASURED: &str = "iW.m0";
/// The size they're measured at, in points: large enough for a difference to show.
const MEASURED_SIZE: f64 = 100.0;
/// How far widths may be apart and still count as the same, in points.
const SAME_WIDTH: f64 = 0.01;

/// The families on this Mac that suit code, in macOS's order. Measures every font, which takes
/// a few tenths of a second.
pub fn code_fonts() -> Vec<String> {
    // SAFETY: takes nothing, and returns an array that holds only strings.
    let families: CFRetained<CFArray<CFString>> = unsafe { CFRetained::cast_unchecked(CTFontManagerCopyAvailableFontFamilyNames()) };
    families
        .iter()
        .filter(|family| has_one_width(family))
        .map(|family| family.to_string())
        // A name that starts with a dot is macOS's own, which apps can't ask for.
        .filter(|name| !name.starts_with('.') && config::is_font_name(name))
        .collect()
}

/// Whether the family's characters are all as wide. Measured, because many fonts for code don't
/// say that they are.
fn has_one_width(family: &CFString) -> bool {
    let characters: Vec<u16> = MEASURED.encode_utf16().collect();
    let mut glyphs = vec![0_u16; characters.len()];
    let mut widths = vec![CGSize::default(); characters.len()];
    let Ok(count) = isize::try_from(characters.len()) else { return false };
    // SAFETY: a null matrix means none, and each buffer holds `count` items, which is all that's
    // read or written.
    let has_all = unsafe {
        let font = CTFont::with_name(family, MEASURED_SIZE, null());
        let glyphs = NonNull::from(glyphs.as_mut_slice()).cast();
        let has_all = font.glyphs_for_characters(NonNull::from(characters.as_slice()).cast(), glyphs, count);
        font.advances_for_glyphs(CTFontOrientation::Horizontal, glyphs, widths.as_mut_ptr(), count);
        has_all
    };
    has_all && widths.iter().all(|size| (size.width - widths[0].width).abs() < SAME_WIDTH)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offers_the_fonts_for_code_and_no_others() {
        let fonts = code_fonts();
        // Both come with every Mac.
        assert!(fonts.iter().any(|font| font == "Menlo"), "{fonts:?}");
        assert!(!fonts.iter().any(|font| font == "Helvetica"), "{fonts:?}");
        assert!(fonts.iter().all(|font| !font.starts_with('.')), "{fonts:?}");
    }
}
