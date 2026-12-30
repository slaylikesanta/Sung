//! What a surface is made of: an opaque tone, the ink on it, and whether it casts a shadow.
//!
//! Material 3 tells surfaces apart by tone and by elevation
//! (<https://m3.material.io/styles/elevation/overview>). Nothing behind a surface is seen through
//! it, so the contrast of what stands on it is that of its ink on its tone, wherever it lies.

use rune::Color;

use crate::colour::{self, Encoded};

/// Least contrast of ink on a surface that carries text: WCAG 2.2 success criterion 1.4.3
/// (<https://www.w3.org/TR/WCAG22/#contrast-minimum>).
pub const BODY_CONTRAST: f32 = 4.5;

/// Least contrast of a symbol: WCAG 2.2 success criterion 1.4.11
/// (<https://www.w3.org/TR/WCAG22/#non-text-contrast>).
pub const SYMBOL_CONTRAST: f32 = 3.0;

/// A material. Cheap to copy, compared by value.
///
/// ```
/// use rune::Color;
/// use rusty_glass::{BODY_CONTRAST, Glass};
///
/// let quiet = Glass::regular(Color::WHITE, Color::BLACK);
/// assert!(quiet.worst_contrast() >= BODY_CONTRAST);
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glass {
    pub(crate) look: Look,
}

/// The numbers a surface is painted with. A change of colour passes through looks that no
/// [`Glass`] describes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Look {
    pub tone: Encoded,
    pub ink: Encoded,
    /// 1 for a surface that floats and casts a shadow, 0 for one that lies flat.
    pub lifted: f32,
    /// Least contrast of the ink.
    pub floor: f32,
}

impl Look {
    /// Contrast of `ink` on this look.
    pub(crate) fn worst(&self, ink: Encoded) -> f32 {
        colour::contrast(self.tone, ink)
    }

    /// Whether the ink is light.
    pub(crate) fn is_light_ink(&self) -> bool {
        colour::luminance(self.ink) > colour::EVEN
    }

    /// See [`Glass::fill`].
    pub(crate) fn fill(&self, share: f32) -> Encoded {
        let mut share = share.clamp(0.0, 1.0);
        loop {
            let fill = colour::mix(self.tone, self.ink, share);
            if share <= 0.0 || colour::contrast(fill, self.ink) >= self.floor {
                return fill;
            }
            share = (share - 0.01).max(0.0);
        }
    }

    /// See [`Glass::ink_at`]. `fill` is what else than the bare surface can lie under the ink.
    pub(crate) fn ink_at(&self, strength: f32, fill: Option<Encoded>) -> Color {
        let mut strength = strength.clamp(0.0, 1.0);
        loop {
            let ink = colour::mix(self.tone, self.ink, strength);
            let filled = fill.is_none_or(|fill| colour::contrast(fill, ink) >= self.floor);
            if strength >= 1.0 || (filled && self.worst(ink) >= self.floor) {
                return colour::decode(ink);
            }
            strength = (strength + 0.01).min(1.0);
        }
    }

    /// Moves the ink toward black or white until it can be read. For the middle of a colour
    /// change, where a mixed ink on a mixed tone can be too weak.
    pub(crate) fn strengthen(&mut self) {
        let (ink, pole) = (self.ink, colour::pole(self.tone));
        for percent in 1..=100_u8 {
            if self.worst(self.ink) >= self.floor {
                return;
            }
            self.ink = colour::mix(ink, pole, f32::from(percent) / 100.0);
        }
    }
}

impl Glass {
    /// A surface of `tone` that floats over the page and carries `ink`. Both are read as opaque.
    ///
    /// If the pair cannot reach [`BODY_CONTRAST`], `ink` is replaced by black or white.
    pub fn regular(tone: Color, ink: Color) -> Self {
        Self::fitted(tone, ink, 1.0, BODY_CONTRAST)
    }

    /// A surface that lies flat and carries a symbol, as Material's filled and tonal icon buttons
    /// do (<https://m3.material.io/components/icon-buttons/specs>).
    ///
    /// The symbol keeps [`SYMBOL_CONTRAST`], which is too little for text.
    pub fn icon(tone: Color, ink: Color) -> Self {
        Self::fitted(tone, ink, 0.0, SYMBOL_CONTRAST)
    }

    fn fitted(tone: Color, ink: Color, lifted: f32, floor: f32) -> Self {
        let mut look = Look {
            tone: colour::encode(tone),
            ink: colour::encode(ink),
            lifted,
            floor,
        };
        // A pair that is too weak is a mistake in the theme.
        if look.worst(look.ink) < floor {
            look.ink = colour::pole(look.tone);
        }
        Self { look }
    }

    /// As far from the ink as a colour can be: for increased contrast.
    pub(crate) fn outlined(&self) -> Look {
        let pole = colour::pole(self.look.tone);
        Look {
            ink: pole,
            tone: pole.map(|v| 1.0 - v),
            ..self.look
        }
    }

    /// The colour for text and icons at full strength.
    pub fn ink(&self) -> Color {
        colour::decode(self.look.ink)
    }

    /// A quieter ink: `strength` 1 is [`ink`](Self::ink), 0 is the surface's own tone. It is
    /// strengthened again until it keeps the contrast that this surface promises.
    pub fn ink_at(&self, strength: f32) -> Color {
        self.look.ink_at(strength, None)
    }

    /// The colour of a state layer on the surface, such as the one under a hovered or chosen row:
    /// `share` of the ink mixed into the tone. It is opaque. A share that would bring it too near
    /// to the ink is taken back.
    pub fn fill(&self, share: f32) -> Color {
        colour::decode(self.look.fill(share))
    }

    /// Contrast of the ink, 1 to 21.
    pub fn worst_contrast(&self) -> f32 {
        self.look.worst(self.look.ink)
    }
}
