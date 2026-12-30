mod config;
mod control;
mod daemon;
mod icon;
mod install;
mod ipc;
mod smc;
mod theme;
mod tray;
mod window;

use std::process::ExitCode;
use std::thread;
use std::time::Duration;

use config::Mode;
use ipc::{Client, Request};
use smc::{SENSORS, Smc, Source};

const USAGE: &str = "\
用法：mac-fan-control [指令]

  （無）           啟動選單列程式
  window           開啟設定視窗
  status           顯示溫度、轉速與背景服務狀態
  set <0-100>      以固定百分比控制風扇，按 Ctrl-C 恢復自動
  sudo … install   安裝背景服務
  sudo … uninstall 移除背景服務並恢復自動";

fn print_fans(smc: &Smc) -> Result<(), String> {
    for (n, fan) in smc.fans()?.iter().enumerate() {
        println!(
            "風扇 {n}  {:>5.0} RPM  目標 {:>5.0}  範圍 {:.0}–{:.0}  {}",
            fan.actual,
            fan.target,
            fan.min,
            fan.max,
            if fan.manual { "手動" } else { "自動" }
        );
    }
    Ok(())
}

fn status() -> Result<(), String> {
    let smc = Smc::open()?;
    let temps = smc.temps();
    print_fans(&smc)?;
    for source in [Source::CpuAverage, Source::GpuAverage, Source::Hottest] {
        if let Some(temp) = temps.get(&source) {
            println!("{}：{temp:.1}°C", source.label());
        }
    }
    for (sensor, temp) in SENSORS.iter().zip(&temps.0) {
        if let Some(temp) = temp {
            println!("  {} {temp:5.1}°C  {}", sensor.key, sensor.name);
        }
    }
    match Client::connect().and_then(|mut c| c.request(&Request::Status)?) {
        Ok(s) => println!(
            "背景服務 {}：{}{}",
            s.version,
            if s.engaged { "控制中" } else { "待命" },
            s.message.map_or(String::new(), |m| format!("（{m}）"))
        ),
        Err(e) => println!("背景服務：{e}"),
    }
    Ok(())
}

fn set(percent: Option<String>) -> Result<(), String> {
    let percent = percent
        .and_then(|p| p.parse().ok())
        .ok_or("請指定 0 到 100 的百分比")?;
    let smc = Smc::open()?;
    let mut client = Client::connect()?;
    let mode = Some(Mode::Fixed { percent });
    let mut status = client.request(&Request::Control { mode })??;
    println!("控制中，按 Ctrl-C 恢復自動");
    loop {
        if let Some(message) = status.message {
            return Err(message);
        }
        print_fans(&smc)?;
        thread::sleep(Duration::from_secs(1));
        status = client.request(&Request::Status)??;
    }
}

fn main() -> ExitCode {
    let mut arguments = std::env::args().skip(1);
    let result = match arguments.next().as_deref() {
        Some("status") => status(),
        Some("set") => set(arguments.next()),
        Some("install") => install::install(),
        Some("uninstall") => install::uninstall(),
        Some("daemon") => match arguments.next().and_then(|uid| uid.parse().ok()) {
            Some(uid) => daemon::run(uid),
            None => Err("daemon 需要使用者 uid".into()),
        },
        None | Some("tray") => tray::run(),
        Some("window") => window::run(),
        Some(_) => Err(USAGE.into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
