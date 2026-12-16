//! The notification-area icon's panel (#1365): a click on the icon shows, over it, what is
//! downloading (each download's name, its progress bar, how much has come of how much, its speed
//! and time left) with the progress window's Pause/Resume (Stop and save for a live recording)
//! and Cancel, and a button that opens the main window. A double click on the icon opens the
//! window straight away. Options → General → "Show downloads when the notification area icon is
//! clicked" (`Settings::tray_panel`): ticked for new lists, unticked for lists saved before the
//! panel, where the click keeps showing or hiding the window.
//!
//! A borderless window of ours, as the drop target is ([`crate::chrome::popup_viewport`], one
//! frame for both: [`crate::chrome::floating_frame`]). It takes the focus and closes once it loses
//! it (a click elsewhere), on Escape, on its × or on another click on the icon. The × is the way
//! that never needs the focus: a Wayland compositor may refuse a new window the focus (its
//! focus-stealing prevention), and a window that never had it can't lose it.

use std::time::Duration;

use egui::{Pos2, Rect, Vec2, ViewportId, pos2, vec2};
use mdm_tools::video::LiveState;

use crate::model::{self, Item, Status};
use crate::winui::{self, ButtonKind, r};

/// The panel's width, and the heights of its parts, in points (English layout).
pub const W: f32 = 360.0;
pub const HEAD: f32 = 32.0;
pub const ROW: f32 = 60.0;
/// The line saying there is nothing to show, or how many more there are.
pub const NOTE: f32 = 30.0;
pub const FOOT: f32 = 44.0;
/// The most downloads listed; the others are counted under them.
const MOST: usize = 5;
/// Between the icon and the panel, and between the panel and the screen's edge.
const GAP: f32 = 12.0;
/// Where no work area is known (Linux, macOS) and the tray gave no place for the click: the
/// height kept free at the top for a desktop's top bar (GNOME's, macOS's menu bar), whose tray
/// sits at the top right.
const TOP_BAR: f32 = 40.0;
/// How often its figures are drawn again while it shows.
pub const BEAT: Duration = Duration::from_millis(500);

/// The panel's name: its window's title, which screen readers announce it by (never shown: it
/// has no title bar; Windows finds it by this name to style it, `chrome::style_popup`).
fn title() -> &'static str {
    // i18n: the notification-area icon's panel (#1365): its title, over the downloads now running (also the tray menu's submenu)
    crate::i18n::t("Downloads in progress")
}

/// Its viewport.
fn viewport() -> ViewportId {
    ViewportId::from_hash_of("tray-panel")
}

/// What the panel asks the app to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// The progress window's Pause: a live recording is stopped and saved
    /// (`App::stop_by_hand`).
    Pause(u64),
    Resume(u64),
    /// The progress window's Cancel (`App::cancel_download`).
    Cancel(u64),
    /// The main window, and the panel closed.
    OpenMain,
    /// Its progress window (the big one), opened only from here (Files Download Manager).
    CheckProgress(u64),
    /// A finished download's file opened.
    Open(u64),
    /// A finished download shown in its folder.
    OpenFolder(u64),
    /// Taken off the panel's list (the download itself stays).
    Dismiss(u64),
    /// Every running download paused (the main window's Stop All).
    PauseAll,
    /// Options.
    Settings,
    /// Closed: its ×, Escape, or it lost the focus.
    Close,
}

/// The panel while it shows.
pub struct Panel {
    /// Where the icon was clicked (screen, points); None where the tray didn't say.
    at: Option<Pos2>,
    /// Downloads paused from the panel: still listed, with Resume, while it shows.
    paused: Vec<u64>,
    /// Its window had the focus: losing it from then on closes the panel.
    focused: bool,
    /// When it opened: it rises from the taskbar and fades in, as Windows 11's Quick Settings.
    opened: std::time::Instant,
    /// When it began to close (sinking and fading out); None while it stays.
    closing: Option<std::time::Instant>,
}

/// The downloads the panel lists: each that ran since the app started, until taken off its
/// list (its ×) or deleted; paused and finished ones stay, saying so (Files Download Manager).
static FOLLOWED: std::sync::Mutex<Vec<u64>> = std::sync::Mutex::new(Vec::new());

/// Remember every download running now, for the panel's list (each frame, panel shown or not).
pub fn note_running(items: &[Item]) {
    let Ok(mut f) = FOLLOWED.lock() else { return };
    for i in items.iter().filter(|i| i.live.is_some()) {
        if !f.contains(&i.id) {
            f.push(i.id);
        }
    }
}

/// Take a download off the panel's list.
pub fn dismiss(id: u64) {
    if let Ok(mut f) = FOLLOWED.lock() {
        f.retain(|x| *x != id);
    }
}

/// How long it takes to rise in or sink out.
const RISE: f32 = 0.2;
/// How far it rises.
const RISE_BY: f32 = 24.0;

/// One download as the panel lists it.
#[derive(Debug, PartialEq)]
pub struct Row {
    pub id: u64,
    pub name: String,
    /// How far, 0 to 1; None without a size.
    pub fraction: Option<f64>,
    /// "12.000 MB of 200.000 MB · 1.500 MB/sec · 2 min 6 sec" (as far as known).
    pub line: String,
    /// What its Pause button says and whether it can be pressed (`progress::pause_button`).
    pub status: Status,
    pub live: Option<LiveState>,
    /// A live stream: its button may read "Stop and save" (`progress::pause_labels`).
    pub live_stream: bool,
    /// Its size as text ("8.000 MB"): a finished card's line.
    pub size_text: String,
    /// The icon before the line under its bar (#2008), as the list's Status column has it.
    pub status_icon: crate::icons::StatusIcon,
    /// Its speed now (bytes a second; 0 when it doesn't run): the panel's foot adds them up.
    pub rate: f64,
}

impl Panel {
    /// A panel for a click on the icon at `at` (screen, points; None where the tray didn't say).
    pub fn new(at: Option<Pos2>) -> Panel {
        Panel {
            at,
            paused: Vec::new(),
            focused: false,
            opened: std::time::Instant::now(),
            closing: None,
        }
    }

    /// Whether its window is on the screen, as the window says (its viewport's `visible`): from
    /// then on the main window's pass runs with every frame of it (eframe draws a window's
    /// viewports while one of them shows), and needs no asking (`App::tray`). Not a count of
    /// passes: on Windows it is made hidden and shown once styled, which a slow machine may take
    /// longer to do, and with the main window hidden nothing else would run the pass meanwhile.
    pub fn up(&self, ctx: &egui::Context) -> bool {
        ctx.input(|i| {
            i.raw
                .viewports
                .get(&viewport())
                .and_then(|v| v.visible())
                .unwrap_or(false)
        })
    }

    /// Paused from the panel: kept in its list, with Resume.
    pub fn paused(&mut self, id: u64) {
        if !self.paused.contains(&id) {
            self.paused.push(id);
        }
    }

    /// Resumed or cancelled: listed again only while it runs.
    pub fn forget(&mut self, id: u64) {
        self.paused.retain(|p| *p != id);
    }

    /// What it lists, in the list's order: every running download, and those paused from it
    /// (not finished since). In that order a paused row stays where it was, under the pointer
    /// that paused it, rather than going after the running ones (a click on Resume then landed
    /// on another download's Pause).
    pub fn rows(&self, items: &[Item]) -> Vec<Row> {
        let f = FOLLOWED.lock().map(|f| f.clone()).unwrap_or_default();
        items
            .iter()
            .filter(|i| i.live.is_some() || f.contains(&i.id) || self.paused.contains(&i.id))
            .map(row)
            .collect()
    }

    /// Show the panel; what was asked in it this frame.
    pub fn show(&mut self, ctx: &egui::Context, items: &[Item]) -> Vec<Event> {
        let rows = self.rows(items);
        let size = vec2(W, height_of(&rows));
        // The screen the click was on; with no click's place, the main window's.
        let near = self.at.unwrap_or_else(|| {
            ctx.input(|i| i.viewport().outer_rect)
                .map_or(Pos2::ZERO, |r| r.center())
        });
        let screen = ctx.input(|i| i.viewport().monitor_size);
        // Where the screen's work area is known (Windows), in its corner over the taskbar as
        // Quick Settings opens, whatever the click's place; elsewhere by the click.
        let area = crate::scale::work_area(ctx, near);
        let click = if area.is_some() { None } else { self.at };
        let mut at = place(click, size, area, screen);
        // Rising in and sinking out: the window moves, its contents fade.
        let t = match self.closing {
            Some(c) => 1.0 - (c.elapsed().as_secs_f32() / RISE).min(1.0),
            None => (self.opened.elapsed().as_secs_f32() / RISE).min(1.0),
        };
        let eased = 1.0 - (1.0 - t) * (1.0 - t) * (1.0 - t);
        at.y += ((1.0 - eased) * RISE_BY).round();
        if t < 1.0 || self.closing.is_some() {
            ctx.request_repaint();
        }
        let name = title();
        let builder = crate::chrome::popup_viewport(name)
            .with_position(at)
            .with_inner_size(size);
        let vid = viewport();
        let mut events = Vec::new();
        let mut styled = false;
        ctx.show_viewport_immediate(vid, builder, |ui, _| {
            styled = crate::chrome::style_popup(name, crate::chrome::PopupLook::Floating);
            crate::dialogs::keyboard_to_click(ui.ctx());
            let o = ui.max_rect().min;
            let _surface = winui::Surface::enter(o.x, o.x + W);
            let mut p = ui.painter().clone();
            p.set_opacity(eased.max(0.05));
            crate::chrome::floating_frame(&p, Rect::from_min_size(o, size), false);
            draw(ui, &p, o, &rows, &mut events);
            // Escape, macOS Cmd+W, or the system asked it to close (Alt+F4, a test closing its windows).
            if winui::escape_pressed(ui) || crate::dialogs::close_requested(ui) {
                events.push(Event::Close);
            }
        });
        if styled {
            crate::chrome::show_popup(ctx, vid);
            crate::dialogs::focus(ctx, vid);
        }
        // Closed once it loses the focus it had (a click elsewhere, the taskbar's included). Not
        // in an off-screen test copy, whose windows are kept from the foreground (win32.rs).
        match ctx
            .input_for(vid, |i| i.viewport().focused)
            .filter(|_| !crate::offscreen())
        {
            Some(true) => self.focused = true,
            Some(false) if self.focused => events.push(Event::Close),
            _ => {}
        }
        // Closed: it sinks and fades out first; the app drops it after.
        if events.contains(&Event::Close) && self.closing.is_none() && !crate::offscreen() {
            self.closing = Some(std::time::Instant::now());
        }
        if let Some(c) = self.closing {
            events.retain(|e| *e != Event::Close);
            if c.elapsed().as_secs_f32() >= RISE {
                events.push(Event::Close);
            }
        }
        // Its figures move: drawn again on its beat while it shows.
        ctx.request_repaint_after(BEAT);
        events
    }
}

/// What a panel of running downloads lists (this one and mini mode's, #2689), in the list's
/// order: every running download, and those paused from it (`paused`, not finished since). In
/// that order a paused row stays where it was, under the pointer that paused it.
pub fn followed(items: &[Item], paused: &[u64]) -> Vec<Row> {
    followed_by(items, paused, |i| i.live.is_some())
}

/// [`followed`], `running` saying which downloads run (a test's have no job of their own).
pub fn followed_by(items: &[Item], paused: &[u64], running: impl Fn(&Item) -> bool) -> Vec<Row> {
    items
        .iter()
        .filter(|i| running(i) || (paused.contains(&i.id) && i.status != Status::Complete))
        .map(row)
        .collect()
}

/// What a card shows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Running,
    Paused,
    Finished,
}

fn kind(row: &Row) -> Kind {
    if row.live.is_some() || row.status == Status::Downloading {
        Kind::Running
    } else if row.status == Status::Complete {
        Kind::Finished
    } else {
        Kind::Paused
    }
}

fn card_h(k: Kind) -> f32 {
    match k {
        Kind::Running => RUN_H,
        Kind::Paused => PAUSED_H,
        Kind::Finished => DONE_H,
    }
}

/// The panel's height for `rows` (Files Download Manager's Quick Settings-like panel: a head,
/// a card per download, an empty state, a foot).
fn height_of(rows: &[Row]) -> f32 {
    let body = if rows.is_empty() {
        EMPTY
    } else {
        rows.iter().take(MOST).map(|r| card_h(kind(r)) + CARD_GAP).sum::<f32>()
            + if rows.len() > MOST { NOTE } else { 0.0 }
    };
    TOP + body + PAD + BOTTOM
}

/// The panel's parts, in points.
const TOP: f32 = 60.0;
const RUN_H: f32 = 104.0;
const PAUSED_H: f32 = 70.0;
const DONE_H: f32 = 56.0;
const CARD_GAP: f32 = 8.0;
const PAD: f32 = 4.0;
const EMPTY: f32 = 150.0;
const BOTTOM: f32 = 48.0;

/// Where the panel goes for a click at `at`: centred over it and above it, inside the screen's
/// work area (`area`: the screen without the taskbar), so it sits beside the taskbar wherever
/// that is (at the bottom, the top or a side). Where the work area isn't known (Linux, macOS),
/// below the click when there is no room above it (macOS's menu bar, a panel at the top).
///
/// Where the tray gave no place for the click (a StatusNotifierItem host may send 0, 0): in the
/// work area's corner at the bottom on the reading side's end, where Windows' own flyouts open
/// for its taskbar; with no work area either, at the top on that side under a top bar (GNOME's
/// tray and macOS's menu bar are at the top right), on the screen `screen` (its size). Native
/// Wayland places windows itself: there it goes where the compositor puts it.
pub fn place(at: Option<Pos2>, size: Vec2, area: Option<Rect>, screen: Option<Vec2>) -> Pos2 {
    let end = |left: f32, right: f32| {
        if crate::i18n::rtl() {
            left + GAP
        } else {
            right - size.x - GAP
        }
    };
    match (at, area) {
        (Some(at), Some(a)) => {
            crate::scale::keep_inside(pos2(at.x - size.x / 2.0, at.y - size.y - GAP), size, a)
        }
        (Some(at), None) => {
            let mut wanted = pos2(at.x - size.x / 2.0, at.y - size.y - GAP);
            // A click on a screen left of the first is negative and stays there. On the first
            // screen - the only one whose size is known here - the panel is kept off its right
            // edge: a tray at the bottom right would otherwise open it half off the screen.
            if at.x >= 0.0 {
                wanted.x = wanted.x.max(0.0);
                if let Some(s) = screen.filter(|s| s.x > size.x && at.x <= s.x && at.y <= s.y) {
                    wanted.x = wanted.x.min(s.x - size.x - GAP).max(0.0);
                }
            }
            pos2(wanted.x, if wanted.y < 0.0 { at.y + GAP } else { wanted.y })
        }
        (None, Some(a)) => pos2(end(a.min.x, a.max.x), a.max.y - size.y - GAP),
        (None, None) => {
            let right = screen
                .filter(|s| s.x > size.x)
                .map_or(size.x + GAP, |s| s.x);
            pos2(end(0.0, right), TOP_BAR)
        }
    }
    .round()
}

/// `item` as a row: its progress as the progress window gives it, its share first (#2689: mini
/// mode's rows say it, and so the tray panel's, one row for both).
fn row(item: &Item) -> Row {
    let done = model::size3(item.downloaded);
    let mut parts = Vec::new();
    if let Some(f) = item.fraction() {
        parts.push(crate::i18n::percent(f, 0));
    }
    parts.push(match item.size.filter(|s| *s > 0) {
        Some(size) => crate::i18n::fmt(
            crate::i18n::t("{done} of {size}"),
            &[("done", &done), ("size", &model::size3(size))],
        ),
        None => done,
    });
    if item.live.is_some() {
        // The shared speed formatter, as the list's Transfer rate column and the progress window.
        parts.push(model::rate(item.rate()));
        let left = item.time_left();
        if !left.is_empty() {
            parts.push(left);
        }
    }
    let live = item.live_state();
    Row {
        id: item.id,
        name: item.file_name.clone(),
        fraction: item.fraction(),
        line: parts.join(" · "),
        status: item.status,
        live,
        live_stream: live.is_some()
            || matches!(item.video_helper(), Some(mdm_tools::streams::Helper::Live)),
        status_icon: item.status_icon(),
        rate: if item.live.is_some() { item.rate() } else { 0.0 },
        size_text: model::size3(item.size.filter(|s| *s > 0).unwrap_or(item.downloaded)),
    }
}

/// "And 3 more": the downloads running past the five listed.
fn more(n: usize) -> String {
    // i18n: the notification-area icon's panel (#1365), under the downloads it lists: how many others are running; {n} a number
    crate::i18n::tn(n as u64, "And {n} more", "And {n} more")
}

/// The panel's contents at `o`, laid out as Windows 11's Quick Settings: a head (title, what
/// runs, Pause all, ×), a card per download (running, paused or finished), an empty state, and
/// a darker foot (the total speed, Open app, Options).
fn draw(ui: &mut egui::Ui, p: &egui::Painter, o: Pos2, rows: &[Row], events: &mut Vec<Event>) {
    let c = crate::theme::colors();
    let (text, muted) = (c.text, c.muted);
    let running = rows.iter().filter(|r| kind(r) == Kind::Running).count();
    let paused = rows.iter().filter(|r| kind(r) == Kind::Paused).count();
    let finished = rows.iter().filter(|r| kind(r) == Kind::Finished).count();
    // i18n: the notification-area icon's panel: its title
    let head = crate::i18n::t("Downloads");
    p.text(
        winui::rect(r(o, 16.0, 14.0, W - 120.0, 20.0)).left_top(),
        egui::Align2::LEFT_TOP,
        head,
        egui::FontId::proportional(14.0),
        text,
    );
    let mut parts = Vec::new();
    if running > 0 {
        // i18n: the notification-area icon's panel, under its title: how many downloads run; {n} a number
        parts.push(crate::i18n::tn(running as u64, "{n} active", "{n} active"));
    }
    if paused > 0 {
        // i18n: the notification-area icon's panel, under its title: how many are paused; {n} a number
        parts.push(crate::i18n::tn(paused as u64, "{n} paused", "{n} paused"));
    }
    if finished > 0 {
        // i18n: the notification-area icon's panel, under its title: how many finished; {n} a number
        parts.push(crate::i18n::tn(finished as u64, "{n} finished", "{n} finished"));
    }
    let sub = if parts.is_empty() {
        // i18n: the notification-area icon's panel, under its title when nothing is listed
        crate::i18n::t("Idle").to_owned()
    } else {
        parts.join(" · ")
    };
    p.text(
        winui::rect(r(o, 16.0, 35.0, W - 120.0, 16.0)).left_top(),
        egui::Align2::LEFT_TOP,
        &sub,
        egui::FontId::proportional(12.0),
        muted,
    );
    if running > 0 {
        let pa = r(o, W - 12.0 - 36.0 - 4.0 - 36.0, 12.0, 36.0, 36.0);
        // i18n: the notification-area icon's panel: its button that pauses every running download
        if icon_button(ui, p, pa, ("tray-panel", "pause-all"), Glyph::PauseQuiet, crate::i18n::t("Pause all")).clicked() {
            events.push(Event::PauseAll);
        }
    }
    let close = r(o, W - 12.0 - 36.0, 12.0, 36.0, 36.0);
    if icon_button(ui, p, close, ("tray-panel", "close"), Glyph::Close, crate::i18n::t("Close")).clicked() {
        events.push(Event::Close);
    }
    let mut y = TOP;
    if rows.is_empty() {
        let mid = r(o, 0.0, y, W, EMPTY).center_top();
        let disc = egui::pos2(mid.x, mid.y + 32.0);
        p.circle_filled(disc, 28.0, c.button);
        egui::Image::new(egui::include_image!("../assets/icons/app/mdm-64.png"))
            .paint_at(ui, Rect::from_center_size(disc, vec2(30.0, 30.0)));
        // i18n: the notification-area icon's panel when its list is empty
        let none = crate::i18n::t("No downloads yet");
        p.text(egui::pos2(mid.x, mid.y + 78.0), egui::Align2::CENTER_CENTER, none, egui::FontId::proportional(14.0), text);
        // i18n: the notification-area icon's panel when its list is empty, under "No downloads yet"
        let hint = crate::i18n::t("Downloads you start show up here, and stay after they finish.");
        let g = p.layout(hint.to_owned(), egui::FontId::proportional(12.0), muted, W - 64.0);
        let gw = g.size().x;
        p.galley(egui::pos2(mid.x - gw / 2.0, mid.y + 92.0), g, muted);
        y += EMPTY;
    } else {
        for row in rows.iter().take(MOST) {
            let k = kind(row);
            draw_card(ui, p, o, y, row, k, events);
            y += card_h(k) + CARD_GAP;
        }
        if rows.len() > MOST {
            winui::fit(ui, p, o.x + 16.0, o.y + y + 18.0, &more(rows.len() - MOST), muted, o.x + W - 16.0, "tray-panel-more");
            y += NOTE;
        }
    }
    y += PAD;
    // The foot: darker, as Quick Settings' battery row.
    let foot = r(o, 0.0, y, W, BOTTOM);
    p.rect_filled(foot.shrink2(vec2(1.0, 0.0)).with_max_y(foot.max.y - 1.0), 0.0, c.window);
    p.hline(foot.x_range(), foot.top(), egui::Stroke::new(1.0, c.field_border));
    let total: f64 = rows.iter().filter(|r| kind(r) == Kind::Running).map(|r| r.rate).sum();
    let speed = if running > 0 {
        crate::model::rate(total)
    } else {
        crate::i18n::t("Idle").to_owned()
    };
    winui::fit(ui, p, o.x + 16.0, o.y + y + 29.0, &speed, if running > 0 { text } else { muted }, o.x + W / 2.0, "tray-panel-speed");
    let gear = r(o, W - 8.0 - 32.0, y + 8.0, 32.0, 32.0);
    if icon_button(ui, p, gear, ("tray-panel", "settings"), Glyph::Gear, crate::i18n::t("Options")).clicked() {
        events.push(Event::Settings);
    }
    // i18n: the notification-area icon's panel: its foot's button that opens the main window
    let open = crate::i18n::t("Open app");
    let galley = p.layout_no_wrap(open.to_owned(), egui::FontId::proportional(13.0), egui::Color32::BLACK);
    let bw = galley.size().x + 20.0;
    let rc = r(o, W - 8.0 - 32.0 - 2.0 - bw, y + 8.0, bw, 32.0);
    if flat_button(ui, p, rc, ("tray-panel", "open"), open, Face::Quiet).clicked() {
        events.push(Event::OpenMain);
    }
}

/// How a hand-drawn button looks at rest.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Face {
    /// The accent's fill.
    Accent,
    /// A raised face, as Quick Settings' tiles.
    Raised,
    /// None until the pointer is over it.
    Quiet,
}

/// A Windows 11 button drawn by hand, with `label` centred.
fn flat_button(
    ui: &mut egui::Ui,
    p: &egui::Painter,
    rc: Rect,
    id: impl std::hash::Hash + std::fmt::Debug,
    label: &str,
    face: Face,
) -> egui::Response {
    let c = crate::theme::colors();
    let resp = ui.interact(rc, ui.make_persistent_id(id), egui::Sense::click());
    let hot = resp.hovered();
    let (fill, ink) = match face {
        Face::Accent => (if hot { c.button_accent.gamma_multiply(0.9) } else { c.button_accent }, c.button_accent_text),
        Face::Raised => (if hot { c.button_hot } else { c.button }, c.text),
        Face::Quiet => (if hot { c.button_hot } else { egui::Color32::TRANSPARENT }, c.text),
    };
    p.rect_filled(rc, 6.0, fill);
    if face == Face::Raised {
        p.rect_stroke(rc, 6.0, egui::Stroke::new(1.0, c.field_border), egui::StrokeKind::Inside);
    }
    p.text(rc.center(), egui::Align2::CENTER_CENTER, label, egui::FontId::proportional(12.5), ink);
    winui::expose(&resp, egui::Role::Button, label, true, None);
    resp
}

/// A square icon button.
fn icon_button(
    ui: &mut egui::Ui,
    p: &egui::Painter,
    rc: Rect,
    id: impl std::hash::Hash + std::fmt::Debug,
    glyph: Glyph,
    tip: &str,
) -> egui::Response {
    let c = crate::theme::colors();
    let resp = ui.interact(rc, ui.make_persistent_id(id), egui::Sense::click());
    let hot = resp.hovered();
    let (fill, ink, edge) = match glyph {
        Glyph::Pause => (if hot { c.button_accent.gamma_multiply(0.9) } else { c.button_accent }, c.button_accent_text, false),
        Glyph::Close | Glyph::Gear | Glyph::Dismiss => (if hot { c.button_hot } else { egui::Color32::TRANSPARENT }, if matches!(glyph, Glyph::Dismiss) { c.muted } else { c.text }, false),
        _ => (if hot { c.button_hot } else { c.button }, c.text, true),
    };
    p.rect_filled(rc, 6.0, fill);
    if edge {
        p.rect_stroke(rc, 6.0, egui::Stroke::new(1.0, c.field_border), egui::StrokeKind::Inside);
    }
    let m = rc.center();
    let s = egui::Stroke::new(1.4, ink);
    match glyph {
        Glyph::Pause | Glyph::PauseQuiet => {
            p.rect_filled(Rect::from_min_size(egui::pos2(m.x - 4.5, m.y - 5.5), vec2(3.0, 11.0)), 1.0, ink);
            p.rect_filled(Rect::from_min_size(egui::pos2(m.x + 1.5, m.y - 5.5), vec2(3.0, 11.0)), 1.0, ink);
        }
        Glyph::Play => {
            let pts = vec![egui::pos2(m.x - 3.5, m.y - 5.5), egui::pos2(m.x + 5.5, m.y), egui::pos2(m.x - 3.5, m.y + 5.5)];
            p.add(egui::Shape::convex_polygon(pts, ink, egui::Stroke::NONE));
        }
        Glyph::Close | Glyph::Dismiss => {
            let d = if matches!(glyph, Glyph::Dismiss) { 3.5 } else { 4.5 };
            p.line_segment([egui::pos2(m.x - d, m.y - d), egui::pos2(m.x + d, m.y + d)], s);
            p.line_segment([egui::pos2(m.x + d, m.y - d), egui::pos2(m.x - d, m.y + d)], s);
        }
        Glyph::Folder => {
            let pts = [
                egui::pos2(m.x - 6.0, m.y - 4.0),
                egui::pos2(m.x - 2.0, m.y - 4.0),
                egui::pos2(m.x - 0.5, m.y - 2.5),
                egui::pos2(m.x + 6.0, m.y - 2.5),
                egui::pos2(m.x + 6.0, m.y + 4.5),
                egui::pos2(m.x - 6.0, m.y + 4.5),
                egui::pos2(m.x - 6.0, m.y - 4.0),
            ];
            p.add(egui::Shape::line(pts.to_vec(), s));
        }
        Glyph::Gear => {
            // The toolbar's own Options gear, in the text's colour.
            crate::icons::Icon::Options
                .image(true)
                .tint(ink)
                // A point lower: on the line of the text beside it (Open app).
                .paint_at(ui, Rect::from_center_size(m + vec2(0.0, 1.0), vec2(16.0, 16.0)));
        }
    }
    winui::expose(&resp, egui::Role::Button, tip, true, None);
    resp.on_hover_text(tip)
}

#[derive(Clone, Copy)]
enum Glyph {
    /// On the accent (a running download's).
    Pause,
    /// Raised (Pause all).
    PauseQuiet,
    Play,
    Folder,
    /// The panel's own ×: no face until the pointer is over it.
    Close,
    /// A card's ×: taken off the list.
    Dismiss,
    Gear,
}

/// One download as a card from `y`: a tile with its kind's mark, its name, and by its state a
/// bar and Pause with Check Progress and Cancel under (running), a grey bar and Resume (paused),
/// or Finished with Open, Open folder and × (finished).
fn draw_card(
    ui: &mut egui::Ui,
    p: &egui::Painter,
    o: Pos2,
    y: f32,
    row: &Row,
    k: Kind,
    events: &mut Vec<Event>,
) {
    let c = crate::theme::colors();
    let (text, muted, accent) = (c.text, c.muted, c.accent);
    let h = card_h(k);
    let card = r(o, 12.0, y, W - 24.0, h);
    p.rect(card, 6.0, c.field, egui::Stroke::new(1.0, c.field_border), egui::StrokeKind::Inside);
    // The tile: the file's icon, or a green tick once finished.
    let tile = r(o, 22.0, y + 10.0, 32.0, 32.0);
    p.rect_filled(tile, 6.0, c.button);
    if k == Kind::Finished {
        let m = tile.center();
        let s = egui::Stroke::new(1.8, c.success);
        p.line_segment([egui::pos2(m.x - 5.0, m.y), egui::pos2(m.x - 1.5, m.y + 3.5)], s);
        p.line_segment([egui::pos2(m.x - 1.5, m.y + 3.5), egui::pos2(m.x + 5.5, m.y - 3.5)], s);
    } else {
        crate::fileicons::paint_at(ui, p, crate::fileicons::Kind::File(&row.name), pos2(tile.min.x + 8.0, tile.min.y + 8.0), 16.0);
    }
    // Room on the right for its buttons.
    let buttons = match k {
        Kind::Running | Kind::Paused => 36.0 + 10.0,
        Kind::Finished => 56.0 + 4.0 + 32.0 + 2.0 + 28.0 + 10.0,
    };
    let lx = o.x + 64.0;
    let right = o.x + W - 12.0 - buttons;
    let name_y = if k == Kind::Finished { y + 25.0 } else { y + 22.0 };
    winui::fit(ui, p, lx, o.y + name_y, &crate::i18n::isolate(&row.name), text, right, ("tray-panel", "name", row.id));
    match k {
        Kind::Running | Kind::Paused => {
            let track = r(o, 64.0, y + 31.0, right - lx, 4.0);
            p.rect_filled(track, 2.0, c.field_border);
            let f = row.fraction.unwrap_or(0.0).clamp(0.0, 1.0) as f32;
            let ink = if k == Kind::Running { accent } else { muted };
            if f > 0.0 {
                let mut done = track;
                if crate::i18n::rtl() {
                    done.min.x = done.max.x - track.width() * f;
                } else {
                    done.max.x = done.min.x + track.width() * f;
                }
                p.rect_filled(done, 2.0, ink);
                if k == Kind::Running {
                    let kx = if crate::i18n::rtl() { done.min.x } else { done.max.x };
                    let kc = egui::pos2(kx, track.center().y);
                    p.circle_filled(kc, 7.0, c.button);
                    p.circle_stroke(kc, 7.0, egui::Stroke::new(1.0, c.field_border));
                    p.circle_filled(kc, 3.0, ink);
                }
            }
            let line = if k == Kind::Paused {
                // i18n: the notification-area icon's panel: a paused download's state, before its progress
                format!("{} · {}", crate::i18n::t("Paused"), row.line)
            } else {
                row.line.clone()
            };
            winui::fit(ui, p, lx, o.y + y + 54.0, &line, muted, right, ("tray-panel", "line", row.id));
            let b = r(o, W - 12.0 - 10.0 - 36.0, y + 14.0, 36.0, 36.0);
            let (label, _) = crate::progress::pause_button(row.status, row.live, false);
            if k == Kind::Running {
                if icon_button(ui, p, b, ("tray-panel", "pause", row.id), Glyph::Pause, label).clicked() {
                    events.push(Event::Pause(row.id));
                }
                // Under it: Check Progress (its progress window) and Cancel.
                // i18n: the notification-area icon's panel: a running download's button that opens its progress window
                let check = crate::i18n::t("Check Progress");
                let g = p.layout_no_wrap(check.to_owned(), egui::FontId::proportional(12.5), egui::Color32::BLACK);
                let cw = g.size().x + 20.0;
                let cb = r(o, 64.0, y + h - 10.0 - 28.0, cw, 28.0);
                if flat_button(ui, p, cb, ("tray-panel", "check", row.id), check, Face::Raised).clicked() {
                    events.push(Event::CheckProgress(row.id));
                }
                // i18n: the notification-area icon's panel: a running download's button that cancels it
                let cancel = crate::i18n::t("Cancel");
                let g = p.layout_no_wrap(cancel.to_owned(), egui::FontId::proportional(12.5), egui::Color32::BLACK);
                let xw = g.size().x + 20.0;
                let xb = r(o, 64.0 + cw + 6.0, y + h - 10.0 - 28.0, xw, 28.0);
                if flat_button(ui, p, xb, ("tray-panel", "cancel", row.id), cancel, Face::Quiet).clicked() {
                    events.push(Event::Cancel(row.id));
                }
            } else if icon_button(ui, p, b, ("tray-panel", "resume", row.id), Glyph::Play, label).clicked() {
                events.push(Event::Resume(row.id));
            }
        }
        Kind::Finished => {
            // i18n: the notification-area icon's panel: a finished download's state, before its size
            let line = format!("{} · {}", crate::i18n::t("Finished"), row.size_text);
            winui::fit(ui, p, lx, o.y + y + 42.0, &line, c.success, right, ("tray-panel", "line", row.id));
            let mut x = W - 12.0 - 10.0 - 28.0;
            let d = r(o, x, y + 14.0, 28.0, 28.0);
            // i18n: the notification-area icon's panel: a finished download's × that takes it off the panel's list (the file stays)
            if icon_button(ui, p, d, ("tray-panel", "dismiss", row.id), Glyph::Dismiss, crate::i18n::t("Remove from this list")).clicked() {
                events.push(Event::Dismiss(row.id));
            }
            x -= 2.0 + 32.0;
            let f = r(o, x, y + 12.0, 32.0, 32.0);
            // i18n: the notification-area icon's panel: a finished download's button that shows it in its folder
            if icon_button(ui, p, f, ("tray-panel", "folder", row.id), Glyph::Folder, crate::i18n::t("Open folder")).clicked() {
                events.push(Event::OpenFolder(row.id));
            }
            x -= 4.0 + 56.0;
            let ob = r(o, x, y + 12.0, 56.0, 32.0);
            // i18n: the notification-area icon's panel: a finished download's button that opens its file
            if flat_button(ui, p, ob, ("tray-panel", "open-file", row.id), crate::i18n::t("Open"), Face::Raised).clicked() {
                events.push(Event::Open(row.id));
            }
        }
    }
    let resp = ui.interact(card, ui.scope_id().with(("tray-panel", "read", row.id)), egui::Sense::hover());
    winui::expose(&resp, egui::Role::ListItem, &format!("{}, {}", row.name, row.line), true, None);
}


/// Where a list of downloads is drawn, for the pieces both panels share ([`draw_rows`],
/// [`draw_open`]): the tray icon's panel and mini mode's (minimode.rs, #2689), one painter.
pub struct Spot {
    /// The panel's top-left (screen points, English layout).
    pub o: Pos2,
    /// Its width.
    pub w: f32,
    /// Its controls' ids, each panel its own.
    pub salt: &'static str,
}

/// How many of `rows` downloads a panel with `room` points between its head and its foot lists:
/// all that fit, or with more than that, as many as fit over the line counting the others
/// ([`more`]); at least one.
pub fn rows_in(room: f32, rows: usize) -> usize {
    let all = (room / ROW).floor() as usize;
    if rows <= all {
        return all.max(1);
    }
    (((room - NOTE) / ROW).floor() as usize).max(1)
}

/// The downloads `rows` from `y` (down from `at.o`), `most` of them at most, each with its bar,
/// Pause (or Resume) and Cancel, and a line under them when none runs or more do. Returns the y
/// under them. Both panels draw their rows here, with the list's bar ([`winui::meter`]) and its
/// speed ([`model::rate`]).
pub fn draw_rows(
    ui: &mut egui::Ui,
    p: &egui::Painter,
    at: &Spot,
    mut y: f32,
    rows: &[Row],
    most: usize,
    events: &mut Vec<Event>,
) -> f32 {
    let (o, w) = (at.o, at.w);
    // Pause and Cancel as wide as their labels in this language: Pause laid out for the widest
    // of the labels it can show, so it keeps its size as its label changes.
    let live_stream = rows.iter().any(|r| r.live_stream);
    // An endless stream's Stop and keep (#1780) is its progress window's only: here its button
    // pauses, keeping nothing, as Stop does.
    let pause_for = winui::widest_label(p, crate::progress::pause_labels(live_stream, false));
    let buttons = winui::button_row(
        p,
        &[
            (pause_for, w - 12.0 - 73.0 - 6.0 - 73.0, 73.0),
            ("Cancel", w - 12.0 - 73.0, 73.0),
        ],
        6.0,
        w / 2.0,
        160.0,
    );
    for row in rows.iter().take(most) {
        draw_row(ui, p, at, y, row, &buttons, events);
        y += ROW;
        winui::etched_h(p, o.x + 8.0, o.y + y - 2.0, w - 16.0);
    }
    let note = if rows.is_empty() {
        // i18n: the notification-area icon's panel (#1365) when no download is running
        Some(crate::i18n::t("No downloads are running").to_owned())
    } else if rows.len() > most {
        Some(more(rows.len() - most))
    } else {
        None
    };
    if let Some(note) = note {
        winui::fit(
            ui,
            p,
            o.x + 12.0,
            o.y + y + 19.0,
            &note,
            winui::MUTED(),
            o.x + w - 12.0,
            // Its own id for each of the two notes (nothing running, or how many more).
            (at.salt, "note", rows.is_empty()),
        );
        y += NOTE;
    }
    y
}

/// The button that opens the main window, at the bottom right from `y`.
pub fn draw_open(ui: &mut egui::Ui, p: &egui::Painter, at: &Spot, y: f32, events: &mut Vec<Event>) {
    // i18n: the notification-area icon's panel (#1365): its button that opens the main window (also the tray menu's first item)
    let open = crate::i18n::mark("Open Files Download Manager");
    let rc = winui::button_rect_for(
        p,
        r(at.o, at.w - 12.0 - 200.0, y + 11.0, 200.0, 23.0),
        open,
        at.w - 24.0,
    );
    ui.push_id((at.salt, "open"), |ui| {
        if winui::button(ui, rc, open, ButtonKind::Default, false, None).clicked() {
            events.push(Event::OpenMain);
        }
    });
}

/// One download's row, from `y` down: its file type's icon and its name, its bar with the
/// progress window's Pause (or Resume, Stop and save) and Cancel beside it at `buttons` (English
/// x, width), and how far it is under them after its status icon; read to screen readers as one
/// line.
fn draw_row(
    ui: &mut egui::Ui,
    p: &egui::Painter,
    at: &Spot,
    y: f32,
    row: &Row,
    buttons: &[(f32, f32)],
    events: &mut Vec<Event>,
) {
    let [(pause_x, pause_w), (cancel_x, cancel_w)] = buttons[..] else {
        return;
    };
    let (o, w, salt) = (at.o, at.w, at.salt);
    // Its file type's icon before its name (#2008), as every other list of downloads has it.
    crate::fileicons::paint_at(
        ui,
        p,
        crate::fileicons::Kind::File(&row.name),
        pos2(o.x + 12.0, o.y + y + 4.0),
        16.0,
    );
    winui::fit(
        ui,
        p,
        o.x + 12.0 + crate::fileicons::INDENT,
        o.y + y + 16.0,
        &crate::i18n::isolate(&row.name),
        winui::TEXT(),
        o.x + w - 12.0,
        (salt, "name", row.id),
    );
    let bar = r(o, 12.0, y + 24.0, pause_x - 12.0 - 10.0, 14.0);
    winui::meter(p, bar, row.fraction.unwrap_or(0.0) as f32);
    let (label, kind) = crate::progress::pause_button(row.status, row.live, false);
    let event = if row.status == Status::Downloading {
        Event::Pause(row.id)
    } else {
        Event::Resume(row.id)
    };
    ui.push_id((salt, "row", row.id), |ui| {
        let at = r(o, pause_x, y + 20.0, pause_w, 21.0);
        if winui::button(ui, at, label, kind, false, None).clicked() {
            events.push(event);
        }
        let at = r(o, cancel_x, y + 20.0, cancel_w, 21.0);
        if winui::button(ui, at, "Cancel", ButtonKind::Normal, false, None).clicked() {
            events.push(Event::Cancel(row.id));
        }
    });
    // Its status icon before how far it is (#2008), as the list's Status column has it.
    winui::status_icon(
        ui,
        p,
        row.status_icon,
        pos2(o.x + 12.0, o.y + y + 41.0),
        false,
    );
    winui::fit(
        ui,
        p,
        o.x + 12.0 + crate::fileicons::INDENT,
        o.y + y + 54.0,
        &row.line,
        winui::MUTED(),
        o.x + w - 12.0,
        (salt, "line", row.id),
    );
    // The row for screen readers: its name and the line under the bar (its share first).
    let whole = r(o, 0.0, y, w, ROW);
    let resp = ui.interact(
        whole,
        ui.scope_id().with((salt, "read", row.id)),
        egui::Sense::hover(),
    );
    winui::expose(
        &resp,
        egui::Role::ListItem,
        &format!("{}, {}", row.name, row.line),
        true,
        None,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Over the icon, inside the work area: above a taskbar at the bottom, under one at the top,
    /// beside one at a side; the screen's edge never cuts it.
    #[test]
    fn the_panel_sits_beside_the_taskbar_wherever_it_is() {
        let size = vec2(380.0, 200.0);
        let at = |x, y| Some(pos2(x, y));
        // A 1920 × 1080 screen, the taskbar at the bottom (40 tall): the icon near the right.
        let bottom = Rect::from_min_max(pos2(0.0, 0.0), pos2(1920.0, 1040.0));
        let p = place(at(1800.0, 1060.0), size, Some(bottom), None);
        assert_eq!(p, pos2(1920.0 - 380.0, 1040.0 - 200.0));
        // In the middle of the taskbar: centred over the click, above the taskbar.
        let p = place(at(960.0, 1060.0), size, Some(bottom), None);
        assert_eq!(p, pos2(770.0, 840.0));
        // The taskbar at the top: under it.
        let top = Rect::from_min_max(pos2(0.0, 40.0), pos2(1920.0, 1080.0));
        assert_eq!(place(at(1800.0, 20.0), size, Some(top), None).y, 40.0);
        // At the left: beside it.
        let left = Rect::from_min_max(pos2(60.0, 0.0), pos2(1920.0, 1080.0));
        assert_eq!(place(at(30.0, 1000.0), size, Some(left), None).x, 60.0);
        // No work area (macOS's menu bar): under the click when there is no room above.
        assert_eq!(
            place(at(1500.0, 12.0), size, None, None),
            pos2(1310.0, 24.0)
        );
        assert_eq!(place(at(100.0, 900.0), size, None, None), pos2(0.0, 688.0));
        // With the screen known (Linux, macOS), a tray at the bottom right no longer opens the
        // panel half off it.
        assert_eq!(
            place(at(1800.0, 1060.0), size, None, Some(vec2(1920.0, 1080.0))),
            pos2(1920.0 - 380.0 - GAP, 1060.0 - 200.0 - GAP)
        );
        // A screen left of the first (negative coordinates) keeps its own place instead of
        // being moved to the first one's left edge.
        assert_eq!(
            place(at(-1500.0, 900.0), size, None, Some(vec2(1920.0, 1080.0))),
            pos2(-1500.0 - 190.0, 688.0)
        );
    }

    /// No place for the click (a tray that sent 0, 0): never the screen's top-left corner, but
    /// the work area's bottom corner, or with none the top corner under a top bar.
    #[test]
    fn with_no_place_for_the_click_it_goes_to_the_trays_corner() {
        let size = vec2(380.0, 200.0);
        let bottom = Rect::from_min_max(pos2(0.0, 0.0), pos2(1920.0, 1040.0));
        assert_eq!(
            place(None, size, Some(bottom), None),
            pos2(1920.0 - 380.0 - GAP, 1040.0 - 200.0 - GAP)
        );
        assert_eq!(
            place(None, size, None, Some(vec2(2560.0, 1440.0))),
            pos2(2560.0 - 380.0 - GAP, TOP_BAR)
        );
        // Not even the screen's size: still on the screen.
        assert_eq!(place(None, size, None, None), pos2(0.0, TOP_BAR));
    }

    /// A panel of a given height lists every download that fits, or with more, as many as fit
    /// over the line that counts the others (mini mode, #2689).
    #[test]
    fn a_panel_lists_as_many_rows_as_fit() {
        let room = 3.0 * ROW;
        assert_eq!(rows_in(room, 2), 3);
        assert_eq!(rows_in(room, 3), 3, "three fit, no line needed");
        assert_eq!(rows_in(room, 4), 2, "two over the line saying 2 more");
        assert_eq!(rows_in(ROW, 9), 1, "always one");
    }

    /// Room for the downloads listed (five at most), and a line when none runs or more do.
    #[test]
    fn the_panel_grows_with_its_downloads_up_to_five() {
        assert_eq!(height_of(&[]), TOP + EMPTY + PAD + BOTTOM);
    }

    fn item(id: u64, size: Option<u64>, downloaded: u64, status: Status) -> Item {
        let mut i = Item::new(
            id,
            "https://x.example/big.iso".parse().unwrap(),
            std::path::PathBuf::from("dl").join("big.iso"),
            crate::model::Category::General,
        );
        (i.size, i.downloaded, i.status) = (size, downloaded, status);
        i
    }

    /// A row says how much of how much has come, or only how much without a size (no share of
    /// it, no bar's fill); a stopped one has no speed or time left, and its button resumes.
    #[test]
    fn a_row_says_what_is_known_of_its_download() {
        let known = row(&item(
            1,
            Some(4 * 1024 * 1024),
            1024 * 1024,
            Status::Stopped,
        ));
        assert_eq!(known.fraction, Some(0.25));
        assert_eq!(known.line, "25% · 1.000 MB of 4.000 MB");
        assert_eq!(known.status, Status::Stopped);
        assert_eq!(known.status_icon, crate::icons::StatusIcon::Paused);
        assert!(known.live.is_none() && !known.live_stream);
        let unknown = row(&item(2, None, 3 * 1024, Status::Stopped));
        assert_eq!(unknown.fraction, None);
        assert_eq!(unknown.line, "3.000 KB");
        assert_eq!(
            crate::progress::pause_button(known.status, known.live, false).0,
            "Resume"
        );
    }

    /// Paused from the panel, a download stays listed (with Resume) until it is resumed,
    /// cancelled or finished; running ones are listed without asking.
    #[test]
    fn a_download_paused_from_it_stays_listed() {
        let mut panel = Panel::new(None);
        let items = vec![
            item(1, Some(100), 10, Status::Stopped),
            item(2, Some(100), 100, Status::Complete),
        ];
        assert!(panel.rows(&items).is_empty());
        panel.paused(1);
        panel.paused(2);
        let ids: Vec<u64> = panel.rows(&items).iter().map(|r| r.id).collect();
        // Files Download Manager: a finished one stays listed too, saying Finished.
        assert_eq!(ids, [1, 2], "a finished one stays listed");
        panel.forget(1);
        panel.forget(2);
        assert!(panel.rows(&items).is_empty());
        // In the list's order, whichever was paused first: a row doesn't move under the pointer.
        let items = vec![
            item(1, Some(100), 10, Status::Stopped),
            item(2, Some(100), 20, Status::Stopped),
        ];
        panel.paused(2);
        panel.paused(1);
        let ids: Vec<u64> = panel.rows(&items).iter().map(|r| r.id).collect();
        assert_eq!(ids, [1, 2]);
    }

    /// The count under the list in every plural form a language has (Arabic has six).
    #[test]
    fn the_count_of_the_others_is_a_plural() {
        assert_eq!(more(1), "And 1 more");
        assert_eq!(more(12), "And 12 more");
    }
}
