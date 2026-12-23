//! Renderer tests. Every scene is drawn into a bitmap, checked, and written to `target/preview`
//! as a PNG, so a change to the layout can be looked at without running the app.

use std::path::PathBuf;

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::Direct2D::{D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1CreateFactory, ID2D1Factory};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush,
    HBITMAP, HDC, HGDIOBJ, SelectObject,
};
use windows::core::Interface;

use super::tokens::{CONTENT_MAX, HERO_H, LIST_MAX, PAD, ROW_H, SHEET_W, WINDOW, WINDOW_MIN};
use super::{
    AMBER, DIM, Deck, Field, Form, Hit, INK, INK_2, Logo, PAPER, Prompt, PromptState, RED, Renderer, SIGNAL, Scene, Sheet, Tone,
    Tunnel, Typeface, target_properties,
};
use crate::checks::{Check, Level, Outside, Verdict};
use crate::engine::{Notice, Snapshot, Traffic};
use crate::shell::settings::Settings;
use crate::vpn::{Kind, Profile, State};

/// A bitmap in memory for Direct2D to draw into.
struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: *const u8,
    width: usize,
    height: usize,
}

impl Surface {
    fn new(width: usize, height: usize) -> Self {
        unsafe {
            let dc = CreateCompatibleDC(None);
            let header = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                // Negative: rows run top to bottom.
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let info = BITMAPINFO { bmiHeader: header, ..Default::default() };
            let bitmap = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).unwrap();
            let previous = SelectObject(dc, bitmap.into());
            Self { dc, bitmap, previous, bits: bits.cast(), width, height }
        }
    }

    /// The pixel at (x, y) as 0xRRGGBB.
    fn pixel(&self, x: usize, y: usize) -> u32 {
        let at = (y * self.width + x) * 4;
        let px = unsafe { std::slice::from_raw_parts(self.bits.add(at), 4) };
        u32::from_be_bytes([0, px[2], px[1], px[0]])
    }

    fn save(&self, name: &str) {
        let mut rgb = Vec::with_capacity(self.width * self.height * 3);
        for y in 0..self.height {
            for x in 0..self.width {
                rgb.extend_from_slice(&self.pixel(x, y).to_be_bytes()[1..]);
            }
        }
        let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target").join("preview");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(format!("{name}.png")), png(self.width, self.height, &rgb)).unwrap();
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// An RGB image as a PNG file. The data is stored, not compressed: this only has to be readable.
fn png(width: usize, height: usize, rgb: &[u8]) -> Vec<u8> {
    fn crc(bytes: &[u8]) -> u32 {
        let mut crc = !0u32;
        for &byte in bytes {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                crc = if crc & 1 == 1 { 0xEDB8_8320 ^ (crc >> 1) } else { crc >> 1 };
            }
        }
        !crc
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend((data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend(kind);
        out.extend(data);
        out.extend(crc(&out[start..]).to_be_bytes());
    }
    // Each row starts with its filter type (none).
    let mut rows = Vec::with_capacity((width * 3 + 1) * height);
    for row in rgb.chunks_exact(width * 3) {
        rows.push(0);
        rows.extend(row);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in &rows {
        a = (a + u32::from(byte)) % 65521;
        b = (b + a) % 65521;
    }
    let mut zlib = vec![0x78, 0x01];
    let mut blocks = rows.chunks(0xFFFF).peekable();
    while let Some(block) = blocks.next() {
        zlib.push(u8::from(blocks.peek().is_none()));
        zlib.extend((block.len() as u16).to_le_bytes());
        zlib.extend((!(block.len() as u16)).to_le_bytes());
        zlib.extend(block);
    }
    zlib.extend((b << 16 | a).to_be_bytes());

    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut header = Vec::new();
    header.extend((width as u32).to_be_bytes());
    header.extend((height as u32).to_be_bytes());
    header.extend([8, 2, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &header);
    chunk(&mut out, b"IDAT", &zlib);
    chunk(&mut out, b"IEND", &[]);
    out
}

/// A renderer drawing a window of `size` DIP into memory at `dpi`.
fn offscreen(size: (f32, f32), dpi: u32) -> (Renderer, Surface) {
    offscreen_with(size, dpi, Typeface::Installed)
}

fn offscreen_with(size: (f32, f32), dpi: u32, typeface: Typeface) -> (Renderer, Surface) {
    let scale = dpi as f32 / 96.0;
    let surface = Surface::new((size.0 * scale).round() as usize, (size.1 * scale).round() as usize);
    unsafe {
        let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).unwrap();
        let target = factory.CreateDCRenderTarget(&target_properties(dpi)).unwrap();
        target.BindDC(surface.dc, &RECT { left: 0, top: 0, right: surface.width as i32, bottom: surface.height as i32 }).unwrap();
        (Renderer::with_target(factory, target.cast().unwrap(), None, dpi, typeface).unwrap(), surface)
    }
}

fn profile(kind: Kind, name: &str, detail: &str, state: State) -> Profile {
    Profile { kind, id: name.into(), name: name.into(), detail: detail.into(), state, locked: false }
}

fn check(level: Level, title: &'static str, detail: &str) -> Check {
    Check { level, title, detail: detail.into() }
}

/// A connection in use: a download that came and went over the last two minutes.
fn busy_traffic() -> Traffic {
    let wave = |step: usize| ((step as f32 / 6.0).sin().abs() * 2_300_000.0) as u32 + 90_000;
    Traffic {
        down: 2_400_000,
        up: 310_000,
        peak_down: 8_500_000,
        peak_up: 1_200_000,
        received: 1_300_000_000,
        sent: 310_000_000,
        minutes: 72,
        history: (0..60).map(|step| (wave(step), wave(step + 9) / 7)).collect(),
        address: "100.96.0.12, 2606:4700:110:8a2e::12".into(),
        dns: "127.0.2.2, 127.0.2.3".into(),
        mtu: 1280,
    }
}

/// A connection that is up and idle, and young enough that its chart is not full yet.
fn quiet_traffic() -> Traffic {
    Traffic {
        received: 31_000_000,
        sent: 17_000_000,
        minutes: 5,
        peak_down: 640_000,
        peak_up: 210_000,
        history: (0..22).map(|step| (if step % 7 == 0 { 3000 } else { 0 }, if step % 5 == 0 { 900 } else { 0 })).collect(),
        address: "10.8.0.2".into(),
        mtu: 1420,
        ..Default::default()
    }
}

/// A PC with one of everything: on, off, failing, and not yet unlocked.
fn busy_pc() -> Snapshot {
    Snapshot {
        ready: true,
        profiles: vec![
            profile(Kind::Warp, "Northwind", "Zero Trust", State::On),
            profile(Kind::Warp, "Rinci work", "Zero Trust", State::Off),
            Profile { locked: true, ..profile(Kind::WireGuard, "home", "Tunnel", State::Off) },
            profile(Kind::WireGuard, "studio", "Tunnel", State::On),
            profile(Kind::Tailscale, "sam@github", "tail1234.ts.net", State::Failed("A firewall blocks the connection to Tailscale's servers".into())),
        ],
        traffic: vec![Some(busy_traffic()), None, None, Some(quiet_traffic()), None],
        installed: vec![Kind::Warp, Kind::WireGuard, Kind::Tailscale, Kind::Windows],
        checks: vec![
            check(Level::Ok, "Internet route", "Through CloudflareWARP"),
            check(Level::Ok, "IPv6", "Through CloudflareWARP"),
            check(Level::Ok, "DNS", "Through a VPN or a resolver on this PC: 127.0.2.2, 127.0.2.3"),
            check(Level::Warn, "Conflicts", "Tailscale: A firewall blocks the connection to Tailscale's servers"),
            check(Level::Ok, "Cloudflare WARP", "Signed by Cloudflare, Inc."),
            check(Level::Ok, "WireGuard", "Signed by WireGuard LLC"),
            check(Level::Ok, "Tailscale", "Signed by Tailscale Inc."),
            check(Level::Ok, "Windows Firewall", "On"),
            check(Level::Ok, "Tunnel scripts", "Not allowed"),
            check(Level::Warn, "Rinci Gate", "Not installed, so another program could replace its file"),
        ],
        verdict: Verdict::Covered,
        via: Some("CloudflareWARP".into()),
        busy: None,
        notice: None,
        outside: None,
        settings: Settings { exclusive: true, ..Default::default() },
        autostart: false,
        replaced: false,
    }
}

fn scene<'a>(snap: &'a Snapshot, sheet: Option<&'a Sheet>) -> Scene<'a> {
    Scene { snap, hovered: None, pressed: None, scroll: [0.0; 2], deck: Deck::Security, sheet, installed_copy: false, time: 0.4, logo: Logo::Clean }
}

fn warp_form() -> Form {
    Form { org: "northwind".into(), label: String::new(), focus: Some(Field::Label), ..Form::new(Kind::Warp) }
}

fn tunnel_form() -> Form {
    let summary = vec![
        ("Server", "vpn.example.com:51820".to_owned()),
        ("DNS", "10.8.0.1".to_owned()),
        ("Networks", "0.0.0.0/0, ::/0".to_owned()),
        ("Traffic", "All or a large part of internet traffic".to_owned()),
        ("Scripts", "2 lines left out; they will not run".to_owned()),
    ];
    let mut form = Form::new(Kind::WireGuard);
    form.tunnel = Some(Tunnel { path: PathBuf::from(r"C:\Users\me\Downloads\office.conf"), summary });
    form.tunnel_name = "office".into();
    form.delete_source = true;
    form.focus = Some(Field::TunnelName);
    form
}

fn inside(area: D2D_RECT_F, size: (f32, f32)) -> bool {
    area.left >= 0.0 && area.top >= 0.0 && area.right <= size.0 && area.bottom <= size.1
}

fn overlap(a: D2D_RECT_F, b: D2D_RECT_F) -> bool {
    a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
}

#[test]
fn every_scene_renders() {
    let pc = busy_pc();
    let empty = Snapshot { ready: false, profiles: Vec::new(), checks: Vec::new(), via: None, ..busy_pc() };
    let compact = Snapshot { settings: Settings { panel: false, exclusive: true, ..Default::default() }, ..busy_pc() };
    let none = Snapshot {
        profiles: Vec::new(),
        installed: vec![Kind::Windows],
        verdict: Verdict::Open,
        via: Some("Wi-Fi".into()),
        checks: vec![check(Level::Warn, "Internet route", "Through Wi-Fi, with no VPN")],
        ..busy_pc()
    };
    let working = Snapshot { busy: Some("Connecting to Rinci work".into()), ..busy_pc() };
    let failed = Snapshot {
        notice: Some(Notice {
            text: "Rinci work failed: It did not connect within 30 seconds. The previous connection is back".into(),
            error: true,
        }),
        verdict: Verdict::Leaking,
        outside: Some(Outside { ip: "203.0.113.7".into(), country: "ID".into(), warp: true }),
        ..busy_pc()
    };
    let add_warp = Sheet::Add(warp_form());
    let add_tunnel = Sheet::Add(tunnel_form());
    let add_tailscale = Sheet::Add(Form::new(Kind::Tailscale));
    let add_windows = Sheet::Add(Form::new(Kind::Windows));
    let remove = Sheet::Remove(pc.profiles[2].clone());

    /// One preview: its file name, what it shows, and the window it is drawn in.
    struct Case<'a>(&'a str, &'a Snapshot, Option<&'a Sheet>, (f32, f32), u32);
    let cases = [
        Case("main", &pc, None, WINDOW, 96),
        Case("main-150", &pc, None, WINDOW, 144),
        Case("main-200", &pc, None, WINDOW, 192),
        Case("main-small", &pc, None, WINDOW_MIN, 96),
        Case("statistics", &pc, None, WINDOW, 96),
        Case("statistics-200", &pc, None, WINDOW, 192),
        Case("statistics-none", &none, None, WINDOW, 96),
        Case("no-panel", &compact, None, WINDOW, 96),
        Case("main-wide", &pc, None, (1536.0, 889.0), 96),
        Case("no-panel-wide", &compact, None, (1536.0, 889.0), 96),
        Case("logo-step-0", &compact, None, (1536.0, 889.0), 96),
        Case("logo-step-3", &compact, None, (1536.0, 889.0), 96),
        Case("logo-step-6", &compact, None, (1536.0, 889.0), 96),
        Case("reading", &empty, None, WINDOW, 96),
        Case("no-vpn", &none, None, WINDOW, 96),
        Case("working", &working, None, WINDOW, 96),
        Case("failed", &failed, None, WINDOW, 96),
        Case("add-warp", &pc, Some(&add_warp), WINDOW, 96),
        Case("add-tunnel", &pc, Some(&add_tunnel), WINDOW, 96),
        Case("add-tailscale", &pc, Some(&add_tailscale), WINDOW, 96),
        Case("add-windows", &none, Some(&add_windows), WINDOW, 96),
        Case("remove", &pc, Some(&remove), WINDOW_MIN, 96),
    ];
    for Case(name, snap, sheet, size, dpi) in cases {
        let (mut renderer, surface) = offscreen(size, dpi);
        // Every preview is of the Security page except the ones named after the other.
        let deck = if name.starts_with("statistics") { Deck::Statistics } else { Deck::Security };
        // The wordmark at rest, except where a step of its entrance is what the picture is of.
        let logo = match name.strip_prefix("logo-step-").and_then(|step| step.parse::<u64>().ok()) {
            Some(step) => Logo::at(std::time::Duration::from_millis(step * 110), false),
            None => Logo::Clean,
        };
        renderer.draw(&Scene { deck, logo, ..scene(snap, sheet) });
        unsafe { GdiFlush() }.unwrap();
        surface.save(name);

        // The corner is the plain body colour (dimmed under a sheet), and something was drawn.
        let corner = surface.pixel(1, 1);
        assert!(if sheet.is_some() { corner < 0x0A0B0A } else { corner == 0x0A0B0A }, "{name}: corner is {corner:06X}");
        let lit = (0..surface.height).any(|y| (0..surface.width).any(|x| surface.pixel(x, y) != corner));
        assert!(lit, "{name} is blank");
        for (area, hit) in renderer.hits.borrow().iter() {
            assert!(inside(*area, size), "{name}: {hit:?} reaches outside the window");
        }
    }
}

#[test]
fn rows_line_up_and_never_cover_each_other() {
    let pc = busy_pc();
    for size in [WINDOW, WINDOW_MIN] {
        let (mut renderer, _surface) = offscreen(size, 96);
        renderer.draw(&scene(&pc, None));
        let rows: Vec<D2D_RECT_F> = (0..pc.profiles.len()).filter_map(|i| renderer.hit_rect(Hit::Row(i))).collect();
        // The smallest window shows the first rows and scrolls to the rest.
        let fits = renderer.overflow()[0] == 0.0;
        assert_eq!(fits, size == WINDOW);
        assert!(if fits { rows.len() == pc.profiles.len() } else { rows.len() >= 3 }, "{} rows at {size:?}", rows.len());
        for (i, row) in rows.iter().enumerate() {
            assert!(rows[..i].iter().all(|earlier| !overlap(*earlier, *row)));
            // A row cut off by the bottom edge is checked once it is scrolled into view.
            if row.bottom - row.top < ROW_H {
                continue;
            }
            let toggle = renderer.hit_rect(Hit::Toggle(i)).unwrap();
            let more = renderer.hit_rect(Hit::More(i)).unwrap();
            assert!(toggle.right <= more.left && more.right <= row.right);
            // The name keeps at least a third of the row beside its buttons.
            assert!(toggle.left - row.left > (row.right - row.left) / 3.0, "{size:?}");
            assert_eq!(toggle.left, renderer.hit_rect(Hit::Toggle(0)).unwrap().left);
        }
        // The list and the deck sit side by side inside the window's padding.
        let deck = renderer.regions.get()[1].area;
        assert!(rows[0].left == PAD && rows[0].right < deck.left && deck.right == size.0 - PAD);
    }
}

#[test]
fn the_deck_ends_with_its_content_and_an_empty_pc_says_so() {
    let bare = Snapshot {
        profiles: Vec::new(),
        installed: vec![Kind::Windows],
        checks: vec![check(Level::Warn, "Internet route", "Through Wi-Fi, with no VPN")],
        ..busy_pc()
    };
    let (mut renderer, _surface) = offscreen(WINDOW, 96);
    renderer.draw(&scene(&bare, None));
    let deck = renderer.regions.get()[1];
    assert!(deck.area.bottom < WINDOW.1 / 2.0, "a deck with one check should not fill the column");
    assert_eq!(deck.overflow, 0.0);
    assert!(renderer.hit_rect(Hit::CheckOutside).is_some_and(|button| button.bottom < deck.area.bottom));

    // The smallest window cannot hold every finding, so the deck fills its column and scrolls.
    let (mut renderer, _surface) = offscreen(WINDOW_MIN, 96);
    renderer.draw(&scene(&busy_pc(), None));
    let full = renderer.regions.get()[1];
    assert!(full.area.bottom == WINDOW_MIN.1 - PAD && full.overflow > 0.0);
}

#[test]
fn the_wordmark_fills_a_tall_window_and_moves_only_during_its_entrance() {
    use std::time::Duration;
    let pc = busy_pc();
    let (mut renderer, surface) = offscreen((1536.0, 889.0), 96);
    // How much of the wordmark's box is in the text colour or the accent.
    let inked = |renderer: &Renderer, surface: &Surface| {
        let logo = renderer.hit_rect(Hit::Logo).unwrap();
        let mut count = [0usize; 2];
        for y in logo.top as usize..logo.bottom as usize {
            for x in logo.left as usize..logo.right as usize {
                match surface.pixel(x, y) {
                    0xF4F5F3 => count[0] += 1,
                    0x6FBF95 => count[1] += 1,
                    _ => {}
                }
            }
        }
        count
    };

    // The first step of the entrance: a third of the coarse blocks, some in the accent, and
    // another frame wanted.
    let first = Logo::at(Duration::ZERO, false);
    assert_eq!(first, Logo::Blocks { size: 0.2, fill: 0.35, salt: 0 });
    renderer.draw(&Scene { logo: first, ..scene(&pc, None) });
    assert!(renderer.moving());
    let [early, accent] = inked(&renderer, &surface);
    assert!(early > 0 && accent > 0);

    // At rest it is whole, in the text colour alone, and nothing asks for a frame.
    assert_eq!(Logo::at(Duration::from_millis(9 * 110), false), Logo::Clean);
    assert_eq!(Logo::at(Duration::from_millis(3 * 110), true), Logo::Clean);
    renderer.draw(&scene(&pc, None));
    assert!(!renderer.moving());
    let [whole, accent] = inked(&renderer, &surface);
    assert!(whole > early * 2 && accent == 0);

    // The window as it opens has no room for it.
    let (mut renderer, _surface) = offscreen(WINDOW, 96);
    renderer.draw(&Scene { logo: first, ..scene(&pc, None) });
    assert!(renderer.hit_rect(Hit::Logo).is_none() && !renderer.moving());
}

#[test]
fn a_large_window_keeps_its_content_in_the_middle() {
    let wide = (1536.0, 889.0);
    let (mut renderer, _surface) = offscreen(wide, 96);
    renderer.draw(&scene(&busy_pc(), None));
    let row = renderer.hit_rect(Hit::Row(0)).unwrap();
    let deck = renderer.regions.get()[1].area;
    assert_eq!(deck.right - row.left, CONTENT_MAX);
    assert_eq!(row.left, wide.0 - deck.right);
    // The headline's actions end where the deck does, not at the window's edge.
    assert_eq!(renderer.hit_rect(Hit::Settings).unwrap().right, deck.right);
}

#[test]
fn a_hidden_deck_gives_its_room_to_the_list_and_leaves_a_way_back() {
    let (mut renderer, _surface) = offscreen(WINDOW, 96);
    renderer.draw(&scene(&busy_pc(), None));
    let beside = renderer.hit_rect(Hit::Row(0)).unwrap();
    // Shown, the deck carries the button that hides it.
    let hide = renderer.hit_rect(Hit::Panel).unwrap();
    assert!(hide.left > beside.right && hide.top > HERO_H);

    let hidden = Snapshot { settings: Settings { panel: false, ..Default::default() }, ..busy_pc() };
    renderer.draw(&scene(&hidden, None));
    // Alone, the list sits in the middle at a width that still reads as a list.
    let alone = renderer.hit_rect(Hit::Row(0)).unwrap();
    assert!(alone.right - alone.left == LIST_MAX && alone.left == WINDOW.0 - alone.right);
    // Nothing of the deck is left to click or to scroll.
    assert_eq!(renderer.regions.get()[1].overflow, 0.0);
    for gone in [Hit::Deck(Deck::Statistics), Hit::CheckOutside, Hit::Install] {
        assert_eq!(renderer.hit_rect(gone), None, "{gone:?}");
    }
    // What wants a look is still said, above the list, and a click on it is the way back.
    let show = renderer.hit_rect(Hit::Panel).unwrap();
    assert!(show.bottom < HERO_H && show.left > alone.left && show.right < alone.right);

    // With nothing to look at there is nothing to say; the settings menu brings the deck back.
    let calm = Snapshot { checks: vec![check(Level::Ok, "Windows Firewall", "On")], ..hidden };
    renderer.draw(&scene(&calm, None));
    assert_eq!(renderer.hit_rect(Hit::Panel), None);
    assert!(renderer.hit_rect(Hit::Settings).is_some());
}

#[test]
fn nothing_under_a_sheet_can_be_clicked() {
    let pc = busy_pc();
    let sheet = Sheet::Add(warp_form());
    let (mut renderer, _surface) = offscreen(WINDOW, 96);
    renderer.draw(&scene(&pc, None));
    let row = renderer.hit_rect(Hit::Row(0)).unwrap();
    let add = renderer.hit_rect(Hit::Add).unwrap();

    renderer.draw(&scene(&pc, Some(&sheet)));
    assert_eq!(renderer.hit_at(row.left + 4.0, row.top + 4.0), Some(Hit::Scrim));
    assert_eq!(renderer.hit_at(add.left + 4.0, add.top + 4.0), Some(Hit::Scrim));
    let body = renderer.hit_rect(Hit::SheetBody).unwrap();
    assert_eq!(body.right - body.left, SHEET_W);
    for hit in [Hit::Submit, Hit::Close, Hit::Field(Field::Org), Hit::Field(Field::Label), Hit::Tab(Kind::Windows)] {
        let area = renderer.hit_rect(hit).unwrap_or_else(|| panic!("{hit:?} is missing"));
        assert!(area.left >= body.left && area.right <= body.right && area.top >= body.top && area.bottom <= body.bottom, "{hit:?}");
    }
}

#[test]
fn nothing_can_be_started_while_something_is_in_progress() {
    let working = Snapshot { busy: Some("Connecting".into()), ..busy_pc() };
    let (mut renderer, _surface) = offscreen(WINDOW, 96);
    renderer.draw(&scene(&working, None));
    for hit in [Hit::Toggle(0), Hit::More(0), Hit::DisconnectAll, Hit::Panel, Hit::CheckOutside, Hit::Install, Hit::Dismiss] {
        assert_eq!(renderer.hit_rect(hit), None, "{hit:?}");
    }
}

#[test]
fn a_long_list_scrolls_and_reports_how_far() {
    let mut crowded = busy_pc();
    crowded.profiles = (0..14).map(|i| profile(Kind::WireGuard, &format!("tunnel-{i}"), "Tunnel", State::Off)).collect();
    let (mut renderer, _surface) = offscreen(WINDOW_MIN, 96);
    renderer.draw(&scene(&crowded, None));
    let overflow = renderer.overflow()[0];
    assert!(overflow > 0.0);
    assert_eq!(renderer.hit_rect(Hit::Row(13)), None, "a row past the edge must not be clickable");

    let scrolled = Scene { scroll: [overflow, 0.0], ..scene(&crowded, None) };
    renderer.draw(&scrolled);
    let last = renderer.hit_rect(Hit::Row(13)).unwrap();
    assert!(last.bottom <= renderer.regions.get()[0].area.bottom);
    assert_eq!(renderer.hit_rect(Hit::Row(0)), None);
}

/// WCAG contrast ratio between two opaque colours.
fn contrast(a: D2D1_COLOR_F, b: D2D1_COLOR_F) -> f32 {
    fn luminance(c: D2D1_COLOR_F) -> f32 {
        let linear = |v: f32| if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
        0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
    }
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[test]
fn text_stays_readable_on_every_surface() {
    // Everything that carries words, on the body and on a sheet: WCAG AA for small text.
    for ground in [INK, INK_2] {
        for (name, color) in [("paper", PAPER), ("dim", DIM), ("signal", SIGNAL), ("amber", AMBER), ("red", RED)] {
            assert!(contrast(color, ground) >= 4.5, "{name}: {}", contrast(color, ground));
        }
    }
    // The label of the primary button.
    assert!(contrast(INK, SIGNAL) >= 4.5);
}

fn grant_prompt() -> Prompt {
    Prompt {
        title: "Let this account control WireGuard tunnels?".into(),
        lead: r"OFFICE-PC\sam will start and stop these tunnels without an administrator prompt:".into(),
        items: vec![("", "home".into()), ("", "studio".into())],
        note: r"Any program running as OFFICE-PC\sam can then do the same. None of them can read or change a tunnel.".into(),
        action: "Allow",
        tone: Tone::Plain,
    }
}

fn import_prompt() -> Prompt {
    Prompt {
        title: "Add the WireGuard tunnel \"office\"?".into(),
        lead: "This is what its file sets up:".into(),
        items: vec![
            ("Server", "vpn.example.com:51820".into()),
            ("DNS", "10.8.0.1".into()),
            ("Networks", "0.0.0.0/0, ::/0, 10.8.0.0/16, 172.16.0.0/12, 192.168.0.0/16, fd00:8::/64".into()),
            ("Traffic", "All or a large part of internet traffic".into()),
            ("Scripts", "2 lines left out; they will not run".into()),
        ],
        note: r"While it is on, this tunnel carries all or most of this PC's internet traffic. OFFICE-PC\sam will be able to start and stop it without an administrator prompt.".into(),
        action: "Add tunnel",
        tone: Tone::Caution,
    }
}

fn remove_prompt() -> Prompt {
    Prompt {
        title: "Remove the WireGuard tunnel \"studio\"?".into(),
        lead: "Its service and its stored config are deleted from this PC.".into(),
        items: Vec::new(),
        note: "This cannot be undone.".into(),
        action: "Remove",
        tone: Tone::Danger,
    }
}

#[test]
fn a_question_fits_its_window_and_cannot_be_answered_at_once() {
    for (name, prompt) in [("grant", grant_prompt()), ("import", import_prompt()), ("remove", remove_prompt())] {
        let (probe, _) = offscreen_with((SHEET_W, 64.0), 96, Typeface::WindowsOnly);
        let size = (SHEET_W, probe.prompt_height(&prompt));

        // Just shown: the keyboard is on Cancel, and yes cannot be clicked yet.
        let (mut renderer, _surface) = offscreen_with(size, 96, Typeface::WindowsOnly);
        renderer.draw_prompt(&prompt, &PromptState::default());
        assert!(renderer.hit_rect(Hit::Close).is_some(), "{name}: no Cancel");
        assert!(renderer.hit_rect(Hit::Submit).is_none(), "{name}: yes can be clicked before it is armed");

        // A moment later both answers are there, inside the window and apart.
        let (mut renderer, surface) = offscreen_with(size, 144, Typeface::WindowsOnly);
        renderer.draw_prompt(&prompt, &PromptState { armed: true, ..Default::default() });
        unsafe { GdiFlush() }.unwrap();
        surface.save(&format!("prompt-{name}"));
        let (no, yes) = (renderer.hit_rect(Hit::Close).unwrap(), renderer.hit_rect(Hit::Submit).unwrap());
        assert!(inside(no, size) && inside(yes, size), "{name}: a button reaches outside the window");
        assert!(!overlap(no, yes) && no.right < yes.left, "{name}: the buttons touch");
        let lit = (0..surface.height).any(|y| (0..surface.width).any(|x| surface.pixel(x, y) == 0xF4F5F3));
        assert!(lit, "{name}: no text was drawn");
    }
}

#[test]
fn windows_own_fonts_say_when_they_lack_a_script() {
    let (pinned, _) = offscreen_with((SHEET_W, 64.0), 96, Typeface::WindowsOnly);
    assert!(pinned.can_show(&grant_prompt().plain()) && pinned.can_show(&import_prompt().plain()));
    assert!(pinned.can_show("Ünïcödé Ελληνικά Кириллица …"));
    assert!(!pinned.can_show(r"OFFICE-PC\田中"), "a name these fonts would draw as boxes");
    // With every installed font to fall back on, nothing is refused.
    let (all, _) = offscreen((SHEET_W, 64.0), 96);
    assert!(all.can_show(r"OFFICE-PC\田中"));
}

#[test]
fn a_question_reads_the_same_as_plain_text() {
    let text = import_prompt().plain();
    assert!(text.starts_with("Add the WireGuard tunnel \"office\"?\n\nThis is what its file sets up:\n\nServer: vpn.example.com:51820\n"));
    assert!(text.ends_with("without an administrator prompt."));
    assert_eq!(remove_prompt().plain().matches("\n\n").count(), 2);
}
