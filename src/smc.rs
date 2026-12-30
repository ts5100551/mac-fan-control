//! AppleSMC access. The key layout is documented in docs/reverse-engineering.md.

use std::ffi::{CStr, c_char, c_void};
use std::mem::{size_of, zeroed};

use serde::{Deserialize, Serialize};

pub const SUPPORTED_MODEL: &str = "MacBookPro18,3";

const SELECTOR: u32 = 2;
const CMD_READ: u8 = 5;
const CMD_WRITE: u8 = 6;
const CMD_KEY_INFO: u8 = 9;

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOServiceMatching(name: *const c_char) -> *mut c_void;
    fn IOServiceGetMatchingService(main_port: u32, matching: *mut c_void) -> u32;
    fn IOServiceOpen(service: u32, task: u32, kind: u32, connect: *mut u32) -> i32;
    fn IOServiceClose(connect: u32) -> i32;
    fn IOObjectRelease(object: u32) -> i32;
    fn IOConnectCallStructMethod(
        connect: u32,
        selector: u32,
        input: *const c_void,
        input_size: usize,
        output: *mut c_void,
        output_size: *mut usize,
    ) -> i32;
}

unsafe extern "C" {
    static mach_task_self_: u32;
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Param {
    key: u32,
    version: [u8; 6],
    limits: [u32; 4],
    size: u32,
    kind: u32,
    attributes: u8,
    _padding: [u8; 3],
    result: u8,
    status: u8,
    command: u8,
    index: u32,
    data: [u8; 32],
}

const _: () = {
    assert!(size_of::<Param>() == 80);
    assert!(std::mem::offset_of!(Param, size) == 28);
    assert!(std::mem::offset_of!(Param, result) == 40);
    assert!(std::mem::offset_of!(Param, data) == 48);
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Group {
    Cpu,
    Gpu,
    Other,
}

pub struct SensorDef {
    pub key: &'static str,
    pub name: &'static str,
    pub group: Group,
}

const fn sensor(key: &'static str, name: &'static str, group: Group) -> SensorDef {
    SensorDef { key, name, group }
}

pub const SENSORS: &[SensorDef] = &[
    sensor("Tp01", "CPU 效能核心 1", Group::Cpu),
    sensor("Tp05", "CPU 效能核心 2", Group::Cpu),
    sensor("Tp0D", "CPU 效能核心 3", Group::Cpu),
    sensor("Tp0H", "CPU 效能核心 4", Group::Cpu),
    sensor("Tp0L", "CPU 效能核心 5", Group::Cpu),
    sensor("Tp0P", "CPU 效能核心 6", Group::Cpu),
    sensor("Tp0X", "CPU 效能核心 7", Group::Cpu),
    sensor("Tp0b", "CPU 效能核心 8", Group::Cpu),
    sensor("Tp09", "CPU 節能核心 1", Group::Cpu),
    sensor("Tp0T", "CPU 節能核心 2", Group::Cpu),
    sensor("Tg05", "GPU 1", Group::Gpu),
    sensor("Tg0D", "GPU 2", Group::Gpu),
    sensor("Tm00", "記憶體 1", Group::Other),
    sensor("Tm04", "記憶體 2", Group::Other),
    sensor("TB0T", "電池", Group::Other),
    sensor("TW0P", "無線網路", Group::Other),
    sensor("Ts0P", "觸控式軌跡板", Group::Other),
    sensor("TPMP", "電源供應", Group::Other),
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    CpuAverage,
    GpuAverage,
    Hottest,
    Sensor(String),
}

impl Source {
    pub fn label(&self) -> &str {
        match self {
            Source::CpuAverage => "CPU 平均",
            Source::GpuAverage => "GPU 平均",
            Source::Hottest => "CPU/GPU 最熱值",
            Source::Sensor(key) => SENSORS
                .iter()
                .find(|s| s.key == key)
                .map_or(key.as_str(), |s| s.name),
        }
    }

    pub fn all() -> Vec<Source> {
        let single = SENSORS.iter().map(|s| Source::Sensor(s.key.into()));
        [Source::CpuAverage, Source::GpuAverage, Source::Hottest]
            .into_iter()
            .chain(single)
            .collect()
    }
}

/// Valid readings, indexed like [`SENSORS`].
#[derive(Clone, Debug, Default)]
pub struct Temps(pub Vec<Option<f32>>);

impl Temps {
    fn group(&self, group: Group) -> impl Iterator<Item = f32> {
        SENSORS
            .iter()
            .zip(&self.0)
            .filter(move |(def, _)| def.group == group)
            .filter_map(|(_, value)| *value)
    }

    pub fn get(&self, source: &Source) -> Option<f32> {
        let average = |group| {
            let (sum, count) = self
                .group(group)
                .fold((0.0, 0), |(sum, n), t| (sum + t, n + 1));
            (count > 0).then(|| sum / count as f32)
        };
        match source {
            Source::CpuAverage => average(Group::Cpu),
            Source::GpuAverage => average(Group::Gpu),
            Source::Hottest => self
                .group(Group::Cpu)
                .chain(self.group(Group::Gpu))
                .reduce(f32::max),
            Source::Sensor(key) => {
                let index = SENSORS.iter().position(|s| s.key == key)?;
                *self.0.get(index)?
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Fan {
    pub actual: f32,
    pub min: f32,
    pub max: f32,
    pub target: f32,
    pub manual: bool,
}

impl Fan {
    pub fn rpm(&self, percent: f32) -> f32 {
        self.min + (self.max - self.min) * percent.clamp(0.0, 100.0) / 100.0
    }

    /// Share of the maximum speed, so a fan at its minimum still shows as turning.
    pub fn load(&self) -> f32 {
        (self.actual / self.max).clamp(0.0, 1.0)
    }
}

pub struct Smc {
    connection: u32,
}

impl Drop for Smc {
    fn drop(&mut self) {
        unsafe { IOServiceClose(self.connection) };
    }
}

fn fourcc(key: &str) -> u32 {
    let bytes: [u8; 4] = key.as_bytes().try_into().expect("SMC keys have 4 bytes");
    u32::from_be_bytes(bytes)
}

impl Smc {
    pub fn open() -> Result<Self, String> {
        unsafe {
            let service = IOServiceGetMatchingService(0, IOServiceMatching(c"AppleSMC".as_ptr()));
            if service == 0 {
                return Err("找不到 AppleSMC 服務".into());
            }
            let mut connection = 0;
            let code = IOServiceOpen(service, mach_task_self_, 0, &mut connection);
            IOObjectRelease(service);
            if code != 0 {
                return Err(format!("無法開啟 AppleSMC（{code:#x}）"));
            }
            Ok(Self { connection })
        }
    }

    fn call(&self, key: &str, input: &mut Param) -> Result<Param, String> {
        input.key = fourcc(key);
        let mut output: Param = unsafe { zeroed() };
        let mut size = size_of::<Param>();
        let code = unsafe {
            IOConnectCallStructMethod(
                self.connection,
                SELECTOR,
                (&raw const *input).cast(),
                size_of::<Param>(),
                (&raw mut output).cast(),
                &mut size,
            )
        };
        if code != 0 {
            return Err(format!("SMC {key} 呼叫失敗（{code:#x}）"));
        }
        if output.result != 0 {
            return Err(format!("SMC {key} 回傳錯誤（{:#04x}）", output.result));
        }
        Ok(output)
    }

    /// Size of `key`, after checking that it holds the expected type.
    fn size(&self, key: &str, kind: &str) -> Result<u32, String> {
        let mut input: Param = unsafe { zeroed() };
        input.command = CMD_KEY_INFO;
        let info = self.call(key, &mut input)?;
        if info.kind != fourcc(kind) {
            return Err(format!("SMC {key} 的資料型別不是 {kind}"));
        }
        Ok(info.size)
    }

    fn read<const N: usize>(&self, key: &str, kind: &str) -> Result<[u8; N], String> {
        let mut input: Param = unsafe { zeroed() };
        input.size = self.size(key, kind)?;
        if input.size as usize != N {
            return Err(format!("SMC {key} 的資料長度不符"));
        }
        input.command = CMD_READ;
        let output = self.call(key, &mut input)?;
        Ok(std::array::from_fn(|i| output.data[i]))
    }

    fn write(&self, key: &str, kind: &str, value: &[u8]) -> Result<(), String> {
        let mut input: Param = unsafe { zeroed() };
        input.size = self.size(key, kind)?;
        if input.size as usize != value.len() {
            return Err(format!("SMC {key} 的資料長度不符"));
        }
        input.command = CMD_WRITE;
        input.data[..value.len()].copy_from_slice(value);
        self.call(key, &mut input).map(|_| ())
    }

    fn float(&self, key: &str) -> Result<f32, String> {
        let value = f32::from_le_bytes(self.read(key, "flt ")?);
        if value.is_finite() {
            Ok(value)
        } else {
            Err(format!("SMC {key} 的數值無效"))
        }
    }

    pub fn fans(&self) -> Result<Vec<Fan>, String> {
        let [count] = self.read("FNum", "ui8 ")?;
        (0..count.min(10))
            .map(|n| {
                let [mode] = self.read(&format!("F{n}Md"), "ui8 ")?;
                Ok(Fan {
                    actual: self.float(&format!("F{n}Ac"))?,
                    min: self.float(&format!("F{n}Mn"))?,
                    max: self.float(&format!("F{n}Mx"))?,
                    target: self.float(&format!("F{n}Tg"))?,
                    manual: mode != 0,
                })
            })
            .collect()
    }

    pub fn temps(&self) -> Temps {
        let read = |def: &SensorDef| self.float(def.key).ok().filter(|t| *t > 0.0 && *t < 127.0);
        Temps(SENSORS.iter().map(read).collect())
    }

    pub fn set_manual(&self, fan: usize, manual: bool) -> Result<(), String> {
        self.write(&format!("F{fan}Md"), "ui8 ", &[manual as u8])
    }

    pub fn set_target(&self, fan: usize, rpm: f32) -> Result<(), String> {
        self.write(&format!("F{fan}Tg"), "flt ", &rpm.to_le_bytes())
    }

    /// Hand every fan back to the system. Tries all fans even if one fails.
    pub fn restore_auto(&self) -> Result<(), String> {
        let mut result = Ok(());
        for (n, fan) in self.fans()?.iter().enumerate() {
            if fan.manual {
                result = result.and(self.set_manual(n, false));
            }
        }
        result
    }
}

pub fn model() -> String {
    let mut buffer = [0u8; 64];
    let mut size = buffer.len();
    let code = unsafe {
        libc::sysctlbyname(
            c"hw.model".as_ptr(),
            buffer.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if code != 0 {
        return String::new();
    }
    CStr::from_bytes_until_nul(&buffer).map_or(String::new(), |s| s.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temps(cpu: f32, gpu: f32) -> Temps {
        let value = |def: &SensorDef| match def.group {
            Group::Cpu => Some(cpu),
            Group::Gpu => Some(gpu),
            Group::Other => None,
        };
        Temps(SENSORS.iter().map(value).collect())
    }

    #[test]
    fn sources() {
        let mut t = temps(50.0, 60.0);
        assert_eq!(t.get(&Source::CpuAverage), Some(50.0));
        assert_eq!(t.get(&Source::Hottest), Some(60.0));
        assert_eq!(t.get(&Source::Sensor("Tm00".into())), None);
        assert_eq!(t.get(&Source::Sensor("nope".into())), None);
        // A powered-down core reports nothing and must not drag the average down.
        t.0[0] = None;
        assert_eq!(t.get(&Source::CpuAverage), Some(50.0));
        assert_eq!(Temps::default().get(&Source::Hottest), None);
    }

    #[test]
    fn percent_spans_fan_range() {
        let fan = Fan {
            actual: 0.0,
            min: 1200.0,
            max: 5779.0,
            target: 0.0,
            manual: false,
        };
        assert_eq!(fan.rpm(0.0), 1200.0);
        assert_eq!(fan.rpm(100.0), 5779.0);
        assert_eq!(fan.rpm(250.0), 5779.0);
    }

    #[test]
    fn key_encoding() {
        assert_eq!(fourcc("F0Md"), 0x4630_4d64);
    }
}
