//! The notification area icon of the resident Arke (Windows: `windows/tray.rs`): what it can
//! ask of Arke.

/// What the icon or its menu asks for; queued for the UI thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayCommand {
    /// Open a new window
    Open,
    /// Switch "Open folders in Arke" (the setting) on or off
    ToggleTakeover,
    /// Gestures: switch them on or off
    ToggleGestures,
    /// Quit Arke
    Quit,
    /// Show the update that was found (its notes and Download)
    Update,
    /// Shot: capture a region
    ShotRegion,
    /// Shot: capture the window in front
    ShotWindow,
    /// Shot: capture a scrolling page
    ShotScroll,
    /// Shot: click a window or box and capture all it scrolls
    ShotScrollWindow,
    /// A choice in Clip's submenu
    Clip(ClipTray),
}

/// A choice in Clip's submenu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipTray {
    /// Show the clipboard history
    Open,
    /// Show Clip's settings
    Settings,
    /// Pause or resume watching the clipboard
    TogglePause,
    /// Switch opening by resting the pointer at the edge
    ToggleHover,
    /// Stick to the left edge
    StickLeft,
    /// Stick to the right edge
    StickRight,
    /// Stick to the screen at this place in [`ClipMenu::displays`]
    Display(u8),
    /// Delete the history that is not pinned
    ClearHistory,
}

/// Clip's submenu: its words and its check marks, as they are when the menu opens.
#[derive(Clone, Debug, Default)]
pub struct ClipMenu {
    /// The submenu's own name
    pub title: String,
    /// [`ClipTray::Open`]
    pub open: String,
    /// [`ClipTray::Settings`]
    pub settings: String,
    /// [`ClipTray::TogglePause`]
    pub pause: String,
    /// Watching is paused
    pub paused: bool,
    /// [`ClipTray::ToggleHover`]
    pub hover: String,
    /// Opening by hover is on
    pub hover_on: bool,
    /// The submenu of the two edges
    pub side: String,
    /// [`ClipTray::StickLeft`]
    pub left: String,
    /// [`ClipTray::StickRight`]
    pub right: String,
    /// It sticks to the right edge
    pub on_right: bool,
    /// The submenu of the screens
    pub display: String,
    /// Each screen's name, and whether Clip is on it
    pub displays: Vec<(String, bool)>,
    /// [`ClipTray::ClearHistory`]
    pub clear: String,
}
