//! The window.
//!
//! Everything is laid out for a fixed base size and zoomed to fit the window.
//! Wide windows get two columns, tall ones a single column.

use azoth_pad::config::{parse_command, Config};
use azoth_pad::decode::KEYS;
use azoth_pad::engine::{Command, Handle, Note, Phase, Status};
use azoth_pad::stick::{Side, StickConfig};
use azoth_pad::update::{self, Progress, Update};
use eframe::egui::{
    self, epaint::Mesh, pos2, vec2, Align, Align2, Color32, CornerRadius, FontData, FontDefinitions,
    FontFamily, FontId, Layout, Pos2, Rect, RichText, Sense, Shape, Slider, Stroke, StrokeKind, Ui,
};
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

const BACK: Color32 = Color32::from_rgb(11, 12, 15);
const PANEL: Color32 = Color32::from_rgb(20, 22, 27);
const RAISED: Color32 = Color32::from_rgb(33, 36, 43);
const LINE: Color32 = Color32::from_rgb(48, 52, 62);
const TEXT: Color32 = Color32::from_rgb(238, 240, 234);
const DIM: Color32 = Color32::from_rgb(154, 160, 170);
const ACCENT: Color32 = Color32::from_rgb(198, 255, 61);
const WARN: Color32 = Color32::from_rgb(255, 125, 105);
/// W, A, S, D: the same colour on the key and in the graph.
const HUES: [Color32; 4] =
    [ACCENT, Color32::from_rgb(70, 208, 255), Color32::from_rgb(255, 171, 64), Color32::from_rgb(255, 94, 156)];

/// Seconds of history in the graph, and of trail behind the stick.
const GRAPH: f64 = 5.0;
const TRAIL: f64 = 0.45;

const WIDE: egui::Vec2 = vec2(960.0, 700.0);
const TALL: egui::Vec2 = vec2(460.0, 760.0);

pub struct App {
    engine: Handle,
    digital: bool,
    init_text: String,
    poll_text: String,
    unsaved: bool,
    on_top: bool,
    drawn: bool,
    update: Option<Update>,
    /// Time, key depths, stick position.
    history: VecDeque<(f64, [f32; 4], (f32, f32))>,
}

fn fonts() -> FontDefinitions {
    let mut f = FontDefinitions::default();
    let mut add = |name: &str, bytes: &'static [u8], family: FontFamily| {
        f.font_data.insert(name.into(), Arc::new(FontData::from_static(bytes)));
        // Fall back to the built-in fonts for symbols this one lacks.
        let mut list = vec![name.to_string()];
        list.extend(f.families[&FontFamily::Proportional].iter().filter(|n| *n != "medium").cloned());
        f.families.insert(family, list);
    };
    add("medium", include_bytes!("../assets/ChakraPetch-Medium.ttf"), FontFamily::Proportional);
    add("bold", include_bytes!("../assets/ChakraPetch-SemiBold.ttf"), FontFamily::Name("bold".into()));
    f
}

fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, engine: Handle) -> Self {
        #[cfg(windows)]
        crate::log::line("window created");
        cc.egui_ctx.set_fonts(fonts());
        cc.egui_ctx.set_theme(egui::Theme::Dark);
        cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
        cc.egui_ctx.all_styles_mut(|s| {
            let v = &mut s.visuals;
            v.panel_fill = BACK;
            v.override_text_color = Some(TEXT);
            v.selection.bg_fill = Color32::from_rgb(112, 148, 28);
            v.selection.stroke = Stroke::new(1.0, ACCENT);
            v.slider_trailing_fill = true;
            v.extreme_bg_color = BACK;
            for (w, fill) in [
                (&mut v.widgets.inactive, RAISED),
                (&mut v.widgets.hovered, LINE),
                (&mut v.widgets.active, LINE),
                (&mut v.widgets.open, RAISED),
            ] {
                w.corner_radius = CornerRadius::same(4);
                (w.bg_fill, w.weak_bg_fill) = (fill, fill);
                w.fg_stroke = Stroke::new(1.5, TEXT);
            }
            v.widgets.hovered.bg_stroke = Stroke::new(1.0, DIM);
            s.spacing.item_spacing = vec2(8.0, 7.0);
            s.spacing.button_padding = vec2(12.0, 5.0);
            s.spacing.scroll = egui::style::ScrollStyle::solid();
            for font in s.text_styles.values_mut() {
                font.size = font.size.max(14.0);
            }
        });
        let cfg = engine.config();
        Self {
            digital: !cfg.ready(),
            init_text: cfg.init.join("\n"),
            poll_text: cfg.poll.join("\n"),
            engine,
            unsaved: false,
            on_top: false,
            drawn: false,
            update: None,
            history: VecDeque::new(),
        }
    }

    /// Zoom so the layout fills the window. Returns whether it is the wide one.
    fn fit(&self, ctx: &egui::Context) -> bool {
        let window = ctx.content_rect().size() * ctx.zoom_factor();
        let wide = window.x > window.y * 1.15;
        let base = if wide { WIDE } else { TALL };
        let zoom = (window.x / base.x).min(window.y / base.y).clamp(0.6, 4.0);
        // Small steps, so fonts are not redrawn for every pixel of a resize.
        let zoom = (zoom * 40.0).floor() / 40.0;
        if (zoom - ctx.zoom_factor()).abs() > 0.001 {
            ctx.set_zoom_factor(zoom);
        }
        wide
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        if !self.drawn {
            self.drawn = true;
            #[cfg(windows)]
            crate::log::line("first frame drawn");
        }
        let status = self.engine.status();
        let cfg = self.engine.config();
        let busy = status.phase != Phase::Idle;
        let wide = self.fit(ui.ctx());
        self.finish_update(ui.ctx());

        let now = ui.input(|i| i.time);
        self.history.push_back((now, status.depth, status.stick));
        while self.history.front().is_some_and(|h| now - h.0 > GRAPH) {
            self.history.pop_front();
        }
        // Keep drawing until the graph has scrolled empty.
        let moving = busy || self.history.iter().any(|h| h.1 != [0.0; 4]);
        ui.ctx().request_repaint_after(Duration::from_millis(if moving { 16 } else { 250 }));

        // Keep the instructions visible during key setup.
        let on_top = busy && status.phase != Phase::Running;
        if on_top != self.on_top {
            self.on_top = on_top;
            let level = if on_top { egui::WindowLevel::AlwaysOnTop } else { egui::WindowLevel::Normal };
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::WindowLevel(level));
        }

        egui::CentralPanel::default().show(ui, |ui| {
            self.header(ui, &status);
            if on_top {
                return self.recording_page(ui, &status);
            }
            if wide {
                let height = ui.available_height();
                let left = ui.available_width() * 0.58;
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(vec2(left, height), Layout::top_down(Align::Min), |ui| {
                        self.play_card(ui, &status, &cfg, height);
                    });
                    ui.vertical(|ui| {
                        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| self.side(ui, &status, &cfg));
                    });
                });
            } else {
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    self.play_card(ui, &status, &cfg, 440.0);
                    self.side(ui, &status, &cfg);
                });
            }
        });
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.engine.send(Command::Stop);
        if self.unsaved {
            self.engine.save();
        }
    }
}

fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0, Color32::from_rgb(34, 37, 45)))
        .corner_radius(6)
        .inner_margin(13)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

fn hint(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(13.0).color(DIM));
}

fn title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(bold(16.0)));
}

fn light(ui: &mut Ui, label: &str, good: bool, yes: &str, no: &str) {
    ui.label(RichText::new(format!("{label} {}", if good { yes } else { no })).size(13.0).color(DIM));
    let (rect, _) = ui.allocate_exact_size(vec2(10.0, 16.0), Sense::hover());
    if good {
        glow(ui.painter(), rect.center(), 8.0, ACCENT, 0.5);
        ui.painter().circle_filled(rect.center(), 3.5, ACCENT);
    } else {
        ui.painter().circle_stroke(rect.center(), 3.5, Stroke::new(1.5, WARN));
    }
}

/// Two choices side by side, the chosen one lit.
fn switch<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: [(T, &str); 2]) -> bool {
    let mut changed = false;
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 32.0), Sense::hover());
    ui.painter().rect_filled(rect, 4, BACK);
    for (i, (option, text)) in options.into_iter().enumerate() {
        let half = Rect::from_min_size(rect.min + vec2(width / 2.0 * i as f32, 0.0), vec2(width / 2.0, 32.0));
        let r = ui.interact(half, ui.scope_id().with(text), Sense::click());
        let enabled = ui.is_enabled();
        r.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, enabled, *value == option, text));
        if r.clicked() && *value != option {
            *value = option;
            changed = true;
        }
        let on = *value == option;
        if on {
            ui.painter().rect_filled(half.shrink(3.0), 3, RAISED);
            let bar = Rect::from_min_max(pos2(half.left() + 3.0, half.bottom() - 5.0), half.max - vec2(3.0, 3.0));
            ui.painter().rect_filled(bar, 1, ACCENT);
        }
        if r.has_focus() {
            ui.painter().rect_stroke(half.shrink(2.0), 3, Stroke::new(1.5, TEXT), StrokeKind::Inside);
        }
        let color = if on || r.hovered() { TEXT } else { DIM };
        ui.painter().text(half.center() - vec2(0.0, 1.0), Align2::CENTER_CENTER, text, FontId::proportional(14.0), color);
    }
    changed
}

impl App {
    fn header(&mut self, ui: &mut Ui, s: &Status) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("AZOTH PAD").font(bold(24.0)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                light(ui, "Driver", s.driver, "ready", "missing");
                ui.add_space(6.0);
                light(ui, "Keyboard", s.keyboard, "ready", "not found");
            });
        });
        if !s.driver {
            card(ui, |ui| {
                ui.label("The virtual controller needs the free ViGEmBus driver.");
                #[cfg(windows)]
                if ui.button("Install driver").clicked() {
                    if let Err(e) = crate::windows::install_driver() {
                        self.engine.note(Some(Note::Error(format!("Couldn't start winget: {e}"))));
                    }
                }
                hint(ui, "Opens a console that runs winget. Windows will ask for your permission.");
            });
        }
        if let Some(note) = &s.note {
            let (text, color) = match note {
                Note::Info(t) => (t, ACCENT),
                Note::Error(t) => (t, WARN),
            };
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    let width = ui.available_width() - 96.0;
                    ui.scope(|ui| {
                        ui.set_max_width(width);
                        ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Dismiss").clicked() {
                            self.engine.note(None);
                        }
                    });
                });
            });
        }
    }

    /// Keys, stick, graph and the start button.
    fn play_card(&mut self, ui: &mut Ui, s: &Status, cfg: &Config, height: f32) {
        let running = s.phase == Phase::Running;
        card(ui, |ui| {
            let live = running && !s.paused;
            let extra = if s.silent { 44.0 } else { 0.0 };
            // Whatever the controls below don't need goes to the picture.
            let picture = (height - 26.0 - 146.0 - extra).max(200.0);
            self.picture(ui, s, live, picture);
            ui.add_space(4.0);
            ui.add_enabled_ui(!running, |ui| {
                switch(ui, &mut self.digital, [(false, "Analog"), (true, "On/off keys")]);
            });
            let blocked = !running && !self.digital && !cfg.ready();
            if s.silent {
                ui.label(RichText::new("Your keyboard isn't sending key depth, so keys act as on/off. Close Gear Link, check the USB cable, then press Stop and Start.").size(13.0).color(WARN));
            }
            hint(ui, match (running, self.digital, blocked) {
                (true, ..) if s.paused => "Paused. Ctrl+F9 resumes.",
                (true, ..) => "Ctrl+F9 pauses, even inside a game.",
                (_, true, _) => "Each key is fully on or off. Good for testing the controller.",
                (.., true) => "Set up the keys before using analog.",
                _ => "The stick follows how far you press each key.",
            });
            let (fill, ink, text) = match (running, blocked) {
                (true, _) => (RAISED, TEXT, "STOP"),
                (_, true) => (RAISED, DIM, "START"),
                _ => (ACCENT, BACK, "START"),
            };
            ui.add_enabled_ui(!blocked, |ui| {
                let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
                r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, !blocked, text));
                if r.hovered() && !blocked {
                    ui.painter().rect_filled(rect.expand(3.0), 8, fill.gamma_multiply(0.25));
                }
                ui.painter().rect_filled(rect, 5, if r.is_pointer_button_down_on() { fill.gamma_multiply(0.8) } else { fill });
                if r.has_focus() {
                    ui.painter().rect_stroke(rect.shrink(3.0), 3, Stroke::new(1.5, ink), StrokeKind::Inside);
                }
                ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, bold(19.0), ink);
                if r.clicked() {
                    self.engine.send(if running { Command::Stop } else { Command::Start { digital: self.digital } });
                }
            });
        });
    }

    fn picture(&self, ui: &mut Ui, s: &Status, live: bool, height: f32) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        let graph_h = (height * 0.27).clamp(70.0, 140.0);
        let top = Rect::from_min_max(rect.min, pos2(rect.right(), rect.bottom() - graph_h - 10.0));
        let graph = Rect::from_min_max(pos2(rect.left(), rect.bottom() - graph_h), rect.max);

        // Three keys wide, two high, next to a round stick of the same height.
        let unit = (top.height() / 2.35).min(top.width() / 6.0);
        let keys = Rect::from_center_size(pos2(top.left() + top.width() * 0.29, top.center().y), vec2(unit * 3.0, unit * 2.1));
        for (i, r) in key_rects(keys.min, unit).into_iter().enumerate() {
            draw_key(ui, r, i, s.depth[i], true);
        }
        let radius = (top.height() / 2.0 - 14.0).min(top.width() * 0.2);
        let centre = pos2(top.left() + top.width() * 0.78, top.center().y - 6.0);
        self.draw_stick(ui, centre, radius, s, live);
        self.draw_graph(ui, graph);
    }

    fn draw_stick(&self, ui: &Ui, c: Pos2, radius: f32, s: &Status, live: bool) {
        let p = ui.painter();
        p.circle_filled(c, radius, BACK);
        for i in 1..=3 {
            let strong = i == 3;
            p.circle_stroke(c, radius * i as f32 / 3.0, Stroke::new(if strong { 1.5 } else { 1.0 }, if strong { LINE } else { RAISED }));
        }
        for i in 0..8 {
            let a = i as f32 * std::f32::consts::FRAC_PI_4;
            let dir = vec2(a.cos(), a.sin());
            p.line_segment([c + dir * radius * 0.9, c + dir * radius], Stroke::new(1.5, DIM));
        }
        let at = |(x, y): (f32, f32)| c + vec2(x, -y) * (radius - 9.0);
        if live {
            let now = self.history.back().map_or(0.0, |h| h.0);
            let trail: Vec<_> = self.history.iter().filter(|h| now - h.0 < TRAIL).collect();
            for w in trail.windows(2) {
                let age = 1.0 - ((now - w[0].0) / TRAIL) as f32;
                p.line_segment([at(w[0].2), at(w[1].2)], Stroke::new(1.0 + 5.0 * age, ACCENT.gamma_multiply(0.5 * age)));
            }
        }
        let dot = at(s.stick);
        if s.stick != (0.0, 0.0) {
            p.line_segment([c, dot], Stroke::new(1.0, ACCENT.gamma_multiply(0.4)));
        }
        if live {
            glow(p, dot, 26.0, ACCENT, 0.55);
        }
        p.circle_filled(dot, 8.0, if live { ACCENT } else { DIM });
        let text = format!("X {:+.2}    Y {:+.2}", s.stick.0, s.stick.1);
        p.text(c + vec2(0.0, radius + 13.0), Align2::CENTER_CENTER, text, FontId::proportional(13.0), DIM);
    }

    fn draw_graph(&self, ui: &Ui, rect: Rect) {
        let p = ui.painter().with_clip_rect(rect);
        p.rect_filled(rect, 4, BACK);
        for i in 1..4 {
            let y = rect.top() + 24.0 + (rect.height() - 29.0) * (i - 1) as f32 / 2.0;
            p.line_segment([pos2(rect.left(), y), pos2(rect.right(), y)], Stroke::new(1.0, RAISED.gamma_multiply(0.7)));
        }
        let now = self.history.back().map_or(0.0, |h| h.0);
        let inner = Rect::from_min_max(rect.min + vec2(0.0, 24.0), rect.max - vec2(0.0, 5.0));
        for k in 0..4 {
            if self.history.iter().all(|h| h.1[k] == 0.0) {
                continue;
            }
            let points: Vec<Pos2> = self.history.iter().map(|h| {
                pos2(inner.right() - ((now - h.0) / GRAPH) as f32 * inner.width(), inner.bottom() - h.1[k] * inner.height())
            }).collect();
            let mut mesh = Mesh::default();
            for (i, q) in points.iter().enumerate() {
                let h = (inner.bottom() - q.y) / inner.height();
                mesh.colored_vertex(*q, HUES[k].gamma_multiply(0.22 * h));
                mesh.colored_vertex(pos2(q.x, rect.bottom()), Color32::TRANSPARENT);
                if i > 0 {
                    let v = i as u32 * 2;
                    mesh.add_triangle(v - 2, v - 1, v);
                    mesh.add_triangle(v - 1, v, v + 1);
                }
            }
            p.add(Shape::mesh(mesh));
            p.add(Shape::line(points, Stroke::new(1.8, HUES[k])));
        }
        p.text(rect.min + vec2(8.0, 5.0), Align2::LEFT_TOP, "Key depth, last 5 seconds", FontId::proportional(12.0), DIM);
    }

    fn side(&mut self, ui: &mut Ui, s: &Status, cfg: &Config) {
        let running = s.phase == Phase::Running;
        self.settings(ui, s, cfg);
        card(ui, |ui| {
            ui.horizontal(|ui| {
                title(ui, "Key setup");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let text = if cfg.ready() { "Set up again" } else { "Set up keys" };
                    if ui.add_enabled(!running, egui::Button::new(text)).clicked() {
                        self.digital = false;
                        self.engine.send(Command::Learn);
                    }
                });
            });
            hint(ui, if cfg.ready() {
                "Done. Repeat this if the stick stops matching the keys."
            } else {
                "Learns how your keyboard reports key depth. Use the USB cable and close Gear Link first."
            });
        });
        card(ui, |ui| self.updates(ui));
        card(ui, |ui| self.advanced(ui, running));
    }

    /// Restart into a new version once it has been installed.
    fn finish_update(&mut self, ctx: &egui::Context) {
        if let Some(Progress::Ready(program)) = self.update.as_ref().map(Update::progress) {
            match std::process::Command::new(&program).spawn() {
                Ok(_) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                Err(_) => self.engine.note(Some(Note::Info(
                    "The update is installed. Close the app and open it again.".into(),
                ))),
            }
            self.update = None;
        }
    }

    fn updates(&mut self, ui: &mut Ui) {
        let progress = self.update.as_ref().map(Update::progress);
        let busy = matches!(progress, Some(Progress::Checking | Progress::Downloading(..)));
        ui.horizontal(|ui| {
            title(ui, "Updates");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add_enabled(!busy, egui::Button::new("Check for updates")).clicked() {
                    let ctx = ui.ctx().clone();
                    self.update = Some(Update::start(move || ctx.request_repaint()));
                }
            });
        });
        match progress {
            None | Some(Progress::Ready(_)) => hint(ui, &format!("You have version {}.", update::VERSION)),
            Some(Progress::Checking) => hint(ui, "Checking..."),
            Some(Progress::UpToDate) => hint(ui, &format!("You have the latest version, {}.", update::VERSION)),
            Some(Progress::Downloading(version, done)) => {
                hint(ui, &format!("Downloading version {version}. The app will restart by itself."));
                ui.add(egui::ProgressBar::new(done).desired_height(6.0).fill(ACCENT));
            }
            Some(Progress::Failed(why)) => {
                ui.label(RichText::new(why).size(13.0).color(WARN));
            }
        }
    }

    fn settings(&mut self, ui: &mut Ui, s: &Status, cfg: &Config) {
        card(ui, |ui| {
            let mut new = cfg.clone();
            let mut done = false;
            ui.horizontal(|ui| {
                title(ui, "Stick response");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Reset").clicked() {
                        new.stick = StickConfig::default();
                        done = true;
                    }
                });
            });
            draw_curve(ui, &cfg.stick, s.depth);
            let c = &mut new.stick;
            let mut row = |name: &str, tip: &str, value: &mut f32, range, percent: bool| {
                ui.horizontal(|ui| {
                    let (r, response) = ui.allocate_exact_size(vec2(112.0, 22.0), Sense::hover());
                    ui.painter().text(r.left_center(), Align2::LEFT_CENTER, name, FontId::proportional(14.0), DIM);
                    response.on_hover_text(tip);
                    ui.spacing_mut().slider_width = (ui.available_width() - 68.0).max(60.0);
                    let slider = Slider::new(value, range);
                    let slider = if percent {
                        slider
                            .custom_formatter(|v, _| format!("{:.0}%", v * 100.0))
                            .custom_parser(|t| t.trim_end_matches('%').trim().parse::<f64>().ok().map(|v| v / 100.0))
                    } else {
                        slider.fixed_decimals(1)
                    };
                    let r = ui.add(slider).on_hover_text(tip);
                    done |= r.drag_stopped() || (r.changed() && !r.dragged());
                });
            };
            row("Ignore first", "Key travel ignored at the top of the press", &mut c.deadzone, 0.0..=0.5, true);
            row("Full tilt at", "Key travel that already counts as fully pressed", &mut c.saturation, 0.55..=1.0, true);
            row("Curve", "Higher makes light presses move the stick less", &mut c.curve, 0.5..=3.0, false);
            row("Minimum tilt", "Raise this if a game ignores small movements", &mut c.anti_deadzone, 0.0..=0.5, true);
            ui.add_space(2.0);
            done |= switch(ui, &mut new.stick.side, [(Side::Left, "Left stick"), (Side::Right, "Right stick")]);
            done |= ui.checkbox(&mut new.block_keys, "Hide WASD from other programs while running").changed();
            if new != *cfg {
                let (stick, block) = (new.stick, new.block_keys);
                self.engine.edit(|c| (c.stick, c.block_keys) = (stick, block));
                self.unsaved = true;
            }
            if done && self.unsaved {
                self.engine.save();
                self.unsaved = false;
            }
        });
    }

    fn advanced(&mut self, ui: &mut Ui, running: bool) {
        egui::CollapsingHeader::new("Advanced").show(ui, |ui| {
            ui.add_enabled_ui(!running, |ui| {
                hint(ui, "Extra commands for the keyboard. Not normally needed. One per line, hex, report ID first.");
                ui.label("Send once when connecting");
                ui.add(egui::TextEdit::multiline(&mut self.init_text).code_editor().desired_rows(2).desired_width(f32::INFINITY));
                ui.label("Send repeatedly");
                ui.add(egui::TextEdit::multiline(&mut self.poll_text).code_editor().desired_rows(1).desired_width(f32::INFINITY));
                let lines = |t: &str| -> Vec<String> {
                    t.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect()
                };
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Save commands").clicked() {
                        let (init, poll) = (lines(&self.init_text), lines(&self.poll_text));
                        match init.iter().chain(&poll).find_map(|c| parse_command(c).err()) {
                            Some(e) => self.engine.note(Some(Note::Error(format!("{e:#}")))),
                            None => {
                                self.engine.edit(|c| (c.init, c.poll) = (init, poll));
                                self.engine.note(Some(Note::Info("Commands saved.".into())));
                                self.engine.save();
                            }
                        }
                    }
                    if ui.button("Record raw data").on_hover_text("Saves 20 seconds of what the keyboard sends").clicked() {
                        self.engine.send(Command::Capture);
                    }
                    #[cfg(windows)]
                    if ui.button("Open data folder").clicked() {
                        if let Err(e) = crate::windows::open_folder(self.engine.folder()) {
                            self.engine.note(Some(Note::Error(format!("{e}"))));
                        }
                    }
                });
            });
        });
    }

    fn recording_page(&mut self, ui: &mut Ui, s: &Status) {
        card(ui, |ui| {
            ui.set_min_height(ui.available_height());
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() * 0.08);
                let (key, title, text, left) = match s.phase {
                    Phase::LearnIntro { left } => (None, "Get ready".into(),
                        "You will press W, A, S and D, one at a time.", Some((left, 6.0))),
                    Phase::LearnReady { key, left } => (Some(key), format!("Next: {}", KEYS[key]),
                        "Don't press anything yet.", Some((left, 2.0))),
                    Phase::LearnPress { key, left } => (Some(key), format!("Press {} slowly", KEYS[key]),
                        "All the way down, hold, then let go slowly. Follow the key below.", Some((left, 6.0))),
                    Phase::Capturing { left } => (None, "Recording".into(),
                        "Hold W, press and release D a few times, then swap: hold D and press W.", Some((left, 20.0))),
                    _ => (None, "Working it out".into(), "This takes a few seconds.", None),
                };
                let pressing = matches!(s.phase, Phase::LearnPress { .. });
                ui.label(RichText::new(title).font(bold(34.0)).color(if pressing { ACCENT } else { TEXT }));
                ui.label(text);
                ui.add_space(16.0);
                if let Some((left, total)) = left {
                    let (r, _) = ui.allocate_exact_size(vec2(300.0, 6.0), Sense::hover());
                    ui.painter().rect_filled(r, 3, BACK);
                    let fill = Rect::from_min_size(r.min, vec2(r.width() * (left / total).clamp(0.0, 1.0), r.height()));
                    ui.painter().rect_filled(fill, 3, if pressing { ACCENT } else { DIM });
                } else {
                    ui.spinner();
                }
                if let (Some(key), Some((left, total))) = (key, left) {
                    ui.add_space(14.0);
                    let unit = 82.0;
                    let (r, _) = ui.allocate_exact_size(vec2(unit * 3.0, unit * 2.1), Sense::hover());
                    // Show the press to copy: down, hold, up.
                    let t = 1.0 - left / total;
                    let demo = ((t - 0.1) / 0.3).min((0.85 - t) / 0.3).clamp(0.0, 1.0);
                    for (i, rect) in key_rects(r.min, unit).into_iter().enumerate() {
                        draw_key(ui, rect, i, if i == key && pressing { demo } else { 0.0 }, i == key);
                    }
                }
                ui.add_space(8.0);
                if pressing || matches!(s.phase, Phase::Capturing { .. }) {
                    hint(ui, &format!("{} reports from the keyboard", s.reports));
                }
                ui.add_space(8.0);
                if ui.button("Cancel").clicked() {
                    self.engine.send(Command::Stop);
                }
            });
        });
    }
}

/// W, A, S, D in keyboard positions, `unit` apart.
fn key_rects(at: Pos2, unit: f32) -> [Rect; 4] {
    [(1.0, 0.0), (0.0, 1.05), (1.0, 1.05), (2.0, 1.05)]
        .map(|(x, y)| Rect::from_min_size(at + vec2(x, y) * unit + vec2(unit, unit) * 0.04, vec2(unit, unit) * 0.92))
}

/// A soft round light.
fn glow(p: &egui::Painter, c: Pos2, radius: f32, color: Color32, strength: f32) {
    let mut mesh = Mesh::default();
    mesh.colored_vertex(c, color.gamma_multiply(strength));
    let n = 32;
    for i in 0..=n {
        let a = i as f32 / n as f32 * std::f32::consts::TAU;
        mesh.colored_vertex(c + vec2(a.cos(), a.sin()) * radius, Color32::TRANSPARENT);
        if i > 0 {
            mesh.add_triangle(0, i, i + 1);
        }
    }
    p.add(Shape::mesh(mesh));
}

/// A keycap that sinks into its socket as it is pressed.
fn draw_key(ui: &Ui, socket: Rect, key: usize, depth: f32, bright: bool) {
    let p = ui.painter();
    let (size, hue) = (socket.width(), HUES[key]);
    let round = |f: f32| CornerRadius::same((size * f) as u8);
    if depth > 0.0 {
        glow(p, socket.center(), size * 0.95, hue, 0.45 * depth);
    }
    p.rect_filled(socket, round(0.12), BACK);
    p.rect_stroke(socket, round(0.12), Stroke::new(1.5, lerp(LINE, hue, depth)), StrokeKind::Inside);

    // The cap: a darker skirt that shortens, and the face on top of it.
    let travel = size * 0.13;
    let face = Rect::from_min_size(
        socket.min + vec2(size * 0.1, size * 0.05 + travel * depth),
        vec2(size * 0.8, size * 0.72),
    );
    let skirt = Rect::from_min_max(face.min - vec2(size * 0.03, 0.0), pos2(face.right() + size * 0.03, socket.bottom() - size * 0.06));
    p.rect_filled(skirt, round(0.12), lerp(Color32::from_rgb(24, 26, 32), hue, depth * 0.45));
    p.rect_filled(face, round(0.11), lerp(Color32::from_rgb(46, 50, 60), hue, depth * 0.85));
    let ink = if depth > 0.45 { BACK } else if bright { TEXT } else { DIM };
    p.text(face.center() - vec2(0.0, size * 0.08), Align2::CENTER_CENTER, KEYS[key], bold(size * 0.34), ink);
    let small = if depth > 0.45 { BACK } else { DIM };
    let text = format!("{:.0}%", depth * 100.0);
    p.text(face.center() + vec2(0.0, size * 0.2), Align2::CENTER_CENTER, text, FontId::proportional((size * 0.17).max(11.0)), small);
}

fn lerp(a: Color32, b: Color32, t: f32) -> Color32 {
    let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t.clamp(0.0, 1.0)) as u8;
    Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

/// Key travel across, stick tilt up, with a dot for every key being pressed.
fn draw_curve(ui: &mut Ui, c: &StickConfig, depth: [f32; 4]) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 118.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 4, BACK);
    let plot = Rect::from_min_max(rect.min + vec2(12.0, 12.0), rect.max - vec2(12.0, 24.0));
    let tilt = |d: f32| c.position([d, 0.0, 0.0, 0.0]).1;
    let at = |d: f32| pos2(plot.left() + d * plot.width(), plot.bottom() - tilt(d) * plot.height());
    for i in 0..=4 {
        let x = plot.left() + plot.width() * i as f32 / 4.0;
        p.line_segment([pos2(x, plot.top()), pos2(x, plot.bottom())], Stroke::new(1.0, RAISED));
    }
    p.add(Shape::line((0..=120).map(|i| at(i as f32 / 120.0)).collect(), Stroke::new(2.0, TEXT)));
    for (k, d) in depth.into_iter().enumerate().filter(|(_, d)| *d > 0.0) {
        glow(p, at(d), 14.0, HUES[k], 0.6);
        p.circle_filled(at(d), 5.0, HUES[k]);
    }
    let y = rect.bottom() - 11.0;
    p.text(pos2(plot.left(), y), Align2::LEFT_CENTER, "Light press", FontId::proportional(12.0), DIM);
    p.text(pos2(plot.right(), y), Align2::RIGHT_CENTER, "Full press", FontId::proportional(12.0), DIM);
}
