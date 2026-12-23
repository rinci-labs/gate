//! Design tokens: one source for spacing, radii, type sizes, and opacity. The view code takes its
//! numbers from here instead of writing new literals; see DESIGN.md.

/// Client area the window opens at, and the smallest it can be resized to.
pub const WINDOW: (f32, f32) = (880.0, 600.0);
/// The widest the list and the deck grow together. A larger window keeps them in its middle
/// instead of stretching them.
pub const CONTENT_MAX: f32 = 1000.0;
/// The widest the list grows when the deck is hidden.
pub const LIST_MAX: f32 = 720.0;
/// Height of the RINCI wordmark under a short list.
pub const LOGO_H: f32 = 64.0;
/// The room under the list that the wordmark needs before it is drawn at all.
pub const LOGO_ROOM: f32 = 240.0;
/// How long each step of the wordmark's pixel entrance stays, as in `@rinci/brand`.
pub const LOGO_STEP_MS: u32 = 110;
pub const WINDOW_MIN: (f32, f32) = (720.0, 480.0);

/// Window edge to content, on all four sides.
pub const PAD: f32 = 24.0;
/// Between the profile list and the deck.
pub const GUTTER: f32 = 24.0;
/// Between adjacent elements, such as two buttons in a row.
pub const TIGHT: f32 = 8.0;
/// Padding inside a deck, a sheet, and a row.
pub const INSET: f32 = 16.0;

/// The headline with the window's two actions, the line under it, and the gap to the lists.
pub const HERO_H: f32 = 100.0;
/// Width of the deck.
pub const SIDE_W: f32 = 304.0;
/// A profile: two lines of text and its action.
pub const ROW_H: f32 = 56.0;
pub const ROW_GAP: f32 = 6.0;
/// Between one VPN's profiles and the next VPN's label.
pub const SECTION_GAP: f32 = 20.0;
/// Buttons.
pub const CONTROL_H: f32 = 28.0;
/// Text boxes.
pub const FIELD_H: f32 = 34.0;
/// The add and remove sheets.
pub const SHEET_W: f32 = 440.0;
/// How far one notch of the mouse wheel moves a list.
pub const WHEEL_STEP: f32 = 48.0;

/// Buttons, text boxes, checkboxes. Kept small: the RINCI mark is all right angles.
pub const RADIUS_CONTROL: f32 = 6.0;
/// Profile rows and the message bar.
pub const RADIUS_ROW: f32 = 10.0;
/// The deck and sheets.
pub const RADIUS_CARD: f32 = 14.0;

// Fills, as the opacity of the text colour over the body.
/// Resting surface of a row and the deck.
pub const FILL_GHOST: f32 = 0.045;
/// Resting button; hovered row.
pub const FILL_SUBTLE: f32 = 0.08;
/// Hovered button.
pub const FILL_SOFT: f32 = 0.12;
/// Current choice in a segmented control; switch that is off.
pub const FILL_STRONG: f32 = 0.16;
/// Laid over any click target while the mouse button is held on it.
pub const FILL_PRESS: f32 = 0.10;
/// Edges of the deck, sheets, and text boxes.
pub const HAIRLINE: f32 = 0.10;
/// The ring around the button the keyboard is on.
pub const FOCUS_RING: f32 = 0.55;
/// A control that cannot be used right now.
pub const DISABLED: f32 = 0.40;
/// The window behind an open sheet.
pub const SCRIM: f32 = 0.62;

// Type, in whole DIP so text lands on the pixel grid. Nothing under 12.
pub const TYPE_CAPTION: f32 = 12.0;
pub const TYPE_BODY: f32 = 13.0;
pub const TYPE_LABEL: f32 = 14.0;
pub const TYPE_TITLE: f32 = 17.0;
pub const TYPE_HERO: f32 = 22.0;

/// Longest text a box accepts; every value typed into one is shorter than this.
pub const FIELD_MAX: usize = 64;
