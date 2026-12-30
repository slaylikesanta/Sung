//! What the person has asked of every application, and the state of the window.

use rune::{Color, Cx};

use crate::colour;
use crate::material::{Glass, Look};
use crate::motion::{EFFECT, Value};

/// Conditions the surfaces answer to. Read it in the view with [`Env::of`] and hand it to
/// [`Stage::set_env`](crate::Stage::set_env).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Env {
    /// Nothing travels, grows or overshoots. Pieces appear in place.
    pub reduced_motion: bool,
    /// Surfaces are black or white with an outline in their ink.
    pub increased_contrast: bool,
    /// Whether the window is in use. Surfaces do not answer to it.
    pub focused: bool,
    /// Colour of the keyboard focus ring. It lies on the page, 2 points outside the surface, so it
    /// is the page's ink and not the surface's. A thin stroke in black or white, whichever is its
    /// opposite, lies inside of it: over a picture one of the two always shows.
    pub ring: Color,
}

impl Default for Env {
    fn default() -> Self {
        Self {
            reduced_motion: false,
            increased_contrast: false,
            focused: true,
            ring: Color::WHITE,
        }
    }
}

impl Env {
    /// The system's settings, with `ring` as the colour of the focus ring.
    pub fn of<S: 'static>(cx: &Cx<S>, ring: Color) -> Self {
        Self {
            reduced_motion: cx.is_reduced_motion(),
            increased_contrast: cx.system_increased_contrast(),
            focused: cx.window_focused(),
            ring,
        }
    }

    /// A quieter ink for `glass` under these conditions: see [`Glass::ink_at`].
    pub fn ink_at(&self, glass: &Glass, strength: f32) -> Color {
        Air::from(self).look(glass).ink_at(strength, None)
    }

    /// The same for text that has a [`fill`](Self::fill) of up to `share` under it at times, as the
    /// second line of a row that answers the pointer.
    pub fn ink_on(&self, glass: &Glass, share: f32, strength: f32) -> Color {
        let look = Air::from(self).look(glass);
        look.ink_at(strength, Some(look.fill(share)))
    }

    /// An opaque state layer on `glass`, with `share` of its ink: see [`Glass::fill`].
    pub fn fill(&self, glass: &Glass, share: f32) -> Color {
        colour::decode(Air::from(self).look(glass).fill(share))
    }

    /// The surface under what is chosen, and the ink on it. With increased contrast a grey would
    /// not be told from the surface, and it is the other way round: a surface of ink, and what
    /// stands on it in the tone.
    pub fn chosen(&self, glass: &Glass, share: f32) -> (Color, Color) {
        let look = Air::from(self).look(glass);
        if self.increased_contrast {
            (colour::decode(look.ink), colour::decode(look.tone))
        } else {
            (colour::decode(look.fill(share)), colour::decode(look.ink))
        }
    }
}

/// What the stage draws by in one frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Air {
    pub reduced_motion: bool,
    pub contrast: bool,
    /// 1 when the outline of increased contrast is there.
    outline: f32,
}

impl From<&Env> for Air {
    fn from(env: &Env) -> Self {
        Self {
            reduced_motion: env.reduced_motion,
            contrast: env.increased_contrast,
            outline: outline(env),
        }
    }
}

fn outline(env: &Env) -> f32 {
    if env.increased_contrast { 1.0 } else { 0.0 }
}

/// The outline of [`Air`] on its spring.
#[derive(Debug, Default)]
pub(crate) struct Weather(Option<Value>);

impl Weather {
    /// Takes over a new target. The first one is there at once: nothing was seen before.
    pub(crate) fn aim(&mut self, env: &Env) {
        let to = outline(env);
        self.0.get_or_insert(Value::resting(to)).to = to;
    }

    /// Returns whether anything will look different in the next frame.
    pub(crate) fn step(&mut self, dt: f32) -> bool {
        let Some(value) = &mut self.0 else {
            return false;
        };
        let moving = !value.rests();
        value.step(EFFECT, dt, 0.0005);
        moving
    }

    pub(crate) fn air(&self, env: &Env) -> Air {
        let mut air = Air::from(env);
        if let Some(value) = &self.0 {
            air.outline = value.at.clamp(0.0, 1.0);
        }
        air
    }
}

/// Points of the outline in the ink that increased contrast draws.
const BORDER: f32 = 1.5;

impl Air {
    /// The look of `glass` under these conditions.
    pub(crate) fn look(&self, glass: &Glass) -> Look {
        if self.contrast {
            glass.outlined()
        } else {
            glass.look
        }
    }

    /// Width of the outline of every piece, in points.
    pub(crate) fn border(&self) -> f32 {
        BORDER * self.outline
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::material::SYMBOL_CONTRAST;

    #[test]
    fn text_on_a_fill_can_be_read() {
        let pairs = [
            (Color::WHITE, Color::BLACK),
            (Color::BLACK, Color::WHITE),
            (Color::srgb(0x00e6_e0e9), Color::srgb(0x001d_1b20)),
            (Color::srgb(0x0036_343b), Color::srgb(0x00e6_e0e9)),
            (Color::srgb(0x0080_8080), Color::srgb(0x0070_7070)),
        ];
        for glass in pairs.map(|(tone, ink)| Glass::regular(tone, ink)) {
            for contrast in [false, true] {
                let env = Env {
                    increased_contrast: contrast,
                    ..Env::default()
                };
                let look = Air::from(&env).look(&glass);
                let floor = look.floor - 2e-3;
                let read = |fill: Color, ink: Color| {
                    colour::contrast(colour::encode(fill), colour::encode(ink))
                };
                for share in [0.08, 0.10, 0.14, 0.20, 0.9] {
                    let on = env.ink_on(&glass, share, 0.6);
                    assert!(read(env.fill(&glass, share), on) >= floor);
                    assert!(look.worst(colour::encode(on)) >= floor);
                    let (chosen, ink) = env.chosen(&glass, share);
                    assert!(read(chosen, ink) >= floor);
                    if contrast {
                        assert!(read(chosen, colour::decode(look.tone)) >= SYMBOL_CONTRAST);
                    }
                }
            }
        }
    }
}
