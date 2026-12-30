//! Draws the menu bar icon: a fan inside a ring that fills with the fan speed.

use std::f32::consts::TAU;

/// Distinct ring positions; the icon is only redrawn when one of them changes.
const STEPS: f32 = 24.0;
const SAMPLES: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Heat {
    Normal,
    Warm,
    Hot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Look {
    pub heat: Heat,
    /// We are controlling the fans, shown as a solid hub.
    pub manual: bool,
    ring: u8,
}

impl Look {
    pub fn new(hottest: Option<f32>, load: f32, manual: bool) -> Self {
        let heat = match hottest {
            Some(t) if t >= 95.0 => Heat::Hot,
            Some(t) if t >= 75.0 => Heat::Warm,
            _ => Heat::Normal,
        };
        Self {
            heat,
            manual,
            ring: (load.clamp(0.0, 1.0) * STEPS).round() as u8,
        }
    }

    fn opacity(self, x: f32, y: f32) -> f32 {
        // Unit circle around the centre; angle 0 is up and grows clockwise.
        let radius = x.hypot(y);
        let turn = x.atan2(-y).rem_euclid(TAU) / TAU;
        match radius {
            r if r > 0.96 => 0.0,
            r if r > 0.80 => {
                if turn < f32::from(self.ring) / STEPS {
                    1.0
                } else {
                    0.3
                }
            }
            r if r > 0.66 => 0.0,
            r if r > 0.24 => {
                let swirl = (turn * 3.0 - r * 0.55).rem_euclid(1.0);
                f32::from(swirl < 0.35 + 0.3 * r)
            }
            r if r > 0.17 => 0.0,
            r => f32::from(self.manual || r > 0.09),
        }
    }

    /// Square RGBA image. The normal look is black, to be used as a template image.
    pub fn render(self, size: usize) -> Vec<u8> {
        let color = match self.heat {
            Heat::Normal => [0, 0, 0],
            Heat::Warm => [255, 149, 0],
            Heat::Hot => [255, 59, 48],
        };
        let scale = 2.0 / (size * SAMPLES) as f32;
        let at =
            |pixel: usize, sample: usize| ((pixel * SAMPLES + sample) as f32 + 0.5) * scale - 1.0;
        let mut image = Vec::with_capacity(size * size * 4);
        for y in 0..size {
            for x in 0..size {
                let mut sum = 0.0;
                for i in 0..SAMPLES * SAMPLES {
                    sum += self.opacity(at(x, i % SAMPLES), at(y, i / SAMPLES));
                }
                let alpha = sum / (SAMPLES * SAMPLES) as f32 * 255.0;
                image.extend_from_slice(&[color[0], color[1], color[2], alpha.round() as u8]);
            }
        }
        image
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_grows_with_speed_and_colour_follows_heat() {
        let ink = |look: Look| -> u64 {
            let image = look.render(44);
            assert_eq!(image.len(), 44 * 44 * 4);
            image.chunks(4).map(|p| u64::from(p[3])).sum()
        };
        let look = |load| Look::new(Some(50.0), load, false);
        assert!(ink(look(0.0)) < ink(look(0.5)) && ink(look(0.5)) < ink(look(1.0)));
        assert_eq!(Look::new(Some(80.0), 0.0, false).heat, Heat::Warm);
        assert_eq!(Look::new(Some(95.0), 0.0, false).heat, Heat::Hot);
        assert_eq!(Look::new(None, 0.0, false).heat, Heat::Normal);
        assert_eq!(look(0.500), look(0.505));
    }
}
