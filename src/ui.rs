//! The window.
//!
//! Everything is laid out for a fixed base size and zoomed to fit the window.
//! Wide windows get two columns, tall ones a single column.

use azoth_pad::binding::{mouse, Action, Binding, ACTIONS};
use azoth_pad::colors::{Colors, Rgb, PRESETS};
use azoth_pad::config::{parse_command, Config, Connect};
use azoth_pad::engine::{Command, Connection, Handle, Note, Phase, Status};
use azoth_pad::report::millimetres;
use azoth_pad::stick::{Output, Response, Responses};
use azoth_pad::update::{self, Progress, Update};
use eframe::egui::{
    self, epaint::Mesh, pos2, vec2, Align, Align2, Color32, CornerRadius, FontData, FontDefinitions,
    FontFamily, FontId, Layout, Pos2, Rect, RichText, Sense, Shape, Slider, Stroke, StrokeKind, Ui,
};
use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

/// The colours in use, worked out from the user's settings.
#[derive(Clone, Copy)]
struct Theme {
    back: Color32,
    panel: Color32,
    raised: Color32,
    line: Color32,
    text: Color32,
    dim: Color32,
    accent: Color32,
    lights: Color32,
    warn: Color32,
    /// One per action, the same on the key and in the graph.
    hues: [Color32; ACTIONS],
}

thread_local! {
    static THEME: Cell<Theme> = Cell::new(Theme::new(&Colors::default()));
}

fn t() -> Theme {
    THEME.get()
}

fn color(Rgb([r, g, b]): Rgb) -> Color32 {
    Color32::from_rgb(r, g, b)
}

fn is_light(c: Color32) -> bool {
    0.299 * c.r() as f32 + 0.587 * c.g() as f32 + 0.114 * c.b() as f32 > 140.0
}

/// Readable text on top of `c`.
fn ink_on(c: Color32) -> Color32 {
    if is_light(c) { Color32::from_rgb(12, 13, 16) } else { Color32::from_rgb(250, 250, 250) }
}

impl Theme {
    fn new(c: &Colors) -> Self {
        let (panel, text) = (color(c.panels), color(c.text));
        Self {
            back: color(c.background),
            panel,
            raised: lerp(panel, text, 0.09),
            line: lerp(panel, text, 0.17),
            text,
            dim: lerp(panel, text, 0.64),
            accent: color(c.accent),
            lights: color(c.lights),
            warn: if is_light(panel) { Color32::from_rgb(190, 45, 30) } else { Color32::from_rgb(255, 125, 105) },
            hues: Action::ALL.map(|a| color(c.of(a))),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum View {
    Sticks,
    Buttons,
    Travel,
}

/// Seconds of history in the graph, and of trail behind the stick.
const GRAPH: f64 = 5.0;
const TRAIL: f64 = 0.45;

const WIDE: egui::Vec2 = vec2(980.0, 790.0);
const TALL: egui::Vec2 = vec2(460.0, 760.0);

pub struct App {
    engine: Handle,
    digital: bool,
    view: View,
    /// Which part of the controller the response sliders are for.
    part: usize,
    /// The key shown large in the travel view.
    focus: Option<Action>,
    /// Deepest point of each key's current or last press.
    deepest: [f32; ACTIONS],
    before: [f32; ACTIONS],
    /// Ask the engine to show key depth as soon as it is free.
    want_watch: bool,
    colors: Option<Colors>,
    init_text: String,
    poll_text: String,
    unsaved: bool,
    on_top: bool,
    drawn: bool,
    update: Option<Update>,
    /// Time, key depths, and what went to the controller.
    history: VecDeque<(f64, [f32; ACTIONS], Output)>,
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

fn apply_style(ctx: &egui::Context) {
    ctx.all_styles_mut(|s| {
        let v = &mut s.visuals;
        v.panel_fill = t().back;
        v.override_text_color = Some(t().text);
        v.selection.bg_fill = lerp(t().panel, t().accent, 0.5);
        v.selection.stroke = Stroke::new(1.0, t().accent);
        v.slider_trailing_fill = true;
        v.extreme_bg_color = t().back;
        for (w, fill) in [
            (&mut v.widgets.inactive, t().raised),
            (&mut v.widgets.hovered, t().line),
            (&mut v.widgets.active, t().line),
            (&mut v.widgets.open, t().raised),
        ] {
            w.corner_radius = CornerRadius::same(4);
            (w.bg_fill, w.weak_bg_fill) = (fill, fill);
            w.fg_stroke = Stroke::new(1.5, t().text);
        }
        v.widgets.hovered.bg_stroke = Stroke::new(1.0, t().dim);
        s.spacing.item_spacing = vec2(8.0, 7.0);
        s.spacing.button_padding = vec2(12.0, 5.0);
        s.spacing.scroll = egui::style::ScrollStyle::solid();
        for font in s.text_styles.values_mut() {
            font.size = font.size.max(14.0);
        }
    });
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, engine: Handle) -> Self {
        #[cfg(windows)]
        {
            crate::log::line("window created");
            crate::keys::drop_raw_input();
        }
        cc.egui_ctx.set_fonts(fonts());
        cc.egui_ctx.set_theme(egui::Theme::Dark);
        cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let cfg = engine.config();
        Self {
            digital: false,
            view: View::Sticks,
            part: 0,
            focus: None,
            deepest: [0.0; ACTIONS],
            before: [0.0; ACTIONS],
            want_watch: false,
            colors: None,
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
        if self.colors != Some(cfg.colors) {
            self.colors = Some(cfg.colors);
            THEME.set(Theme::new(&cfg.colors));
            apply_style(ui.ctx());
        }
        self.follow_keys(&status);
        self.finish_update(ui.ctx());

        let now = ui.input(|i| i.time);
        self.history.push_back((now, status.depth, status.pad.output));
        while self.history.front().is_some_and(|h| now - h.0 > GRAPH) {
            self.history.pop_front();
        }
        // Keep drawing until the graph has scrolled empty.
        let moving = busy || self.history.iter().any(|h| h.1 != [0.0; ACTIONS] || h.2 != Output::default());
        ui.ctx().request_repaint_after(Duration::from_millis(if moving { 16 } else { 250 }));

        // Keep the instructions visible while recording.
        let on_top = matches!(status.phase, Phase::Capturing { .. });
        if on_top != self.on_top {
            self.on_top = on_top;
            let level = if on_top { egui::WindowLevel::AlwaysOnTop } else { egui::WindowLevel::Normal };
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::WindowLevel(level));
        }

        egui::CentralPanel::default().frame(egui::Frame::new().fill(t().back).inner_margin(8)).show(ui, |ui| {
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
                    self.play_card(ui, &status, &cfg, 550.0);
                    self.side(ui, &status, &cfg);
                });
            }
        });
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.engine.send(Command::Stop);
        // Give a running session a moment to unplug the controller and save.
        for _ in 0..50 {
            if self.engine.status().phase == Phase::Idle {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        if self.unsaved {
            self.engine.save();
        }
    }
}

fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(t().panel)
        .stroke(Stroke::new(1.0, t().line))
        .corner_radius(6)
        .inner_margin(13)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

fn hint(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(13.0).color(t().dim));
}

fn title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(bold(16.0)));
}

fn light(ui: &mut Ui, label: &str, good: bool, yes: &str, no: &str) {
    ui.label(RichText::new(format!("{label} {}", if good { yes } else { no })).size(13.0).color(t().dim));
    let (rect, _) = ui.allocate_exact_size(vec2(10.0, 16.0), Sense::hover());
    if good {
        glow(ui.painter(), rect.center(), 8.0, t().lights, 0.5);
        ui.painter().circle_filled(rect.center(), 3.5, t().lights);
    } else {
        ui.painter().circle_stroke(rect.center(), 3.5, Stroke::new(1.5, t().warn));
    }
}

/// Across the top of the window: whether the keys are a controller right now.
fn state_banner(ui: &mut Ui, s: &Status) {
    let amber = Color32::from_rgb(255, 176, 32);
    let (fill, ink, word, more) = match (s.phase == Phase::Running, s.paused) {
        (true, false) => (t().lights, ink_on(t().lights), "ACTIVE", "Ctrl+F9 pauses"),
        (true, true) => (amber, ink_on(amber), "PAUSED", "Keys type normally. Ctrl+F9 resumes"),
        _ => (t().raised, t().dim, "OFF", "Press Start to use your keys as a controller"),
    };
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::hover());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, format!("{word}. {more}")));
    let p = ui.painter();
    p.rect_filled(rect, 6, fill);
    let c = pos2(rect.left() + 27.0, rect.center().y);
    if word == "PAUSED" {
        for x in [-5.0, 5.0] {
            p.rect_filled(Rect::from_center_size(c + vec2(x, 0.0), vec2(6.0, 20.0)), 1, ink);
        }
    } else if word == "ACTIVE" {
        p.add(Shape::convex_polygon(vec![c + vec2(-7.0, -10.0), c + vec2(10.0, 0.0), c + vec2(-7.0, 10.0)], ink, Stroke::NONE));
    } else {
        p.circle_stroke(c, 8.0, Stroke::new(2.5, ink));
    }
    p.text(pos2(rect.left() + 50.0, c.y), Align2::LEFT_CENTER, word, bold(25.0), ink);
    p.text(pos2(rect.right() - 16.0, c.y), Align2::RIGHT_CENTER, more, FontId::proportional(14.0), ink);
}

/// Choices side by side, the chosen one lit.
fn switch<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let mut changed = false;
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 32.0), Sense::hover());
    ui.painter().rect_filled(rect, 4, t().back);
    let each = width / options.len() as f32;
    for (i, &(option, text)) in options.iter().enumerate() {
        let half = Rect::from_min_size(rect.min + vec2(each * i as f32, 0.0), vec2(each, 32.0));
        let r = ui.interact(half, ui.scope_id().with(text), Sense::click());
        let enabled = ui.is_enabled();
        r.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, enabled, *value == option, text));
        if r.clicked() && *value != option {
            *value = option;
            changed = true;
        }
        let on = *value == option;
        if on {
            ui.painter().rect_filled(half.shrink(3.0), 3, t().raised);
            let bar = Rect::from_min_max(pos2(half.left() + 3.0, half.bottom() - 5.0), half.max - vec2(3.0, 3.0));
            ui.painter().rect_filled(bar, 1, t().accent);
        }
        if r.has_focus() {
            ui.painter().rect_stroke(half.shrink(2.0), 3, Stroke::new(1.5, t().text), StrokeKind::Inside);
        }
        let color = if on || r.hovered() { t().text } else { t().dim };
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
                let way = match s.keyboard {
                    Some(Connection::Cable) => "on cable",
                    _ => "on receiver",
                };
                light(ui, "Keyboard", s.keyboard.is_some(), way, "not found");
            });
        });
        state_banner(ui, s);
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
                Note::Info(text) => (text, t().accent),
                Note::Error(text) => (text, t().warn),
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

    /// Sticks, triggers, graph and the start button.
    fn play_card(&mut self, ui: &mut Ui, s: &Status, cfg: &Config, height: f32) {
        let running = s.phase == Phase::Running;
        card(ui, |ui| {
            let extra = if s.silent { 44.0 } else { 0.0 };
            // Whatever the controls below don't need goes to the picture.
            let picture = (height - 26.0 - 186.0 - extra).max(280.0);
            if switch(ui, &mut self.view, &[(View::Sticks, "Sticks, triggers"), (View::Buttons, "Buttons"), (View::Travel, "Key travel")]) {
                self.want_watch = self.view == View::Travel;
                if s.phase == Phase::Watching {
                    self.engine.send(Command::Stop);
                }
            }
            let clicked = match self.view {
                View::Sticks => self.picture(ui, s, cfg, picture),
                View::Buttons => self.buttons(ui, s, cfg, picture),
                View::Travel => {
                    self.travel(ui, s, cfg, picture);
                    None
                }
            };
            if let Some(action) = clicked {
                self.engine.send(Command::Bind(action));
            }
            ui.add_space(4.0);
            if let Phase::Binding { action, left } = s.phase {
                return self.choose_key(ui, cfg, action, left);
            }
            ui.add_enabled_ui(!running, |ui| {
                switch(ui, &mut self.digital, &[(false, "Analog"), (true, "On/off keys")]);
            });
            if s.silent {
                ui.label(RichText::new("Your keyboard isn't sending key depth, so keys act as on/off. Close Gear Link and check the connection, then press Stop and Start.").size(13.0).color(t().warn));
            }
            hint(ui, match (running, self.digital) {
                (false, _) if s.phase == Phase::Watching => "Press your bound keys to test them. No controller is connected yet.",
                (true, _) => "Ctrl+F9 works inside a game too. Press Stop to change keys.",
                (_, true) => "Each key is fully on or off. Click a spot above to change it.",
                _ => "Sticks and triggers follow how far you press. Click a spot to change it.",
            });
            let (fill, ink, text) = if running { (t().raised, t().text, "STOP") } else { (t().accent, ink_on(t().accent), "START") };
            let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
            r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, text));
            if r.hovered() {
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
    }

    /// Shown in place of the start button while waiting for a key.
    fn choose_key(&mut self, ui: &mut Ui, cfg: &Config, action: Action, left: f32) {
        let hue = t().hues[action as usize];
        ui.label(RichText::new(format!("Press a key for {}", action.name())).font(bold(20.0)).color(hue));
        let how = if action.button().is_some() { "" } else { "all the way down " };
        hint(ui, &format!("Press it {how}within {:.0} s. Esc cancels.", left.ceil()));
        // Any mouse button counts, but only in here, so Cancel can be clicked.
        let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
        ui.painter().rect_filled(rect, 4, if r.hovered() { t().line } else { t().raised });
        ui.painter().rect_stroke(rect, 4, Stroke::new(1.0, hue), StrokeKind::Inside);
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, "Or click here with a mouse button", FontId::proportional(14.0), t().text);
        use egui::PointerButton::{Extra1, Extra2, Middle, Primary, Secondary};
        let pressed = ui.input(|i| {
            [Primary, Secondary, Middle, Extra1, Extra2].iter().position(|b| i.pointer.button_pressed(*b))
        });
        if let Some(button) = pressed.filter(|_| r.hovered()) {
            self.engine.send(Command::Stop);
            self.engine.bind(mouse(action, button));
        }
        ui.horizontal(|ui| {
            if ui.button("Cancel").clicked() {
                self.engine.send(Command::Stop);
            }
            let bound = cfg.bindings.iter().any(|b| b.action == action);
            if bound && ui.button("Remove").clicked() {
                self.engine.send(Command::Stop);
                self.engine.edit(|c| c.bindings.retain(|b| b.action != action));
                self.engine.save();
            }
        });
    }

    /// One spot on the controller. Returns whether it was clicked to change it.
    fn spot(&self, ui: &mut Ui, s: &Status, cfg: &Config, action: Action, centre: Pos2, size: f32) -> bool {
        let choosing = matches!(s.phase, Phase::Binding { action: a, .. } if a == action);
        let binding = cfg.bindings.iter().find(|b| b.action == action);
        let socket = Rect::from_center_size(centre, vec2(size, size));
        let r = ui.interact(socket, ui.scope_id().with(action as usize), Sense::click());
        let can_change = matches!(s.phase, Phase::Idle | Phase::Watching);
        let label = format!("{}: {}", action.name(), binding.map_or("nothing", |b| &b.name));
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, can_change, &label));
        let lit = choosing || (can_change && (r.hovered() || r.has_focus()));
        // A real controller's buttons light up too.
        let real = action.button().is_some_and(|b| s.pad.output.buttons & b != 0);
        let depth = s.depth[action as usize].max(real as u8 as f32);
        draw_key(ui, socket, binding, t().hues[action as usize], depth, lit, action.button().is_none());
        can_change && r.on_hover_text(format!("Click to change {}", action.name())).clicked()
    }

    /// The rest of the controller, laid out like the real thing.
    fn buttons(&self, ui: &mut Ui, s: &Status, cfg: &Config, height: f32) -> Option<Action> {
        const PLACES: [(Action, f32, f32, &str); 15] = [
            (Action::LeftBumper, 0.85, 0.6, "LB"),
            (Action::View, 3.3, 0.6, "View"),
            (Action::Xbox, 4.5, 0.6, "Xbox"),
            (Action::Menu, 5.7, 0.6, "Menu"),
            (Action::RightBumper, 8.15, 0.6, "RB"),
            (Action::PadUp, 1.95, 2.25, "Up"),
            (Action::PadLeft, 0.75, 3.55, "Left"),
            (Action::PadRight, 3.15, 3.55, "Right"),
            (Action::PadDown, 1.95, 4.85, "Down"),
            (Action::Y, 7.05, 2.25, "Y"),
            (Action::X, 5.85, 3.55, "X"),
            (Action::B, 8.25, 3.55, "B"),
            (Action::A, 7.05, 4.85, "A"),
            (Action::LeftStick, 3.9, 5.15, "LS press"),
            (Action::RightStick, 5.1, 5.15, "RS press"),
        ];
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        let unit = (rect.width() / 9.0).min(rect.height() / 5.95);
        let origin = rect.center() - vec2(4.5, 2.97) * unit;
        let small = FontId::proportional((unit * 0.24).max(11.0));
        ui.painter().text(origin + vec2(1.95, 3.55) * unit, Align2::CENTER_CENTER, "D-pad", small.clone(), t().dim);
        let mut clicked = None;
        for (action, x, y, label) in PLACES {
            let at = origin + vec2(x, y) * unit;
            if self.spot(ui, s, cfg, action, at, unit * 0.9) {
                clicked = Some(action);
            }
            let hue = if (Action::A as usize..=Action::Y as usize).contains(&(action as usize)) { t().hues[action as usize] } else { t().dim };
            ui.painter().text(at + vec2(0.0, unit * 0.6), Align2::CENTER_CENTER, label, small.clone(), hue);
        }
        clicked
    }

    /// The controller. Returns the key that was clicked, if it may be changed.
    fn picture(&self, ui: &mut Ui, s: &Status, cfg: &Config, height: f32) -> Option<Action> {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        let graph_h = (height * 0.2).clamp(62.0, 130.0);
        let graph = Rect::from_min_max(pos2(rect.left(), rect.bottom() - graph_h), rect.max);
        let top = Rect::from_min_max(rect.min, pos2(rect.right(), graph.top() - 8.0));
        self.draw_graph(ui, graph);

        let live = s.phase == Phase::Running;
        let mut clicked = None;
        let mut key = |ui: &mut Ui, action: Action, centre: Pos2, size: f32| {
            if self.spot(ui, s, cfg, action, centre, size) {
                clicked = Some(action);
            }
        };

        // Left half and right half: a trigger, and a stick with its four keys.
        let unit = (top.width() / 2.0 / 4.5).min(top.height() / 5.75);
        let halves = [
            (0.25, -1.0, &Action::ALL[0..4], Action::LeftTrigger, "Left stick"),
            (0.75, 1.0, &Action::ALL[4..8], Action::RightTrigger, "Right stick"),
        ];
        for (x, outward, sticks, trigger, name) in halves {
            let right = outward > 0.0;
            let middle = top.left() + top.width() * x;
            let y = top.center().y - unit * 2.8;

            let row = pos2(middle, y + unit * 0.5);
            key(ui, trigger, row + vec2(outward * unit * 1.67, 0.0), unit * 0.95);
            let from = row.x + outward * unit * 1.0;
            let to = row.x - outward * unit * 2.1;
            let bar = Rect::from_x_y_ranges(from.min(to)..=from.max(to), row.y..=row.y + unit * 0.24);
            let p = ui.painter();
            p.rect_filled(bar, 3, t().back);
            let pull = if right { s.pad.output.triggers.1 } else { s.pad.output.triggers.0 };
            let end = from - outward * bar.width() * pull;
            p.rect_filled(Rect::from_x_y_ranges(from.min(end)..=from.max(end), bar.y_range()), 3, t().hues[trigger as usize]);
            let align = if right { Align2::RIGHT_BOTTOM } else { Align2::LEFT_BOTTOM };
            let text = if right { "Right trigger" } else { "Left trigger" };
            p.text(pos2(from, bar.top() - 3.0), align, text, FontId::proportional(13.0), t().dim);

            let centre = pos2(middle, y + unit * 3.4);
            let away = unit * 1.67;
            let places = [vec2(0.0, -away), vec2(-away, 0.0), vec2(0.0, away), vec2(away, 0.0)];
            for (action, at) in sticks.iter().zip(places) {
                key(ui, *action, centre + at, unit * 0.95);
            }
            self.draw_stick(ui, centre, unit * 1.08, s, live, right);
            let corner = centre + vec2(outward * unit * 2.1, unit * 2.1);
            ui.painter().text(corner, align, name, FontId::proportional(13.0), t().dim);
        }
        clicked
    }

    /// Keep track of presses, and have depth shown when the travel view is open.
    fn follow_keys(&mut self, s: &Status) {
        for i in 0..ACTIONS {
            if self.before[i] == 0.0 && s.depth[i] > 0.0 {
                self.deepest[i] = 0.0;
                if Responses::part(Action::ALL[i]).is_some() {
                    self.focus = Some(Action::ALL[i]);
                }
            }
            self.deepest[i] = self.deepest[i].max(s.depth[i]);
        }
        self.before = s.depth;
        match s.phase {
            // Go back to watching after binding a key or stopping.
            Phase::Running | Phase::Binding { .. } | Phase::Capturing { .. } => {
                self.want_watch = self.view == View::Travel;
            }
            Phase::Idle if self.want_watch => {
                self.want_watch = false;
                self.engine.send(Command::Watch);
            }
            _ => {}
        }
    }

    /// How far down every key is: one large gauge with the numbers, a small one
    /// for each key, and the last few seconds.
    fn travel(&mut self, ui: &mut Ui, s: &Status, cfg: &Config, height: f32) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        let graph_h = (height * 0.2).clamp(62.0, 130.0);
        let graph = Rect::from_min_max(pos2(rect.left(), rect.bottom() - graph_h), rect.max);
        self.draw_graph(ui, graph);
        let top = Rect::from_min_max(rect.min + vec2(0.0, 4.0), pos2(rect.right(), graph.top() - 8.0));
        let keys: Vec<&Binding> = Action::ALL.iter().filter(|a| Responses::part(**a).is_some())
            .filter_map(|a| cfg.bindings.iter().find(|b| b.action == *a && b.key != 0)).collect();
        if keys.is_empty() {
            ui.painter().text(top.center(), Align2::CENTER_CENTER, "No keys on sticks or triggers yet", FontId::proportional(15.0), t().dim);
            return;
        }
        let focus = keys.iter().find(|b| Some(b.action) == self.focus).unwrap_or(&keys[0]);
        let split = top.left() + top.width() * 0.56;

        let area = Rect::from_min_max(top.min, pos2(split - 8.0, top.bottom()));
        self.large_gauge(ui, area, s, cfg, focus);

        let area = Rect::from_min_max(pos2(split + 8.0, top.top()), top.max);
        ui.painter().text(area.left_top(), Align2::LEFT_TOP, "All keys", FontId::proportional(13.0), t().dim);
        let each = (area.width() / keys.len() as f32).min(62.0);
        let left = area.center().x - each * keys.len() as f32 / 2.0;
        for (i, b) in keys.iter().enumerate() {
            let k = b.action as usize;
            let x = left + each * (i as f32 + 0.5);
            let cap = (each * 0.86).min(44.0);
            let bar = Rect::from_x_y_ranges(x - each * 0.16..=x + each * 0.16, area.top() + 26.0..=area.bottom() - cap - 26.0);
            let response = cfg.response.each()[Responses::part(b.action).unwrap_or(0)];
            draw_gauge(ui.painter(), bar, s.depth[k], self.deepest[k], t().hues[k]);
            for d in [response.deadzone, response.saturation] {
                let y = bar.top() + bar.height() * gauge_at(d);
                ui.painter().line_segment([pos2(bar.left() - 3.0, y), pos2(bar.right() + 3.0, y)], Stroke::new(1.0, t().dim));
            }
            let text = format!("{:.2}", millimetres(s.depth[k]));
            ui.painter().text(pos2(x, bar.bottom() + 10.0), Align2::CENTER_CENTER, text, FontId::proportional((each * 0.34).clamp(9.0, 13.0)), t().text);
            let socket = Rect::from_center_size(pos2(x, area.bottom() - cap / 2.0), vec2(cap, cap));
            let r = ui.interact(socket.union(bar), ui.scope_id().with(("travel", k)), Sense::click());
            let label = format!("{}: {}", b.name, b.action.name());
            r.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, b.action == focus.action, &label));
            draw_key(ui, socket, Some(b), t().hues[k], s.depth[k], b.action == focus.action || r.hovered() || r.has_focus(), false);
            if r.on_hover_text(label).clicked() {
                self.focus = Some(b.action);
            }
        }
    }

    fn large_gauge(&self, ui: &Ui, area: Rect, s: &Status, cfg: &Config, b: &Binding) {
        let p = ui.painter();
        let k = b.action as usize;
        let (depth, hue) = (s.depth[k], t().hues[k]);
        let response = cfg.response.each()[Responses::part(b.action).unwrap_or(0)];
        let name = format!("{}  ", b.name);
        let big = p.text(area.left_top(), Align2::LEFT_TOP, name, bold(20.0), hue);
        p.text(pos2(big.right(), big.center().y), Align2::LEFT_CENTER, b.action.name(), FontId::proportional(13.0), t().dim);

        let bar = Rect::from_x_y_ranges(
            area.left() + area.width() * 0.5 - 11.0..=area.left() + area.width() * 0.5 + 11.0,
            area.top() + 40.0..=area.bottom() - 34.0,
        );
        draw_gauge(p, bar, depth, self.deepest[k], hue);
        let y_of = |d: f32| bar.top() + bar.height() * gauge_at(d);
        let tag = |y: f32, text: String, fill: Color32, ink: Color32| {
            let at = pos2(bar.right() + 16.0, y);
            let words = p.layout_no_wrap(text, FontId::proportional(13.0), ink);
            let size = words.size() + vec2(18.0, 8.0);
            let (l, r, h) = (at.x, at.x + size.x, size.y / 2.0);
            p.add(Shape::convex_polygon(
                vec![pos2(l, y), pos2(l + 7.0, y - h), pos2(r, y - h), pos2(r, y + h), pos2(l + 7.0, y + h)],
                fill, Stroke::NONE,
            ));
            p.galley(pos2(l + 11.0, y - words.size().y / 2.0), words, ink);
        };
        let dashes = |y: f32, color: Color32| {
            p.extend(Shape::dashed_line(&[pos2(bar.left() - 12.0, y), pos2(bar.right() + 12.0, y)], Stroke::new(1.5, color), 4.0, 3.0));
        };
        let full = if k >= Action::LeftTrigger as usize { "Full pull" } else { "Full tilt" };
        for (d, text) in [(response.deadzone, "Starts moving"), (response.saturation, full)] {
            let y = y_of(d);
            dashes(y, t().dim);
            p.text(pos2(bar.left() - 20.0, y), Align2::RIGHT_CENTER, text, FontId::proportional(13.0), t().text);
            tag(y, format!("{:.2} mm", gauge_at(d) * 3.5), t().raised, t().text);
        }
        if depth > 0.0 {
            dashes(y_of(depth), hue);
            tag(y_of(depth), format!("{:.2} mm", millimetres(depth)), hue, ink_on(hue));
        }
        let text = format!(
            "Output {:.0}%     Deepest {:.2} mm",
            response.single(depth) * 100.0, millimetres(self.deepest[k])
        );
        p.text(pos2(area.center().x, area.bottom() - 10.0), Align2::CENTER_CENTER, text, FontId::proportional(14.0), t().dim);
    }

    fn draw_stick(&self, ui: &Ui, c: Pos2, radius: f32, s: &Status, live: bool, right: bool) {
        let p = ui.painter();
        p.circle_filled(c, radius, t().back);
        p.circle_stroke(c, radius * 0.5, Stroke::new(1.0, t().raised));
        p.circle_stroke(c, radius, Stroke::new(1.5, t().line));
        for i in 0..8 {
            let a = i as f32 * std::f32::consts::FRAC_PI_4;
            let dir = vec2(a.cos(), a.sin());
            p.line_segment([c + dir * radius * 0.88, c + dir * radius], Stroke::new(1.5, t().dim));
        }
        let dot_size = radius * 0.13;
        let stick = |o: &Output| if right { o.right } else { o.left };
        let at = |(x, y): (f32, f32)| {
            let over = x.hypot(y).max(1.0);
            c + vec2(x, -y) / over * (radius - dot_size)
        };
        if live {
            let now = self.history.back().map_or(0.0, |h| h.0);
            let trail: Vec<_> = self.history.iter().filter(|h| now - h.0 < TRAIL).collect();
            for w in trail.windows(2) {
                let age = 1.0 - ((now - w[0].0) / TRAIL) as f32;
                p.line_segment([at(stick(&w[0].2)), at(stick(&w[1].2))], Stroke::new(1.0 + 4.0 * age, t().accent.gamma_multiply(0.5 * age)));
            }
        }
        let now = stick(&s.pad.output);
        let dot = at(now);
        if now != (0.0, 0.0) {
            p.line_segment([c, dot], Stroke::new(1.0, t().accent.gamma_multiply(0.4)));
            glow(p, dot, radius * 0.45, t().accent, 0.55);
        }
        p.circle_filled(dot, dot_size, if live && !s.paused { t().accent } else { t().dim });
    }

    fn draw_graph(&self, ui: &Ui, rect: Rect) {
        let p = ui.painter().with_clip_rect(rect);
        p.rect_filled(rect, 4, t().back);
        let inner = Rect::from_min_max(rect.min + vec2(0.0, 22.0), rect.max - vec2(0.0, 4.0));
        for i in 0..3 {
            let y = inner.top() + inner.height() * i as f32 / 2.0;
            p.line_segment([pos2(rect.left(), y), pos2(rect.right(), y)], Stroke::new(1.0, t().raised.gamma_multiply(0.7)));
        }
        let now = self.history.back().map_or(0.0, |h| h.0);
        for k in 0..=Action::RightTrigger as usize {
            if self.history.iter().all(|h| h.1[k] == 0.0) {
                continue;
            }
            let points: Vec<Pos2> = self.history.iter().map(|h| {
                pos2(inner.right() - ((now - h.0) / GRAPH) as f32 * inner.width(), inner.bottom() - h.1[k] * inner.height())
            }).collect();
            let mut mesh = Mesh::default();
            for (i, q) in points.iter().enumerate() {
                let h = (inner.bottom() - q.y) / inner.height();
                mesh.colored_vertex(*q, t().hues[k].gamma_multiply(0.2 * h));
                mesh.colored_vertex(pos2(q.x, inner.bottom()), Color32::TRANSPARENT);
                if i > 0 {
                    let v = i as u32 * 2;
                    mesh.add_triangle(v - 2, v - 1, v);
                    mesh.add_triangle(v - 1, v, v + 1);
                }
            }
            p.add(Shape::mesh(mesh));
            p.add(Shape::line(points, Stroke::new(1.8, t().hues[k])));
        }
        p.text(rect.min + vec2(8.0, 4.0), Align2::LEFT_TOP, "Key depth, last 5 seconds", FontId::proportional(12.0), t().dim);
    }

    fn side(&mut self, ui: &mut Ui, s: &Status, cfg: &Config) {
        let running = s.phase == Phase::Running;
        self.settings(ui, s, cfg);
        card(ui, |ui| self.connection(ui, s, cfg));
        card(ui, |ui| self.combine(ui, s, cfg));
        card(ui, |ui| self.pick_colors(ui, cfg));
        card(ui, |ui| self.updates(ui));
        card(ui, |ui| self.advanced(ui, running));
    }

    fn connection(&mut self, ui: &mut Ui, s: &Status, cfg: &Config) {
        title(ui, "Connection");
        let mut way = cfg.connect;
        if switch(ui, &mut way, &[(Connect::Auto, "Auto"), (Connect::Cable, "Cable"), (Connect::Receiver, "Receiver")]) {
            self.engine.edit(|c| c.connect = way);
            self.engine.save();
            self.want_watch = self.view == View::Travel;
        }
        hint(ui, match (way, s.keyboard) {
            (Connect::Auto, _) => "Uses the cable when it is plugged in, and the wireless receiver otherwise.",
            (Connect::Cable, _) => "Only uses the USB cable.",
            (Connect::Receiver, Some(_)) => "Set the keyboard's own switch to 2.4 GHz as well.",
            (Connect::Receiver, None) => "Plug in the receiver, and set the keyboard's own switch to 2.4 GHz.",
        });
    }

    fn pick_colors(&mut self, ui: &mut Ui, cfg: &Config) {
        egui::CollapsingHeader::new(RichText::new("Colors").font(bold(16.0))).show(ui, |ui| {
            let mut new = cfg.colors;
            ui.horizontal_wrapped(|ui| {
                for (name, preset) in PRESETS {
                    if ui.selectable_label(new == preset, name).clicked() {
                        new = preset;
                    }
                }
            });
            let swatch = |ui: &mut Ui, label: &str, c: &mut Rgb| {
                ui.color_edit_button_srgb(&mut c.0).on_hover_text(label);
            };
            egui::Grid::new("colors").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                for (name, c) in [("Accent", &mut new.accent), ("Background", &mut new.background), ("Panels", &mut new.panels), ("Text", &mut new.text), ("Status lights", &mut new.lights)] {
                    ui.label(RichText::new(name).color(t().dim));
                    swatch(ui, name, c);
                    ui.end_row();
                }
                let four = ["Up", "Left", "Down", "Right"];
                let groups: [(&str, &mut [Rgb], &[&str]); 5] = [
                    ("Left stick", &mut new.left_stick, &four),
                    ("Right stick", &mut new.right_stick, &four),
                    ("Triggers", &mut new.triggers, &["Left trigger", "Right trigger"]),
                    ("A, B, X, Y", &mut new.face, &["A", "B", "X", "Y"]),
                    ("Other buttons", std::slice::from_mut(&mut new.buttons), &["Other buttons"]),
                ];
                for (name, colors, labels) in groups {
                    ui.label(RichText::new(name).color(t().dim));
                    ui.horizontal(|ui| {
                        for (c, label) in colors.iter_mut().zip(labels) {
                            swatch(ui, label, c);
                        }
                    });
                    ui.end_row();
                }
            });
            if new != cfg.colors {
                self.engine.edit(|c| c.colors = new);
                self.unsaved = true;
            }
            // Dragging in a picker changes the colour many times a second, so
            // those are saved when the button is let go.
            if self.unsaved && !ui.input(|i| i.pointer.any_down()) {
                self.engine.save();
                self.unsaved = false;
            }
        });
    }

    fn combine(&mut self, ui: &mut Ui, s: &Status, cfg: &Config) {
        title(ui, "Real controller");
        let mut on = cfg.combine;
        if ui.checkbox(&mut on, "Combine it with my keys").changed() {
            self.engine.edit(|c| c.combine = on);
            self.engine.save();
        }
        let running = s.phase == Phase::Running;
        if running && s.pad.slot.is_some_and(|slot| slot > 0) {
            let text = format!(
                "Games see Azoth Pad as controller {}, so it may be player {}. Press Stop, turn your real controller off, press Start, then turn it back on.",
                s.pad.slot.unwrap_or(0) + 1, s.pad.slot.unwrap_or(0) + 1
            );
            ui.label(RichText::new(text).size(13.0).color(t().warn));
        } else if !on {
            hint(ui, "Lets a game use both as one player.");
        } else if !running {
            hint(ui, "For player 1: turn your controller off, press Start, then turn it back on.");
        } else if s.pad.real.is_some() {
            ui.label(RichText::new("Both are working as controller 1.").size(13.0).color(t().accent));
        } else {
            hint(ui, "Now turn on your real controller. It has to be an Xbox controller, or act like one.");
        }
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
                ui.add(egui::ProgressBar::new(done).desired_height(6.0).fill(t().accent));
            }
            Some(Progress::Failed(why)) => {
                ui.label(RichText::new(why).size(13.0).color(t().warn));
            }
        }
    }

    fn settings(&mut self, ui: &mut Ui, s: &Status, cfg: &Config) {
        card(ui, |ui| {
            let mut new = cfg.clone();
            let mut done = false;
            ui.horizontal(|ui| {
                title(ui, "Response");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Reset").clicked() {
                        *new.response.each_mut()[self.part] = Response::default();
                        done = true;
                    }
                    if ui.button("Copy to all").on_hover_text("Use these settings for both sticks and both triggers").clicked() {
                        new.response = Responses::all(cfg.response.each()[self.part]);
                        done = true;
                    }
                });
            });
            switch(ui, &mut self.part, &[(0, "L stick"), (1, "R stick"), (2, "L trigger"), (3, "R trigger")]);
            let part = self.part;
            let depth = std::array::from_fn(|i| {
                if Responses::part(Action::ALL[i]) == Some(part) { s.depth[i] } else { 0.0 }
            });
            draw_curve(ui, cfg.response.each()[part], depth);
            let trigger = part >= 2;
            let c = &mut *new.response.each_mut()[part];
            let mut row = |name: &str, tip: &str, value: &mut f32, range, percent: bool| {
                ui.horizontal(|ui| {
                    let (r, response) = ui.allocate_exact_size(vec2(112.0, 22.0), Sense::hover());
                    ui.painter().text(r.left_center(), Align2::LEFT_CENTER, name, FontId::proportional(14.0), t().dim);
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
            row(if trigger { "Full pull at" } else { "Full tilt at" }, "Key travel that already counts as fully pressed", &mut c.saturation, 0.55..=1.0, true);
            row("Curve", "Higher makes light presses do less", &mut c.curve, 0.5..=3.0, false);
            row(if trigger { "Minimum pull" } else { "Minimum tilt" }, "Raise this if a game ignores small movements", &mut c.anti_deadzone, 0.0..=0.5, true);
            done |= ui.checkbox(&mut new.block_keys, "Hide these keys from other programs while running")
                .on_hover_text("Mouse buttons are only hidden while a game hides the pointer, so you can always click in menus.").changed();
            if new != *cfg {
                let (response, block) = (new.response, new.block_keys);
                self.engine.edit(|c| (c.response, c.block_keys) = (response, block));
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
        let Phase::Capturing { left } = s.phase else { return };
        card(ui, |ui| {
            ui.set_min_height(ui.available_height());
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() * 0.25);
                ui.label(RichText::new("Recording").font(bold(34.0)).color(t().accent));
                ui.label("Press the keys that misbehave. Everything you press is recorded, so don't type anything private.");
                ui.add_space(10.0);
                hint(ui, &format!("{:.0} s left, {} reports from the keyboard", left.ceil(), s.reports));
                ui.add_space(10.0);
                if ui.button("Cancel").clicked() {
                    self.engine.send(Command::Stop);
                }
            });
        });
    }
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

/// Where a depth is on a gauge that runs the key's whole 3.5 mm, from 0 to 1.
fn gauge_at(depth: f32) -> f32 {
    // A tiny depth instead of zero, which means "not touched" and is 0 mm.
    millimetres(depth.max(0.0001)) / 3.5
}

/// An upright bar that fills from the top as the key goes down, with a line at
/// the deepest point of the press.
fn draw_gauge(p: &egui::Painter, bar: Rect, depth: f32, deepest: f32, hue: Color32) {
    p.rect_filled(bar, 3, t().back);
    if depth > 0.0 {
        let y = bar.top() + bar.height() * gauge_at(depth);
        p.rect_filled(Rect::from_min_max(bar.min, pos2(bar.right(), y)), 3, hue);
    }
    if deepest > depth {
        let y = bar.top() + bar.height() * gauge_at(deepest);
        p.line_segment([pos2(bar.left() + 1.0, y), pos2(bar.right() - 1.0, y)], Stroke::new(2.0, t().text));
    }
    p.rect_stroke(bar, 3, Stroke::new(1.0, t().line), StrokeKind::Outside);
}

/// A keycap that sinks into its socket as it is pressed, or an empty socket.
fn draw_key(ui: &Ui, socket: Rect, binding: Option<&Binding>, hue: Color32, depth: f32, lit: bool, percent: bool) {
    let p = ui.painter();
    let size = socket.width();
    let round = |f: f32| CornerRadius::same((size * f) as u8);
    if depth > 0.0 || lit {
        glow(p, socket.center(), size * 0.95, hue, 0.45 * depth.max(if lit { 0.4 } else { 0.0 }));
    }
    p.rect_filled(socket, round(0.12), t().back);
    let edge = lerp(t().line, hue, if lit { 1.0 } else { depth });
    p.rect_stroke(socket, round(0.12), Stroke::new(1.5, edge), StrokeKind::Inside);
    let Some(binding) = binding else {
        let ink = if lit { hue } else { t().dim };
        p.text(socket.center(), Align2::CENTER_CENTER, "+", bold(size * 0.42), ink);
        return;
    };

    // The cap: a darker skirt that shortens, and the face on top of it.
    let travel = size * 0.13;
    let face = Rect::from_min_size(
        socket.min + vec2(size * 0.1, size * 0.05 + travel * depth),
        vec2(size * 0.8, size * 0.72),
    );
    let skirt = Rect::from_min_max(face.min - vec2(size * 0.03, 0.0), pos2(face.right() + size * 0.03, socket.bottom() - size * 0.06));
    p.rect_filled(skirt, round(0.12), lerp(lerp(t().back, t().text, 0.07), hue, depth * 0.45));
    let top = lerp(lerp(t().panel, t().text, 0.15), hue, depth * 0.85);
    p.rect_filled(face, round(0.11), top);
    let pressed = depth > 0.45;
    // Long names shrink to fit, and wrap at spaces.
    let longest = binding.name.split(' ').map(|w| w.chars().count()).max().unwrap_or(1).max(1);
    let two_lines = binding.name.contains(' ');
    let text_size = (size * 1.25 / longest as f32).min(size * if two_lines { 0.2 } else { 0.34 }).max(8.0);
    let color = if pressed { ink_on(top) } else { t().text };
    let name = p.layout(binding.name.replace(' ', "\n"), bold(text_size), color, f32::INFINITY);
    let show_depth = percent && size > 40.0 && !two_lines;
    let lift = if show_depth { size * 0.09 } else { 0.0 };
    p.galley(face.center() - name.size() / 2.0 - vec2(0.0, lift), name, color);
    if show_depth {
        let text = format!("{:.0}%", depth * 100.0);
        let small = FontId::proportional((size * 0.18).max(10.0));
        p.text(face.center() + vec2(0.0, size * 0.22), Align2::CENTER_CENTER, text, small, if pressed { ink_on(top) } else { t().dim });
    }
}

fn lerp(a: Color32, b: Color32, t: f32) -> Color32 {
    let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t.clamp(0.0, 1.0)) as u8;
    Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

/// Key travel across, output up, with a dot for every key being pressed.
fn draw_curve(ui: &mut Ui, c: &Response, depth: [f32; ACTIONS]) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 118.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 4, t().back);
    let plot = Rect::from_min_max(rect.min + vec2(12.0, 12.0), rect.max - vec2(12.0, 24.0));
    let at = |d: f32| pos2(plot.left() + d * plot.width(), plot.bottom() - c.single(d) * plot.height());
    for i in 0..=4 {
        let x = plot.left() + plot.width() * i as f32 / 4.0;
        p.line_segment([pos2(x, plot.top()), pos2(x, plot.bottom())], Stroke::new(1.0, t().raised));
    }
    p.add(Shape::line((0..=120).map(|i| at(i as f32 / 120.0)).collect(), Stroke::new(2.0, t().text)));
    for (k, d) in depth.into_iter().enumerate().take(Action::A as usize).filter(|(_, d)| *d > 0.0) {
        glow(p, at(d), 14.0, t().hues[k], 0.6);
        p.circle_filled(at(d), 5.0, t().hues[k]);
    }
    let y = rect.bottom() - 11.0;
    p.text(pos2(plot.left(), y), Align2::LEFT_CENTER, "Light press", FontId::proportional(12.0), t().dim);
    p.text(pos2(plot.right(), y), Align2::RIGHT_CENTER, "Full press", FontId::proportional(12.0), t().dim);
}
