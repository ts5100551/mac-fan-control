//! Draws the menu bar icon: a blower wheel whose blades turn orange with the fan speed.

use std::f32::consts::TAU;

pub const ORANGE: [u8; 3] = [255, 106, 43];

const BLADES: f32 = 10.0;
/// How far a blade leans from root to tip, and how wide it is, in blade spacings.
const LEAN: f32 = 0.78;
const WIDTH: f32 = 0.42;
const SAMPLES: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Look {
    /// Orange blades, from none when stopped to all of them at full speed.
    lit: u8,
    /// We are controlling the fans, shown as a solid hub.
    manual: bool,
    dark_background: bool,
}

impl Look {
    pub fn new(load: f32, manual: bool, dark_background: bool) -> Self {
        Self {
            lit: (load.clamp(0.0, 1.0) * BLADES).round() as u8,
            manual,
            dark_background,
        }
    }

    /// Colour at a point of the unit circle, or `None` where the icon is transparent.
    fn color(self, x: f32, y: f32) -> Option<[u8; 3]> {
        let radius = x.hypot(y);
        let lit = match radius {
            r if r > 0.98 => return None,
            r if r > 0.43 => {
                // Angle 0 is up and grows clockwise, counted in blades.
                let turn = x.atan2(-y).rem_euclid(TAU) / TAU * BLADES;
                let t = (r - 0.43) / 0.55;
                let blade = (turn - LEAN * (t + t * t) / 2.0).rem_euclid(BLADES);
                if blade.fract() > WIDTH {
                    return None;
                }
                blade < f32::from(self.lit)
            }
            r if r > 0.28 => return None,
            r if r < 0.12 && !self.manual => return None,
            _ => f32::from(self.lit) >= BLADES,
        };
        Some(match (lit, self.dark_background) {
            (true, _) => ORANGE,
            (false, true) => [255; 3],
            (false, false) => [0; 3],
        })
    }

    /// Square RGBA image.
    pub fn render(self, size: usize) -> Vec<u8> {
        let scale = 2.0 / (size * SAMPLES) as f32;
        let at =
            |pixel: usize, sample: usize| ((pixel * SAMPLES + sample) as f32 + 0.5) * scale - 1.0;
        let mut image = Vec::with_capacity(size * size * 4);
        for y in 0..size {
            for x in 0..size {
                let inked: Vec<[u8; 3]> = (0..SAMPLES * SAMPLES)
                    .filter_map(|i| self.color(at(x, i % SAMPLES), at(y, i / SAMPLES)))
                    .collect();
                let count = inked.len();
                for channel in 0..3 {
                    let sum: usize = inked.iter().map(|c| usize::from(c[channel])).sum();
                    image.push(sum.checked_div(count).unwrap_or(0) as u8);
                }
                image.push((count * 255 / (SAMPLES * SAMPLES)) as u8);
            }
        }
        image
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Opaque pixels of one colour.
    fn count(look: Look, color: [u8; 3]) -> usize {
        let image = look.render(44);
        assert_eq!(image.len(), 44 * 44 * 4);
        let solid = |p: &&[u8]| p[3] == 255 && p[..3] == color;
        image.chunks(4).filter(solid).count()
    }

    #[test]
    fn blades_turn_orange_with_speed() {
        let orange = |load| count(Look::new(load, true, true), ORANGE);
        let white = |load| count(Look::new(load, true, true), [255; 3]);
        assert_eq!(orange(0.0), 0);
        assert!(orange(0.2) > 0 && orange(0.2) < orange(0.5) && orange(0.5) < orange(0.9));
        assert!(white(0.9) > 0);
        assert_eq!(white(1.0), 0);
        assert_eq!(Look::new(0.50, true, true), Look::new(0.51, true, true));
    }

    #[test]
    fn unlit_parts_contrast_with_the_menu_bar() {
        assert_eq!(count(Look::new(0.0, false, false), [255; 3]), 0);
        assert!(count(Look::new(0.0, false, false), [0; 3]) > 0);
        assert_eq!(count(Look::new(0.0, false, true), [0; 3]), 0);
    }
}
