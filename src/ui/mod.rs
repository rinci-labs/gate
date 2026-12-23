//! Draws the window with software Direct2D. Nothing here changes state: the app hands over a
//! [`Scene`], and gets back which part of it a point falls on ([`Hit`]).
//!
//! This module holds the core and the drawing primitives; the layout of the window is in `view`.

pub mod tokens;
mod view;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;

use windows::Win32::Foundation::{COLORREF, D2DERR_RECREATE_TARGET, HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_ALIASED, D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_FEATURE_LEVEL_DEFAULT, D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT, D2D1CreateFactory, ID2D1Factory,
    ID2D1HwndRenderTarget, ID2D1RenderTarget, ID2D1SolidColorBrush, ID2D1StrokeStyle,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_ISOLATED, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_METRICS, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP, DWriteCreateFactory,
    IDWriteFactory, IDWriteFactory5, IDWriteFont, IDWriteFontCollection, IDWriteFontFallback, IDWriteTextFormat,
    IDWriteTextFormat1,
};
use windows::Win32::Graphics::Dwm::{DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows::core::{BOOL, HSTRING, Interface, PCWSTR, Result, w};
use windows_numerics::Vector2;

use crate::system;

use crate::engine::Snapshot;
use crate::vpn::{Kind, Profile};

// The RINCI brand (`@rinci/brand`, components.css): an off-black ground, paper type, and one
// muted accent.
pub const INK: D2D1_COLOR_F = rgb(0x0A0B0A);
const INK_2: D2D1_COLOR_F = rgb(0x101210);
const PAPER: D2D1_COLOR_F = rgb(0xF4F5F3);
const DIM: D2D1_COLOR_F = rgb(0x9AA09A);
/// Placeholders and switched-off dots only: too faint for text that has to be read.
const FAINT: D2D1_COLOR_F = rgb(0x62675F);
const SIGNAL: D2D1_COLOR_F = rgb(0x6FBF95);
// The brand has one accent, so "check this" and "this is wrong" get their own colours, at the
// accent's muted strength rather than a traffic light's.
const AMBER: D2D1_COLOR_F = rgb(0xE3B45A);
const RED: D2D1_COLOR_F = rgb(0xEC8479);
const BLACK: D2D1_COLOR_F = rgb(0x000000);
const WHITE: D2D1_COLOR_F = rgb(0xFFFFFF);

// Glyphs from the built-in Windows icon font (Segoe Fluent Icons / Segoe MDL2 Assets).
const ICON_MORE: char = '\u{E712}';
const ICON_SETTINGS: char = '\u{E713}';
const ICON_CLOSE: char = '\u{E711}';
const ICON_CHECK: char = '\u{E73E}';

/// A part of the window that reacts to the mouse.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hit {
    Add,
    DisconnectAll,
    /// A profile's row, by its position in `Snapshot::profiles`; right-click opens its menu.
    Row(usize),
    /// Connect or disconnect that profile.
    Toggle(usize),
    More(usize),
    /// Opens the menu of Gate's own settings.
    Settings,
    /// One of the deck's two pages.
    Deck(Deck),
    /// Hides the deck, or brings it back.
    Panel,
    /// The wordmark under the list, which replays its entrance for the pointer.
    Logo,
    CheckOutside,
    Install,
    Dismiss,
    /// The dimmed window behind a sheet.
    Scrim,
    SheetBody,
    Close,
    Tab(Kind),
    Field(Field),
    Pick,
    DeleteSource,
    Submit,
    ConfirmRemove,
}

/// What the panel beside the list shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Deck {
    #[default]
    Security,
    Statistics,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Field {
    Org,
    Label,
    TunnelName,
}

/// A panel over the window that has to be answered or closed first.
pub enum Sheet {
    Add(Form),
    Remove(Profile),
}

/// How much care a question asks for.
#[derive(Clone, Copy, PartialEq)]
pub enum Tone {
    Plain,
    /// Nothing is lost, but the consequence is easy to overlook: the note stands out.
    Caution,
    /// Something is deleted: the button that says yes is red.
    Danger,
}

/// A question the administrator copy asks before it changes anything, shown in a window of its
/// own (`shell::prompt`).
pub struct Prompt {
    pub title: String,
    /// One sentence under the title; may be empty.
    pub lead: String,
    /// Exactly what is affected, one line each: a name and its value, or only a value.
    pub items: Vec<(&'static str, String)>,
    /// What saying yes means afterwards; may be empty.
    pub note: String,
    /// The verb on the button that says yes.
    pub action: &'static str,
    pub tone: Tone,
}

impl Prompt {
    /// The same question as plain text, for a message box when the window cannot be drawn.
    pub fn plain(&self) -> String {
        let items: Vec<String> =
            self.items.iter().map(|(name, value)| if name.is_empty() { value.clone() } else { format!("{name}: {value}") }).collect();
        [self.title.as_str(), self.lead.as_str(), items.join("\n").as_str(), self.note.as_str()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n")
    }
}

/// What the mouse and keyboard are doing to a [`Prompt`].
#[derive(Clone, Copy, Default)]
pub struct PromptState {
    pub hovered: Option<Hit>,
    pub pressed: Option<Hit>,
    /// The keyboard is on the button that says yes; otherwise on Cancel, where it starts.
    pub action_focused: bool,
    /// The button that says yes can be used. It cannot for the first moment, so a click or key
    /// press already on its way to another window does not answer the question.
    pub armed: bool,
}

/// Where text gets its fonts.
#[derive(Clone, Copy, PartialEq)]
pub enum Typeface {
    /// Every font installed on the PC, with Windows' fallback for other scripts.
    Installed,
    /// Only the font files in Windows' own folder, and no fallback. For the administrator copy:
    /// a user can install a font for their own account, and that copy must not parse one.
    WindowsOnly,
}

/// The font files the window's text and icons come from, in Windows' font folder. Windows 10
/// lacks the first and the fourth; the family is then taken from the ones after them.
const WINDOWS_FONT_FILES: [&str; 5] = ["SegUIVar.ttf", "segoeui.ttf", "seguisb.ttf", "SegoeIcons.ttf", "segmdl2.ttf"];

/// The icon resource build.rs embeds.
pub const ICON_RESOURCE: PCWSTR = PCWSTR(std::ptr::without_provenance(1));
/// The window's title bar and edge, matching the body (0x00BBGGRR).
const CAPTION: COLORREF = COLORREF(0x000A_0B0A);
const BORDER: COLORREF = COLORREF(0x001E_211E);

/// A dark title bar on Windows 10; the body's own colours on Windows 11.
pub fn dark_frame(hwnd: HWND) {
    let (dark, caption, border) = (BOOL(1), CAPTION, BORDER);
    // SAFETY: each value outlives its call and is the four bytes the attribute takes.
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, (&raw const dark).cast(), 4);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_CAPTION_COLOR, (&raw const caption).cast(), 4);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, (&raw const border).cast(), 4);
    }
}

pub struct Form {
    pub kind: Kind,
    pub org: String,
    pub label: String,
    pub tunnel: Option<Tunnel>,
    pub tunnel_name: String,
    pub delete_source: bool,
    /// The box that receives typing.
    pub focus: Option<Field>,
    pub error: Option<String>,
}

impl Form {
    pub fn new(kind: Kind) -> Self {
        let mut form = Self {
            kind,
            org: String::new(),
            label: String::new(),
            tunnel: None,
            tunnel_name: String::new(),
            delete_source: false,
            focus: None,
            error: None,
        };
        form.focus = form.fields().first().copied();
        form
    }

    /// The boxes on the current tab, in Tab order.
    pub fn fields(&self) -> &'static [Field] {
        match self.kind {
            Kind::Warp => &[Field::Org, Field::Label],
            Kind::WireGuard if self.tunnel.is_some() => &[Field::TunnelName],
            _ => &[],
        }
    }

    pub fn value(&mut self, field: Field) -> &mut String {
        match field {
            Field::Org => &mut self.org,
            Field::Label => &mut self.label,
            Field::TunnelName => &mut self.tunnel_name,
        }
    }
}

/// What is shown of a WireGuard config before it is added. Never its keys.
pub struct Tunnel {
    pub path: PathBuf,
    pub summary: Vec<(&'static str, String)>,
}

/// Everything one frame shows.
pub struct Scene<'a> {
    pub snap: &'a Snapshot,
    pub hovered: Option<Hit>,
    /// The click target the mouse button is held on.
    pub pressed: Option<Hit>,
    /// How far the profile list and the deck are scrolled.
    pub scroll: [f32; 2],
    pub deck: Deck,
    pub sheet: Option<&'a Sheet>,
    /// Running from Program Files, so there is nothing to install.
    pub installed_copy: bool,
    /// Seconds since the app started, for the "working" dots.
    pub time: f32,
    /// What the wordmark under the list shows in this frame.
    pub logo: Logo,
}

/// One frame of the RINCI wordmark, which `@rinci/brand` defines as "clean at rest, resolving
/// out of pixel blocks on load and on hover".
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Logo {
    Clean,
    /// Drawn as blocks `size` of its height wide, of which the share `fill` is there yet. `salt`
    /// makes each step's choice of blocks its own.
    Blocks { size: f32, fill: f32, salt: i32 },
}

impl Logo {
    /// Block sizes as a fraction of the wordmark's height, coarse to fine; the brand's own steps.
    const ENTRANCE: [f32; 9] = [0.2, 0.14, 0.1, 0.07, 0.05, 0.035, 0.024, 0.016, 0.01];
    /// The short version, for the pointer coming to it.
    const REPLAY: [f32; 3] = [0.07, 0.035, 0.016];

    /// The frame `elapsed` after the logo began to play. The entrance assembles from a third of
    /// its blocks; a replay shows them all. After the last step the clean wordmark takes over.
    pub fn at(elapsed: std::time::Duration, replay: bool) -> Self {
        let steps: &[f32] = if replay { &Self::REPLAY } else { &Self::ENTRANCE };
        let step = (elapsed.as_millis() / u128::from(tokens::LOGO_STEP_MS)) as usize;
        match steps.get(step) {
            Some(&size) => Self::Blocks { size, fill: if replay { 1.0 } else { (0.35 + step as f32 / 3.0 * 0.65).min(1.0) }, salt: step as i32 },
            None => Self::Clean,
        }
    }
}

/// A part of the window that scrolls: where it is, and how much of its content does not fit.
#[derive(Clone, Copy, Default)]
pub struct Region {
    pub area: D2D_RECT_F,
    pub overflow: f32,
}

#[derive(Clone, Copy, PartialEq)]
enum Style {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

pub struct Renderer {
    factory: ID2D1Factory,
    dwrite: IDWriteFactory,
    target: ID2D1RenderTarget,
    /// The window `target` draws to; none when it draws to a bitmap.
    window: Option<(HWND, ID2D1HwndRenderTarget)>,
    brush: ID2D1SolidColorBrush,
    fonts: Fonts,
    dpi: u32,
    /// Clickable areas from the last frame.
    hits: RefCell<Vec<(D2D_RECT_F, Hit)>>,
    /// Clip rectangles in force; click areas are cut to the innermost one.
    clips: RefCell<Vec<D2D_RECT_F>>,
    /// While set, nothing is drawn or recorded: a layout pass that only measures.
    measuring: Cell<bool>,
    /// The last frame showed something still in motion, so another frame is wanted soon.
    moving: Cell<bool>,
    regions: Cell<[Region; 2]>,
    /// UTF-16 conversion buffer, reused so drawing text does not allocate.
    wide: RefCell<Vec<u16>>,
}

struct Fonts {
    hero: IDWriteTextFormat,
    title: IDWriteTextFormat,
    /// Like `title`, wrapping and aligned to the top of its box.
    title_wrap: IDWriteTextFormat,
    label: IDWriteTextFormat,
    /// Button text.
    button: IDWriteTextFormat,
    body: IDWriteTextFormat,
    /// Like `body`, wrapping and aligned to the top of its box.
    body_wrap: IDWriteTextFormat,
    /// Like `body` but without "…", for text being typed.
    input: IDWriteTextFormat,
    caption: IDWriteTextFormat,
    caption_wrap: IDWriteTextFormat,
    icon: IDWriteTextFormat,
    icon_small: IDWriteTextFormat,
    /// The one font all text comes from, when no other may stand in for a glyph it lacks.
    only: Option<IDWriteFont>,
}

/// Which fonts text is set in, and where they are looked up.
struct Faces {
    /// None for every font installed on the PC.
    collection: Option<IDWriteFontCollection>,
    /// Set when no font outside `collection` may be used for a missing glyph.
    fallback: Option<IDWriteFontFallback>,
    display: PCWSTR,
    text: PCWSTR,
    icons: PCWSTR,
}

impl Faces {
    fn new(dwrite: &IDWriteFactory, typeface: Typeface) -> Result<Self> {
        let (collection, fallback) = match typeface {
            Typeface::Installed => (None, None),
            Typeface::WindowsOnly => {
                let (collection, fallback) = windows_fonts(dwrite)?;
                (Some(collection), Some(fallback))
            }
        };
        let lookup = match &collection {
            Some(collection) => collection.clone(),
            None => unsafe {
                let mut system = None;
                dwrite.GetSystemFontCollection(&mut system, false)?;
                system.ok_or_else(windows::core::Error::empty)?
            },
        };
        let has = |family: PCWSTR| {
            let (mut index, mut exists) = (0u32, BOOL(0));
            unsafe { lookup.FindFamilyName(family, &mut index, &mut exists) }.is_ok() && exists.as_bool()
        };
        // Windows 11 has Segoe UI Variable and Segoe Fluent Icons; Windows 10 has Segoe UI and
        // Segoe MDL2 Assets, with the same icon code points.
        let pick = |first: PCWSTR, second: PCWSTR| if has(first) { first } else { second };
        Ok(Self {
            display: pick(w!("Segoe UI Variable Display"), w!("Segoe UI")),
            text: pick(w!("Segoe UI Variable Text"), w!("Segoe UI")),
            icons: pick(w!("Segoe Fluent Icons"), w!("Segoe MDL2 Assets")),
            collection,
            fallback,
        })
    }
}

/// A collection holding only Windows' own font files, and a fallback that maps nothing, so a
/// glyph those files lack is drawn as a box instead of being looked up in another font.
fn windows_fonts(dwrite: &IDWriteFactory) -> Result<(IDWriteFontCollection, IDWriteFontFallback)> {
    let folder = system::system32().with_file_name("Fonts");
    unsafe {
        let factory: IDWriteFactory5 = dwrite.cast()?;
        let builder = factory.CreateFontSetBuilder()?;
        for name in WINDOWS_FONT_FILES {
            if let Ok(file) = factory.CreateFontFileReference(&HSTRING::from(folder.join(name).as_os_str()), None) {
                // A file this Windows does not have is left out; `Faces` picks from what is there.
                let _ = builder.AddFontFile(&file);
            }
        }
        let collection = factory.CreateFontCollectionFromFontSet(&builder.CreateFontSet()?)?.cast()?;
        let fallback = factory.CreateFontFallbackBuilder()?.CreateFontFallback()?;
        Ok((collection, fallback))
    }
}

impl Fonts {
    fn new(dwrite: &IDWriteFactory, typeface: Typeface) -> Result<Self> {
        let faces = Faces::new(dwrite, typeface)?;
        let (display, text, icons) = (faces.display, faces.text, faces.icons);
        let (lead, center) = (DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_CENTER);
        let (middle, top) = (DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
        let (normal, semi) = (DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD);
        let line = |family, weight, size, align, trim| text_format(dwrite, &faces, family, weight, size, align, middle, trim);
        let wrapped = |family, weight, size| -> Result<IDWriteTextFormat> {
            let format = text_format(dwrite, &faces, family, weight, size, lead, top, false)?;
            unsafe { format.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)? };
            Ok(format)
        };
        let only = match &faces.collection {
            Some(collection) => unsafe {
                let (mut index, mut exists) = (0u32, BOOL(0));
                collection.FindFamilyName(text, &mut index, &mut exists)?;
                let family = collection.GetFontFamily(index)?;
                Some(family.GetFirstMatchingFont(normal, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL)?)
            },
            None => None,
        };
        Ok(Self {
            only,
            hero: line(display, semi, tokens::TYPE_HERO, lead, true)?,
            title: line(display, semi, tokens::TYPE_TITLE, lead, true)?,
            title_wrap: wrapped(display, semi, tokens::TYPE_TITLE)?,
            label: line(text, semi, tokens::TYPE_LABEL, lead, true)?,
            button: line(text, semi, tokens::TYPE_BODY, center, false)?,
            body: line(text, normal, tokens::TYPE_BODY, lead, true)?,
            body_wrap: wrapped(text, normal, tokens::TYPE_BODY)?,
            input: line(text, normal, tokens::TYPE_BODY, lead, false)?,
            caption: line(text, normal, tokens::TYPE_CAPTION, lead, true)?,
            caption_wrap: wrapped(text, normal, tokens::TYPE_CAPTION)?,
            icon: line(icons, normal, 14.0, center, false)?,
            icon_small: line(icons, normal, 10.0, center, false)?,
        })
    }
}

impl Renderer {
    pub fn new(hwnd: HWND, dpi: u32, typeface: Typeface) -> Result<Self> {
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let window = window_target(&factory, hwnd, dpi)?;
            Self::with_target(factory, window.cast()?, Some((hwnd, window)), dpi, typeface)
        }
    }

    fn with_target(
        factory: ID2D1Factory,
        target: ID2D1RenderTarget,
        window: Option<(HWND, ID2D1HwndRenderTarget)>,
        dpi: u32,
        typeface: Typeface,
    ) -> Result<Self> {
        unsafe {
            // Isolated: the administrator copy shares no font cache with other processes.
            let kind = if typeface == Typeface::WindowsOnly { DWRITE_FACTORY_TYPE_ISOLATED } else { DWRITE_FACTORY_TYPE_SHARED };
            let dwrite: IDWriteFactory = DWriteCreateFactory(kind)?;
            Ok(Self {
                brush: target.CreateSolidColorBrush(&WHITE, None)?,
                fonts: Fonts::new(&dwrite, typeface)?,
                factory,
                dwrite,
                target,
                window,
                dpi,
                hits: RefCell::new(Vec::new()),
                clips: RefCell::new(Vec::new()),
                measuring: Cell::new(false),
                moving: Cell::new(false),
                regions: Cell::new([Region::default(); 2]),
                wide: RefCell::new(Vec::with_capacity(128)),
            })
        }
    }

    /// Follows the window to a new size, in physical pixels.
    pub fn resize(&mut self, width: u32, height: u32) {
        if let Some((_, window)) = &self.window {
            let _ = unsafe { window.Resize(&D2D_SIZE_U { width, height }) };
        }
    }

    /// Gives up the picture of the window, which is as large as the window itself, while nobody
    /// can see it. `resize` brings it back.
    pub fn rest(&mut self) {
        self.resize(1, 1);
        self.hits.borrow_mut().clear();
    }

    pub fn set_dpi(&mut self, dpi: u32) {
        self.dpi = dpi;
        unsafe { self.target.SetDpi(dpi as f32, dpi as f32) };
    }

    /// Physical pixels per DIP.
    pub fn scale(&self) -> f32 {
        self.dpi as f32 / 96.0
    }

    pub fn draw(&mut self, scene: &Scene) {
        self.frame(|renderer| renderer.paint(scene));
    }

    /// Draws a question filling its own window.
    pub fn draw_prompt(&mut self, prompt: &Prompt, state: &PromptState) {
        self.frame(|renderer| {
            renderer.prompt(prompt, state);
        });
    }

    /// Whether every character of `text` can be drawn as itself. Always true with the fonts of
    /// the whole PC to fall back on; with Windows' own alone, a script they lack would come out
    /// as boxes.
    pub fn can_show(&self, text: &str) -> bool {
        let Some(font) = &self.fonts.only else { return true };
        text.chars().all(|c| c == '\n' || unsafe { font.HasCharacter(c as u32) }.is_ok_and(|has| has.as_bool()))
    }

    /// The height a question needs at its fixed width (`tokens::SHEET_W`), in DIP.
    pub fn prompt_height(&self, prompt: &Prompt) -> f32 {
        self.measuring.set(true);
        let height = self.prompt(prompt, &PromptState::default());
        self.measuring.set(false);
        height
    }

    fn frame(&mut self, paint: impl FnOnce(&Self)) {
        unsafe {
            self.target.BeginDraw();
            self.target.Clear(Some(&INK));
        }
        self.hits.borrow_mut().clear();
        self.moving.set(false);
        paint(self);
        let lost = unsafe { self.target.EndDraw(None, None) }.is_err_and(|e| e.code() == D2DERR_RECREATE_TARGET);
        if lost && let Some((hwnd, _)) = self.window {
            // The display driver went away under the window; the next frame draws to a new target.
            let rebuilt = window_target(&self.factory, hwnd, self.dpi).and_then(|window| {
                let target: ID2D1RenderTarget = window.cast()?;
                let brush = unsafe { target.CreateSolidColorBrush(&WHITE, None)? };
                Ok((window, target, brush))
            });
            if let Ok((window, target, brush)) = rebuilt {
                (self.window, self.target, self.brush) = (Some((hwnd, window)), target, brush);
                // Nothing reached the screen in this frame, so the next one is asked for.
                self.moving.set(true);
            }
        }
    }

    /// Whether the last frame caught something mid-motion. The window draws again shortly while
    /// this holds, and not at all once it does not.
    pub fn moving(&self) -> bool {
        self.moving.get()
    }

    /// The part of the window at a point (DIP), from the last frame.
    pub fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        self.hits.borrow().iter().rev().find(|(r, _)| contains(r, x, y)).map(|(_, hit)| *hit)
    }

    /// Where a click target was drawn in the last frame.
    #[cfg(test)]
    pub fn hit_rect(&self, hit: Hit) -> Option<D2D_RECT_F> {
        self.hits.borrow().iter().find(|(_, h)| *h == hit).map(|(r, _)| *r)
    }

    /// The scrolling part of the window under a point, if any, and how far it can scroll.
    pub fn region_at(&self, x: f32, y: f32) -> Option<(usize, f32)> {
        self.regions.get().iter().position(|r| contains(&r.area, x, y)).map(|i| (i, self.regions.get()[i].overflow))
    }

    pub fn overflow(&self) -> [f32; 2] {
        self.regions.get().map(|r| r.overflow)
    }

    fn set_region(&self, index: usize, area: D2D_RECT_F, content_bottom: f32) {
        if self.measuring.get() {
            return;
        }
        let mut regions = self.regions.get();
        regions[index] = Region { area, overflow: (content_bottom - area.bottom).max(0.0) };
        self.regions.set(regions);
    }

    // --- primitives ----------------------------------------------------------------------

    fn size(&self) -> (f32, f32) {
        let size = unsafe { self.target.GetSize() };
        (size.width, size.height)
    }

    /// Records a click target, cut to the clip in force.
    fn hit(&self, area: D2D_RECT_F, hit: Hit) {
        if self.measuring.get() {
            return;
        }
        let area = match self.clips.borrow().last() {
            Some(clip) => rect(area.left.max(clip.left), area.top.max(clip.top), area.right.min(clip.right), area.bottom.min(clip.bottom)),
            None => area,
        };
        if area.right > area.left && area.bottom > area.top {
            self.hits.borrow_mut().push((area, hit));
        }
    }

    fn push_clip(&self, area: D2D_RECT_F) {
        self.clips.borrow_mut().push(area);
        if !self.measuring.get() {
            unsafe { self.target.PushAxisAlignedClip(&area, D2D1_ANTIALIAS_MODE_ALIASED) };
        }
    }

    fn pop_clip(&self) {
        self.clips.borrow_mut().pop();
        if !self.measuring.get() {
            unsafe { self.target.PopAxisAlignedClip() };
        }
    }

    fn fill(&self, area: D2D_RECT_F, color: D2D1_COLOR_F) {
        if self.measuring.get() {
            return;
        }
        unsafe {
            self.brush.SetColor(&color);
            self.target.FillRectangle(&area, &self.brush);
        }
    }

    fn rounded(&self, area: D2D_RECT_F, radius: f32, color: D2D1_COLOR_F) {
        if self.measuring.get() {
            return;
        }
        unsafe {
            self.brush.SetColor(&color);
            self.target.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: area, radiusX: radius, radiusY: radius }, &self.brush);
        }
    }

    /// A one-DIP line just inside the edge of `area`.
    fn outline(&self, area: D2D_RECT_F, radius: f32, color: D2D1_COLOR_F) {
        if self.measuring.get() {
            return;
        }
        let inner = rect(area.left + 0.5, area.top + 0.5, area.right - 0.5, area.bottom - 0.5);
        let shape = D2D1_ROUNDED_RECT { rect: inner, radiusX: radius - 0.5, radiusY: radius - 0.5 };
        unsafe {
            self.brush.SetColor(&color);
            self.target.DrawRoundedRectangle(&shape, &self.brush, 1.0, None::<&ID2D1StrokeStyle>);
        }
    }

    fn circle(&self, cx: f32, cy: f32, radius: f32, color: D2D1_COLOR_F) {
        if self.measuring.get() {
            return;
        }
        unsafe {
            self.brush.SetColor(&color);
            self.target.FillEllipse(&D2D1_ELLIPSE { point: Vector2 { X: cx, Y: cy }, radiusX: radius, radiusY: radius }, &self.brush);
        }
    }

    fn text(&self, s: &str, format: &IDWriteTextFormat, area: D2D_RECT_F, color: D2D1_COLOR_F) {
        if self.measuring.get() || s.is_empty() {
            return;
        }
        let mut wide = self.wide.borrow_mut();
        wide.clear();
        wide.extend(s.encode_utf16());
        unsafe {
            self.brush.SetColor(&color);
            self.target.DrawText(&wide, format, &area, &self.brush, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
        }
    }

    fn glyph(&self, icon: char, format: &IDWriteTextFormat, cx: f32, cy: f32, color: D2D1_COLOR_F) {
        let mut buf = [0u8; 4];
        self.text(icon.encode_utf8(&mut buf), format, rect(cx - 16.0, cy - 16.0, cx + 16.0, cy + 16.0), color);
    }

    /// Width and height of `s` laid out within `max_width`, in DIP.
    fn measure(&self, s: &str, format: &IDWriteTextFormat, max_width: f32) -> (f32, f32) {
        let mut wide = self.wide.borrow_mut();
        wide.clear();
        wide.extend(s.encode_utf16());
        unsafe {
            let Ok(layout) = self.dwrite.CreateTextLayout(&wide, format, max_width.max(1.0), 10_000.0) else { return (0.0, 0.0) };
            let mut metrics = DWRITE_TEXT_METRICS::default();
            match layout.GetMetrics(&mut metrics) {
                Ok(()) => (metrics.widthIncludingTrailingWhitespace, metrics.height),
                Err(_) => (0.0, 0.0),
            }
        }
    }

    fn text_width(&self, s: &str, format: &IDWriteTextFormat) -> f32 {
        self.measure(s, format, 10_000.0).0
    }

    /// Height `s` needs when wrapped to `width`, on whole DIP.
    fn text_height(&self, s: &str, format: &IDWriteTextFormat, width: f32) -> f32 {
        self.measure(s, format, width).1.ceil()
    }

    /// The text colour at an opacity: every surface and edge in the window.
    fn tint(&self, opacity: f32) -> D2D1_COLOR_F {
        with_alpha(PAPER, opacity)
    }
}

fn window_target(factory: &ID2D1Factory, hwnd: HWND, dpi: u32) -> Result<ID2D1HwndRenderTarget> {
    let mut client = RECT::default();
    unsafe { GetClientRect(hwnd, &mut client)? };
    let window = D2D1_HWND_RENDER_TARGET_PROPERTIES {
        hwnd,
        pixelSize: D2D_SIZE_U { width: client.right.max(1) as u32, height: client.bottom.max(1) as u32 },
        presentOptions: D2D1_PRESENT_OPTIONS_NONE,
    };
    unsafe { factory.CreateHwndRenderTarget(&target_properties(dpi), &window) }
}

/// Software rendering: the window is redrawn only when something changes, and a discrete GPU
/// stays asleep.
fn target_properties(dpi: u32) -> D2D1_RENDER_TARGET_PROPERTIES {
    D2D1_RENDER_TARGET_PROPERTIES {
        r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
        pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
        dpiX: dpi as f32,
        dpiY: dpi as f32,
        usage: D2D1_RENDER_TARGET_USAGE_NONE,
        minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
    }
}

#[allow(clippy::too_many_arguments)]
fn text_format(
    dwrite: &IDWriteFactory,
    faces: &Faces,
    family: PCWSTR,
    weight: DWRITE_FONT_WEIGHT,
    size: f32,
    align: DWRITE_TEXT_ALIGNMENT,
    paragraph: DWRITE_PARAGRAPH_ALIGNMENT,
    trim: bool,
) -> Result<IDWriteTextFormat> {
    unsafe {
        let format = dwrite.CreateTextFormat(
            family,
            faces.collection.as_ref(),
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            w!("en-US"),
        )?;
        if let Some(fallback) = &faces.fallback {
            format.cast::<IDWriteTextFormat1>()?.SetFontFallback(fallback)?;
        }
        format.SetTextAlignment(align)?;
        format.SetParagraphAlignment(paragraph)?;
        format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        if trim {
            // Text that is too long is trimmed with "…".
            let sign = dwrite.CreateEllipsisTrimmingSign(&format)?;
            let trimming = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
            format.SetTrimming(&trimming, &sign)?;
        }
        Ok(format)
    }
}

fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F { left, top, right, bottom }
}

fn contains(area: &D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= area.left && x < area.right && y >= area.top && y < area.bottom
}

const fn rgb(hex: u32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: ((hex >> 16) & 0xFF) as f32 / 255.0, g: ((hex >> 8) & 0xFF) as f32 / 255.0, b: (hex & 0xFF) as f32 / 255.0, a: 1.0 }
}

fn with_alpha(color: D2D1_COLOR_F, alpha: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { a: color.a * alpha, ..color }
}

/// Mix of two colours: `t` = 0 is `from`, 1 is `to`.
fn blend(from: D2D1_COLOR_F, to: D2D1_COLOR_F, t: f32) -> D2D1_COLOR_F {
    let mix = |a: f32, b: f32| a + (b - a) * t;
    D2D1_COLOR_F { r: mix(from.r, to.r), g: mix(from.g, to.g), b: mix(from.b, to.b), a: mix(from.a, to.a) }
}

#[cfg(test)]
mod tests;
