//! Settings window: live readings and the profile editor.
//!
//! It only edits the configuration file; the menu bar app applies it.

use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Color32, ComboBox, DragValue, Layout, ProgressBar, RichText, ViewportCommand,
};
use egui_plot::{Line, Plot, PlotPoint, PlotUi, Points, VLine};

use crate::config::{AUTO, Config, MAX_POINTS, MAX_TEMP, MIN_TEMP, Mode, Point, Profile};
use crate::icon::Look;
use crate::ipc::{Client, Request, Status};
use crate::smc::{Fan, SENSORS, Smc, Source, Temps};
use crate::tray;

const PERIOD: Duration = Duration::from_secs(1);
/// How close, in screen points, a click must be to grab a curve point.
const GRAB_RADIUS: f32 = 16.0;
const ACCENT: Color32 = Color32::from_rgb(0, 122, 255);

struct App {
    smc: Smc,
    client: Option<Client>,
    fans: Vec<Fan>,
    temps: Temps,
    status: Result<Status, String>,
    tray_running: bool,
    saved: Config,
    draft: Config,
    /// Index into the draft's profiles; `None` is the automatic entry.
    selected: Option<usize>,
    dragging: Option<usize>,
    error: Option<String>,
    next: Instant,
}

impl App {
    fn poll(&mut self) {
        self.temps = self.smc.temps();
        self.fans = self.smc.fans().unwrap_or_default();
        self.status = match self.client.take().map_or_else(Client::connect, Ok) {
            Ok(mut client) => match client.request(&Request::Status) {
                Ok(reply) => {
                    self.client = Some(client);
                    reply
                }
                Err(e) => Err(e),
            },
            Err(e) => Err(e),
        };
        self.tray_running = tray::is_running();
        // The menu bar app changes the active profile in the same file.
        match Config::load() {
            Ok(config) if config != self.saved => {
                if self.draft == self.saved {
                    self.draft = config.clone();
                    self.selected = self.selected.filter(|i| *i < config.profiles.len());
                } else {
                    self.draft.active = config.active.clone();
                }
                self.saved = config;
            }
            Ok(_) => {}
            Err(e) => self.error = Some(e),
        }
    }

    fn save(&mut self) {
        self.error = self.draft.save().err();
        if self.error.is_none() {
            self.saved = self.draft.clone();
        }
    }

    fn readings(&self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            for source in [Source::CpuAverage, Source::GpuAverage, Source::Hottest] {
                let value = self.temps.get(&source);
                let text = value.map_or("—".into(), |t| format!("{t:.0}°C"));
                ui.label(source.label());
                ui.label(RichText::new(text).size(20.0).strong());
                ui.add_space(16.0);
            }
        });
        for (fan, side) in self.fans.iter().zip(["左風扇", "右風扇"]) {
            ui.horizontal(|ui| {
                ui.label(side);
                let text = format!("{:.0} / {:.0} RPM", fan.actual, fan.max);
                ui.add(ProgressBar::new(fan.load()).corner_radius(3.0).text(text));
            });
        }
        let (color, text) = match &self.status {
            Ok(s) if s.overheated => (Color32::RED, "過熱保護中：強制全速".into()),
            Ok(Status {
                message: Some(message),
                ..
            }) => (Color32::ORANGE, message.clone()),
            Ok(s) if s.engaged => (ACCENT, "本程式正在控制風扇".into()),
            Ok(_) => (ui.visuals().text_color(), "風扇由系統自動控制".into()),
            Err(e) => (Color32::ORANGE, e.clone()),
        };
        ui.colored_label(color, text);
        if !self.tray_running {
            ui.colored_label(Color32::ORANGE, "選單列程式未執行，設定檔不會生效");
        }
    }

    fn sensors(&self, ui: &mut egui::Ui) {
        ui.collapsing("所有感測器", |ui| {
            egui::Grid::new("sensors")
                .striped(true)
                .num_columns(4)
                .show(ui, |ui| {
                    for (i, (sensor, temp)) in SENSORS.iter().zip(&self.temps.0).enumerate() {
                        ui.label(sensor.name);
                        ui.label(temp.map_or("—".into(), |t| format!("{t:.1}°C")));
                        if i % 2 == 1 {
                            ui.end_row();
                        }
                    }
                });
        });
    }

    fn profile_list(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        ui.strong("設定檔");
        let row = |ui: &mut egui::Ui, selected, active, name: &str| {
            let text = if active {
                format!("{name}（使用中）")
            } else {
                name.to_owned()
            };
            ui.selectable_label(selected, text).clicked()
        };
        if row(
            ui,
            self.selected.is_none(),
            self.draft.active.is_none(),
            AUTO,
        ) {
            self.selected = None;
        }
        for (i, profile) in self.draft.profiles.iter().enumerate() {
            let active = self.draft.active.as_ref() == Some(&profile.name);
            if row(ui, self.selected == Some(i), active, &profile.name) {
                self.selected = Some(i);
            }
        }
        ui.separator();
        if ui.button("新增").clicked() {
            let name = (1..)
                .map(|n| format!("設定檔 {n}"))
                .find(|name| self.draft.profiles.iter().all(|p| p.name != *name))
                .expect("some number is unused");
            self.draft.profiles.push(Profile {
                name,
                mode: default_curve(),
            });
            self.selected = Some(self.draft.profiles.len() - 1);
        }
    }

    fn editor(&mut self, ui: &mut egui::Ui) {
        let Some(index) = self.selected else {
            ui.heading(AUTO);
            ui.label("由 macOS 決定轉速，低溫時風扇會停轉。");
            return;
        };
        let profile = &mut self.draft.profiles[index];
        ui.horizontal(|ui| {
            let label = ui.label("名稱");
            let before = profile.name.clone();
            if ui
                .text_edit_singleline(&mut profile.name)
                .labelled_by(label.id)
                .changed()
                && self.draft.active.as_ref() == Some(&before)
            {
                self.draft.active = Some(profile.name.clone());
            }
        });
        ui.horizontal(|ui| {
            let fixed = matches!(profile.mode, Mode::Fixed { .. });
            if ui.radio(fixed, "固定轉速").clicked() && !fixed {
                profile.mode = Mode::Fixed { percent: 50 };
            }
            if ui.radio(!fixed, "依溫度調速").clicked() && fixed {
                profile.mode = default_curve();
            }
        });
        match &mut profile.mode {
            Mode::Fixed { percent } => {
                ui.add(egui::Slider::new(percent, 0..=100).suffix("%"));
                let share = f32::from(*percent);
                let rpm: Vec<String> = self
                    .fans
                    .iter()
                    .map(|f| format!("{:.0}", f.rpm(share)))
                    .collect();
                ui.label(format!("約 {} RPM", rpm.join(" / ")));
            }
            Mode::Curve { source, points } => {
                ui.horizontal(|ui| {
                    ui.label("溫度來源");
                    ComboBox::from_id_salt("source")
                        .selected_text(source.label())
                        .show_ui(ui, |ui| {
                            for option in Source::all() {
                                let label = option.label().to_owned();
                                ui.selectable_value(source, option, label);
                            }
                        });
                });
                let live = self.temps.get(source);
                curve_plot(ui, points, live, &mut self.dragging);
                point_table(ui, points);
            }
        }
    }

    fn actions(&mut self, ui: &mut egui::Ui) {
        if let Some(error) = &self.error {
            ui.colored_label(Color32::RED, error);
        }
        ui.horizontal(|ui| {
            let changed = self.draft != self.saved;
            let name = self.selected.map(|i| self.draft.profiles[i].name.clone());
            if ui.button("套用並使用").clicked() {
                self.draft.active = name;
                self.save();
            }
            if ui
                .add_enabled(changed, egui::Button::new("只儲存"))
                .clicked()
            {
                self.save();
            }
            if ui
                .add_enabled(changed, egui::Button::new("放棄變更"))
                .clicked()
            {
                self.draft = self.saved.clone();
                self.selected = self.selected.filter(|i| *i < self.draft.profiles.len());
                self.error = None;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(index) = self.selected
                    && ui.button("刪除設定檔").clicked()
                {
                    let removed = self.draft.profiles.remove(index);
                    if self.draft.active == Some(removed.name) {
                        self.draft.active = None;
                    }
                    self.selected = None;
                }
                if changed {
                    ui.label("有未儲存的變更");
                }
            });
        });
    }
}

fn default_curve() -> Mode {
    Mode::Curve {
        source: Source::CpuAverage,
        points: vec![
            Point {
                temp: 60,
                percent: 0,
            },
            Point {
                temp: 90,
                percent: 100,
            },
        ],
    }
}

/// Limits that keep point `i` between its neighbours.
fn limits(points: &[Point], i: usize) -> ((u8, u8), (u8, u8)) {
    let before = i.checked_sub(1).map(|i| points[i]);
    let after = points.get(i + 1);
    (
        (
            before.map_or(MIN_TEMP, |p| p.temp + 1),
            after.map_or(MAX_TEMP, |p| p.temp - 1),
        ),
        (
            before.map_or(0, |p| p.percent),
            after.map_or(100, |p| p.percent),
        ),
    )
}

/// Insert a point in the widest temperature gap. Returns false if there is no room.
fn add_point(points: &mut Vec<Point>) -> bool {
    let widest = (1..points.len()).max_by_key(|&i| points[i].temp - points[i - 1].temp);
    let Some(i) = widest.filter(|&i| points[i].temp - points[i - 1].temp > 1) else {
        return false;
    };
    let (a, b) = (points[i - 1], points[i]);
    points.insert(
        i,
        Point {
            temp: a.temp.midpoint(b.temp),
            percent: a.percent.midpoint(b.percent),
        },
    );
    true
}

fn drag_point(ui: &PlotUi<'_>, points: &mut [Point], dragging: &mut Option<usize>) {
    let response = ui.response();
    if response.drag_started()
        && let Some(origin) = ui.ctx().input(|i| i.pointer.press_origin())
    {
        let distance = |p: &Point| {
            let at = PlotPoint::new(f64::from(p.temp), f64::from(p.percent));
            ui.screen_from_plot(at).distance(origin)
        };
        *dragging = (0..points.len())
            .min_by(|&a, &b| distance(&points[a]).total_cmp(&distance(&points[b])))
            .filter(|&i| distance(&points[i]) <= GRAB_RADIUS);
    }
    if !response.dragged() {
        *dragging = None;
    }
    if let Some(i) = dragging.filter(|i| *i < points.len())
        && let Some(pointer) = ui.pointer_coordinate()
    {
        let ((t0, t1), (p0, p1)) = limits(points, i);
        points[i] = Point {
            temp: (pointer.x.round() as u8).clamp(t0, t1),
            percent: (pointer.y.round() as u8).clamp(p0, p1),
        };
    }
}

fn curve_plot(
    ui: &mut egui::Ui,
    points: &mut [Point],
    live: Option<f32>,
    dragging: &mut Option<usize>,
) {
    Plot::new("curve")
        .height(230.0)
        .allow_drag(false)
        .allow_zoom(false)
        .allow_scroll(false)
        .allow_boxed_zoom(false)
        .allow_double_click_reset(false)
        .y_axis_min_width(44.0)
        .x_axis_formatter(|mark, _| format!("{:.0}°C", mark.value))
        .y_axis_formatter(|mark, _| format!("{:.0}%", mark.value))
        .show(ui, |ui| {
            ui.set_plot_bounds_x(f64::from(MIN_TEMP)..=100.0);
            ui.set_plot_bounds_y(-4.0..=104.0);
            drag_point(ui, points, dragging);
            let coordinates: Vec<[f64; 2]> = points
                .iter()
                .map(|p| [f64::from(p.temp), f64::from(p.percent)])
                .collect();
            let mut line = coordinates.clone();
            if let Some(last) = line.last().copied() {
                line.push([100.0, last[1]]);
            }
            ui.line(Line::new("曲線", line).color(ACCENT).width(2.0));
            ui.points(Points::new("控制點", coordinates).color(ACCENT).radius(6.0));
            if let Some(temp) = live {
                ui.vline(VLine::new("目前溫度", f64::from(temp)).color(Color32::ORANGE));
            }
        });
    ui.small("拖曳圓點調整。橘線是目前溫度；低於第一個點時交還系統控制。兩個點就是線性調速。");
}

fn point_table(ui: &mut egui::Ui, points: &mut Vec<Point>) {
    let mut remove = None;
    egui::Grid::new("points").num_columns(4).show(ui, |ui| {
        for i in 0..points.len() {
            let ((t0, t1), (p0, p1)) = limits(points, i);
            let removable = points.len() > 2;
            let point = &mut points[i];
            ui.label(format!("控制點 {}", i + 1));
            ui.add(DragValue::new(&mut point.temp).range(t0..=t1).suffix("°C"));
            ui.add(
                DragValue::new(&mut point.percent)
                    .range(p0..=p1)
                    .suffix("%"),
            );
            if ui
                .add_enabled(removable, egui::Button::new("移除"))
                .clicked()
            {
                remove = Some(i);
            }
            ui.end_row();
        }
    });
    if let Some(i) = remove {
        points.remove(i);
    }
    let room = points.len() < MAX_POINTS;
    if ui
        .add_enabled(room, egui::Button::new("加入控制點"))
        .clicked()
    {
        add_point(points);
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if Instant::now() >= self.next {
            self.poll();
            self.next = Instant::now() + PERIOD;
        }
        ctx.request_repaint_after(self.next.saturating_duration_since(Instant::now()));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        egui::Panel::left("profiles")
            .default_size(150.0)
            .show(ui, |ui| self.profile_list(ui));
        egui::Panel::bottom("actions").show(ui, |ui| {
            ui.add_space(6.0);
            self.actions(ui);
            ui.add_space(6.0);
        });
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                self.readings(ui);
                self.sensors(ui);
                ui.separator();
                self.editor(ui);
            });
        });
    }
}

/// The menu bar app sends SIGUSR1 when the user asks for a window that is already open.
fn focus_on_signal(ctx: egui::Context, signals: libc::sigset_t) {
    std::thread::spawn(move || {
        let mut signal = 0;
        while unsafe { libc::sigwait(&signals, &mut signal) } == 0 {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
            ctx.request_repaint();
        }
    });
}

pub fn run() -> Result<(), String> {
    let signals = unsafe {
        let mut set = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGUSR1);
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        set
    };
    let smc = Smc::open()?;
    let (config, error) = match Config::load() {
        Ok(config) => (config, None),
        Err(e) => (Config::default(), Some(e)),
    };
    let selected = config
        .active
        .as_ref()
        .and_then(|name| config.profiles.iter().position(|p| p.name == *name));
    let app = App {
        smc,
        client: None,
        fans: Vec::new(),
        temps: Temps::default(),
        status: Err("連線中…".into()),
        tray_running: true,
        saved: config.clone(),
        draft: config,
        selected,
        dragging: None,
        error,
        next: Instant::now(),
    };
    let size = 256;
    let icon = egui::IconData {
        rgba: Look::new(Some(80.0), 0.6, true).render(size),
        width: size as u32,
        height: size as u32,
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([720.0, 720.0])
            .with_min_inner_size([560.0, 420.0])
            .with_icon(icon),
        ..Default::default()
    };
    eframe::run_native(
        "Mac Fan Control",
        options,
        Box::new(move |context| {
            focus_on_signal(context.egui_ctx.clone(), signals);
            Ok(Box::new(app))
        }),
    )
    .map_err(|e| format!("無法開啟視窗：{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edited_curves_stay_valid() {
        let Mode::Curve { source, mut points } = default_curve() else {
            unreachable!()
        };
        while points.len() < MAX_POINTS && add_point(&mut points) {}
        assert_eq!(points.len(), MAX_POINTS);
        for i in 0..points.len() {
            let ((t0, t1), (p0, p1)) = limits(&points, i);
            assert!(t0 <= t1 && p0 <= p1);
            points[i] = Point {
                temp: t1,
                percent: p1,
            };
        }
        Mode::Curve { source, points }.validate().unwrap();
    }

    #[test]
    fn adjacent_points_leave_no_room() {
        let mut points = [60, 61].map(|temp| Point { temp, percent: 0 }).to_vec();
        assert!(!add_point(&mut points));
    }
}
