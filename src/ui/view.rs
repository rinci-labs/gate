//! The layout of the window: header, headline, the profile list, the deck, the message
//! bar, and the sheets. Numbers come from `tokens`.

use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};

use super::tokens::*;
use super::{
    AMBER, BLACK, DIM, Deck, FAINT, Field, Form, Hit, ICON_CHECK, ICON_CLOSE, ICON_MORE, ICON_SETTINGS, INK, INK_2, Logo, PAPER, Prompt, PromptState,
    RED, Renderer, SIGNAL, Scene, Sheet, Style, Tone, WHITE, blend, rect, with_alpha,
};
use crate::checks::{Level, Verdict};
use crate::engine::{HISTORY, Snapshot, Traffic};
use crate::vpn::{Kind, Profile, State};

/// Height of a line of each text size, so rows of text stack on one rhythm.
const LINE_CAPTION: f32 = 16.0;
const LINE_BODY: f32 = 18.0;
const LINE_LABEL: f32 = 20.0;
const LINE_TITLE: f32 = 24.0;
const LINE_HERO: f32 = 30.0;
/// Radius of a status dot, and the space it takes at the start of a line.
const DOT: f32 = 4.0;
const DOT_LEAD: f32 = 18.0;
/// Width of the Connect / Disconnect button, so every row's button lines up.
const TOGGLE_W: f32 = 96.0;
/// Space left and right of a button's label.
const BUTTON_PAD: f32 = 14.0;
/// Widest a paragraph in the empty list runs, so its lines stay short enough to read.
const EMPTY_W: f32 = 380.0;
/// Shortest a scroll thumb gets.
const THUMB_MIN: f32 = 28.0;
/// Room a profile's name always keeps; its statistics are left out of a row narrower than that.
const NAME_MIN: f32 = 132.0;
/// The chart on the Statistics page: its height, and how much of that is for what was received.
const CHART_H: f32 = 48.0;
const CHART_DOWN: f32 = 30.0;
/// The lowest speed the top of a chart stands for, so that a few stray bytes on an idle
/// connection do not look like a busy one.
const CHART_FLOOR: u32 = 8 * 1024;
/// Width of the names in the Statistics page's facts.
const FACT_NAME_W: f32 = 72.0;
/// Space around a question in its own window.
const PROMPT_PAD: f32 = 20.0;
/// Space inside the box that lists what a question is about.
const PROMPT_BOX_PAD: f32 = 12.0;
/// Width of the names in that box, when its lines have names.
const PROMPT_NAME_W: f32 = 76.0;
/// Narrowest the two answer buttons get, so a short verb is still an easy target.
const PROMPT_BUTTON_W: f32 = 84.0;
/// How far the keyboard-focus ring stands off its button.
const FOCUS_GAP: f32 = 2.0;

/// What a button says and does, apart from where it is.
#[derive(Clone, Copy)]
struct Button<'a> {
    label: &'a str,
    style: Style,
    hit: Hit,
    /// A button that cannot be used yet is dimmed and not clickable.
    enabled: bool,
}

/// A byte count the way Windows writes one: "0 B", "310 KB", "2.3 MB", "1.5 GB".
fn bytes(n: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if n < 1024 {
        return format!("{n} B");
    }
    let (mut value, mut unit) = (n as f64 / 1024.0, 0);
    // From 1000 up the next unit reads better: "1.0 MB", not "1004 KB".
    while value >= 1000.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if value < 9.95 { format!("{value:.1} {}", UNITS[unit]) } else { format!("{value:.0} {}", UNITS[unit]) }
}

/// A length of time in whole minutes, in words: "under a minute", "12 min", "1 h 12 min".
fn span(minutes: u64) -> String {
    match (minutes / 1440, minutes % 1440 / 60, minutes % 60) {
        (0, 0, 0) => "under a minute".into(),
        (0, 0, m) => format!("{m} min"),
        (0, h, 0) => format!("{h} h"),
        (0, h, m) => format!("{h} h {m} min"),
        (d, h, _) => format!("{d} d {h} h"),
    }
}

/// A connected profile's speed right now, down then up.
fn speeds(t: &Traffic) -> String {
    format!("↓ {}/s   ↑ {}/s", bytes(t.down), bytes(t.up))
}

/// A connection's facts for the Statistics page, as names and values. An adapter that has no
/// address or DNS server of its own simply has no such line.
fn facts(t: &Traffic) -> Vec<(&'static str, String)> {
    let mut out = vec![
        ("Received", bytes(t.received)),
        ("Sent", bytes(t.sent)),
        ("Connected", span(t.minutes)),
        ("Fastest", format!("↓ {}/s   ↑ {}/s", bytes(t.peak_down), bytes(t.peak_up))),
    ];
    for (name, value) in [("Address", &t.address), ("DNS", &t.dns)] {
        if !value.is_empty() {
            out.push((name, value.clone()));
        }
    }
    if t.mtu > 0 {
        out.push(("Packet size", format!("up to {} bytes", t.mtu)));
    }
    out
}

/// The wordmark of `@rinci/brand` (`assets/logo-text.svg`) as the rectangles its one path is
/// made of, in the file's own units: r, the dot and stem of i, n, c, and the second i.
const LOGO_SIZE: (f32, f32) = (1277.58, 455.817);
const LOGO: [[f32; 4]; 12] = [
    [0.0, 0.0, 101.393, 455.817],
    [0.0, 0.0, 265.881, 101.393],
    [313.922, 0.0, 415.315, 101.393],
    [313.922, 151.827, 415.315, 455.817],
    [467.417, 151.992, 568.81, 455.817],
    [467.417, 151.992, 772.756, 253.385],
    [671.363, 151.992, 772.756, 455.817],
    [820.746, 151.147, 922.139, 455.817],
    [820.746, 151.147, 1125.919, 252.54],
    [820.746, 354.424, 1125.919, 455.817],
    [1176.187, 0.0, 1277.58, 101.393],
    [1176.187, 151.827, 1277.58, 455.817],
];

/// A whole-number hash to [0, 1), the same as `hash` in `@rinci/brand`, so a block that is in at
/// one step of the entrance there is in here.
fn grain(x: i32, y: i32, z: i32) -> f32 {
    let mixed = x.wrapping_mul(374_761_393).wrapping_add(y.wrapping_mul(668_265_263)).wrapping_add(z.wrapping_mul(1_442_695_041));
    let mixed = (mixed ^ (mixed as u32 >> 13) as i32).wrapping_mul(1_274_126_177);
    (mixed ^ (mixed as u32 >> 16) as i32) as u32 as f32 / 4_294_967_296.0
}

/// How many findings want a look, in words and in the colour of the worst. Nothing when none do.
fn findings(snap: &Snapshot) -> Option<(D2D1_COLOR_F, String)> {
    let worst = snap.checks.iter().map(|c| c.level).max().filter(|worst| *worst >= Level::Warn)?;
    let summary = match snap.checks.iter().filter(|c| c.level >= Level::Warn).count() {
        1 => "1 thing to look at".into(),
        count => format!("{count} things to look at"),
    };
    Some((level_color(worst), summary))
}

fn level_color(level: Level) -> D2D1_COLOR_F {
    match level {
        Level::Ok => SIGNAL,
        Level::Info => DIM,
        Level::Warn => AMBER,
        Level::Bad => RED,
    }
}

fn verdict_color(verdict: Verdict) -> D2D1_COLOR_F {
    match verdict {
        Verdict::Covered => SIGNAL,
        Verdict::Leaking => RED,
        Verdict::Split | Verdict::Open => AMBER,
    }
}

/// What a profile's second line says, and in which colour.
fn status(p: &Profile) -> (D2D1_COLOR_F, String) {
    match &p.state {
        State::On => (SIGNAL, "Connected".into()),
        State::Busy => (AMBER, "Connecting".into()),
        State::Login => (AMBER, "Needs a sign-in".into()),
        State::Failed(why) => (RED, why.clone()),
        State::Off if p.locked => (DIM, format!("{} · asks for an administrator once", p.detail)),
        State::Off => (DIM, p.detail.clone()),
    }
}

impl Renderer {
    pub(super) fn paint(&self, s: &Scene) {
        let (w, h) = self.size();
        // A large window keeps its content in the middle at a width that still reads as one
        // list, instead of stretching every row from edge to edge.
        let panel = s.snap.settings.panel;
        let width = (w - 2.0 * PAD).min(if panel { CONTENT_MAX } else { LIST_MAX });
        let l = ((w - width) / 2.0).floor();
        let r = l + width;
        self.hero(s, l, r);

        let top = HERO_H;
        let bar = self.bar_height(s, width + 2.0 * PAD);
        let bottom = if bar > 0.0 { h - PAD - bar - INSET } else { h - PAD };
        let deck = rect(r - SIDE_W, top, r, bottom);
        if panel {
            self.profiles(s, rect(l, top, deck.left - GUTTER, bottom));
            self.deck(s, deck);
        } else {
            // Without the deck the list has the whole width, and nothing there scrolls.
            self.profiles(s, rect(l, top, r, bottom));
            self.set_region(1, rect(r, top, r, top), top);
        }
        if bar > 0.0 {
            self.bar(s, rect(l, h - PAD - bar, r, h - PAD));
        }
        if let Some(sheet) = s.sheet {
            self.sheet(s, sheet, w, h);
        }
    }

    // --- headline --------------------------------------------------------------------------

    /// The one-line answer to "where does my traffic go", with the window's actions beside it,
    /// between `l` and `r`. The title bar already names the app, so there is no second brand row.
    fn hero(&self, s: &Scene, l: f32, r: f32) {
        let top = PAD;
        let cy = top + LINE_HERO / 2.0;
        let idle = s.snap.busy.is_none();
        // The three controls are one group: the same height, the same resting fill, the primary
        // one between the two quiet ones.
        let settings = rect(r - CONTROL_H, cy - CONTROL_H / 2.0, r, cy + CONTROL_H / 2.0);
        self.rounded(settings, RADIUS_CONTROL, self.tint(FILL_SUBTLE));
        self.icon_button(s, settings, ICON_SETTINGS, Hit::Settings, true);
        let add = Button { label: "Add VPN", style: Style::Primary, hit: Hit::Add, enabled: s.snap.ready };
        let mut right = self.button_ending(s, settings.left - TIGHT, cy, add);
        if s.snap.profiles.iter().any(Profile::active) {
            let all = Button { label: "Disconnect all", style: Style::Secondary, hit: Hit::DisconnectAll, enabled: idle };
            right = self.button_ending(s, right - TIGHT, cy, all);
        }

        let (tone, headline) = match s.snap.ready {
            true => (verdict_color(s.snap.verdict), s.snap.verdict.headline()),
            false => (FAINT, "Reading the current state"),
        };
        let text_left = l + DOT_LEAD + 4.0;
        self.circle(l + 5.0, cy + 1.0, 5.0, tone);
        self.text(headline, &self.fonts.hero, rect(text_left, top, right - INSET, top + LINE_HERO), PAPER);

        let mut line = match &s.snap.via {
            Some(via) if s.snap.ready => format!("Leaving through {via}"),
            _ if s.snap.ready => "No route to the internet".into(),
            _ => String::new(),
        };
        if let Some(outside) = &s.snap.outside {
            let warp = if outside.warp { ", through WARP" } else { "" };
            line += &format!(" · seen from outside as {} ({}){warp}", outside.ip, outside.country);
        }
        let second = top + LINE_HERO + 4.0;
        // Hiding the deck never hides a warning: what wants a look is said on the same line, in
        // its colour, and a click on it brings the deck back.
        let mut line_right = r;
        if let Some((tone, summary)) = findings(s.snap).filter(|_| !s.snap.settings.panel) {
            line += if line.is_empty() { "" } else { "  ·  " };
            // The warning has its room first; a long route gives way to it, not the other way.
            let width = self.text_width(&summary, &self.fonts.body).ceil() + 2.0;
            let x = text_left + self.text_width(&line, &self.fonts.body).ceil().min((r - text_left - width).max(0.0));
            let area = rect(x, second, x + width, second + LINE_BODY);
            self.text(&summary, &self.fonts.body, area, if s.hovered == Some(Hit::Panel) { PAPER } else { tone });
            // Like everything else that changes something, not while an action is in progress.
            if idle {
                self.hit(rect(area.left - 4.0, area.top - 4.0, area.right + 4.0, area.bottom + 4.0), Hit::Panel);
            }
            line_right = x;
        }
        self.text(&line, &self.fonts.body, rect(text_left, second, line_right, second + LINE_BODY), DIM);
    }

    // --- profiles --------------------------------------------------------------------------

    fn profiles(&self, s: &Scene, area: D2D_RECT_F) {
        let (l, r) = (area.left, area.right);
        let mut y = area.top - s.scroll[0];
        let mut sections = 0;
        self.push_clip(area);
        for kind in Kind::ALL {
            let rows: Vec<(usize, &Profile)> = s.snap.profiles.iter().enumerate().filter(|(_, p)| p.kind == kind).collect();
            // A VPN app that is installed but has no profile still gets its label, so it is clear
            // the app was found. Windows itself is always there, so it only shows with a profile.
            if rows.is_empty() && (kind == Kind::Windows || !s.snap.installed.contains(&kind)) {
                continue;
            }
            sections += 1;
            self.text(kind.label(), &self.fonts.caption, rect(l, y, r, y + LINE_CAPTION), DIM);
            y += LINE_CAPTION + TIGHT;
            if rows.is_empty() {
                self.text("No profiles yet", &self.fonts.body, rect(l, y, r, y + LINE_BODY), DIM);
                y += LINE_BODY + ROW_GAP;
            }
            for (index, p) in rows {
                self.profile(s, rect(l, y, r, y + ROW_H), index, p);
                y += ROW_H + ROW_GAP;
            }
            y += SECTION_GAP - ROW_GAP;
        }
        if s.snap.ready && sections == 0 {
            self.text("No VPN on this PC yet", &self.fonts.label, rect(l, y, r, y + LINE_LABEL), PAPER);
            let hint = "Install Cloudflare WARP, WireGuard, or Tailscale, or set up a VPN in Windows Settings. It shows up here once it exists.";
            y = self.paragraph(hint, DIM, l, r.min(l + EMPTY_W), y + LINE_LABEL + 4.0);
        }
        self.pop_clip();
        // The gap under the last group is not content to scroll to.
        let end = y - SECTION_GAP + s.scroll[0];
        self.set_region(0, area, end);
        self.scroll_thumb(0, area.right + GUTTER / 2.0, s.scroll[0]);
        // A short list in a tall window leaves a field of nothing; the wordmark stands in it.
        if area.bottom - end >= LOGO_ROOM {
            self.logo(s, rect(l, end, r, area.bottom));
        }
    }

    /// The RINCI wordmark in the middle of `room`, drawn as `@rinci/brand` draws its pixel logo:
    /// clean and in the text colour at rest, and on the way there as blocks that get finer, a
    /// few of them flashing in the accent.
    fn logo(&self, s: &Scene, room: D2D_RECT_F) {
        let scale = LOGO_H / LOGO_SIZE.1;
        let (w, h) = ((LOGO_SIZE.0 * scale).round(), LOGO_H);
        let x0 = ((room.left + room.right - w) / 2.0).round();
        let y0 = ((room.top + room.bottom - h) / 2.0).round();
        self.hit(rect(x0, y0, x0 + w, y0 + h), Hit::Logo);
        let Logo::Blocks { size, fill, salt } = s.logo else {
            for [left, top, right, bottom] in LOGO {
                let edge = |at: f32| (at * scale).round();
                self.fill(rect(x0 + edge(left), y0 + edge(top), x0 + edge(right), y0 + edge(bottom)), PAPER);
            }
            return;
        };
        self.moving.set(true);
        let size = (h * size).round().max(2.0);
        // A hairline between the coarse blocks, so they read as pixels and not as blur.
        let gap = if size >= 10.0 { (size * 0.08).round().max(1.0) } else { 0.0 };
        let quarter = size / 4.0;
        let covered = |x: f32, y: f32| {
            let (u, v) = (x / scale, y / scale);
            LOGO.iter().any(|&[left, top, right, bottom]| u >= left && u < right && v >= top && v < bottom)
        };
        for row in 0..(h / size).ceil() as i32 {
            for column in 0..(w / size).ceil() as i32 {
                let (x, y) = (column as f32 * size, row as f32 * size);
                // Four samples a block, so the thin strokes survive the coarse steps.
                let samples = [(quarter, quarter), (3.0 * quarter, quarter), (quarter, 3.0 * quarter), (3.0 * quarter, 3.0 * quarter)];
                if samples.iter().filter(|&&(dx, dy)| covered(x + dx, y + dy)).count() < 2 {
                    continue;
                }
                let roll = grain(column, row, salt);
                if roll > fill {
                    continue;
                }
                // The blocks that only just made it in arrive in the accent.
                let flash = fill < 1.0 && roll > fill - 0.06;
                self.fill(rect(x0 + x, y0 + y, x0 + x + size - gap, y0 + y + size - gap), if flash { SIGNAL } else { PAPER });
            }
        }
    }

    fn profile(&self, s: &Scene, area: D2D_RECT_F, index: usize, p: &Profile) {
        let hovered = matches!(s.hovered, Some(Hit::Row(i) | Hit::Toggle(i) | Hit::More(i)) if i == index);
        self.rounded(area, RADIUS_ROW, self.tint(if hovered { FILL_SUBTLE } else { FILL_GHOST }));
        if p.state == State::On {
            self.outline(area, RADIUS_ROW, with_alpha(SIGNAL, 0.38));
        }
        self.hit(area, Hit::Row(index));

        let cy = (area.top + area.bottom) / 2.0;
        let idle = s.snap.busy.is_none();
        let more = rect(area.right - INSET + 4.0 - CONTROL_H, cy - CONTROL_H / 2.0, area.right - INSET + 4.0, cy + CONTROL_H / 2.0);
        self.icon_button(s, more, ICON_MORE, Hit::More(index), idle);
        let toggle = rect(more.left - TIGHT / 2.0 - TOGGLE_W, more.top, more.left - TIGHT / 2.0, more.bottom);
        let label = if p.active() { "Disconnect" } else { "Connect" };
        self.button(s, toggle, Button { label, style: Style::Secondary, hit: Hit::Toggle(index), enabled: idle });

        let (tone, second) = status(p);
        let dot = if matches!(p.state, State::Off) { FAINT } else { tone };
        self.circle(area.left + INSET + DOT, cy, DOT, dot);
        let mut text = (area.left + INSET + DOT_LEAD + 2.0, toggle.left - INSET);
        let first = cy - (LINE_LABEL + LINE_CAPTION) / 2.0;
        let lines = [(first, LINE_LABEL), (first + LINE_LABEL, LINE_CAPTION)];
        if let Some(traffic) = s.snap.traffic.get(index).and_then(Option::as_ref) {
            // One quiet line just before the button; the rest is on the Statistics page.
            let speed = speeds(traffic);
            let width = self.text_width(&speed, &self.fonts.caption).ceil();
            if text.1 - width - INSET >= text.0 + NAME_MIN {
                self.text(&speed, &self.fonts.caption, rect(text.1 - width, cy - LINE_CAPTION / 2.0, text.1, cy + LINE_CAPTION / 2.0), DIM);
                text.1 -= width + INSET;
            }
        }
        self.text(&p.name, &self.fonts.label, rect(text.0, lines[0].0, text.1, lines[0].0 + lines[0].1), PAPER);
        self.text(&second, &self.fonts.caption, rect(text.0, lines[1].0, text.1, lines[1].0 + lines[1].1), tone);
    }

    // --- the deck: security and statistics --------------------------------------------------

    /// The deck is as tall as its content, up to the space it is given.
    fn deck(&self, s: &Scene, space: D2D_RECT_F) {
        // Laid out once without drawing, to learn the height.
        self.measuring.set(true);
        let content = self.deck_content(s, space, 0.0);
        self.measuring.set(false);

        let area = rect(space.left, space.top, space.right, content.min(space.bottom));
        self.rounded(area, RADIUS_CARD, self.tint(FILL_GHOST));
        self.outline(area, RADIUS_CARD, self.tint(HAIRLINE));
        self.deck_content(s, area, s.scroll[1]);
    }

    /// Draws the deck's two page names and the page that is open, inside `area` and scrolled by
    /// `scroll`. Returns where the unscrolled content ends.
    fn deck_content(&self, s: &Scene, area: D2D_RECT_F, scroll: f32) -> f32 {
        let y = area.top + INSET - 2.0;
        let mut x = area.left + INSET;
        for (page, name) in [(Deck::Security, "Security"), (Deck::Statistics, "Statistics")] {
            let width = self.text_width(name, &self.fonts.label).ceil();
            let open = s.deck == page;
            let lit = open || s.hovered == Some(Hit::Deck(page));
            self.text(name, &self.fonts.label, rect(x, y, x + width + 2.0, y + LINE_LABEL), if lit { PAPER } else { DIM });
            if open {
                self.rounded(rect(x, y + LINE_LABEL + 3.0, x + width, y + LINE_LABEL + 5.0), 1.0, SIGNAL);
            } else {
                self.hit(rect(x - TIGHT, area.top, x + width + TIGHT, y + LINE_LABEL + TIGHT), Hit::Deck(page));
            }
            x += width + INSET;
        }
        let (side, cy) = (CONTROL_H, y + LINE_LABEL / 2.0);
        let idle = s.snap.busy.is_none();
        self.icon_button(s, rect(area.right - TIGHT - side, cy - side / 2.0, area.right - TIGHT, cy + side / 2.0), ICON_CLOSE, Hit::Panel, idle);
        let y = y + LINE_LABEL + TIGHT + 2.0;
        match s.deck {
            Deck::Security => self.security_page(s, area, y, scroll),
            Deck::Statistics => self.statistics_page(s, area, y, scroll),
        }
    }

    /// Every connected VPN's speed, a chart of its last two minutes, and its facts.
    fn statistics_page(&self, s: &Scene, area: D2D_RECT_F, mut y: f32, scroll: f32) -> f32 {
        let (l, r) = (area.left + INSET, area.right - INSET);
        let connected: Vec<_> = s.snap.profiles.iter().zip(&s.snap.traffic).filter_map(|(p, t)| Some((p, t.as_ref()?))).collect();
        let summary = match connected.len() {
            _ if !s.snap.ready => String::new(),
            0 => "No VPN is connected".into(),
            1 => "1 VPN connected".into(),
            n => format!("{n} VPNs connected"),
        };
        self.text(&summary, &self.fonts.caption, rect(l, y, r, y + LINE_CAPTION), DIM);
        y += LINE_CAPTION + INSET - 4.0;

        let body = rect(area.left, y, area.right, area.bottom);
        let mut y = body.top - scroll;
        self.push_clip(rect(body.left, body.top, body.right, body.bottom - 1.0));
        for (p, t) in connected {
            self.circle(l + DOT, y + LINE_BODY / 2.0, DOT - 0.5, SIGNAL);
            let kind = self.text_width(p.kind.label(), &self.fonts.caption).ceil();
            self.text(&p.name, &self.fonts.body, rect(l + DOT_LEAD, y, r - kind - TIGHT, y + LINE_BODY), PAPER);
            self.text(p.kind.label(), &self.fonts.caption, rect(r - kind, y, r, y + LINE_BODY), DIM);
            y += LINE_BODY + TIGHT;

            let half = (l + r) / 2.0;
            self.text(&format!("↓ {}/s", bytes(t.down)), &self.fonts.label, rect(l, y, half, y + LINE_LABEL), PAPER);
            self.text(&format!("↑ {}/s", bytes(t.up)), &self.fonts.label, rect(half, y, r, y + LINE_LABEL), PAPER);
            y += LINE_LABEL + TIGHT;
            y = self.chart(&t.history, l, r, y) + TIGHT;

            for (name, value) in facts(t) {
                let left = l + FACT_NAME_W;
                let height = self.text_height(&value, &self.fonts.caption_wrap, r - left).max(LINE_CAPTION);
                self.text(name, &self.fonts.caption, rect(l, y, left - TIGHT, y + LINE_CAPTION), DIM);
                self.text(&value, &self.fonts.caption_wrap, rect(left, y, r, y + height), PAPER);
                y += height + 4.0;
            }
            y += INSET;
        }
        let note = match s.snap.traffic.iter().any(Option::is_some) {
            true => "Counted by Windows on each VPN's adapter, from when Gate began watching it. Nothing is saved or sent.",
            false => "Speed, data, and time connected show here while a VPN is on.",
        };
        if s.snap.ready {
            let height = self.text_height(note, &self.fonts.caption_wrap, r - l);
            self.text(note, &self.fonts.caption_wrap, rect(l, y, r, y + height), DIM);
            y += height + INSET;
        }
        self.pop_clip();
        self.set_region(1, body, y + scroll);
        self.scroll_thumb(1, area.right - 5.0, scroll);
        y + scroll
    }

    /// Two minutes of speed as thin bars, newest at the right: what was received stands on the
    /// line, what was sent hangs under it, both to one scale. Returns where the chart ends.
    fn chart(&self, history: &[(u32, u32)], l: f32, r: f32, y: f32) -> f32 {
        let line = y + CHART_DOWN;
        self.fill(rect(l, line, r, line + 1.0), self.tint(HAIRLINE));
        let top = history.iter().map(|&(down, up)| down.max(up)).max().unwrap_or(0).max(CHART_FLOOR) as f32;
        let slot = (r - l) / HISTORY as f32;
        // The newest reading is always in the last slot, so a young connection grows from the right.
        let first = HISTORY - history.len().min(HISTORY);
        for (at, &(down, up)) in history.iter().rev().take(HISTORY).rev().enumerate() {
            let left = (l + (first + at) as f32 * slot).round();
            let bar = |value: u32, room: f32| if value == 0 { 0.0 } else { (value as f32 / top * room).max(1.0) };
            let (above, below) = (bar(down, CHART_DOWN), bar(up, CHART_H - CHART_DOWN - 1.0));
            self.fill(rect(left, line - above, left + slot - 1.5, line), with_alpha(SIGNAL, 0.85));
            self.fill(rect(left, line + 1.0, left + slot - 1.5, line + 1.0 + below), self.tint(FILL_STRONG * 2.0));
        }
        let scale = format!("Last 2 minutes, to a scale of {}/s", bytes(top as u64));
        self.text(&scale, &self.fonts.caption, rect(l, y + CHART_H + 2.0, r, y + CHART_H + 2.0 + LINE_CAPTION), DIM);
        y + CHART_H + 2.0 + LINE_CAPTION
    }

    /// The findings about where traffic goes and what can be trusted, with the two actions.
    fn security_page(&self, s: &Scene, area: D2D_RECT_F, mut y: f32, scroll: f32) -> f32 {
        let (l, r) = (area.left + INSET, area.right - INSET);
        let checks = &s.snap.checks;
        let (tone, summary) = match findings(s.snap) {
            _ if !s.snap.ready => (DIM, String::new()),
            None => (DIM, "Nothing needs attention".into()),
            Some(found) => found,
        };
        self.text(&summary, &self.fonts.caption, rect(l, y, r, y + LINE_CAPTION), tone);
        y += LINE_CAPTION + INSET - 4.0;

        let body = rect(area.left, y, area.right, area.bottom);
        let text_left = l + DOT_LEAD;
        let mut y = body.top - scroll;
        // One DIP short of the deck, so scrolled text never covers its bottom edge.
        self.push_clip(rect(body.left, body.top, body.right, body.bottom - 1.0));
        for check in checks {
            self.circle(l + DOT, y + LINE_BODY / 2.0, DOT - 0.5, level_color(check.level));
            self.text(check.title, &self.fonts.body, rect(text_left, y, r, y + LINE_BODY), PAPER);
            let title = self.text_width(check.title, &self.fonts.body).ceil();
            let short = self.text_width(&check.detail, &self.fonts.caption).ceil();
            // A finding that is fine and short is one line. One that wants a look, or has more
            // to say, keeps its detail on lines of its own.
            if check.level < Level::Warn && title + INSET + short <= r - text_left {
                self.text(&check.detail, &self.fonts.caption, rect(r - short, y, r, y + LINE_BODY), DIM);
                y += LINE_BODY + TIGHT;
            } else {
                let detail = self.text_height(&check.detail, &self.fonts.caption_wrap, r - text_left);
                self.text(&check.detail, &self.fonts.caption_wrap, rect(text_left, y + LINE_BODY, r, y + LINE_BODY + detail), DIM);
                y += LINE_BODY + detail + TIGHT + 2.0;
            }
        }
        if s.snap.ready {
            y += 4.0;
            let cy = y + CONTROL_H / 2.0;
            let idle = s.snap.busy.is_none();
            let right = self.button_starting(s, l, cy, Button { label: "Check public IP", style: Style::Secondary, hit: Hit::CheckOutside, enabled: idle });
            if !s.installed_copy {
                self.button_starting(s, right + TIGHT, cy, Button { label: "Install", style: Style::Secondary, hit: Hit::Install, enabled: idle });
            }
            y += CONTROL_H + INSET;
        } else {
            y += INSET - 12.0;
        }
        self.pop_clip();
        self.set_region(1, body, y + scroll);
        self.scroll_thumb(1, area.right - 5.0, scroll);
        y + scroll
    }

    /// A thin thumb at `x` beside a scrolling region that does not fit, showing where in it the
    /// view is.
    fn scroll_thumb(&self, region: usize, x: f32, scroll: f32) {
        let super::Region { area, overflow } = self.regions.get()[region];
        let height = area.bottom - area.top;
        if self.measuring.get() || overflow <= 0.0 || height <= 0.0 {
            return;
        }
        let thumb = (height * height / (height + overflow)).max(THUMB_MIN);
        let top = area.top + (height - thumb) * (scroll / overflow).clamp(0.0, 1.0);
        self.rounded(rect(x - 1.5, top + 2.0, x + 1.5, top + thumb - 2.0), 1.5, self.tint(FILL_STRONG));
    }

    // --- message bar -----------------------------------------------------------------------

    /// Space the bar's text gets, beside its dot and its Dismiss button.
    fn bar_text_width(&self, s: &Scene, w: f32) -> f32 {
        let dismiss = if s.snap.busy.is_some() { 0.0 } else { 80.0 };
        w - 2.0 * PAD - 2.0 * INSET - DOT_LEAD - 8.0 - dismiss
    }

    fn bar_text<'a>(&self, s: &'a Scene) -> Option<&'a str> {
        s.snap.busy.as_deref().or(s.snap.notice.as_ref().map(|n| n.text.as_str()))
    }

    fn bar_height(&self, s: &Scene, w: f32) -> f32 {
        match self.bar_text(s) {
            Some(text) => (self.text_height(text, &self.fonts.body_wrap, self.bar_text_width(s, w)) + 22.0).max(40.0),
            None => 0.0,
        }
    }

    fn bar(&self, s: &Scene, area: D2D_RECT_F) {
        let Some(text) = self.bar_text(s) else { return };
        let busy = s.snap.busy.is_some();
        let tone = match &s.snap.notice {
            _ if busy => PAPER,
            Some(notice) if notice.error => RED,
            _ => SIGNAL,
        };
        self.rounded(area, RADIUS_ROW, blend(INK_2, tone, 0.10));
        self.outline(area, RADIUS_ROW, with_alpha(tone, if busy { HAIRLINE } else { 0.38 }));

        let (l, lead) = (area.left + INSET, area.top + 11.0 + LINE_BODY / 2.0);
        if busy {
            // Three dots taking turns, the same "working" sign wherever something takes time.
            for i in 0..3 {
                let phase = (s.time * 1.6 - i as f32 * 0.22).rem_euclid(1.0);
                let lit = 1.0 - (phase * 2.0 - 1.0).abs();
                self.circle(l + 2.0 + i as f32 * 7.0, lead, 2.0, with_alpha(PAPER, 0.25 + 0.75 * lit));
            }
        } else {
            self.circle(l + DOT, lead, DOT, tone);
        }
        let text_left = l + DOT_LEAD + 8.0;
        let width = self.bar_text_width(s, area.right + PAD);
        self.text(text, &self.fonts.body_wrap, rect(text_left, area.top + 11.0, text_left + width, area.bottom - 11.0), PAPER);
        if !busy {
            self.button_ending(s, area.right - TIGHT, area.top + 20.0, Button { label: "Dismiss", style: Style::Ghost, hit: Hit::Dismiss, enabled: true });
        }
    }

    // --- sheets ----------------------------------------------------------------------------

    fn sheet(&self, s: &Scene, sheet: &Sheet, w: f32, h: f32) {
        let window = rect(0.0, 0.0, w, h);
        self.fill(window, with_alpha(BLACK, SCRIM));
        // Nothing under the sheet can be clicked.
        self.hits.borrow_mut().clear();
        self.hit(window, Hit::Scrim);

        // Laid out once without drawing, to learn the height.
        self.measuring.set(true);
        let height = self.sheet_body(s, sheet, 0.0, 0.0);
        self.measuring.set(false);

        let left = ((w - SHEET_W) / 2.0).round();
        let top = ((h - height) / 2.0).max(INSET).round();
        let card = rect(left, top, left + SHEET_W, top + height);
        self.rounded(card, RADIUS_CARD, INK_2);
        self.outline(card, RADIUS_CARD, self.tint(FILL_STRONG));
        self.hit(card, Hit::SheetBody);
        self.sheet_body(s, sheet, left, top);
    }

    /// Draws the sheet's content from (`x`, `top`) and returns its height.
    fn sheet_body(&self, s: &Scene, sheet: &Sheet, x: f32, top: f32) -> f32 {
        let pad = INSET + 4.0;
        let (l, r) = (x + pad, x + SHEET_W - pad);
        let y = top + pad;
        let bottom = match sheet {
            Sheet::Add(form) => self.add_sheet(s, form, l, r, y),
            Sheet::Remove(profile) => self.remove_sheet(s, profile, l, r, y),
        };
        bottom + pad - top
    }

    fn sheet_title(&self, s: &Scene, title: &str, l: f32, r: f32, y: f32) -> f32 {
        self.text(title, &self.fonts.title, rect(l, y, r - CONTROL_H - TIGHT, y + LINE_TITLE), PAPER);
        let close = rect(r - CONTROL_H + 6.0, y - 2.0, r + 6.0, y - 2.0 + CONTROL_H);
        self.icon_button(s, close, ICON_CLOSE, Hit::Close, true);
        y + LINE_TITLE
    }

    /// A paragraph in the secondary colour. Returns where it ends.
    fn paragraph(&self, text: &str, color: D2D1_COLOR_F, l: f32, r: f32, y: f32) -> f32 {
        let height = self.text_height(text, &self.fonts.body_wrap, r - l);
        self.text(text, &self.fonts.body_wrap, rect(l, y, r, y + height), color);
        y + height
    }

    /// Cancel and the sheet's one action, at the right. Returns where they end.
    fn sheet_actions(&self, s: &Scene, r: f32, y: f32, action: Option<Button>) -> f32 {
        let cy = y + CONTROL_H / 2.0;
        let left = match action {
            Some(action) => self.button_ending(s, r, cy, action) - TIGHT,
            None => r,
        };
        let label = if action.is_some() { "Cancel" } else { "Close" };
        self.button_ending(s, left, cy, Button { label, style: Style::Ghost, hit: Hit::Close, enabled: true });
        y + CONTROL_H
    }

    fn add_sheet(&self, s: &Scene, form: &Form, l: f32, r: f32, y: f32) -> f32 {
        let mut y = self.sheet_title(s, "Add a VPN", l, r, y) + INSET - 2.0;
        y = self.tabs(s, form.kind, l, r, y) + INSET;

        let idle = s.snap.busy.is_none();
        let mut action = None;
        if !s.snap.installed.contains(&form.kind) {
            y = self.paragraph(&format!("Install the {} app first, then add it here.", form.kind.label()), DIM, l, r, y);
        } else {
            match form.kind {
                Kind::Warp => {
                    let hint = "Each Zero Trust organization keeps its own sign-in, so switching between them does not ask you to sign in again.";
                    y = self.paragraph(hint, DIM, l, r, y) + INSET - 2.0;
                    y = self.field(s, form, Field::Org, ("Team name", "the first part of <team>.cloudflareaccess.com"), (l, r), y);
                    y = self.field(s, form, Field::Label, ("Name in the list", "Office"), (l, r), y);
                    let note = "The WARP account in use now joins the list, and may ask you to sign in once more.";
                    let height = self.text_height(note, &self.fonts.caption_wrap, r - l);
                    self.text(note, &self.fonts.caption_wrap, rect(l, y, r, y + height), DIM);
                    y += height;
                    action = Some(Button { label: "Add account", style: Style::Primary, hit: Hit::Submit, enabled: idle });
                }
                Kind::WireGuard => {
                    let hint = "Choose a .conf file, or drop one on this window. WireGuard stores it encrypted; Rinci Gate never keeps the key.";
                    y = self.paragraph(hint, DIM, l, r, y) + INSET - 4.0;
                    let label = if form.tunnel.is_some() { "Choose another file" } else { "Choose a file" };
                    self.button_starting(s, l, y + CONTROL_H / 2.0, Button { label, style: Style::Secondary, hit: Hit::Pick, enabled: true });
                    y += CONTROL_H;
                    if let Some(tunnel) = &form.tunnel {
                        y += INSET - 2.0;
                        for (key, value) in &tunnel.summary {
                            self.text(key, &self.fonts.caption, rect(l, y, l + 64.0, y + LINE_BODY), DIM);
                            self.text(value, &self.fonts.body, rect(l + 64.0, y, r, y + LINE_BODY), PAPER);
                            y += LINE_BODY + 2.0;
                        }
                        y += INSET - 6.0;
                        y = self.field(s, form, Field::TunnelName, ("Tunnel name", "office"), (l, r), y);
                        let label = "Delete the original file; its key is not encrypted";
                        y = self.checkbox(s, form.delete_source, label, Hit::DeleteSource, (l, r), y);
                    }
                    let enabled = idle && form.tunnel.is_some();
                    action = Some(Button { label: "Add tunnel", style: Style::Primary, hit: Hit::Submit, enabled });
                }
                Kind::Tailscale => {
                    let hint = "Accounts that are already signed in stay. Signing in happens in the browser; no password passes through Rinci Gate.";
                    y = self.paragraph(hint, DIM, l, r, y);
                    action = Some(Button { label: "Sign in", style: Style::Primary, hit: Hit::Submit, enabled: idle });
                }
                Kind::Windows => {
                    let hint = "IKEv2, SSTP, L2TP, and PPTP connections are made in Windows Settings. They then show up here.";
                    y = self.paragraph(hint, DIM, l, r, y);
                    action = Some(Button { label: "Open Windows Settings", style: Style::Secondary, hit: Hit::Submit, enabled: true });
                }
            }
        }
        if let Some(error) = &form.error {
            y = self.paragraph(error, RED, l, r, y + TIGHT + 2.0);
        }
        self.sheet_actions(s, r, y + INSET + 2.0, action)
    }

    fn remove_sheet(&self, s: &Scene, p: &Profile, l: f32, r: f32, y: f32) -> f32 {
        let mut y = self.sheet_title(s, &format!("Remove {}?", p.name), l, r, y) + TIGHT + 2.0;
        let consequence = match p.kind {
            Kind::WireGuard => "Its encrypted config is deleted from this PC and cannot be brought back. Windows will ask for an administrator.",
            Kind::Tailscale => "This PC signs out of that account. Using it again takes a new sign-in.",
            _ => "The account leaves the list. Using it again takes a new sign-in. Windows will ask for an administrator.",
        };
        y = self.paragraph(consequence, DIM, l, r, y);
        let remove = Button { label: "Remove", style: Style::Danger, hit: Hit::ConfirmRemove, enabled: s.snap.busy.is_none() };
        self.sheet_actions(s, r, y + INSET + 2.0, Some(remove))
    }

    // --- the administrator copy's question --------------------------------------------------

    /// A question filling its own window: what is asked, exactly what it touches, what saying
    /// yes means afterwards, and the two answers. Returns the height it needs.
    pub(super) fn prompt(&self, p: &Prompt, state: &PromptState) -> f32 {
        let (l, r) = (PROMPT_PAD, SHEET_W - PROMPT_PAD);
        let title = self.text_height(&p.title, &self.fonts.title_wrap, r - l);
        self.text(&p.title, &self.fonts.title_wrap, rect(l, PROMPT_PAD, r, PROMPT_PAD + title), PAPER);
        let mut y = PROMPT_PAD + title;
        if !p.lead.is_empty() {
            y = self.paragraph(&p.lead, DIM, l, r, y + TIGHT);
        }
        if !p.items.is_empty() {
            y = self.prompt_items(p, l, r, y + INSET);
        }
        if !p.note.is_empty() {
            let color = if p.tone == Tone::Caution { AMBER } else { DIM };
            y = self.paragraph(&p.note, color, l, r, y + INSET);
        }

        let top = y + PROMPT_PAD;
        let width = |label| self.button_width(label).max(PROMPT_BUTTON_W);
        let yes = rect(r - width(p.action), top, r, top + CONTROL_H);
        let no = rect(yes.left - TIGHT - width("Cancel"), top, yes.left - TIGHT, top + CONTROL_H);
        let style = if p.tone == Tone::Danger { Style::Danger } else { Style::Primary };
        let cancel = Button { label: "Cancel", style: Style::Secondary, hit: Hit::Close, enabled: true };
        self.button_in(no, cancel, state.hovered, state.pressed);
        self.button_in(yes, Button { label: p.action, style, hit: Hit::Submit, enabled: state.armed }, state.hovered, state.pressed);
        let focused = if state.action_focused { yes } else { no };
        let ring = rect(focused.left - FOCUS_GAP, focused.top - FOCUS_GAP, focused.right + FOCUS_GAP, focused.bottom + FOCUS_GAP);
        self.outline(ring, RADIUS_CONTROL + FOCUS_GAP, self.tint(FOCUS_RING));
        top + CONTROL_H + PROMPT_PAD
    }

    /// The box naming what the question touches. Every line is shown whole, wrapped rather than
    /// cut, because this is what the person is agreeing to. Returns where it ends.
    fn prompt_items(&self, p: &Prompt, l: f32, r: f32, y: f32) -> f32 {
        let named = p.items.iter().any(|(name, _)| !name.is_empty());
        let left = l + PROMPT_BOX_PAD + if named { PROMPT_NAME_W } else { 0.0 };
        let right = r - PROMPT_BOX_PAD;
        let heights: Vec<f32> =
            p.items.iter().map(|(_, value)| self.text_height(value, &self.fonts.body_wrap, right - left).max(LINE_BODY)).collect();
        let rows = heights.iter().sum::<f32>() + ROW_GAP * (heights.len() - 1) as f32;
        let frame = rect(l, y, r, y + rows + 2.0 * PROMPT_BOX_PAD);
        self.rounded(frame, RADIUS_ROW, self.tint(FILL_GHOST));
        self.outline(frame, RADIUS_ROW, self.tint(HAIRLINE));

        let mut top = y + PROMPT_BOX_PAD;
        for ((name, value), height) in p.items.iter().zip(heights) {
            if named {
                self.text(name, &self.fonts.caption, rect(l + PROMPT_BOX_PAD, top, left - TIGHT, top + LINE_BODY), DIM);
            }
            self.text(value, &self.fonts.body_wrap, rect(left, top, right, top + height), PAPER);
            top += height + ROW_GAP;
        }
        frame.bottom
    }

    // --- controls --------------------------------------------------------------------------

    fn button(&self, s: &Scene, area: D2D_RECT_F, button: Button) {
        self.button_in(area, button, s.hovered, s.pressed);
    }

    /// A button, given what the mouse is over and held on.
    fn button_in(&self, area: D2D_RECT_F, button: Button, over: Option<Hit>, held: Option<Hit>) {
        let Button { label, style, hit, enabled } = button;
        let hovered = enabled && over == Some(hit);
        let dim = |color| if enabled { color } else { with_alpha(color, DISABLED) };
        let (fill, text) = match style {
            Style::Primary => (Some(blend(SIGNAL, WHITE, if hovered { 0.14 } else { 0.0 })), INK),
            Style::Secondary => (Some(self.tint(if hovered { FILL_SOFT } else { FILL_SUBTLE })), PAPER),
            Style::Ghost => (hovered.then(|| self.tint(FILL_SUBTLE)), if hovered { PAPER } else { DIM }),
            Style::Danger => (Some(with_alpha(RED, if hovered { 0.24 } else { 0.14 })), RED),
        };
        if let Some(fill) = fill {
            self.rounded(area, RADIUS_CONTROL, dim(fill));
        }
        if hovered && held == Some(hit) {
            self.rounded(area, RADIUS_CONTROL, self.tint(FILL_PRESS));
        }
        self.text(label, &self.fonts.button, area, dim(text));
        if enabled {
            self.hit(area, hit);
        }
    }

    fn button_width(&self, label: &str) -> f32 {
        (self.text_width(label, &self.fonts.button) + 2.0 * BUTTON_PAD).ceil()
    }

    /// A button whose right edge is at `right`. Returns its left edge.
    fn button_ending(&self, s: &Scene, right: f32, cy: f32, button: Button) -> f32 {
        let left = right - self.button_width(button.label);
        self.button(s, rect(left, cy - CONTROL_H / 2.0, right, cy + CONTROL_H / 2.0), button);
        left
    }

    /// A button whose left edge is at `left`. Returns its right edge.
    fn button_starting(&self, s: &Scene, left: f32, cy: f32, button: Button) -> f32 {
        let right = left + self.button_width(button.label);
        self.button(s, rect(left, cy - CONTROL_H / 2.0, right, cy + CONTROL_H / 2.0), button);
        right
    }

    fn icon_button(&self, s: &Scene, area: D2D_RECT_F, icon: char, hit: Hit, enabled: bool) {
        let hovered = enabled && s.hovered == Some(hit);
        if hovered {
            let fill = if s.pressed == Some(hit) { FILL_SOFT + FILL_PRESS } else { FILL_SOFT };
            self.rounded(area, RADIUS_CONTROL, self.tint(fill));
        }
        let color = if hovered { PAPER } else { with_alpha(DIM, if enabled { 1.0 } else { DISABLED }) };
        self.glyph(icon, &self.fonts.icon, (area.left + area.right) / 2.0, (area.top + area.bottom) / 2.0, color);
        if enabled {
            self.hit(area, hit);
        }
    }

    /// One track with the current choice on a raised key. Returns where it ends.
    fn tabs(&self, s: &Scene, current: Kind, l: f32, r: f32, y: f32) -> f32 {
        let track = rect(l, y, r, y + CONTROL_H + 4.0);
        self.rounded(track, RADIUS_CONTROL + 2.0, self.tint(FILL_GHOST));
        self.outline(track, RADIUS_CONTROL + 2.0, self.tint(HAIRLINE));
        let width = (r - l - 4.0) / Kind::ALL.len() as f32;
        for (i, kind) in Kind::ALL.into_iter().enumerate() {
            let key = rect(l + 2.0 + i as f32 * width, y + 2.0, l + 2.0 + (i + 1) as f32 * width, track.bottom - 2.0);
            let hit = Hit::Tab(kind);
            if kind == current {
                self.rounded(key, RADIUS_CONTROL, self.tint(FILL_STRONG));
            }
            let lit = kind == current || s.hovered == Some(hit);
            self.text(kind.label(), &self.fonts.button, key, if lit { PAPER } else { DIM });
            self.hit(key, hit);
        }
        track.bottom
    }

    /// A labelled text box between `l` and `r`. Returns where the next thing goes.
    fn field(&self, s: &Scene, form: &Form, field: Field, (label, placeholder): (&str, &str), (l, r): (f32, f32), y: f32) -> f32 {
        self.text(label, &self.fonts.caption, rect(l, y, r, y + LINE_CAPTION), DIM);
        let area = rect(l, y + LINE_CAPTION + 4.0, r, y + LINE_CAPTION + 4.0 + FIELD_H);
        let value = match field {
            Field::Org => &form.org,
            Field::Label => &form.label,
            Field::TunnelName => &form.tunnel_name,
        };
        let hit = Hit::Field(field);
        let focused = form.focus == Some(field);
        self.rounded(area, RADIUS_CONTROL, with_alpha(BLACK, 0.35));
        let edge = match () {
            () if focused => SIGNAL,
            () if s.hovered == Some(hit) => self.tint(FILL_STRONG + HAIRLINE),
            () => self.tint(HAIRLINE + 0.04),
        };
        self.outline(area, RADIUS_CONTROL, edge);

        let inner = rect(area.left + 12.0, area.top, area.right - 12.0, area.bottom);
        let cy = (area.top + area.bottom) / 2.0;
        self.push_clip(inner);
        if focused {
            // The text is shifted so that the typed end, and the caret after it, stay in view.
            let width = self.text_width(value, &self.fonts.input);
            let start = if width > inner.right - inner.left - 2.0 { inner.right - 2.0 - width } else { inner.left };
            self.text(value, &self.fonts.input, rect(start, inner.top, start + width + 4.0, inner.bottom), PAPER);
            let caret = start + width + 1.0;
            self.fill(rect(caret, cy - 8.0, caret + 1.0, cy + 8.0), PAPER);
            if value.is_empty() {
                self.text(placeholder, &self.fonts.input, rect(caret + 5.0, inner.top, inner.right, inner.bottom), FAINT);
            }
        } else if value.is_empty() {
            self.text(placeholder, &self.fonts.body, inner, FAINT);
        } else {
            self.text(value, &self.fonts.body, inner, PAPER);
        }
        self.pop_clip();
        self.hit(area, hit);
        area.bottom + INSET - 4.0
    }

    /// A tick box with its label, between `l` and `r`. Returns where it ends.
    fn checkbox(&self, s: &Scene, checked: bool, label: &str, hit: Hit, (l, r): (f32, f32), y: f32) -> f32 {
        let cy = y + LINE_BODY / 2.0 + 1.0;
        let square = rect(l, cy - 8.0, l + 16.0, cy + 8.0);
        if checked {
            self.rounded(square, 4.0, SIGNAL);
            self.glyph(ICON_CHECK, &self.fonts.icon_small, l + 8.0, cy, INK);
        } else {
            self.rounded(square, 4.0, with_alpha(BLACK, 0.35));
            self.outline(square, 4.0, self.tint(if s.hovered == Some(hit) { FILL_STRONG + HAIRLINE } else { FILL_STRONG }));
        }
        let color = if s.hovered == Some(hit) { PAPER } else { DIM };
        self.text(label, &self.fonts.body, rect(l + 16.0 + TIGHT, cy - LINE_BODY / 2.0, r, cy + LINE_BODY / 2.0), color);
        self.hit(rect(l, cy - CONTROL_H / 2.0, r, cy + CONTROL_H / 2.0), hit);
        cy + LINE_BODY / 2.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_counts_read_like_windows_writes_them() {
        let cases = [(0, "0 B"), (1023, "1023 B"), (1024, "1.0 KB"), (310_000, "303 KB"), (1_023_000, "999 KB"), (1_024_000, "1.0 MB")];
        for (n, want) in cases {
            assert_eq!(bytes(n), want);
        }
        assert_eq!([bytes(2_400_000), bytes(10 << 20), bytes(1_600_000_000), bytes(u64::MAX)], ["2.3 MB", "10 MB", "1.5 GB", "16777216 TB"]);
    }

    #[test]
    fn times_are_told_in_the_largest_two_units() {
        let cases = [(0, "under a minute"), (1, "1 min"), (59, "59 min"), (60, "1 h"), (72, "1 h 12 min"), (1440, "1 d 0 h"), (3000, "2 d 2 h")];
        for (minutes, want) in cases {
            assert_eq!(span(minutes), want);
        }
    }

    #[test]
    fn the_grain_is_the_brands() {
        // Values printed by `hash` in @rinci/brand (src/core/motion.ts) for the same inputs.
        for ((x, y, z), want) in [((0, 0, 0), 0.0), ((1, 2, 3), 0.952769), ((7, 3, 8), 0.332619), ((40, 12, 5), 0.168347)] {
            assert!((grain(x, y, z) - want).abs() < 1e-5, "grain({x}, {y}, {z}) = {}", grain(x, y, z));
        }
    }

    #[test]
    fn statistics_say_speed_first_then_how_much_in_how_long() {
        let traffic = Traffic {
            down: 2_400_000,
            up: 310_000,
            received: 1_300_000_000,
            sent: 310_000_000,
            minutes: 72,
            peak_down: 8_500_000,
            address: "10.8.0.2".into(),
            mtu: 1420,
            ..Default::default()
        };
        assert_eq!(speeds(&traffic), "↓ 2.3 MB/s   ↑ 303 KB/s");
        let shown: Vec<String> = facts(&traffic).into_iter().map(|(name, value)| format!("{name}: {value}")).collect();
        // A tunnel without DNS servers of its own has no such line.
        assert_eq!(
            shown,
            ["Received: 1.2 GB", "Sent: 296 MB", "Connected: 1 h 12 min", "Fastest: ↓ 8.1 MB/s   ↑ 0 B/s", "Address: 10.8.0.2", "Packet size: up to 1420 bytes"]
        );
    }
}
