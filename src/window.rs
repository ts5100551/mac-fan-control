//! Settings window: live readings and the profile editor.
//!
//! It only edits the configuration file; the menu bar app applies it.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Button, Color32, ComboBox, DragValue, Frame, Layout, Margin, RichText,
    Role, Sense, Stroke, ViewportCommand, WidgetInfo, pos2, vec2,
};
use egui_plot::{
    Line, LineStyle, MarkerShape, Plot, PlotPoint, PlotUi, Points, Span, Text, uniform_grid_spacer,
};

use crate::config::{AUTO, Config, MAX_POINTS, MAX_TEMP, MIN_TEMP, Mode, Point, Profile};
use crate::control::{Target, evaluate};
use crate::ipc::{Client, Request, Status};
use crate::smc::{Fan, SENSORS, Smc, Source, Temps};
use crate::theme::{ACCENT, DANGER, DIM, LINE, ON_ACCENT, PANEL, RAISED, SUNKEN, TEXT, apply};
use crate::tray;

const PERIOD: Duration = Duration::from_secs(1);
/// How close, in screen points, a click must be to grab a curve point.
const GRAB_RADIUS: f32 = 16.0;
/// Five minutes of readings.
const HISTORY: usize = 300;
/// Readings glide to their new value, at a frame rate low enough to stay cheap.
const EASE: Duration = Duration::from_millis(300);
const EASE_FRAME: Duration = Duration::from_millis(40);
const WARM: f32 = 75.0;
const HOT: f32 = 95.0;
/// Leaves room for the live label above 100%.
const PLOT_TOP: f64 = 114.0;
const RAIL_WIDTH: f32 = 150.0;
const MARGIN: i8 = 20;

/// CPU, GPU and hottest temperature, then the left and right fan.
type Readings = [Option<f32>; 5];

#[derive(Default)]
struct History(VecDeque<Readings>);

impl History {
    fn push(&mut self, readings: Readings) {
        if self.0.len() == HISTORY {
            self.0.pop_front();
        }
        self.0.push_back(readings);
    }

    /// Unbroken stretches of one reading, as (samples ago, value).
    fn runs(&self, reading: usize) -> Vec<Vec<(usize, f32)>> {
        let mut runs = vec![Vec::new()];
        for (i, readings) in self.0.iter().enumerate() {
            match readings[reading] {
                Some(value) => {
                    let run = runs.last_mut().expect("starts with one run");
                    run.push((self.0.len() - 1 - i, value));
                }
                None => runs.push(Vec::new()),
            }
        }
        runs.retain(|run| !run.is_empty());
        runs
    }
}

struct App {
    smc: Smc,
    client: Option<Client>,
    fans: Vec<Fan>,
    temps: Temps,
    /// Temperatures and fans one poll earlier, where the gliding starts.
    before: (Temps, Vec<Fan>),
    polled: Instant,
    history: History,
    status: Result<Status, String>,
    tray_running: bool,
    saved: Config,
    draft: Config,
    /// Index into the draft's profiles; `None` is the automatic entry.
    selected: Option<usize>,
    dragging: Option<usize>,
    show_sensors: bool,
    error: Option<String>,
    next: Instant,
}

impl App {
    fn poll(&mut self) {
        self.before = (
            std::mem::replace(&mut self.temps, self.smc.temps()),
            std::mem::replace(&mut self.fans, self.smc.fans().unwrap_or_default()),
        );
        self.polled = Instant::now();
        let readings = self.latest();
        self.history.push(readings);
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

    fn latest(&self) -> Readings {
        readings(&self.temps, &self.fans)
    }

    fn glide(&self, before: Option<f32>, now: Option<f32>) -> Option<f32> {
        let share = (self.polled.elapsed().as_secs_f32() / EASE.as_secs_f32()).min(1.0);
        now.map(|now| before.map_or(now, |before| before + (now - before) * share))
    }

    fn readings(&self, ui: &mut egui::Ui) {
        let latest = self.latest();
        let before = readings(&self.before.0, &self.before.1);
        let names = ["CPU 平均", "GPU 平均", "最熱值", "左風扇", "右風扇"];
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.columns(names.len(), |columns| {
            for (i, ui) in columns.iter_mut().enumerate() {
                let color = match latest[i] {
                    Some(t) if i == 2 && t >= HOT => DANGER,
                    Some(t) if i == 2 && t >= WARM => ACCENT,
                    _ => TEXT,
                };
                let (unit, digits, range) = match i.checked_sub(3) {
                    None => ("°C", 1, (20.0, 100.0)),
                    Some(n) => ("RPM", 0, (0.0, self.fans.get(n).map_or(1.0, |f| f.max))),
                };
                let cell = Frame::new().inner_margin(Margin::symmetric(14, 12));
                let area = cell.show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(names[i]).small().color(DIM));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(RichText::new(unit).small().color(DIM));
                        });
                    });
                    let text = self
                        .glide(before[i], latest[i])
                        .map_or("—".into(), |value| format!("{value:.digits$}"));
                    ui.label(RichText::new(text).monospace().size(27.0).color(color));
                    trend(ui, &self.history.runs(i), range, color);
                });
                if i > 0 {
                    let rect = area.response.rect;
                    ui.painter()
                        .vline(rect.left(), rect.y_range(), Stroke::new(1.0, LINE));
                }
            }
        });
    }

    fn status_line(&mut self, ui: &mut egui::Ui) {
        let (color, text) = match &self.status {
            Ok(s) if s.overheated => (DANGER, "過熱保護中：強制全速".into()),
            Ok(Status {
                message: Some(message),
                ..
            }) => (ACCENT, message.clone()),
            Ok(s) if s.engaged => (ACCENT, "本程式正在控制風扇".into()),
            Ok(_) => (DIM, "風扇由系統自動控制".into()),
            Err(e) => (DANGER, e.clone()),
        };
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if self.show_sensors {
                    "收合感測器"
                } else {
                    "所有感測器"
                };
                let button = toggle(self.show_sensors, RichText::new(label).small());
                if ui.add(button).clicked() {
                    self.show_sensors = !self.show_sensors;
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let (dot, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                    ui.painter().circle_filled(dot.center(), 4.0, color);
                    ui.add(egui::Label::new(text).truncate());
                });
            });
        });
        if !self.tray_running {
            ui.colored_label(DANGER, "選單列程式未執行，設定檔不會生效");
        }
    }

    fn sensors(&self, ui: &mut egui::Ui) {
        egui::Grid::new("sensors")
            .striped(true)
            .num_columns(6)
            .spacing(vec2(16.0, 6.0))
            .show(ui, |ui| {
                for (i, (sensor, temp)) in SENSORS.iter().zip(&self.temps.0).enumerate() {
                    ui.label(RichText::new(sensor.name).small().color(DIM));
                    ui.monospace(temp.map_or("—".into(), |t| format!("{t:.1}°C")));
                    if i % 3 == 2 {
                        ui.end_row();
                    }
                }
            });
    }

    fn profile_list(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.add_space(16.0);
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            ui.label(RichText::new("設定檔").small().color(DIM));
        });
        ui.add_space(6.0);
        let row = |ui: &mut egui::Ui, selected, active, name: &str| {
            let mut button = Button::selectable(selected, name)
                .truncate()
                .stroke(Stroke::NONE)
                .corner_radius(0.0)
                .min_size(vec2(RAIL_WIDTH, 32.0));
            if active {
                button = button.right_text(RichText::new("使用中").small().color(ACCENT));
            } else {
                button = button.right_text("");
            }
            let response = ui.add(button);
            if selected {
                let mut bar = response.rect;
                bar.set_width(3.0);
                ui.painter().rect_filled(bar, 0.0, ACCENT);
            }
            response.clicked()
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
        ui.add_space(12.0);
        let add = Button::new("＋ 新增").min_size(vec2(RAIL_WIDTH - 24.0, 28.0));
        if ui
            .horizontal(|ui| {
                ui.add_space(12.0);
                ui.add(add).clicked()
            })
            .inner
        {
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

    fn editor(&mut self, ui: &mut egui::Ui, room: f32) {
        let Some(index) = self.selected else {
            ui.heading(AUTO);
            ui.label(RichText::new("由 macOS 決定轉速，低溫時風扇會停轉。").color(DIM));
            return;
        };
        let live = match &self.draft.profiles[index].mode {
            Mode::Curve { source, .. } => {
                self.glide(self.before.0.get(source), self.temps.get(source))
            }
            Mode::Fixed { .. } => None,
        };
        let profile = &mut self.draft.profiles[index];
        ui.horizontal(|ui| {
            let label = ui.label(RichText::new("名稱").small().color(DIM));
            let before = profile.name.clone();
            let name = egui::TextEdit::singleline(&mut profile.name)
                .desired_width(150.0)
                .align(Align2::LEFT_CENTER)
                .min_size(vec2(0.0, 28.0));
            if ui.add(name).labelled_by(label.id).changed()
                && self.draft.active.as_ref() == Some(&before)
            {
                self.draft.active = Some(profile.name.clone());
            }
            ui.add_space(8.0);
            let fixed = matches!(profile.mode, Mode::Fixed { .. });
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                if ui.add(toggle(fixed, "固定轉速")).clicked() && !fixed {
                    profile.mode = Mode::Fixed { percent: 50 };
                }
                if ui.add(toggle(!fixed, "依溫度調速")).clicked() && fixed {
                    profile.mode = default_curve();
                }
            });
            if let Mode::Curve { source, .. } = &mut profile.mode {
                ui.add_space(8.0);
                ui.label(RichText::new("來源").small().color(DIM));
                ComboBox::from_id_salt("source")
                    .width(140.0)
                    .selected_text(source.label())
                    .show_ui(ui, |ui| {
                        for option in Source::all() {
                            let label = option.label().to_owned();
                            ui.selectable_value(source, option, label);
                        }
                    });
            }
        });
        ui.add_space(12.0);
        match &mut profile.mode {
            Mode::Fixed { percent } => {
                ui.scope(|ui| {
                    let style = ui.style_mut();
                    let large = egui::FontId::monospace(40.0);
                    style.text_styles.insert(egui::TextStyle::Monospace, large);
                    style.drag_value_text_style = egui::TextStyle::Monospace;
                    style.visuals.widgets.inactive.weak_bg_fill = PANEL;
                    ui.add(DragValue::new(percent).range(0..=100).suffix("%"));
                });
                ui.add_space(8.0);
                ui.scope(|ui| {
                    ui.spacing_mut().slider_width = ui.available_width();
                    ui.visuals_mut().selection.bg_fill = ACCENT;
                    ui.add(egui::Slider::new(percent, 0..=100).show_value(false));
                });
                let share = f32::from(*percent);
                let rpm: Vec<String> = self
                    .fans
                    .iter()
                    .map(|f| format!("{:.0}", f.rpm(share)))
                    .collect();
                ui.label(RichText::new(format!("約 {} RPM", rpm.join(" / "))).color(DIM));
            }
            Mode::Curve { points, .. } => {
                let height = (room - 190.0).clamp(200.0, 520.0);
                ui.scope(|ui| {
                    ui.visuals_mut().override_text_color = Some(DIM);
                    curve_plot(ui, points, live, height, &mut self.dragging);
                });
                point_table(ui, points);
            }
        }
    }

    fn actions(&mut self, ui: &mut egui::Ui) {
        if let Some(error) = &self.error {
            ui.colored_label(DANGER, error);
        }
        ui.horizontal(|ui| {
            let changed = self.draft != self.saved;
            let name = self.selected.map(|i| self.draft.profiles[i].name.clone());
            let apply = Button::new(RichText::new("套用並使用").color(ON_ACCENT)).fill(ACCENT);
            if ui.add(apply).clicked() {
                self.draft.active = name;
                self.save();
            }
            if ui.add_enabled(changed, Button::new("只儲存")).clicked() {
                self.save();
            }
            if ui.add_enabled(changed, Button::new("放棄變更")).clicked() {
                self.draft = self.saved.clone();
                self.selected = self.selected.filter(|i| *i < self.draft.profiles.len());
                self.error = None;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(index) = self.selected
                    && ui
                        .button(RichText::new("刪除設定檔").color(DANGER))
                        .clicked()
                {
                    let removed = self.draft.profiles.remove(index);
                    if self.draft.active == Some(removed.name) {
                        self.draft.active = None;
                    }
                    self.selected = None;
                }
                if changed {
                    ui.label(RichText::new("有未儲存的變更").small().color(ACCENT));
                }
            });
        });
    }
}

fn readings(temps: &Temps, fans: &[Fan]) -> Readings {
    let speed = |n: usize| fans.get(n).map(|f| f.actual);
    [
        temps.get(&Source::CpuAverage),
        temps.get(&Source::GpuAverage),
        temps.get(&Source::Hottest),
        speed(0),
        speed(1),
    ]
}

/// Button that stays outlined in the accent colour while it is on.
fn toggle<'a>(on: bool, label: impl Into<RichText>) -> Button<'a> {
    let border = if on { ACCENT } else { LINE };
    Button::selectable(on, label.into())
        .frame_when_inactive(true)
        .stroke(Stroke::new(1.0, border))
}

/// Line of recent readings, with the newest at the right edge.
fn trend(ui: &mut egui::Ui, runs: &[Vec<(usize, f32)>], (low, high): (f32, f32), color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
    let step = rect.width() / (HISTORY - 1) as f32;
    for run in runs {
        let line = run
            .iter()
            .map(|&(ago, value)| {
                let share = ((value - low) / (high - low)).clamp(0.0, 1.0);
                pos2(
                    rect.right() - ago as f32 * step,
                    rect.bottom() - 1.0 - share * (rect.height() - 2.0),
                )
            })
            .collect();
        ui.painter()
            .line(line, Stroke::new(1.4, color.gamma_multiply(0.85)));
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
    height: f32,
    dragging: &mut Option<usize>,
) {
    Plot::new("curve")
        .height(height)
        .allow_drag(false)
        .allow_zoom(false)
        .allow_scroll(false)
        .allow_boxed_zoom(false)
        .allow_double_click_reset(false)
        .show_crosshair(false)
        .show_x(false)
        .show_y(false)
        .show_background(false)
        .grid_color(LINE)
        .x_grid_spacer(uniform_grid_spacer(|_| [100.0, 10.0, 10.0]))
        .y_grid_spacer(uniform_grid_spacer(|_| [100.0, 25.0, 25.0]))
        .y_axis_min_width(44.0)
        .x_axis_formatter(|mark, _| format!("{:.0}°C", mark.value))
        .y_axis_formatter(|mark, _| format!("{:.0}%", mark.value))
        .show(ui, |ui| {
            ui.set_plot_bounds_x(f64::from(MIN_TEMP) - 1.0..=101.0);
            ui.set_plot_bounds_y(-4.0..=PLOT_TOP);
            drag_point(ui, points, dragging);
            let coordinates: Vec<[f64; 2]> = points
                .iter()
                .map(|p| [f64::from(p.temp), f64::from(p.percent)])
                .collect();
            let start = coordinates[0][0];
            ui.span(Span::new("由系統控制", 0.0..=start).fill(RAISED));
            let mut line = coordinates.clone();
            if let Some(last) = line.last().copied() {
                line.push([101.0, last[1]]);
            }
            ui.line(Line::new("曲線", line).color(TEXT).width(2.0));
            if let Some(temp) = live {
                live_marker(ui, points, temp);
            }
            // A filled square under an outlined one hides the line inside the handle.
            for (color, filled) in [(SUNKEN, true), (TEXT, false)] {
                ui.points(
                    Points::new("控制點", coordinates.clone())
                        .shape(MarkerShape::Square)
                        .color(color)
                        .filled(filled)
                        .radius(6.0),
                );
            }
        });
    ui.label(
        RichText::new("拖曳方塊調整。橘點是目前溫度對應的轉速，低於第一個點時交還系統控制。")
            .small()
            .color(DIM),
    );
}

/// Where the current temperature falls on the curve being edited.
fn live_marker(ui: &mut PlotUi<'_>, points: &[Point], temp: f32) {
    let x = f64::from(temp.min(100.0));
    let dashed = |path: Vec<[f64; 2]>| {
        Line::new("目前溫度", path)
            .color(ACCENT)
            .width(1.2)
            .style(LineStyle::Dashed { length: 5.0 })
    };
    let (y, text) = match evaluate(points, temp) {
        Target::Percent(percent) => {
            let y = f64::from(percent);
            ui.line(dashed(vec![[x, -4.0], [x, y], [0.0, y]]));
            ui.points(Points::new("目前溫度", [x, y]).color(ACCENT).radius(5.5));
            (y, format!("{temp:.1}° → {percent:.0}%"))
        }
        Target::Auto => {
            ui.line(dashed(vec![[x, -4.0], [x, PLOT_TOP]]));
            (50.0, format!("{temp:.1}°"))
        }
    };
    // The curve never falls, so the space above and left of the marker is free.
    let (side, gap) = if temp < 45.0 {
        (Align::Min, 1.0)
    } else {
        (Align::Max, -1.0)
    };
    ui.text(
        Text::new(
            "目前溫度",
            PlotPoint::new(x + gap, y + 2.0),
            RichText::new(text).monospace().color(ACCENT),
        )
        .anchor(Align2([side, Align::Max])),
    );
}

fn point_table(ui: &mut egui::Ui, points: &mut Vec<Point>) {
    const CHIP: f32 = 132.0;
    let mut remove = None;
    let mut add = false;
    let removable = points.len() > 2;
    let room = points.len() < MAX_POINTS;
    let per_row = ((ui.available_width() / CHIP) as usize).max(1);
    let cells: Vec<usize> = (0..=points.len()).collect();
    ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
    for row in cells.chunks(per_row) {
        ui.horizontal(|ui| {
            for &i in row {
                if i == points.len() {
                    let button = Button::new("＋ 加入").min_size(vec2(CHIP - 8.0, 30.0));
                    add = ui.add_enabled(room, button).clicked();
                    continue;
                }
                let ((t0, t1), (p0, p1)) = limits(points, i);
                let point = &mut points[i];
                let chip = Frame::new()
                    .fill(SUNKEN)
                    .stroke(Stroke::new(1.0, LINE))
                    .corner_radius(3.0);
                chip.show(ui, |ui| {
                    ui.set_min_width(CHIP - 10.0);
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.spacing_mut().button_padding = vec2(4.0, 5.0);
                    ui.spacing_mut().interact_size.x = 48.0;
                    ui.style_mut().drag_value_text_style = egui::TextStyle::Monospace;
                    ui.visuals_mut().widgets.inactive.bg_stroke = Stroke::NONE;
                    ui.add(DragValue::new(&mut point.temp).range(t0..=t1).suffix("°C"));
                    ui.add(
                        DragValue::new(&mut point.percent)
                            .range(p0..=p1)
                            .suffix("%"),
                    );
                    let cross = ui
                        .add_enabled(removable, Button::new(RichText::new("×").color(DIM)))
                        .on_hover_text("移除");
                    cross.widget_info(|| {
                        WidgetInfo::labeled(
                            Role::Button,
                            removable,
                            format!("移除控制點 {}", i + 1),
                        )
                    });
                    if cross.clicked() {
                        remove = Some(i);
                    }
                });
            }
        });
    }
    if let Some(i) = remove {
        points.remove(i);
    }
    if add {
        add_point(points);
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let focused = ctx.input(|i| i.focused);
        if Instant::now() >= self.next {
            self.poll();
            if !focused {
                // One repaint a second is enough in the background, so skip the glide.
                self.before = (self.temps.clone(), self.fans.clone());
            }
            self.next = Instant::now() + PERIOD;
        }
        let wait = self.next.saturating_duration_since(Instant::now());
        let gliding = focused && self.polled.elapsed() < EASE;
        ctx.request_repaint_after(if gliding { EASE_FRAME } else { wait });
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let plain = Frame::new().fill(PANEL);
        let bar = plain.inner_margin(Margin::symmetric(MARGIN, 10));
        egui::Panel::left("profiles")
            .resizable(false)
            .exact_size(RAIL_WIDTH)
            .frame(Frame::new().fill(SUNKEN))
            .show(ui, |ui| self.profile_list(ui));
        egui::Panel::top("readings")
            .frame(plain)
            .show(ui, |ui| self.readings(ui));
        egui::Panel::top("status")
            .frame(bar.inner_margin(Margin::symmetric(MARGIN, 5)))
            .show(ui, |ui| self.status_line(ui));
        egui::Panel::bottom("actions")
            .frame(bar)
            .show(ui, |ui| self.actions(ui));
        egui::CentralPanel::default().frame(plain).show(ui, |ui| {
            let room = ui.available_height();
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| {
                    Frame::new()
                        .inner_margin(Margin::symmetric(MARGIN, 14))
                        .show(ui, |ui| {
                            if self.show_sensors {
                                self.sensors(ui);
                                ui.add_space(12.0);
                            }
                            self.editor(ui, room);
                        });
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
        before: Default::default(),
        polled: Instant::now(),
        history: History::default(),
        status: Err("連線中…".into()),
        tray_running: true,
        saved: config.clone(),
        draft: config,
        selected,
        dragging: None,
        show_sensors: false,
        error,
        next: Instant::now(),
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([860.0, 720.0])
            .with_min_inner_size([800.0, 560.0])
            // Empty, so that the icon of the app bundle stays in place.
            .with_icon(egui::IconData::default()),
        ..Default::default()
    };
    eframe::run_native(
        "Mac Fan Control",
        options,
        Box::new(move |context| {
            apply(&context.egui_ctx);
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
    fn history_is_bounded_and_keeps_gaps() {
        let mut history = History::default();
        history.push([Some(1.0); 5]);
        history.push([None; 5]);
        history.push([Some(3.0); 5]);
        assert_eq!(history.runs(0), [vec![(2, 1.0)], vec![(0, 3.0)]]);
        for _ in 0..HISTORY {
            history.push([Some(4.0); 5]);
        }
        let runs = history.runs(4);
        assert_eq!((runs.len(), runs[0].len()), (1, HISTORY));
        assert_eq!(runs[0][0], (HISTORY - 1, 4.0));
    }

    #[test]
    fn adjacent_points_leave_no_room() {
        let mut points = [60, 61].map(|temp| Point { temp, percent: 0 }).to_vec();
        assert!(!add_point(&mut points));
    }
}
