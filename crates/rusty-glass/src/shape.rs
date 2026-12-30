//! The outline of a surface: a box with four corner radii. The shader draws with the same maths.

/// An axis-aligned box with four corner radii.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Body {
    /// Centre.
    pub centre: [f32; 2],
    /// Half of width and height.
    pub half: [f32; 2],
    /// Top left, top right, bottom right, bottom left. Capped at half the shorter side.
    pub radii: [f32; 4],
}

impl Body {
    /// Distance from `p` to the outline, negative inside.
    pub fn distance(&self, p: [f32; 2]) -> f32 {
        let q = [p[0] - self.centre[0], p[1] - self.centre[1]];
        let [tl, tr, br, bl] = self.radii;
        let radius = match (q[0] > 0.0, q[1] > 0.0) {
            (false, false) => tl,
            (true, false) => tr,
            (true, true) => br,
            (false, true) => bl,
        };
        let r = radius.min(self.half[0]).min(self.half[1]);
        let x = q[0].abs() - self.half[0] + r;
        let y = q[1].abs() - self.half[1] + r;
        x.max(0.0).hypot(y.max(0.0)) + x.max(y).min(0.0) - r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_distance_is_that_to_the_outline() {
        let body = Body {
            centre: [100.0, 50.0],
            half: [40.0, 20.0],
            radii: [20.0; 4],
        };
        for (p, wanted) in [
            ([100.0, 50.0], -20.0),
            ([100.0, 80.0], 10.0),
            ([150.0, 50.0], 10.0),
            ([60.0, 30.0], 800.0_f32.sqrt() - 20.0),
        ] {
            assert!((body.distance(p) - wanted).abs() < 1e-3, "{p:?}");
        }
    }
}
