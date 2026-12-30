//! Pure control policy: decides the fan speed from temperatures.

use std::time::{Duration, Instant};

use crate::config::{Mode, Point};
use crate::smc::{Source, Temps};

/// The temperature must fall this far before the speed follows it down.
const DEADBAND: f32 = 3.0;
const OVERHEAT_ON: f32 = 100.0;
const OVERHEAT_OFF: f32 = 90.0;
const OVERHEAT_DELAY: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Target {
    Auto,
    Percent(f32),
}

pub struct Controller {
    mode: Mode,
    /// Temperature the curve is evaluated at, after the deadband.
    held: Option<f32>,
    hot_since: Option<Instant>,
    pub overheated: bool,
}

impl Controller {
    pub fn new(mode: Mode) -> Self {
        Self {
            mode,
            held: None,
            hot_since: None,
            overheated: false,
        }
    }

    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
        self.held = None;
    }

    pub fn step(&mut self, temps: &Temps, now: Instant) -> Result<Target, String> {
        let hottest = temps
            .get(&Source::Hottest)
            .ok_or("讀不到 CPU/GPU 溫度，無法安全控制")?;
        if self.overheat(hottest, now) {
            return Ok(Target::Percent(100.0));
        }
        match &self.mode {
            Mode::Fixed { percent } => Ok(Target::Percent(f32::from(*percent))),
            Mode::Curve { source, points } => {
                let temp = temps
                    .get(source)
                    .ok_or_else(|| format!("讀不到溫度：{}", source.label()))?;
                let held = match self.held {
                    Some(held) if temp <= held => held.min(temp + DEADBAND),
                    _ => temp,
                };
                self.held = Some(held);
                Ok(evaluate(points, held))
            }
        }
    }

    fn overheat(&mut self, hottest: f32, now: Instant) -> bool {
        if hottest >= OVERHEAT_ON {
            let since = *self.hot_since.get_or_insert(now);
            self.overheated |= now.duration_since(since) >= OVERHEAT_DELAY;
        } else {
            self.hot_since = None;
            self.overheated &= hottest > OVERHEAT_OFF;
        }
        self.overheated
    }
}

/// Below the first point the system takes over, so the fans may stop completely.
pub fn evaluate(points: &[Point], temp: f32) -> Target {
    let Some(first) = points.first() else {
        return Target::Auto;
    };
    if temp < f32::from(first.temp) {
        return Target::Auto;
    }
    for pair in points.windows(2) {
        let (t0, t1) = (f32::from(pair[0].temp), f32::from(pair[1].temp));
        if temp < t1 {
            let (p0, p1) = (f32::from(pair[0].percent), f32::from(pair[1].percent));
            return Target::Percent(p0 + (p1 - p0) * (temp - t0) / (t1 - t0));
        }
    }
    Target::Percent(f32::from(points[points.len() - 1].percent))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::smc::{Group, SENSORS};

    fn temps(cpu: f32) -> Temps {
        let value = |g: Group| (g != Group::Other).then_some(cpu);
        Temps(SENSORS.iter().map(|s| value(s.group)).collect())
    }

    fn points() -> Vec<Point> {
        [(50, 0), (70, 40), (90, 100)]
            .map(|(temp, percent)| Point { temp, percent })
            .to_vec()
    }

    fn curve() -> Controller {
        Controller::new(Mode::Curve {
            source: Source::CpuAverage,
            points: points(),
        })
    }

    #[test]
    fn interpolates() {
        assert_eq!(evaluate(&points(), 49.9), Target::Auto);
        assert_eq!(evaluate(&points(), 50.0), Target::Percent(0.0));
        assert_eq!(evaluate(&points(), 60.0), Target::Percent(20.0));
        assert_eq!(evaluate(&points(), 80.0), Target::Percent(70.0));
        assert_eq!(evaluate(&points(), 99.0), Target::Percent(100.0));
    }

    #[test]
    fn rises_at_once_and_falls_after_the_deadband() {
        let (mut c, now) = (curve(), Instant::now());
        assert_eq!(c.step(&temps(60.0), now), Ok(Target::Percent(20.0)));
        assert_eq!(c.step(&temps(57.5), now), Ok(Target::Percent(20.0)));
        assert_eq!(c.step(&temps(52.0), now), Ok(Target::Percent(10.0)));
        assert_eq!(c.step(&temps(70.0), now), Ok(Target::Percent(40.0)));
    }

    #[test]
    fn hands_over_and_back_without_flapping() {
        let (mut c, now) = (curve(), Instant::now());
        assert_eq!(c.step(&temps(49.0), now), Ok(Target::Auto));
        assert_eq!(c.step(&temps(50.0), now), Ok(Target::Percent(0.0)));
        assert_eq!(c.step(&temps(47.5), now), Ok(Target::Percent(0.0)));
        assert_eq!(c.step(&temps(46.5), now), Ok(Target::Auto));
        assert_eq!(c.step(&temps(48.0), now), Ok(Target::Auto));
    }

    #[test]
    fn overheat_overrides_every_mode() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let mut c = Controller::new(Mode::Fixed { percent: 10 });
        assert_eq!(c.step(&temps(101.0), at(0)), Ok(Target::Percent(10.0)));
        assert_eq!(c.step(&temps(101.0), at(4)), Ok(Target::Percent(10.0)));
        assert_eq!(c.step(&temps(101.0), at(5)), Ok(Target::Percent(100.0)));
        assert_eq!(c.step(&temps(91.0), at(6)), Ok(Target::Percent(100.0)));
        assert_eq!(c.step(&temps(90.0), at(7)), Ok(Target::Percent(10.0)));
    }

    #[test]
    fn brief_spike_does_not_trip_overheat() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let mut c = Controller::new(Mode::Fixed { percent: 10 });
        c.step(&temps(101.0), at(0)).unwrap();
        c.step(&temps(99.0), at(3)).unwrap();
        assert_eq!(c.step(&temps(101.0), at(6)), Ok(Target::Percent(10.0)));
    }

    #[test]
    fn missing_temperature_is_an_error() {
        let empty = Temps(vec![None; SENSORS.len()]);
        assert!(curve().step(&empty, Instant::now()).is_err());
        let mut fixed = Controller::new(Mode::Fixed { percent: 50 });
        assert!(fixed.step(&empty, Instant::now()).is_err());
    }
}
