//! Frontend-neutral color and theme types.
//!
//! `Color` is structurally identical to `ratatui::style::Color` so the theme
//! system carries no terminal-toolkit dependency; the TUI converts at the
//! render boundary (`tui/theme.rs`). The on-disk `config.yml` format is
//! hand-parsed by [`parse_theme_item`] / [`color_to_string`] and must stay
//! byte-identical across this move.

use anyhow::Result;
use serde::{Deserialize, Serialize};

/// A color in the terminal's color model. Named variants follow the 16 ANSI
/// palette entries; `Reset` is the frontend's default foreground/background.
///
/// The serde derives are the *wire* representation for the shared action
/// vocabulary (`core/action`) and future frontend codegen. They are unrelated
/// to the on-disk `config.yml` format, which stays hand-parsed by
/// [`parse_theme_item`] / [`color_to_string`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub enum Color {
  Reset,
  Black,
  Red,
  Green,
  Yellow,
  Blue,
  Magenta,
  Cyan,
  Gray,
  DarkGray,
  LightRed,
  LightGreen,
  LightYellow,
  LightBlue,
  LightMagenta,
  LightCyan,
  White,
  Rgb(u8, u8, u8),
  Indexed(u8),
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Theme {
  #[allow(dead_code)]
  pub analysis_bar: Color,
  #[allow(dead_code)]
  pub analysis_bar_text: Color,
  #[allow(dead_code)]
  pub active: Color,
  pub banner: Color,
  pub error_border: Color,
  pub error_text: Color,
  pub hint: Color,
  pub hovered: Color,
  pub inactive: Color,
  pub playbar_background: Color,
  pub playbar_progress: Color,
  pub playbar_progress_text: Color,
  pub playbar_text: Color,
  pub selected: Color,
  pub text: Color,
  pub background: Color,
  pub header: Color,
  pub highlighted_lyrics: Color,
}

impl Default for Theme {
  fn default() -> Self {
    // Use RGB colors for cross-terminal compatibility
    // Named ANSI colors (like Color::Cyan) can be remapped by terminal themes
    // causing inconsistent appearance across different terminals
    Theme {
      analysis_bar: Color::Rgb(0, 200, 200), // LightCyan equivalent
      analysis_bar_text: Color::Reset,
      active: Color::Rgb(0, 180, 180),       // Cyan equivalent
      banner: Color::Rgb(0, 200, 200),       // LightCyan equivalent
      error_border: Color::Rgb(200, 0, 0),   // Red equivalent
      error_text: Color::Rgb(255, 100, 100), // LightRed equivalent
      hint: Color::Rgb(200, 200, 0),         // Yellow equivalent
      hovered: Color::Rgb(180, 0, 180),      // Magenta equivalent
      inactive: Color::Rgb(128, 128, 128),   // Gray equivalent
      playbar_background: Color::Reset,
      playbar_progress: Color::Rgb(0, 200, 200), // LightCyan equivalent
      playbar_progress_text: Color::Rgb(255, 255, 255), // Bright white for visibility
      playbar_text: Color::Reset,
      selected: Color::Rgb(0, 200, 200), // LightCyan equivalent
      text: Color::Reset,
      background: Color::Reset,
      header: Color::Reset,
      highlighted_lyrics: Color::Rgb(0, 200, 200), // LightCyan equivalent
    }
  }
}

/// A [`Theme`] field addressed by name, one variant per struct field.
///
/// This is the single source of truth coupling the runtime theme-override
/// surface (Lua `spotatui.set_theme`, `Action::SetTheme`) to the struct:
/// a new variant without a struct field breaks [`Theme::set`]'s exhaustive
/// match, and a new `Theme` field breaks the full destructuring at the top
/// of `set`, so either half added alone is a compile error where the old
/// parallel string whitelists silently dropped the write on a typo.
#[cfg_attr(not(feature = "scripting"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(all(test, feature = "gui"), derive(ts_rs::TS))]
pub enum ThemeField {
  Active,
  Banner,
  ErrorBorder,
  ErrorText,
  Hint,
  Hovered,
  Inactive,
  PlaybarBackground,
  PlaybarProgress,
  PlaybarProgressText,
  PlaybarText,
  Selected,
  Text,
  Background,
  Header,
  HighlightedLyrics,
  AnalysisBar,
  AnalysisBarText,
}

#[cfg_attr(not(feature = "scripting"), allow(dead_code))]
impl ThemeField {
  /// Every field, in the order the Lua API has always advertised them.
  pub const ALL: [ThemeField; 18] = [
    ThemeField::Active,
    ThemeField::Banner,
    ThemeField::ErrorBorder,
    ThemeField::ErrorText,
    ThemeField::Hint,
    ThemeField::Hovered,
    ThemeField::Inactive,
    ThemeField::PlaybarBackground,
    ThemeField::PlaybarProgress,
    ThemeField::PlaybarProgressText,
    ThemeField::PlaybarText,
    ThemeField::Selected,
    ThemeField::Text,
    ThemeField::Background,
    ThemeField::Header,
    ThemeField::HighlightedLyrics,
    ThemeField::AnalysisBar,
    ThemeField::AnalysisBarText,
  ];

  /// The snake_case field name as it appears in `config.yml` and the Lua API.
  pub fn name(self) -> &'static str {
    match self {
      ThemeField::Active => "active",
      ThemeField::Banner => "banner",
      ThemeField::ErrorBorder => "error_border",
      ThemeField::ErrorText => "error_text",
      ThemeField::Hint => "hint",
      ThemeField::Hovered => "hovered",
      ThemeField::Inactive => "inactive",
      ThemeField::PlaybarBackground => "playbar_background",
      ThemeField::PlaybarProgress => "playbar_progress",
      ThemeField::PlaybarProgressText => "playbar_progress_text",
      ThemeField::PlaybarText => "playbar_text",
      ThemeField::Selected => "selected",
      ThemeField::Text => "text",
      ThemeField::Background => "background",
      ThemeField::Header => "header",
      ThemeField::HighlightedLyrics => "highlighted_lyrics",
      ThemeField::AnalysisBar => "analysis_bar",
      ThemeField::AnalysisBarText => "analysis_bar_text",
    }
  }

  /// Look up a field by its snake_case name; `None` for unknown names.
  pub fn from_name(name: &str) -> Option<ThemeField> {
    ThemeField::ALL.into_iter().find(|f| f.name() == name)
  }
}

impl Theme {
  /// Set one field by [`ThemeField`], the runtime-override write path.
  #[cfg_attr(not(feature = "scripting"), allow(dead_code))]
  pub fn set(&mut self, field: ThemeField, color: Color) {
    // Full destructuring, no rest pattern: a new `Theme` field fails to
    // compile here until this function (and so the variant list) is updated.
    let Theme {
      analysis_bar: _,
      analysis_bar_text: _,
      active: _,
      banner: _,
      error_border: _,
      error_text: _,
      hint: _,
      hovered: _,
      inactive: _,
      playbar_background: _,
      playbar_progress: _,
      playbar_progress_text: _,
      playbar_text: _,
      selected: _,
      text: _,
      background: _,
      header: _,
      highlighted_lyrics: _,
    } = *self;
    match field {
      ThemeField::Active => self.active = color,
      ThemeField::Banner => self.banner = color,
      ThemeField::ErrorBorder => self.error_border = color,
      ThemeField::ErrorText => self.error_text = color,
      ThemeField::Hint => self.hint = color,
      ThemeField::Hovered => self.hovered = color,
      ThemeField::Inactive => self.inactive = color,
      ThemeField::PlaybarBackground => self.playbar_background = color,
      ThemeField::PlaybarProgress => self.playbar_progress = color,
      ThemeField::PlaybarProgressText => self.playbar_progress_text = color,
      ThemeField::PlaybarText => self.playbar_text = color,
      ThemeField::Selected => self.selected = color,
      ThemeField::Text => self.text = color,
      ThemeField::Background => self.background = color,
      ThemeField::Header => self.header = color,
      ThemeField::HighlightedLyrics => self.highlighted_lyrics = color,
      ThemeField::AnalysisBar => self.analysis_bar = color,
      ThemeField::AnalysisBarText => self.analysis_bar_text = color,
    }
  }

  /// Read one field by [`ThemeField`].
  #[cfg(feature = "gui")]
  pub fn get(&self, field: ThemeField) -> Color {
    match field {
      ThemeField::Active => self.active,
      ThemeField::Banner => self.banner,
      ThemeField::ErrorBorder => self.error_border,
      ThemeField::ErrorText => self.error_text,
      ThemeField::Hint => self.hint,
      ThemeField::Hovered => self.hovered,
      ThemeField::Inactive => self.inactive,
      ThemeField::PlaybarBackground => self.playbar_background,
      ThemeField::PlaybarProgress => self.playbar_progress,
      ThemeField::PlaybarProgressText => self.playbar_progress_text,
      ThemeField::PlaybarText => self.playbar_text,
      ThemeField::Selected => self.selected,
      ThemeField::Text => self.text,
      ThemeField::Background => self.background,
      ThemeField::Header => self.header,
      ThemeField::HighlightedLyrics => self.highlighted_lyrics,
      ThemeField::AnalysisBar => self.analysis_bar,
      ThemeField::AnalysisBarText => self.analysis_bar_text,
    }
  }
}

/// Available theme presets
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum ThemePreset {
  #[default]
  Default,
  Terminal,
  PookiePink,
  Spotify,
  Vesper,
  Dracula,
  Nord,
  SolarizedDark,
  Monokai,
  Gruvbox,
  GruvboxLight,
  GruvboxCove,
  CatppuccinMocha,
  TokyoNight,
  Kanagawa,
  Amber,
  Custom, // When user has manually customized colors
}

impl ThemePreset {
  pub fn all() -> &'static [ThemePreset] {
    &[
      ThemePreset::Default,
      ThemePreset::Terminal,
      ThemePreset::PookiePink,
      ThemePreset::Spotify,
      ThemePreset::Vesper,
      ThemePreset::Dracula,
      ThemePreset::Nord,
      ThemePreset::SolarizedDark,
      ThemePreset::Monokai,
      ThemePreset::Gruvbox,
      ThemePreset::GruvboxLight,
      ThemePreset::GruvboxCove,
      ThemePreset::CatppuccinMocha,
      ThemePreset::TokyoNight,
      ThemePreset::Kanagawa,
      ThemePreset::Amber,
      ThemePreset::Custom,
    ]
  }

  pub fn name(&self) -> &'static str {
    match self {
      ThemePreset::Default => "Default (Cyan)",
      ThemePreset::Terminal => "Terminal (ANSI)",
      ThemePreset::PookiePink => "Pookie Pink",
      ThemePreset::Spotify => "Spotify",
      ThemePreset::Vesper => "Vesper",
      ThemePreset::Dracula => "Dracula",
      ThemePreset::Nord => "Nord",
      ThemePreset::SolarizedDark => "Solarized Dark",
      ThemePreset::Monokai => "Monokai",
      ThemePreset::Gruvbox => "Gruvbox",
      ThemePreset::GruvboxLight => "Gruvbox Light",
      ThemePreset::GruvboxCove => "Gruvbox Cove",
      ThemePreset::CatppuccinMocha => "Catppuccin Mocha",
      ThemePreset::TokyoNight => "Tokyo Night",
      ThemePreset::Kanagawa => "Kanagawa",
      ThemePreset::Amber => "Amber",
      ThemePreset::Custom => "Custom",
    }
  }

  pub fn from_name(name: &str) -> Self {
    Self::all()
      .iter()
      .copied()
      .find(|preset| preset.name() == name)
      .unwrap_or(Self::Custom)
  }

  pub fn next(&self) -> Self {
    let presets = Self::all();
    let current_idx = presets.iter().position(|p| p == self).unwrap_or(0);
    let next_idx = (current_idx + 1) % presets.len();
    presets[next_idx]
  }

  pub fn prev(&self) -> Self {
    let presets = Self::all();
    let current_idx = presets.iter().position(|p| p == self).unwrap_or(0);
    let prev_idx = if current_idx == 0 {
      presets.len() - 1
    } else {
      current_idx - 1
    };
    presets[prev_idx]
  }

  /// Default banner-gradient state for this preset. The Terminal preset
  /// exists to follow the terminal's ANSI palette live, which the gradient's
  /// fixed RGB colors would defeat, so it defaults to a solid banner.
  pub fn default_banner_gradient(&self) -> bool {
    !matches!(self, ThemePreset::Terminal)
  }

  /// The presets a frontend with no terminal offers: `Terminal` needs a
  /// terminal palette and `Custom` the color editor.
  pub fn standalone() -> impl Iterator<Item = ThemePreset> {
    Self::all()
      .iter()
      .copied()
      .filter(|preset| !matches!(preset, ThemePreset::Terminal | ThemePreset::Custom))
  }

  /// Stand in for the terminal only where the preset leaves a role at `Color::Reset`.
  #[cfg(feature = "gui")]
  pub fn reset_color(self, field: ThemeField) -> [u8; 3] {
    if !matches!(
      field,
      ThemeField::Background | ThemeField::PlaybarBackground
    ) {
      return [230, 230, 230];
    }
    match self {
      Self::Spotify => [18, 18, 18],
      Self::Dracula => [40, 42, 54],
      Self::Nord => [46, 52, 64],
      Self::SolarizedDark => [0, 43, 54],
      Self::Monokai => [39, 40, 34],
      Self::Gruvbox => [40, 40, 40],
      Self::CatppuccinMocha => [30, 30, 46],
      _ => [14, 16, 18],
    }
  }

  /// Get the theme colors for this preset
  pub fn to_theme(self) -> Theme {
    match self {
      ThemePreset::Default => Theme::default(),
      // Deliberately uses named ANSI colors (unlike the RGB rationale in
      // Theme::default) so terminal-palette tools like pywal restyle the UI
      // live, without restarting spotatui.
      ThemePreset::Terminal => Theme {
        analysis_bar: Color::Cyan,
        analysis_bar_text: Color::Reset,
        active: Color::Cyan,
        banner: Color::Cyan,
        error_border: Color::Red,
        error_text: Color::LightRed,
        hint: Color::Yellow,
        hovered: Color::Magenta,
        inactive: Color::DarkGray,
        playbar_background: Color::Reset,
        playbar_progress: Color::Cyan,
        playbar_progress_text: Color::Reset,
        playbar_text: Color::Reset,
        selected: Color::Cyan,
        text: Color::Reset,
        background: Color::Reset,
        header: Color::Reset,
        highlighted_lyrics: Color::Cyan,
      },
      ThemePreset::PookiePink => Theme {
        analysis_bar: Color::Rgb(255, 255, 255),         // White
        analysis_bar_text: Color::Rgb(165, 30, 100),     // Dark pink
        active: Color::Rgb(150, 25, 92),                 // Deep pink
        banner: Color::Rgb(255, 145, 205),               // Light-medium pink
        error_border: Color::Rgb(175, 0, 75),            // Deep rose
        error_text: Color::Rgb(255, 215, 235),           // Light pink-white
        hint: Color::Rgb(255, 235, 245),                 // Soft white-pink
        hovered: Color::Rgb(220, 85, 155),               // Mid pink for hover
        inactive: Color::Rgb(255, 195, 225),             // Muted pink
        playbar_background: Color::Rgb(245, 115, 180),   // Pink
        playbar_progress: Color::Rgb(255, 255, 255),     // White
        playbar_progress_text: Color::Rgb(175, 35, 105), // Dark pink
        playbar_text: Color::Rgb(255, 255, 255),         // White
        selected: Color::Rgb(125, 20, 80),               // Deeper pink for selected row
        text: Color::Rgb(255, 255, 255),                 // White
        background: Color::Rgb(245, 115, 180),           // Pink background
        header: Color::Rgb(255, 255, 255),               // White
        highlighted_lyrics: Color::Rgb(255, 230, 245),   // Light pink-white
      },
      ThemePreset::Vesper => Theme {
        analysis_bar: Color::Rgb(153, 255, 228),     // Mint (#99FFE4)
        analysis_bar_text: Color::Rgb(16, 16, 16),   // Near-black (#101010)
        active: Color::Rgb(255, 199, 153),           // Accent orange (#FFC799)
        banner: Color::Rgb(255, 199, 153),           // Accent orange
        error_border: Color::Rgb(255, 128, 128),     // Error red (#FF8080)
        error_text: Color::Rgb(255, 128, 128),       // Error red
        hint: Color::Rgb(255, 199, 153),             // Accent orange
        hovered: Color::Rgb(255, 207, 168),          // Hover orange (#FFCFA8)
        inactive: Color::Rgb(190, 190, 190),         // Higher-contrast muted gray
        playbar_background: Color::Rgb(22, 22, 22),  // Elevated bg (#161616)
        playbar_progress: Color::Rgb(153, 255, 228), // Mint
        playbar_progress_text: Color::Rgb(255, 255, 255), // White for readability
        playbar_text: Color::Rgb(210, 210, 210),     // Higher-contrast playbar text
        selected: Color::Rgb(255, 199, 153),         // Accent orange
        text: Color::Rgb(255, 255, 255),             // White
        background: Color::Rgb(16, 16, 16),          // Base bg (#101010)
        header: Color::Rgb(255, 255, 255),           // White
        highlighted_lyrics: Color::Rgb(153, 255, 228), // Mint
      },
      ThemePreset::Dracula => Theme {
        analysis_bar: Color::Rgb(189, 147, 249),      // Purple
        analysis_bar_text: Color::Rgb(248, 248, 242), // Foreground
        active: Color::Rgb(80, 250, 123),             // Green
        banner: Color::Rgb(255, 121, 198),            // Pink
        error_border: Color::Rgb(255, 85, 85),        // Red
        error_text: Color::Rgb(255, 85, 85),
        hint: Color::Rgb(241, 250, 140),    // Yellow
        hovered: Color::Rgb(189, 147, 249), // Purple
        inactive: Color::Rgb(98, 114, 164), // Comment
        playbar_background: Color::Reset,
        playbar_progress: Color::Rgb(80, 250, 123), // Green
        playbar_progress_text: Color::Rgb(248, 248, 242),
        playbar_text: Color::Rgb(248, 248, 242),
        selected: Color::Rgb(139, 233, 253), // Cyan
        text: Color::Rgb(248, 248, 242),
        background: Color::Reset,
        header: Color::Rgb(255, 121, 198),             // Pink
        highlighted_lyrics: Color::Rgb(255, 121, 198), // Pink
      },
      ThemePreset::Nord => Theme {
        analysis_bar: Color::Rgb(136, 192, 208),      // Nord8 (frost)
        analysis_bar_text: Color::Rgb(236, 239, 244), // Nord6
        active: Color::Rgb(163, 190, 140),            // Nord14 (green)
        banner: Color::Rgb(136, 192, 208),            // Nord8
        error_border: Color::Rgb(191, 97, 106),       // Nord11 (red)
        error_text: Color::Rgb(191, 97, 106),
        hint: Color::Rgb(235, 203, 139),    // Nord13 (yellow)
        hovered: Color::Rgb(180, 142, 173), // Nord15 (purple)
        inactive: Color::Rgb(76, 86, 106),  // Nord3
        playbar_background: Color::Reset,
        playbar_progress: Color::Rgb(136, 192, 208), // Nord8
        playbar_progress_text: Color::Rgb(236, 239, 244),
        playbar_text: Color::Rgb(236, 239, 244),
        selected: Color::Rgb(129, 161, 193), // Nord9
        text: Color::Rgb(236, 239, 244),     // Nord6
        background: Color::Reset,
        header: Color::Rgb(136, 192, 208),
        highlighted_lyrics: Color::Rgb(136, 192, 208), // Nord8 (frost)
      },
      ThemePreset::SolarizedDark => Theme {
        analysis_bar: Color::Rgb(38, 139, 210),       // Blue
        analysis_bar_text: Color::Rgb(253, 246, 227), // Base3
        active: Color::Rgb(133, 153, 0),              // Green
        banner: Color::Rgb(38, 139, 210),             // Blue
        error_border: Color::Rgb(220, 50, 47),        // Red
        error_text: Color::Rgb(220, 50, 47),
        hint: Color::Rgb(181, 137, 0),      // Yellow
        hovered: Color::Rgb(211, 54, 130),  // Magenta
        inactive: Color::Rgb(88, 110, 117), // Base01
        playbar_background: Color::Reset,
        playbar_progress: Color::Rgb(42, 161, 152), // Cyan
        playbar_progress_text: Color::Rgb(253, 246, 227),
        playbar_text: Color::Rgb(147, 161, 161), // Base1
        selected: Color::Rgb(42, 161, 152),      // Cyan
        text: Color::Rgb(147, 161, 161),         // Base1
        background: Color::Reset,
        header: Color::Rgb(38, 139, 210),
        highlighted_lyrics: Color::Rgb(38, 139, 210), // Blue
      },
      ThemePreset::Monokai => Theme {
        analysis_bar: Color::Rgb(102, 217, 239),      // Cyan
        analysis_bar_text: Color::Rgb(248, 248, 242), // Foreground
        active: Color::Rgb(166, 226, 46),             // Green
        banner: Color::Rgb(249, 38, 114),             // Pink
        error_border: Color::Rgb(249, 38, 114),       // Pink (error)
        error_text: Color::Rgb(249, 38, 114),
        hint: Color::Rgb(230, 219, 116),    // Yellow
        hovered: Color::Rgb(174, 129, 255), // Purple
        inactive: Color::Rgb(117, 113, 94), // Comment
        playbar_background: Color::Reset,
        playbar_progress: Color::Rgb(166, 226, 46), // Green
        playbar_progress_text: Color::Rgb(248, 248, 242),
        playbar_text: Color::Rgb(248, 248, 242),
        selected: Color::Rgb(102, 217, 239), // Cyan
        text: Color::Rgb(248, 248, 242),
        background: Color::Reset,
        header: Color::Rgb(249, 38, 114),
        highlighted_lyrics: Color::Rgb(249, 38, 114), // Pink
      },
      ThemePreset::Gruvbox => Theme {
        analysis_bar: Color::Rgb(131, 165, 152),      // Aqua
        analysis_bar_text: Color::Rgb(235, 219, 178), // fg
        active: Color::Rgb(184, 187, 38),             // Green
        banner: Color::Rgb(254, 128, 25),             // Orange
        error_border: Color::Rgb(251, 73, 52),        // Red
        error_text: Color::Rgb(251, 73, 52),
        hint: Color::Rgb(250, 189, 47),      // Yellow
        hovered: Color::Rgb(211, 134, 155),  // Purple
        inactive: Color::Rgb(146, 131, 116), // Gray
        playbar_background: Color::Reset,
        playbar_progress: Color::Rgb(184, 187, 38), // Green
        playbar_progress_text: Color::Rgb(235, 219, 178),
        playbar_text: Color::Rgb(235, 219, 178),
        selected: Color::Rgb(131, 165, 152), // Aqua
        text: Color::Rgb(235, 219, 178),     // fg
        background: Color::Reset,
        header: Color::Rgb(254, 128, 25),             // Orange
        highlighted_lyrics: Color::Rgb(254, 128, 25), // Orange
      },
      ThemePreset::GruvboxLight => Theme {
        analysis_bar: Color::Rgb(66, 123, 88),     // Aqua
        analysis_bar_text: Color::Rgb(60, 56, 54), // fg
        active: Color::Rgb(121, 116, 14),          // Green
        banner: Color::Rgb(175, 58, 3),            // Orange
        error_border: Color::Rgb(157, 0, 6),       // Red
        error_text: Color::Rgb(157, 0, 6),
        hint: Color::Rgb(181, 118, 20),                // Yellow
        hovered: Color::Rgb(143, 63, 113),             // Purple
        inactive: Color::Rgb(146, 131, 116),           // Gray
        playbar_background: Color::Rgb(251, 241, 199), // bg
        playbar_progress: Color::Rgb(121, 116, 14),    // Green
        playbar_progress_text: Color::Rgb(60, 56, 54),
        playbar_text: Color::Rgb(60, 56, 54),
        selected: Color::Rgb(66, 123, 88), // Aqua
        text: Color::Rgb(60, 56, 54),      // fg
        background: Color::Rgb(251, 241, 199),
        header: Color::Rgb(175, 58, 3),             // Orange
        highlighted_lyrics: Color::Rgb(175, 58, 3), // Orange
      },
      // Gruvbox Cove: gruvbox dark on bg0 with green as the one primary
      // accent and aqua as the second. Yellow is kept for nothing but
      // warnings, so hints read in blue.
      ThemePreset::GruvboxCove => Theme {
        analysis_bar: Color::Rgb(184, 187, 38),           // green
        analysis_bar_text: Color::Rgb(29, 32, 33),        // bg0_h
        active: Color::Rgb(184, 187, 38),                 // green
        banner: Color::Rgb(184, 187, 38),                 // green
        error_border: Color::Rgb(251, 73, 52),            // red
        error_text: Color::Rgb(251, 73, 52),              // red
        hint: Color::Rgb(131, 165, 152),                  // blue
        hovered: Color::Rgb(142, 192, 124),               // aqua
        inactive: Color::Rgb(146, 131, 116),              // gray
        playbar_background: Color::Rgb(29, 32, 33),       // bg0_h (recessed)
        playbar_progress: Color::Rgb(184, 187, 38),       // green
        playbar_progress_text: Color::Rgb(251, 241, 199), // fg0
        playbar_text: Color::Rgb(235, 219, 178),          // fg1
        selected: Color::Rgb(184, 187, 38),               // green
        text: Color::Rgb(235, 219, 178),                  // fg1
        background: Color::Rgb(40, 40, 40),               // bg0
        header: Color::Rgb(184, 187, 38),                 // green
        highlighted_lyrics: Color::Rgb(184, 187, 38),     // green
      },
      ThemePreset::CatppuccinMocha => Theme {
        analysis_bar: Color::Rgb(166, 227, 161),      // Green
        analysis_bar_text: Color::Rgb(205, 214, 244), // Text
        active: Color::Rgb(180, 190, 254),            // Lavender
        banner: Color::Rgb(180, 190, 254),            // Lavender
        error_border: Color::Rgb(243, 139, 168),      // Red
        error_text: Color::Rgb(243, 139, 168),        // Red
        hint: Color::Rgb(250, 179, 135),              // Peach
        hovered: Color::Rgb(137, 180, 250),           // Blue
        inactive: Color::Rgb(108, 112, 134),          // Overlay 0
        playbar_background: Color::Reset,
        playbar_progress: Color::Rgb(180, 190, 254), // Lavender
        playbar_progress_text: Color::Rgb(88, 91, 112), // Surface 2
        playbar_text: Color::Rgb(186, 194, 222),     // Subtext 1
        selected: Color::Rgb(180, 190, 254),         // Lavender
        text: Color::Rgb(205, 214, 244),             // Text
        background: Color::Reset,
        header: Color::Rgb(180, 190, 254),             // Lavender
        highlighted_lyrics: Color::Rgb(180, 190, 254), // Lavender
      },
      ThemePreset::Spotify => Theme {
        analysis_bar: Color::Rgb(29, 185, 84), // Spotify Green #1DB954
        analysis_bar_text: Color::Rgb(255, 255, 255), // White
        active: Color::Rgb(29, 185, 84),       // Spotify Green
        banner: Color::Rgb(29, 185, 84),       // Spotify Green
        error_border: Color::Rgb(230, 76, 76), // Soft red
        error_text: Color::Rgb(230, 76, 76),
        hint: Color::Rgb(179, 179, 179),  // Gray hint
        hovered: Color::Rgb(29, 185, 84), // Spotify Green
        inactive: Color::Rgb(83, 83, 83), // Dark gray
        playbar_background: Color::Reset,
        playbar_progress: Color::Rgb(29, 185, 84), // Spotify Green
        playbar_progress_text: Color::Rgb(255, 255, 255),
        playbar_text: Color::Rgb(179, 179, 179), // Light gray
        selected: Color::Rgb(29, 185, 84),       // Spotify Green
        text: Color::Rgb(255, 255, 255),         // White
        background: Color::Reset,
        header: Color::Rgb(29, 185, 84),             // Spotify Green
        highlighted_lyrics: Color::Rgb(29, 185, 84), // Spotify Green
      },
      ThemePreset::TokyoNight => Theme {
        analysis_bar: Color::Rgb(122, 162, 247), //Darker blue #7aa2f7
        analysis_bar_text: Color::Rgb(42, 195, 222), // Light blue #2ac3de
        active: Color::Rgb(115, 218, 202),       // Teal #73daca
        banner: Color::Rgb(42, 195, 222),        // Light blue #2ac3de
        error_border: Color::Rgb(247, 118, 142), // Red #f7768e
        error_text: Color::Rgb(247, 118, 142),   // Red #f7768e
        hint: Color::Rgb(255, 158, 100),         // Orange #ff9e64
        hovered: Color::Rgb(157, 124, 216),      // Purple #9d7cd8
        inactive: Color::Rgb(192, 202, 245),     // Light blue #c0caf5
        playbar_background: Color::Rgb(36, 40, 59), // Gray #24283b
        playbar_progress: Color::Rgb(122, 162, 247), //Darker blue #7aa2f7
        playbar_progress_text: Color::Rgb(169, 177, 214), // Light purple #a9b1d6
        playbar_text: Color::Rgb(122, 162, 247), //Darker blue #7aa2f7
        selected: Color::Rgb(125, 207, 255),     // Light blue #7dcfff
        text: Color::Rgb(169, 177, 214),         // Light purple #a9b1d6
        background: Color::Rgb(36, 40, 59),      // Gray #24283b
        header: Color::Rgb(122, 162, 247),       // Blue #7aa2f7,
        highlighted_lyrics: Color::Rgb(42, 195, 222), // Light blue #2ac3de
      },
      // Kanagawa (Wave), from rebelot/kanagawa.nvim: Hokusai's ink blues on
      // sumiInk3, with fujiWhite text. Crystal blue is the primary accent,
      // spring green marks the active block, and the warm carp yellow and
      // surimi orange are kept for hints and the sung lyric line.
      ThemePreset::Kanagawa => Theme {
        analysis_bar: Color::Rgb(126, 156, 216), // crystalBlue #7E9CD8
        analysis_bar_text: Color::Rgb(220, 215, 186), // fujiWhite #DCD7BA
        active: Color::Rgb(152, 187, 108),       // springGreen #98BB6C
        banner: Color::Rgb(126, 156, 216),       // crystalBlue #7E9CD8
        error_border: Color::Rgb(232, 36, 36),   // samuraiRed #E82424
        error_text: Color::Rgb(255, 93, 98),     // peachRed #FF5D62
        hint: Color::Rgb(230, 195, 132),         // carpYellow #E6C384
        hovered: Color::Rgb(210, 126, 153),      // sakuraPink #D27E99
        inactive: Color::Rgb(114, 113, 105),     // fujiGray #727169
        playbar_background: Color::Rgb(42, 42, 55), // sumiInk4 #2A2A37
        playbar_progress: Color::Rgb(126, 156, 216), // crystalBlue #7E9CD8
        playbar_progress_text: Color::Rgb(220, 215, 186), // fujiWhite #DCD7BA
        playbar_text: Color::Rgb(200, 192, 147), // oldWhite #C8C093
        selected: Color::Rgb(127, 180, 202),     // springBlue #7FB4CA
        text: Color::Rgb(220, 215, 186),         // fujiWhite #DCD7BA
        background: Color::Rgb(31, 31, 40),      // sumiInk3 #1F1F28
        header: Color::Rgb(149, 127, 184),       // oniViolet #957FB8
        highlighted_lyrics: Color::Rgb(255, 160, 102), // surimiOrange #FFA066
      },
      // Amber: spotatui's own amber on warm ink. One accent marks what is
      // active, selected and sung; straw is kept for headers and hints.
      ThemePreset::Amber => {
        let amber = Color::Rgb(240, 168, 58);
        let ink = Color::Rgb(18, 17, 16);
        let text = Color::Rgb(236, 231, 220);
        let straw = Color::Rgb(203, 185, 143);
        let red = Color::Rgb(229, 100, 90);
        Theme {
          analysis_bar: amber,
          analysis_bar_text: ink,
          active: amber,
          banner: amber,
          error_border: red,
          error_text: red,
          hint: straw,
          hovered: Color::Rgb(255, 208, 138),
          inactive: Color::Rgb(128, 121, 109),
          playbar_background: ink,
          playbar_progress: amber,
          playbar_progress_text: text,
          playbar_text: text,
          selected: amber,
          text,
          background: ink,
          header: straw,
          highlighted_lyrics: amber,
        }
      }
      ThemePreset::Custom => Theme::default(), // Won't be used directly
    }
  }
}

pub fn parse_theme_item(theme_item: &str) -> Result<Color> {
  let color = match theme_item {
    "Reset" => Color::Reset,
    "Black" => Color::Black,
    "Red" => Color::Red,
    "Green" => Color::Green,
    "Yellow" => Color::Yellow,
    "Blue" => Color::Blue,
    "Magenta" => Color::Magenta,
    "Cyan" => Color::Cyan,
    "Gray" => Color::Gray,
    "DarkGray" => Color::DarkGray,
    "LightRed" => Color::LightRed,
    "LightGreen" => Color::LightGreen,
    "LightYellow" => Color::LightYellow,
    "LightBlue" => Color::LightBlue,
    "LightMagenta" => Color::LightMagenta,
    "LightCyan" => Color::LightCyan,
    "White" => Color::White,
    _ => {
      let colors = theme_item.split(',').collect::<Vec<&str>>();
      if let [r, g, b] = colors.as_slice() {
        Color::Rgb(
          r.trim().parse::<u8>()?,
          g.trim().parse::<u8>()?,
          b.trim().parse::<u8>()?,
        )
      } else {
        anyhow::bail!(
          "Unknown color {:?}: use a name such as LightBlue or \"r, g, b\"",
          theme_item
        );
      }
    }
  };

  Ok(color)
}

pub fn color_to_string(color: Color) -> String {
  match color {
    Color::Reset => "Reset".to_string(),
    Color::Black => "Black".to_string(),
    Color::Red => "Red".to_string(),
    Color::Green => "Green".to_string(),
    Color::Yellow => "Yellow".to_string(),
    Color::Blue => "Blue".to_string(),
    Color::Magenta => "Magenta".to_string(),
    Color::Cyan => "Cyan".to_string(),
    Color::Gray => "Gray".to_string(),
    Color::DarkGray => "DarkGray".to_string(),
    Color::LightRed => "LightRed".to_string(),
    Color::LightGreen => "LightGreen".to_string(),
    Color::LightYellow => "LightYellow".to_string(),
    Color::LightBlue => "LightBlue".to_string(),
    Color::LightMagenta => "LightMagenta".to_string(),
    Color::LightCyan => "LightCyan".to_string(),
    Color::White => "White".to_string(),
    Color::Rgb(r, g, b) => format!("{}, {}, {}", r, g, b),
    _ => "Reset".to_string(),
  }
}

/// Concrete RGB values for the colors a terminal resolves itself. A frontend
/// that has no terminal palette (a GUI) supplies one of these to [`resolve`].
///
/// `Reset` means "the frontend's default"; a caller that needs distinct
/// foreground and background defaults uses two palettes differing only in
/// `reset`.
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
  /// RGB for [`Color::Reset`].
  pub reset: [u8; 3],
  /// RGB for the 16 named ANSI entries, indexed by ANSI number
  /// (0 = Black … 7 = Gray, 8 = DarkGray … 15 = White).
  pub ansi: [[u8; 3]; 16],
}

impl Default for Palette {
  /// The xterm default palette, with white as the `Reset` fallback.
  fn default() -> Self {
    Palette {
      reset: [255, 255, 255],
      ansi: [
        [0, 0, 0],       // Black
        [205, 0, 0],     // Red
        [0, 205, 0],     // Green
        [205, 205, 0],   // Yellow
        [0, 0, 238],     // Blue
        [205, 0, 205],   // Magenta
        [0, 205, 205],   // Cyan
        [229, 229, 229], // Gray
        [127, 127, 127], // DarkGray
        [255, 0, 0],     // LightRed
        [0, 255, 0],     // LightGreen
        [255, 255, 0],   // LightYellow
        [92, 92, 255],   // LightBlue
        [255, 0, 255],   // LightMagenta
        [0, 255, 255],   // LightCyan
        [255, 255, 255], // White
      ],
    }
  }
}

/// Resolve any [`Color`] to concrete RGB. `Rgb` passes through; named ANSI
/// colors and `Reset` come from `palette`; `Indexed` follows the xterm-256
/// layout (16 palette entries, 6×6×6 color cube, 24-step gray ramp).
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub fn resolve(color: Color, palette: &Palette) -> [u8; 3] {
  match color {
    Color::Reset => palette.reset,
    Color::Black => palette.ansi[0],
    Color::Red => palette.ansi[1],
    Color::Green => palette.ansi[2],
    Color::Yellow => palette.ansi[3],
    Color::Blue => palette.ansi[4],
    Color::Magenta => palette.ansi[5],
    Color::Cyan => palette.ansi[6],
    Color::Gray => palette.ansi[7],
    Color::DarkGray => palette.ansi[8],
    Color::LightRed => palette.ansi[9],
    Color::LightGreen => palette.ansi[10],
    Color::LightYellow => palette.ansi[11],
    Color::LightBlue => palette.ansi[12],
    Color::LightMagenta => palette.ansi[13],
    Color::LightCyan => palette.ansi[14],
    Color::White => palette.ansi[15],
    Color::Rgb(r, g, b) => [r, g, b],
    Color::Indexed(i) => match i {
      0..=15 => palette.ansi[i as usize],
      16..=231 => {
        const STEPS: [u8; 6] = [0, 95, 135, 175, 215, 255];
        let i = i - 16;
        [
          STEPS[(i / 36) as usize],
          STEPS[((i / 6) % 6) as usize],
          STEPS[(i % 6) as usize],
        ]
      }
      232..=255 => {
        let v = 8 + 10 * (i - 232);
        [v, v, v]
      }
    },
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn parse_theme_item_test() {
    assert_eq!(parse_theme_item("Reset").unwrap(), Color::Reset);
    assert_eq!(parse_theme_item("Black").unwrap(), Color::Black);
    assert_eq!(parse_theme_item("Red").unwrap(), Color::Red);
    assert_eq!(parse_theme_item("Green").unwrap(), Color::Green);
    assert_eq!(parse_theme_item("Yellow").unwrap(), Color::Yellow);
    assert_eq!(parse_theme_item("Blue").unwrap(), Color::Blue);
    assert_eq!(parse_theme_item("Magenta").unwrap(), Color::Magenta);
    assert_eq!(parse_theme_item("Cyan").unwrap(), Color::Cyan);
    assert_eq!(parse_theme_item("Gray").unwrap(), Color::Gray);
    assert_eq!(parse_theme_item("DarkGray").unwrap(), Color::DarkGray);
    assert_eq!(parse_theme_item("LightRed").unwrap(), Color::LightRed);
    assert_eq!(parse_theme_item("LightGreen").unwrap(), Color::LightGreen);
    assert_eq!(parse_theme_item("LightYellow").unwrap(), Color::LightYellow);
    assert_eq!(parse_theme_item("LightBlue").unwrap(), Color::LightBlue);
    assert_eq!(
      parse_theme_item("LightMagenta").unwrap(),
      Color::LightMagenta
    );
    assert_eq!(parse_theme_item("LightCyan").unwrap(), Color::LightCyan);
    assert_eq!(parse_theme_item("White").unwrap(), Color::White);
    assert_eq!(
      parse_theme_item("23, 43, 45").unwrap(),
      Color::Rgb(23, 43, 45)
    );
  }

  #[test]
  fn unknown_names_and_malformed_rgb_are_errors() {
    for value in [
      "blue",
      "white",
      "#1e1e2e",
      "255, 0",
      "1, 2, 3, 4",
      "",
      "300, 0, 0",
      "1, , 3",
    ] {
      assert!(
        parse_theme_item(value).is_err(),
        "{value:?} must be rejected"
      );
    }
    let error = parse_theme_item("blue").unwrap_err().to_string();
    assert!(error.contains("blue"));
    assert!(error.contains("LightBlue"));
    assert!(error.contains("r, g, b"));
  }

  #[test]
  fn terminal_preset_colors_round_trip_through_config() {
    let theme = ThemePreset::Terminal.to_theme();
    for color in [
      theme.analysis_bar,
      theme.analysis_bar_text,
      theme.active,
      theme.banner,
      theme.error_border,
      theme.error_text,
      theme.hint,
      theme.hovered,
      theme.inactive,
      theme.playbar_background,
      theme.playbar_progress,
      theme.playbar_progress_text,
      theme.playbar_text,
      theme.selected,
      theme.text,
      theme.background,
      theme.header,
      theme.highlighted_lyrics,
    ] {
      assert_eq!(parse_theme_item(&color_to_string(color)).unwrap(), color);
    }
  }

  #[test]
  fn resolve_maps_every_color_form_to_rgb() {
    let palette = Palette::default();

    assert_eq!(resolve(Color::Reset, &palette), palette.reset);
    assert_eq!(resolve(Color::Rgb(1, 2, 3), &palette), [1, 2, 3]);
    // The 17 named variants all land on a palette entry (Reset checked above).
    for (color, ansi_index) in [
      (Color::Black, 0),
      (Color::Red, 1),
      (Color::Green, 2),
      (Color::Yellow, 3),
      (Color::Blue, 4),
      (Color::Magenta, 5),
      (Color::Cyan, 6),
      (Color::Gray, 7),
      (Color::DarkGray, 8),
      (Color::LightRed, 9),
      (Color::LightGreen, 10),
      (Color::LightYellow, 11),
      (Color::LightBlue, 12),
      (Color::LightMagenta, 13),
      (Color::LightCyan, 14),
      (Color::White, 15),
    ] {
      assert_eq!(resolve(color, &palette), palette.ansi[ansi_index]);
      // Indexed 0-15 aliases the same entries.
      assert_eq!(
        resolve(Color::Indexed(ansi_index as u8), &palette),
        palette.ansi[ansi_index]
      );
    }
    // Cube corners and the gray ramp follow the xterm-256 formula.
    assert_eq!(resolve(Color::Indexed(16), &palette), [0, 0, 0]);
    assert_eq!(resolve(Color::Indexed(231), &palette), [255, 255, 255]);
    assert_eq!(resolve(Color::Indexed(196), &palette), [255, 0, 0]);
    assert_eq!(resolve(Color::Indexed(232), &palette), [8, 8, 8]);
    assert_eq!(resolve(Color::Indexed(255), &palette), [238, 238, 238]);
  }

  // `from_name` ends in a `_ => Custom` fallback, so a preset without an arm
  // there still compiles and then loads back from `config.yml` as Custom.
  #[test]
  fn every_theme_preset_round_trips_through_its_config_name() {
    let mut seen = std::collections::HashSet::new();
    for preset in ThemePreset::all() {
      let name = preset.name();
      assert_eq!(
        ThemePreset::from_name(name),
        *preset,
        "{preset:?} is saved as {name:?} but does not load back from that name"
      );
      assert!(
        seen.insert(name),
        "{preset:?} shares the name {name:?} with another preset"
      );
    }
  }

  #[test]
  fn a_frontend_without_a_terminal_offers_every_preset_but_terminal_and_custom() {
    let offered: Vec<ThemePreset> = ThemePreset::standalone().collect();

    assert!(offered.contains(&ThemePreset::Amber));
    assert!(!offered.contains(&ThemePreset::Terminal));
    assert!(!offered.contains(&ThemePreset::Custom));
    assert_eq!(offered.len(), ThemePreset::all().len() - 2);
  }
}
