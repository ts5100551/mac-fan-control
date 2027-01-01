//! Profiles and the user's configuration file.

use std::path::PathBuf;
use std::{fs, io};

use serde::{Deserialize, Serialize};

use crate::smc::{SENSORS, Source};

/// Name shown for "no profile": the system controls the fans.
pub const AUTO: &str = "自動";
pub const MIN_TEMP: u8 = 20;
pub const MAX_TEMP: u8 = 99;
pub const MAX_POINTS: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Point {
    pub temp: u8,
    pub percent: u8,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Fixed { percent: u8 },
    Curve { source: Source, points: Vec<Point> },
}

impl Mode {
    pub fn validate(&self) -> Result<(), String> {
        match self {
            Mode::Fixed { percent } if *percent > 100 => Err("轉速必須介於 0% 到 100%".into()),
            Mode::Fixed { .. } => Ok(()),
            Mode::Curve { source, points } => {
                if let Source::Sensor(key) = source
                    && !SENSORS.iter().any(|s| s.key == key)
                {
                    return Err(format!("不認識的感測器：{key}"));
                }
                if !(2..=MAX_POINTS).contains(&points.len()) {
                    return Err(format!("曲線需要 2 到 {MAX_POINTS} 個點"));
                }
                if points
                    .iter()
                    .any(|p| p.percent > 100 || !(MIN_TEMP..=MAX_TEMP).contains(&p.temp))
                {
                    return Err(format!("曲線點必須介於 {MIN_TEMP}–{MAX_TEMP}°C 與 0–100%"));
                }
                if points
                    .windows(2)
                    .any(|w| w[0].temp >= w[1].temp || w[0].percent > w[1].percent)
                {
                    return Err("曲線的溫度必須遞增，轉速不可下降".into());
                }
                Ok(())
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    pub mode: Mode,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    /// Name of the active profile; `None` leaves the fans to the system.
    pub active: Option<String>,
    pub profiles: Vec<Profile>,
}

impl Default for Config {
    fn default() -> Self {
        let curve = |points: &[(u8, u8)]| Mode::Curve {
            source: Source::CpuAverage,
            points: points
                .iter()
                .map(|&(temp, percent)| Point { temp, percent })
                .collect(),
        };
        let profile = |name: &str, mode| Profile {
            name: name.into(),
            mode,
        };
        Self {
            active: None,
            profiles: vec![
                profile("安靜", curve(&[(65, 0), (95, 60)])),
                profile("開發", curve(&[(50, 0), (65, 30), (80, 65), (90, 100)])),
                profile("全速", Mode::Fixed { percent: 100 }),
            ],
        }
    }
}

impl Config {
    fn path_in(folder: &str) -> Result<PathBuf, String> {
        let home = std::env::var_os("HOME").ok_or("沒有設定 HOME 環境變數")?;
        Ok(PathBuf::from(home)
            .join("Library/Application Support")
            .join(folder)
            .join("config.json"))
    }

    pub fn path() -> Result<PathBuf, String> {
        Self::path_in("fanlet")
    }

    pub fn active_mode(&self) -> Option<&Mode> {
        let name = self.active.as_ref()?;
        self.profiles
            .iter()
            .find(|p| p.name == *name)
            .map(|p| &p.mode)
    }

    pub fn validate(&self) -> Result<(), String> {
        for (i, profile) in self.profiles.iter().enumerate() {
            let name = profile.name.trim();
            if name.is_empty() || name == AUTO {
                return Err(format!("設定檔名稱不可空白或使用「{AUTO}」"));
            }
            if self.profiles[..i].iter().any(|p| p.name == profile.name) {
                return Err(format!("設定檔名稱重複：{name}"));
            }
            profile
                .mode
                .validate()
                .map_err(|e| format!("設定檔「{name}」：{e}"))?;
        }
        if self.active.is_some() && self.active_mode().is_none() {
            return Err("使用中的設定檔不存在".into());
        }
        Ok(())
    }

    /// A missing file yields the defaults; an unreadable one is an error, never a reset.
    ///
    /// Until the first save, the file of the app's former name is used. It is only read,
    /// so going back to the old version keeps working.
    pub fn load() -> Result<Self, String> {
        Self::load_first(&[Self::path()?, Self::path_in("mac-fan-control")?])
    }

    /// Only a missing file moves on to the next path; a damaged one is reported.
    fn load_first(paths: &[PathBuf]) -> Result<Self, String> {
        for path in paths {
            let text = match fs::read_to_string(path) {
                Ok(text) => text,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(format!("無法讀取設定檔：{e}")),
            };
            let config: Self =
                serde_json::from_str(&text).map_err(|e| format!("設定檔格式錯誤：{e}"))?;
            config.validate()?;
            return Ok(config);
        }
        Ok(Self::default())
    }

    pub fn save(&self) -> Result<(), String> {
        self.validate()?;
        // Never replace a file we cannot read; it may hold hand-made edits.
        Self::load()?;
        let path = Self::path()?;
        let write = || -> io::Result<()> {
            fs::create_dir_all(path.parent().expect("config path has a parent"))?;
            // The tray and the window may both save, so the temporary name is per process.
            let temp = path.with_extension(format!("{}.tmp", std::process::id()));
            fs::write(&temp, serde_json::to_string_pretty(self)?)?;
            fs::rename(&temp, &path)
        };
        write().map_err(|e| format!("無法儲存設定檔：{e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn curve(points: &[(u8, u8)]) -> Mode {
        Mode::Curve {
            source: Source::CpuAverage,
            points: points
                .iter()
                .map(|&(temp, percent)| Point { temp, percent })
                .collect(),
        }
    }

    #[test]
    fn defaults_are_valid_and_round_trip() {
        let config = Config::default();
        config.validate().unwrap();
        let text = serde_json::to_string(&config).unwrap();
        assert_eq!(serde_json::from_str::<Config>(&text).unwrap(), config);
    }

    #[test]
    fn former_settings_are_used_until_new_ones_exist() {
        let folder = std::env::temp_dir().join(format!("fanlet-config-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let paths = [folder.join("new.json"), folder.join("former.json")];
        let load = || Config::load_first(&paths);
        let write = |path: &PathBuf, active: &str| {
            let config = Config {
                active: Some(active.into()),
                ..Config::default()
            };
            fs::write(path, serde_json::to_string(&config).unwrap()).unwrap();
        };
        assert_eq!(load().unwrap(), Config::default());
        write(&paths[1], "開發");
        assert_eq!(load().unwrap().active.as_deref(), Some("開發"));
        write(&paths[0], "安靜");
        assert_eq!(load().unwrap().active.as_deref(), Some("安靜"));
        // A damaged file must not silently bring the former settings back.
        fs::write(&paths[0], "{").unwrap();
        assert!(load().is_err());
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn rejects_bad_modes() {
        assert!(Mode::Fixed { percent: 101 }.validate().is_err());
        assert!(curve(&[(50, 0)]).validate().is_err());
        assert!(curve(&[(50, 0), (50, 10)]).validate().is_err());
        assert!(curve(&[(50, 40), (60, 10)]).validate().is_err());
        assert!(curve(&[(50, 0), (120, 10)]).validate().is_err());
        let unknown = Mode::Curve {
            source: Source::Sensor("XXXX".into()),
            points: vec![],
        };
        assert!(unknown.validate().is_err());
    }

    #[test]
    fn rejects_bad_profiles() {
        let mut config = Config {
            active: Some("不存在".into()),
            ..Config::default()
        };
        assert!(config.validate().is_err());
        config = Config::default();
        config.profiles[1].name = config.profiles[0].name.clone();
        assert!(config.validate().is_err());
        config = Config::default();
        config.profiles[0].name = AUTO.into();
        assert!(config.validate().is_err());
    }
}
