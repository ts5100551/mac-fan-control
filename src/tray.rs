//! Menu bar app. Holds the connection that keeps the active profile in force.

use std::fs::{self, File};
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use objc2::MainThreadMarker;
use objc2_app_kit::NSAppearanceCustomization;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};
use winit::application::ApplicationHandler;
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
use winit::window::WindowId;

use crate::config::{AUTO, Config, Mode};
use crate::icon::Look;
use crate::install;
use crate::ipc::{Client, Request, Status, VERSION};
use crate::smc::{Smc, Source};

const PERIOD: Duration = Duration::from_secs(1);
const ICON_SIZE: usize = 44;
const PROFILE: &str = "profile:";

struct Items {
    reading: MenuItem,
    service: MenuItem,
}

struct Tray {
    smc: Smc,
    config: Config,
    client: Option<Client>,
    /// Mode the daemon accepted on the current connection.
    sent: Option<Mode>,
    window: Option<Child>,
    icon: Option<TrayIcon>,
    look: Option<Look>,
    items: Option<Items>,
    /// Failure of a menu action, shown until the next one succeeds.
    error: Option<String>,
    next: Instant,
}

impl Tray {
    fn build_menu(&mut self) -> Result<Menu, tray_icon::menu::Error> {
        let items = Items {
            reading: MenuItem::new("讀取中…", false, None),
            service: MenuItem::new("連線中…", false, None),
        };
        let menu = Menu::new();
        menu.append_items(&[
            &items.reading,
            &items.service,
            &PredefinedMenuItem::separator(),
        ])?;
        let active = self.config.active.as_deref();
        menu.append(&CheckMenuItem::with_id(
            "auto",
            AUTO,
            true,
            active.is_none(),
            None,
        ))?;
        for profile in &self.config.profiles {
            menu.append(&CheckMenuItem::with_id(
                format!("{PROFILE}{}", profile.name),
                &profile.name,
                true,
                active == Some(&profile.name),
                None,
            ))?;
        }
        menu.append_items(&[
            &PredefinedMenuItem::separator(),
            &MenuItem::with_id("window", "開啟視窗…", true, None),
            &CheckMenuItem::with_id(
                "login",
                "登入時啟動",
                true,
                install::starts_at_login(),
                None,
            ),
            &PredefinedMenuItem::separator(),
            &MenuItem::with_id("quit", "結束並恢復自動", true, None),
        ])?;
        self.items = Some(items);
        Ok(menu)
    }

    fn refresh_menu(&mut self) {
        match self.build_menu() {
            Ok(menu) => {
                if let Some(icon) = &self.icon {
                    icon.set_menu(Some(Box::new(menu)));
                }
            }
            Err(e) => eprintln!("cannot build menu: {e}"),
        }
    }

    /// Send the active profile if the daemon does not have it yet, else a heartbeat.
    fn sync(&mut self) -> Result<Status, String> {
        let mode = self.config.active_mode().cloned();
        let request = if self.sent == mode {
            Request::Status
        } else {
            Request::Control { mode: mode.clone() }
        };
        let client = match &mut self.client {
            Some(client) => client,
            None => self.client.insert(Client::connect()?),
        };
        match client.request(&request) {
            Ok(reply) => {
                let status = reply?;
                self.sent = mode;
                Ok(status)
            }
            Err(e) => {
                self.client = None;
                self.sent = None;
                Err(e)
            }
        }
    }

    fn tick(&mut self) {
        let mut config_error = None;
        match Config::load() {
            Ok(config) if config != self.config => {
                self.config = config;
                self.refresh_menu();
            }
            Ok(_) => {}
            Err(e) => config_error = Some(e),
        }

        let status = self.sync();
        let service = match &status {
            Ok(s) if s.version != VERSION => "背景服務版本不符，請重新安裝".into(),
            Ok(s) if s.overheated => "過熱保護中：強制全速".into(),
            Ok(s) => match &s.message {
                Some(message) => message.clone(),
                None if s.engaged => "控制中".into(),
                None if self.sent.is_some() => "溫度低於曲線起點，由系統控制".into(),
                None => "由系統自動控制".into(),
            },
            Err(e) => e.clone(),
        };
        let service = self.error.clone().or(config_error).unwrap_or(service);

        let temps = self.smc.temps();
        let fans = self.smc.fans().unwrap_or_default();
        let degrees = |source| {
            temps
                .get(&source)
                .map_or("—".into(), |t| format!("{t:.0}°C"))
        };
        let rpm: Vec<String> = fans.iter().map(|f| format!("{:.0}", f.actual)).collect();
        let reading = format!(
            "CPU {}　GPU {}　風扇 {} RPM",
            degrees(Source::CpuAverage),
            degrees(Source::GpuAverage),
            rpm.join(" / ")
        );
        if let Some(items) = &self.items {
            items.reading.set_text(&reading);
            items.service.set_text(&service);
        }

        let Some(icon) = &self.icon else { return };
        let profile = self.config.active.as_deref().unwrap_or(AUTO);
        let _ = icon.set_tooltip(Some(format!("{reading}\n{profile}：{service}")));
        let load = fans.iter().map(|f| f.load()).fold(0.0, f32::max);
        let engaged = status.is_ok_and(|s| s.engaged);
        let look = Look::new(load, engaged, dark_menu_bar(icon));
        if self.look != Some(look) {
            let result =
                image(look).and_then(|i| icon.set_icon(Some(i)).map_err(|e| e.to_string()));
            match result {
                Ok(()) => self.look = Some(look),
                Err(e) => eprintln!("cannot update icon: {e}"),
            }
        }
    }

    fn open_window(&mut self) -> Result<(), String> {
        if let Some(child) = &mut self.window
            && matches!(child.try_wait(), Ok(None))
        {
            unsafe { libc::kill(child.id() as i32, libc::SIGUSR1) };
            return Ok(());
        }
        let child = std::env::current_exe()
            .and_then(|exe| Command::new(exe).arg("window").spawn())
            .map_err(|e| format!("無法開啟視窗：{e}"))?;
        self.window = Some(child);
        Ok(())
    }

    fn activate(&mut self, profile: Option<&str>) -> Result<(), String> {
        // Start from the file, so edits saved by the window are kept.
        let mut config = Config::load()?;
        config.active = profile.map(Into::into);
        config.save()
    }
}

/// The menu bar follows the wallpaper, not the system theme, so ask the item itself.
fn dark_menu_bar(icon: &TrayIcon) -> bool {
    let button = icon
        .ns_status_item()
        .zip(MainThreadMarker::new())
        .and_then(|(item, main_thread)| item.button(main_thread));
    button.is_none_or(|b| b.effectiveAppearance().name().to_string().contains("Dark"))
}

fn image(look: Look) -> Result<Icon, String> {
    let size = ICON_SIZE as u32;
    Icon::from_rgba(look.render(ICON_SIZE), size, size).map_err(|e| e.to_string())
}

impl ApplicationHandler<MenuEvent> for Tray {
    fn resumed(&mut self, _: &ActiveEventLoop) {}

    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}

    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
        // The status item can only be created once the event loop runs.
        if cause == StartCause::Init {
            let look = Look::new(0.0, false, true);
            let built = self
                .build_menu()
                .map_err(|e| e.to_string())
                .and_then(|menu| {
                    TrayIconBuilder::new()
                        .with_menu(Box::new(menu))
                        .with_icon(image(look)?)
                        .build()
                        .map_err(|e| e.to_string())
                });
            match built {
                Ok(icon) => self.icon = Some(icon),
                Err(e) => {
                    eprintln!("cannot create the menu bar icon: {e}");
                    event_loop.exit();
                }
            }
        }
        if Instant::now() >= self.next {
            self.tick();
            self.next = Instant::now() + PERIOD;
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(self.next));
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: MenuEvent) {
        let id = event.id.as_ref();
        let result = match id {
            "auto" => self.activate(None),
            "window" => self.open_window(),
            "login" => install::set_start_at_login(!install::starts_at_login()),
            "quit" => {
                event_loop.exit();
                Ok(())
            }
            _ => self.activate(id.strip_prefix(PROFILE)),
        };
        self.error = result.err();
        self.tick();
        // The clicked item toggled its own check mark; draw the real state.
        self.refresh_menu();
        self.next = Instant::now();
    }
}

fn lock_path() -> Result<PathBuf, String> {
    Ok(Config::path()?.with_file_name("tray.lock"))
}

fn try_lock(file: &File) -> bool {
    unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 }
}

/// Holds a lock for as long as the returned file is open.
fn single_instance() -> Result<File, String> {
    let path = lock_path()?;
    let file = fs::create_dir_all(path.parent().expect("lock path has a parent"))
        .and_then(|()| File::create(&path))
        .map_err(|e| format!("無法建立 {}：{e}", path.display()))?;
    // The window probes this lock for an instant, so one failure proves nothing.
    for _ in 0..5 {
        if try_lock(&file) {
            return Ok(file);
        }
        thread::sleep(Duration::from_millis(50));
    }
    Err("選單列程式已在執行".into())
}

pub fn is_running() -> bool {
    lock_path()
        .ok()
        .and_then(|path| File::open(path).ok())
        .is_some_and(|file| !try_lock(&file))
}

pub fn run() -> Result<(), String> {
    let _lock = single_instance()?;
    let (config, error) = match Config::load() {
        Ok(config) => (config, None),
        Err(e) => (Config::default(), Some(e)),
    };
    let error = error.or(install::migrate_login_item().err());
    let event_loop = EventLoop::<MenuEvent>::with_user_event()
        .with_activation_policy(ActivationPolicy::Accessory)
        .build()
        .map_err(|e| e.to_string())?;
    let proxy = event_loop.create_proxy();
    MenuEvent::set_event_handler(Some(Arc::new(move |event| {
        let _ = proxy.send_event(event);
    })));
    let mut tray = Tray {
        smc: Smc::open()?,
        config,
        client: None,
        sent: None,
        window: None,
        icon: None,
        look: None,
        items: None,
        error,
        next: Instant::now(),
    };
    event_loop.run_app(&mut tray).map_err(|e| e.to_string())
}
