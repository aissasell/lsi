use anyhow::{bail, Context, Result};
use ratatui::style::{Color, Modifier};
use serde::Deserialize;

/// Built-in and custom color themes supported by `lsi`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ThemeName {
    Custom,
    #[default]
    EzaDark,
    Catppuccin,
    Dracula,
    Nord,
    Gruvbox,
    TokyoNight,
    SolarizedLight,
}

impl ThemeName {
    /// All built-in themes in cycling order.
    #[allow(dead_code)]
    pub const BUILTIN: [Self; 7] = [
        Self::EzaDark,
        Self::Catppuccin,
        Self::Dracula,
        Self::Nord,
        Self::Gruvbox,
        Self::TokyoNight,
        Self::SolarizedLight,
    ];

    /// Human-readable kebab-case display name for built-in themes and the custom slot.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Custom => "custom",
            Self::EzaDark => "eza-dark",
            Self::Catppuccin => "catppuccin",
            Self::Dracula => "dracula",
            Self::Nord => "nord",
            Self::Gruvbox => "gruvbox",
            Self::TokyoNight => "tokyo-night",
            Self::SolarizedLight => "solarized-light",
        }
    }

    /// Parses one of the 7 built-in theme names case-insensitively.
    pub fn parse_builtin(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "eza-dark" => Some(Self::EzaDark),
            "catppuccin" => Some(Self::Catppuccin),
            "dracula" => Some(Self::Dracula),
            "nord" => Some(Self::Nord),
            "gruvbox" => Some(Self::Gruvbox),
            "tokyo-night" => Some(Self::TokyoNight),
            "solarized-light" => Some(Self::SolarizedLight),
            _ => None,
        }
    }

    /// Returns the next theme in the cycle.
    pub const fn next(self, has_custom: bool) -> Self {
        match self {
            Self::Custom => Self::EzaDark,
            Self::EzaDark => Self::Catppuccin,
            Self::Catppuccin => Self::Dracula,
            Self::Dracula => Self::Nord,
            Self::Nord => Self::Gruvbox,
            Self::Gruvbox => Self::TokyoNight,
            Self::TokyoNight => Self::SolarizedLight,
            Self::SolarizedLight => {
                if has_custom {
                    Self::Custom
                } else {
                    Self::EzaDark
                }
            }
        }
    }

    /// Returns the previous theme in the cycle.
    #[allow(dead_code)]
    pub const fn prev(self, has_custom: bool) -> Self {
        match self {
            Self::Custom => Self::SolarizedLight,
            Self::EzaDark => {
                if has_custom {
                    Self::Custom
                } else {
                    Self::SolarizedLight
                }
            }
            Self::Catppuccin => Self::EzaDark,
            Self::Dracula => Self::Catppuccin,
            Self::Nord => Self::Dracula,
            Self::Gruvbox => Self::Nord,
            Self::TokyoNight => Self::Gruvbox,
            Self::SolarizedLight => Self::TokyoNight,
        }
    }

    /// Builds the concrete color palette for this theme.
    pub const fn palette(self) -> Theme {
        match self {
            Self::Custom | Self::EzaDark => Theme {
                name: self,
                bg: Color::Rgb(16, 20, 26),
                fg: Color::Rgb(220, 224, 232),
                footer_bg: Color::Rgb(22, 27, 36),
                footer_fg: Color::Rgb(180, 190, 205),
                border: Color::Rgb(62, 74, 92),
                selected_bg: Color::Rgb(42, 56, 78),
                selected_fg: Color::Rgb(255, 255, 255),
                accent: Color::Rgb(97, 175, 239),
                muted: Color::Rgb(115, 125, 145),
                dir_fg: Color::Rgb(97, 175, 239),
                symlink_fg: Color::Rgb(86, 182, 194),
                broken_symlink_fg: Color::Rgb(224, 108, 117),
                exec_fg: Color::Rgb(152, 195, 121),
                hidden_fg: Color::Rgb(128, 138, 156),
                file_fg: Color::Rgb(220, 224, 232),
                code_fg: Color::Rgb(229, 192, 123),
                config_fg: Color::Rgb(198, 120, 221),
                doc_fg: Color::Rgb(97, 175, 239),
                archive_fg: Color::Rgb(224, 108, 117),
                media_fg: Color::Rgb(198, 120, 221),
                perm_dir: Color::Rgb(97, 175, 239),
                perm_read: Color::Rgb(229, 192, 123),
                perm_write: Color::Rgb(224, 108, 117),
                perm_exec: Color::Rgb(152, 195, 121),
                perm_special: Color::Rgb(198, 120, 221),
                perm_none: Color::Rgb(92, 99, 112),
                size_number: Color::Rgb(152, 195, 121),
                size_unit: Color::Rgb(105, 155, 95),
                owner_self: Color::Rgb(229, 192, 123),
                owner_other: Color::Rgb(209, 154, 102),
                group_fg: Color::Rgb(171, 178, 191),
                date_fg: Color::Rgb(86, 182, 194),
                message_success: Color::Rgb(152, 195, 121),
                message_alert: Color::Rgb(224, 108, 117),
                styles: EntryStyles::default_styles(),
            },
            Self::Catppuccin => Theme {
                name: self,
                bg: Color::Rgb(30, 30, 46),
                fg: Color::Rgb(205, 214, 244),
                footer_bg: Color::Rgb(24, 24, 37),
                footer_fg: Color::Rgb(166, 173, 200),
                border: Color::Rgb(88, 91, 112),
                selected_bg: Color::Rgb(69, 71, 90),
                selected_fg: Color::Rgb(245, 224, 220),
                accent: Color::Rgb(137, 180, 250),
                muted: Color::Rgb(127, 132, 156),
                dir_fg: Color::Rgb(137, 180, 250),
                symlink_fg: Color::Rgb(148, 226, 213),
                broken_symlink_fg: Color::Rgb(243, 139, 168),
                exec_fg: Color::Rgb(166, 227, 161),
                hidden_fg: Color::Rgb(147, 153, 178),
                file_fg: Color::Rgb(205, 214, 244),
                code_fg: Color::Rgb(249, 226, 175),
                config_fg: Color::Rgb(203, 166, 247),
                doc_fg: Color::Rgb(116, 199, 236),
                archive_fg: Color::Rgb(243, 139, 168),
                media_fg: Color::Rgb(245, 194, 231),
                perm_dir: Color::Rgb(137, 180, 250),
                perm_read: Color::Rgb(249, 226, 175),
                perm_write: Color::Rgb(243, 139, 168),
                perm_exec: Color::Rgb(166, 227, 161),
                perm_special: Color::Rgb(203, 166, 247),
                perm_none: Color::Rgb(108, 112, 134),
                size_number: Color::Rgb(166, 227, 161),
                size_unit: Color::Rgb(148, 226, 213),
                owner_self: Color::Rgb(249, 226, 175),
                owner_other: Color::Rgb(250, 179, 135),
                group_fg: Color::Rgb(186, 194, 222),
                date_fg: Color::Rgb(137, 220, 235),
                message_success: Color::Rgb(166, 227, 161),
                message_alert: Color::Rgb(243, 139, 168),
                styles: EntryStyles::default_styles(),
            },
            Self::Dracula => Theme {
                name: self,
                bg: Color::Rgb(40, 42, 54),
                fg: Color::Rgb(248, 248, 242),
                footer_bg: Color::Rgb(33, 34, 44),
                footer_fg: Color::Rgb(189, 147, 249),
                border: Color::Rgb(98, 114, 164),
                selected_bg: Color::Rgb(68, 71, 90),
                selected_fg: Color::Rgb(248, 248, 242),
                accent: Color::Rgb(189, 147, 249),
                muted: Color::Rgb(98, 114, 164),
                dir_fg: Color::Rgb(139, 233, 253),
                symlink_fg: Color::Rgb(255, 121, 198),
                broken_symlink_fg: Color::Rgb(255, 85, 85),
                exec_fg: Color::Rgb(80, 250, 123),
                hidden_fg: Color::Rgb(98, 114, 164),
                file_fg: Color::Rgb(248, 248, 242),
                code_fg: Color::Rgb(241, 250, 140),
                config_fg: Color::Rgb(189, 147, 249),
                doc_fg: Color::Rgb(139, 233, 253),
                archive_fg: Color::Rgb(255, 85, 85),
                media_fg: Color::Rgb(255, 121, 198),
                perm_dir: Color::Rgb(139, 233, 253),
                perm_read: Color::Rgb(241, 250, 140),
                perm_write: Color::Rgb(255, 85, 85),
                perm_exec: Color::Rgb(80, 250, 123),
                perm_special: Color::Rgb(189, 147, 249),
                perm_none: Color::Rgb(98, 114, 164),
                size_number: Color::Rgb(80, 250, 123),
                size_unit: Color::Rgb(139, 233, 253),
                owner_self: Color::Rgb(255, 184, 108),
                owner_other: Color::Rgb(255, 85, 85),
                group_fg: Color::Rgb(248, 248, 242),
                date_fg: Color::Rgb(189, 147, 249),
                message_success: Color::Rgb(80, 250, 123),
                message_alert: Color::Rgb(255, 85, 85),
                styles: EntryStyles::default_styles(),
            },
            Self::Nord => Theme {
                name: self,
                bg: Color::Rgb(46, 52, 64),
                fg: Color::Rgb(236, 239, 244),
                footer_bg: Color::Rgb(59, 66, 82),
                footer_fg: Color::Rgb(216, 222, 233),
                border: Color::Rgb(76, 86, 106),
                selected_bg: Color::Rgb(67, 76, 94),
                selected_fg: Color::Rgb(236, 239, 244),
                accent: Color::Rgb(136, 192, 208),
                muted: Color::Rgb(129, 140, 160),
                dir_fg: Color::Rgb(129, 161, 193),
                symlink_fg: Color::Rgb(143, 188, 187),
                broken_symlink_fg: Color::Rgb(191, 97, 106),
                exec_fg: Color::Rgb(163, 190, 140),
                hidden_fg: Color::Rgb(129, 140, 160),
                file_fg: Color::Rgb(229, 233, 240),
                code_fg: Color::Rgb(235, 203, 139),
                config_fg: Color::Rgb(180, 142, 173),
                doc_fg: Color::Rgb(136, 192, 208),
                archive_fg: Color::Rgb(191, 97, 106),
                media_fg: Color::Rgb(180, 142, 173),
                perm_dir: Color::Rgb(129, 161, 193),
                perm_read: Color::Rgb(235, 203, 139),
                perm_write: Color::Rgb(191, 97, 106),
                perm_exec: Color::Rgb(163, 190, 140),
                perm_special: Color::Rgb(180, 142, 173),
                perm_none: Color::Rgb(76, 86, 106),
                size_number: Color::Rgb(163, 190, 140),
                size_unit: Color::Rgb(143, 188, 187),
                owner_self: Color::Rgb(235, 203, 139),
                owner_other: Color::Rgb(208, 135, 112),
                group_fg: Color::Rgb(216, 222, 233),
                date_fg: Color::Rgb(136, 192, 208),
                message_success: Color::Rgb(163, 190, 140),
                message_alert: Color::Rgb(191, 97, 106),
                styles: EntryStyles::default_styles(),
            },
            Self::Gruvbox => Theme {
                name: self,
                bg: Color::Rgb(40, 40, 40),
                fg: Color::Rgb(235, 219, 178),
                footer_bg: Color::Rgb(50, 48, 47),
                footer_fg: Color::Rgb(213, 196, 161),
                border: Color::Rgb(102, 92, 84),
                selected_bg: Color::Rgb(80, 73, 69),
                selected_fg: Color::Rgb(251, 241, 199),
                accent: Color::Rgb(250, 189, 47),
                muted: Color::Rgb(146, 131, 116),
                dir_fg: Color::Rgb(131, 165, 152),
                symlink_fg: Color::Rgb(142, 192, 124),
                broken_symlink_fg: Color::Rgb(251, 73, 52),
                exec_fg: Color::Rgb(184, 187, 38),
                hidden_fg: Color::Rgb(146, 131, 116),
                file_fg: Color::Rgb(235, 219, 178),
                code_fg: Color::Rgb(250, 189, 47),
                config_fg: Color::Rgb(211, 134, 155),
                doc_fg: Color::Rgb(131, 165, 152),
                archive_fg: Color::Rgb(251, 73, 52),
                media_fg: Color::Rgb(211, 134, 155),
                perm_dir: Color::Rgb(131, 165, 152),
                perm_read: Color::Rgb(250, 189, 47),
                perm_write: Color::Rgb(251, 73, 52),
                perm_exec: Color::Rgb(184, 187, 38),
                perm_special: Color::Rgb(211, 134, 155),
                perm_none: Color::Rgb(124, 111, 100),
                size_number: Color::Rgb(184, 187, 38),
                size_unit: Color::Rgb(142, 192, 124),
                owner_self: Color::Rgb(250, 189, 47),
                owner_other: Color::Rgb(254, 128, 25),
                group_fg: Color::Rgb(213, 196, 161),
                date_fg: Color::Rgb(142, 192, 124),
                message_success: Color::Rgb(184, 187, 38),
                message_alert: Color::Rgb(251, 73, 52),
                styles: EntryStyles::default_styles(),
            },
            Self::TokyoNight => Theme {
                name: self,
                bg: Color::Rgb(26, 27, 38),
                fg: Color::Rgb(192, 202, 245),
                footer_bg: Color::Rgb(22, 22, 30),
                footer_fg: Color::Rgb(169, 177, 214),
                border: Color::Rgb(65, 72, 104),
                selected_bg: Color::Rgb(41, 46, 66),
                selected_fg: Color::Rgb(255, 255, 255),
                accent: Color::Rgb(122, 162, 247),
                muted: Color::Rgb(86, 95, 137),
                dir_fg: Color::Rgb(122, 162, 247),
                symlink_fg: Color::Rgb(115, 218, 202),
                broken_symlink_fg: Color::Rgb(247, 118, 142),
                exec_fg: Color::Rgb(158, 206, 106),
                hidden_fg: Color::Rgb(86, 95, 137),
                file_fg: Color::Rgb(192, 202, 245),
                code_fg: Color::Rgb(224, 175, 104),
                config_fg: Color::Rgb(187, 154, 247),
                doc_fg: Color::Rgb(125, 207, 255),
                archive_fg: Color::Rgb(247, 118, 142),
                media_fg: Color::Rgb(187, 154, 247),
                perm_dir: Color::Rgb(122, 162, 247),
                perm_read: Color::Rgb(224, 175, 104),
                perm_write: Color::Rgb(247, 118, 142),
                perm_exec: Color::Rgb(158, 206, 106),
                perm_special: Color::Rgb(187, 154, 247),
                perm_none: Color::Rgb(65, 72, 104),
                size_number: Color::Rgb(158, 206, 106),
                size_unit: Color::Rgb(115, 218, 202),
                owner_self: Color::Rgb(224, 175, 104),
                owner_other: Color::Rgb(255, 158, 100),
                group_fg: Color::Rgb(169, 177, 214),
                date_fg: Color::Rgb(125, 207, 255),
                message_success: Color::Rgb(158, 206, 106),
                message_alert: Color::Rgb(247, 118, 142),
                styles: EntryStyles::default_styles(),
            },
            Self::SolarizedLight => Theme {
                name: self,
                bg: Color::Rgb(253, 246, 227),
                fg: Color::Rgb(88, 110, 117),
                footer_bg: Color::Rgb(238, 232, 213),
                footer_fg: Color::Rgb(88, 110, 117),
                border: Color::Rgb(147, 161, 161),
                selected_bg: Color::Rgb(211, 203, 184),
                selected_fg: Color::Rgb(7, 54, 66),
                accent: Color::Rgb(38, 139, 210),
                muted: Color::Rgb(147, 161, 161),
                dir_fg: Color::Rgb(38, 139, 210),
                symlink_fg: Color::Rgb(42, 161, 152),
                broken_symlink_fg: Color::Rgb(220, 50, 47),
                exec_fg: Color::Rgb(133, 153, 0),
                hidden_fg: Color::Rgb(147, 161, 161),
                file_fg: Color::Rgb(88, 110, 117),
                code_fg: Color::Rgb(181, 137, 0),
                config_fg: Color::Rgb(108, 113, 196),
                doc_fg: Color::Rgb(38, 139, 210),
                archive_fg: Color::Rgb(220, 50, 47),
                media_fg: Color::Rgb(211, 54, 130),
                perm_dir: Color::Rgb(38, 139, 210),
                perm_read: Color::Rgb(181, 137, 0),
                perm_write: Color::Rgb(220, 50, 47),
                perm_exec: Color::Rgb(133, 153, 0),
                perm_special: Color::Rgb(108, 113, 196),
                perm_none: Color::Rgb(147, 161, 161),
                size_number: Color::Rgb(133, 153, 0),
                size_unit: Color::Rgb(42, 161, 152),
                owner_self: Color::Rgb(181, 137, 0),
                owner_other: Color::Rgb(203, 75, 22),
                group_fg: Color::Rgb(101, 123, 131),
                date_fg: Color::Rgb(42, 161, 152),
                message_success: Color::Rgb(133, 153, 0),
                message_alert: Color::Rgb(220, 50, 47),
                styles: EntryStyles::default_styles(),
            },
        }
    }
}

/// Configurable text modifiers for entry foregrounds and row selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EntryStyles {
    pub selected_fg: Modifier,
    pub dir_fg: Modifier,
    pub symlink_fg: Modifier,
    pub broken_symlink_fg: Modifier,
    pub exec_fg: Modifier,
    pub hidden_fg: Modifier,
    pub file_fg: Modifier,
    pub code_fg: Modifier,
    pub config_fg: Modifier,
    pub doc_fg: Modifier,
    pub archive_fg: Modifier,
    pub media_fg: Modifier,
}

impl EntryStyles {
    /// Default entry text styles matching built-in themes (`bold` on `selected_fg`, `dir_fg`, `exec_fg`).
    pub const fn default_styles() -> Self {
        Self {
            selected_fg: Modifier::BOLD,
            dir_fg: Modifier::BOLD,
            symlink_fg: Modifier::empty(),
            broken_symlink_fg: Modifier::empty(),
            exec_fg: Modifier::BOLD,
            hidden_fg: Modifier::empty(),
            file_fg: Modifier::empty(),
            code_fg: Modifier::empty(),
            config_fg: Modifier::empty(),
            doc_fg: Modifier::empty(),
            archive_fg: Modifier::empty(),
            media_fg: Modifier::empty(),
        }
    }
}

/// Concrete semantic color palette for rendering the TUI and eza-style columns.
#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
pub struct Theme {
    #[allow(dead_code)]
    pub name: ThemeName,
    pub bg: Color,
    pub fg: Color,
    pub footer_bg: Color,
    pub footer_fg: Color,
    pub border: Color,
    pub selected_bg: Color,
    pub selected_fg: Color,
    pub accent: Color,
    pub muted: Color,

    pub dir_fg: Color,
    pub symlink_fg: Color,
    pub broken_symlink_fg: Color,
    pub exec_fg: Color,
    pub hidden_fg: Color,
    pub file_fg: Color,

    pub code_fg: Color,
    pub config_fg: Color,
    pub doc_fg: Color,
    pub archive_fg: Color,
    pub media_fg: Color,

    pub perm_dir: Color,
    pub perm_read: Color,
    pub perm_write: Color,
    pub perm_exec: Color,
    pub perm_special: Color,
    pub perm_none: Color,

    pub size_number: Color,
    pub size_unit: Color,

    pub owner_self: Color,
    pub owner_other: Color,
    pub group_fg: Color,

    pub date_fg: Color,

    pub message_success: Color,
    pub message_alert: Color,

    pub styles: EntryStyles,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum ColorSpec {
    Str(String),
    Rgb([u8; 3]),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum StyleArrayItem {
    Str(String),
    Rgb([u8; 3]),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum StyledColorSpec {
    Str(String),
    Rgb([u8; 3]),
    Array(Vec<StyleArrayItem>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StyleToken {
    Regular,
    Bold,
    Italic,
    Underlined,
    Barred,
}

fn parse_style_token(raw: &str) -> Option<StyleToken> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "regular" => Some(StyleToken::Regular),
        "bold" => Some(StyleToken::Bold),
        "italic" => Some(StyleToken::Italic),
        "underlined" => Some(StyleToken::Underlined),
        "barred" => Some(StyleToken::Barred),
        _ => None,
    }
}

impl ColorSpec {
    fn to_color(&self) -> Result<Color> {
        match self {
            Self::Rgb([r, g, b]) => Ok(Color::Rgb(*r, *g, *b)),
            Self::Str(raw) => parse_color_str(raw),
        }
    }
}

fn parse_color_str(raw: &str) -> Result<Color> {
    let trimmed = raw.trim();
    if let Some(hex) = trimmed.strip_prefix('#') {
        return parse_hex_rgb(hex);
    }

    let lower = trimmed.to_ascii_lowercase();
    if let Some(inner) = lower.strip_prefix("rgb(").and_then(|s| s.strip_suffix(')')) {
        let parts: Vec<&str> = inner.split(',').collect();
        if parts.len() != 3 {
            bail!("Invalid rgb() color '{trimmed}'");
        }
        let r: u8 = parts[0]
            .trim()
            .parse()
            .with_context(|| format!("Invalid red component in '{trimmed}'"))?;
        let g: u8 = parts[1]
            .trim()
            .parse()
            .with_context(|| format!("Invalid green component in '{trimmed}'"))?;
        let b: u8 = parts[2]
            .trim()
            .parse()
            .with_context(|| format!("Invalid blue component in '{trimmed}'"))?;
        return Ok(Color::Rgb(r, g, b));
    }

    if lower.len() == 6 && lower.bytes().all(|b| b.is_ascii_hexdigit()) {
        return parse_hex_rgb(&lower);
    }

    let normalized = lower.replace(['-', '_', ' '], "");
    let color = match normalized.as_str() {
        "reset" | "default" => Color::Reset,
        "black" => Color::Black,
        "red" => Color::Red,
        "green" => Color::Green,
        "yellow" => Color::Yellow,
        "blue" => Color::Blue,
        "magenta" | "purple" => Color::Magenta,
        "cyan" => Color::Cyan,
        "gray" | "grey" => Color::Gray,
        "darkgray" | "darkgrey" => Color::DarkGray,
        "lightred" => Color::LightRed,
        "lightgreen" => Color::LightGreen,
        "lightyellow" => Color::LightYellow,
        "lightblue" => Color::LightBlue,
        "lightmagenta" | "lightpurple" => Color::LightMagenta,
        "lightcyan" => Color::LightCyan,
        "white" => Color::White,
        _ => bail!("Unknown color '{trimmed}'"),
    };
    Ok(color)
}

fn parse_hex_rgb(hex: &str) -> Result<Color> {
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("Expected 6-digit hex color, got '#{hex}'");
    }
    let r = u8::from_str_radix(&hex[0..2], 16)
        .with_context(|| format!("Invalid hex red in '#{hex}'"))?;
    let g = u8::from_str_radix(&hex[2..4], 16)
        .with_context(|| format!("Invalid hex green in '#{hex}'"))?;
    let b = u8::from_str_radix(&hex[4..6], 16)
        .with_context(|| format!("Invalid hex blue in '#{hex}'"))?;
    Ok(Color::Rgb(r, g, b))
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ThemeConfig {
    bg: Option<ColorSpec>,
    fg: Option<ColorSpec>,
    footer_bg: Option<ColorSpec>,
    footer_fg: Option<ColorSpec>,
    border: Option<ColorSpec>,
    selected_bg: Option<ColorSpec>,
    selected_fg: Option<StyledColorSpec>,
    accent: Option<ColorSpec>,
    muted: Option<ColorSpec>,

    dir_fg: Option<StyledColorSpec>,
    symlink_fg: Option<StyledColorSpec>,
    broken_symlink_fg: Option<StyledColorSpec>,
    exec_fg: Option<StyledColorSpec>,
    hidden_fg: Option<StyledColorSpec>,
    file_fg: Option<StyledColorSpec>,

    code_fg: Option<StyledColorSpec>,
    config_fg: Option<StyledColorSpec>,
    doc_fg: Option<StyledColorSpec>,
    archive_fg: Option<StyledColorSpec>,
    media_fg: Option<StyledColorSpec>,

    perm_dir: Option<ColorSpec>,
    perm_read: Option<ColorSpec>,
    perm_write: Option<ColorSpec>,
    perm_exec: Option<ColorSpec>,
    perm_special: Option<ColorSpec>,
    perm_none: Option<ColorSpec>,

    size_number: Option<ColorSpec>,
    size_unit: Option<ColorSpec>,

    owner_self: Option<ColorSpec>,
    owner_other: Option<ColorSpec>,
    group_fg: Option<ColorSpec>,

    date_fg: Option<ColorSpec>,

    message_success: Option<ColorSpec>,
    message_alert: Option<ColorSpec>,
}

fn resolve_opt_color(spec: Option<ColorSpec>, default: Color) -> Result<Color> {
    match spec {
        Some(c) => c.to_color(),
        None => Ok(default),
    }
}

fn resolve_opt_styled_color(
    spec: Option<StyledColorSpec>,
    default_color: Color,
    default_style: Modifier,
) -> Result<(Color, Modifier)> {
    match spec {
        None => Ok((default_color, default_style)),
        Some(StyledColorSpec::Str(raw)) => Ok((parse_color_str(&raw)?, default_style)),
        Some(StyledColorSpec::Rgb([r, g, b])) => Ok((Color::Rgb(r, g, b), default_style)),
        Some(StyledColorSpec::Array(items)) => {
            if items.is_empty() {
                bail!("Empty style array");
            }

            let (color, style_items) = match &items[0] {
                StyleArrayItem::Rgb([r, g, b]) => (Color::Rgb(*r, *g, *b), &items[1..]),
                StyleArrayItem::Str(raw) => {
                    if parse_style_token(raw).is_some() {
                        (default_color, &items[..])
                    } else if let Ok(c) = parse_color_str(raw) {
                        (c, &items[1..])
                    } else {
                        bail!("Unknown color or text style '{raw}'");
                    }
                }
            };

            if style_items.is_empty() {
                return Ok((color, default_style));
            }

            let mut has_regular = false;
            let mut has_bold = false;
            let mut has_italic = false;
            let mut has_underlined = false;
            let mut has_barred = false;

            for item in style_items {
                match item {
                    StyleArrayItem::Rgb(_) => {
                        bail!("RGB color must be the first element in a style array");
                    }
                    StyleArrayItem::Str(raw) => match parse_style_token(raw) {
                        Some(StyleToken::Regular) => has_regular = true,
                        Some(StyleToken::Bold) => has_bold = true,
                        Some(StyleToken::Italic) => has_italic = true,
                        Some(StyleToken::Underlined) => has_underlined = true,
                        Some(StyleToken::Barred) => has_barred = true,
                        None => {
                            if parse_color_str(raw).is_ok() {
                                bail!("Color '{raw}' must be the first element in a style array");
                            }
                            bail!("Unknown text style '{raw}'");
                        }
                    },
                }
            }

            let mut mods = Modifier::empty();
            if has_bold && !has_regular {
                mods |= Modifier::BOLD;
            }
            if has_italic {
                mods |= Modifier::ITALIC;
            }
            if has_underlined {
                mods |= Modifier::UNDERLINED;
            }
            if has_barred {
                mods |= Modifier::CROSSED_OUT;
            }
            Ok((color, mods))
        }
    }
}

impl Theme {
    /// Returns `true` when the palette background has light luminance.
    pub const fn is_light(&self) -> bool {
        match self.bg {
            Color::Rgb(r, g, b) => (r as u32 * 299 + g as u32 * 587 + b as u32 * 114) / 1000 > 140,
            Color::White | Color::Gray | Color::LightYellow | Color::LightCyan => true,
            _ => false,
        }
    }

    /// Parses a custom theme from TOML content, merging omitted colors and styles from `eza-dark`.
    pub fn from_toml_str(content: &str) -> Result<Self> {
        let cfg: ThemeConfig = toml::from_str(content).context("Failed to parse theme file")?;
        let base = ThemeName::EzaDark.palette();

        let (selected_fg, selected_fg_style) =
            resolve_opt_styled_color(cfg.selected_fg, base.selected_fg, base.styles.selected_fg)?;
        let (dir_fg, dir_fg_style) =
            resolve_opt_styled_color(cfg.dir_fg, base.dir_fg, base.styles.dir_fg)?;
        let (symlink_fg, symlink_fg_style) =
            resolve_opt_styled_color(cfg.symlink_fg, base.symlink_fg, base.styles.symlink_fg)?;
        let (broken_symlink_fg, broken_symlink_fg_style) = resolve_opt_styled_color(
            cfg.broken_symlink_fg,
            base.broken_symlink_fg,
            base.styles.broken_symlink_fg,
        )?;
        let (exec_fg, exec_fg_style) =
            resolve_opt_styled_color(cfg.exec_fg, base.exec_fg, base.styles.exec_fg)?;
        let (hidden_fg, hidden_fg_style) =
            resolve_opt_styled_color(cfg.hidden_fg, base.hidden_fg, base.styles.hidden_fg)?;
        let (file_fg, file_fg_style) =
            resolve_opt_styled_color(cfg.file_fg, base.file_fg, base.styles.file_fg)?;
        let (code_fg, code_fg_style) =
            resolve_opt_styled_color(cfg.code_fg, base.code_fg, base.styles.code_fg)?;
        let (config_fg, config_fg_style) =
            resolve_opt_styled_color(cfg.config_fg, base.config_fg, base.styles.config_fg)?;
        let (doc_fg, doc_fg_style) =
            resolve_opt_styled_color(cfg.doc_fg, base.doc_fg, base.styles.doc_fg)?;
        let (archive_fg, archive_fg_style) =
            resolve_opt_styled_color(cfg.archive_fg, base.archive_fg, base.styles.archive_fg)?;
        let (media_fg, media_fg_style) =
            resolve_opt_styled_color(cfg.media_fg, base.media_fg, base.styles.media_fg)?;

        Ok(Self {
            name: ThemeName::Custom,
            bg: resolve_opt_color(cfg.bg, base.bg)?,
            fg: resolve_opt_color(cfg.fg, base.fg)?,
            footer_bg: resolve_opt_color(cfg.footer_bg, base.footer_bg)?,
            footer_fg: resolve_opt_color(cfg.footer_fg, base.footer_fg)?,
            border: resolve_opt_color(cfg.border, base.border)?,
            selected_bg: resolve_opt_color(cfg.selected_bg, base.selected_bg)?,
            selected_fg,
            accent: resolve_opt_color(cfg.accent, base.accent)?,
            muted: resolve_opt_color(cfg.muted, base.muted)?,
            dir_fg,
            symlink_fg,
            broken_symlink_fg,
            exec_fg,
            hidden_fg,
            file_fg,
            code_fg,
            config_fg,
            doc_fg,
            archive_fg,
            media_fg,
            perm_dir: resolve_opt_color(cfg.perm_dir, base.perm_dir)?,
            perm_read: resolve_opt_color(cfg.perm_read, base.perm_read)?,
            perm_write: resolve_opt_color(cfg.perm_write, base.perm_write)?,
            perm_exec: resolve_opt_color(cfg.perm_exec, base.perm_exec)?,
            perm_special: resolve_opt_color(cfg.perm_special, base.perm_special)?,
            perm_none: resolve_opt_color(cfg.perm_none, base.perm_none)?,
            size_number: resolve_opt_color(cfg.size_number, base.size_number)?,
            size_unit: resolve_opt_color(cfg.size_unit, base.size_unit)?,
            owner_self: resolve_opt_color(cfg.owner_self, base.owner_self)?,
            owner_other: resolve_opt_color(cfg.owner_other, base.owner_other)?,
            group_fg: resolve_opt_color(cfg.group_fg, base.group_fg)?,
            date_fg: resolve_opt_color(cfg.date_fg, base.date_fg)?,
            message_success: resolve_opt_color(cfg.message_success, base.message_success)?,
            message_alert: resolve_opt_color(cfg.message_alert, base.message_alert)?,
            styles: EntryStyles {
                selected_fg: selected_fg_style,
                dir_fg: dir_fg_style,
                symlink_fg: symlink_fg_style,
                broken_symlink_fg: broken_symlink_fg_style,
                exec_fg: exec_fg_style,
                hidden_fg: hidden_fg_style,
                file_fg: file_fg_style,
                code_fg: code_fg_style,
                config_fg: config_fg_style,
                doc_fg: doc_fg_style,
                archive_fg: archive_fg_style,
                media_fg: media_fg_style,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_cycle_round_trips() {
        let start = ThemeName::EzaDark;
        let mut current = start;
        for _ in 0..ThemeName::BUILTIN.len() {
            current = current.next(false);
        }
        assert_eq!(current, start);

        for theme in ThemeName::BUILTIN {
            assert_eq!(theme.next(false).prev(false), theme);
            assert_eq!(theme.palette().name, theme);
        }

        // Cycling with a custom theme includes Custom after SolarizedLight
        let mut custom_cycle = ThemeName::Custom;
        for _ in 0..=ThemeName::BUILTIN.len() {
            custom_cycle = custom_cycle.next(true);
        }
        assert_eq!(custom_cycle, ThemeName::Custom);
        assert_eq!(ThemeName::SolarizedLight.next(true), ThemeName::Custom);
        assert_eq!(ThemeName::Custom.prev(true), ThemeName::SolarizedLight);
        assert_eq!(ThemeName::EzaDark.prev(true), ThemeName::Custom);
    }

    #[test]
    fn parses_builtin_theme_names_only() {
        for theme in ThemeName::BUILTIN {
            assert_eq!(ThemeName::parse_builtin(theme.as_str()), Some(theme));
            assert_eq!(
                ThemeName::parse_builtin(&theme.as_str().to_ascii_uppercase()),
                Some(theme)
            );
        }
        assert_eq!(ThemeName::parse_builtin("custom"), None);
        assert_eq!(ThemeName::parse_builtin("my-theme"), None);
        assert_eq!(ThemeName::parse_builtin("catppuccin-mocha-mauve"), None);
    }

    #[test]
    fn parses_custom_theme_toml_colors() {
        let toml_str = r##"
            bg = "#112233"
            fg = "445566"
            accent = [10, 20, 30]
            border = "rgb(100, 110, 120)"
            dir_fg = "light-blue"
            exec_fg = "green"
            muted = "reset"
        "##;

        let theme = Theme::from_toml_str(toml_str).expect("valid custom theme");
        assert_eq!(theme.name, ThemeName::Custom);
        assert_eq!(theme.bg, Color::Rgb(0x11, 0x22, 0x33));
        assert_eq!(theme.fg, Color::Rgb(0x44, 0x55, 0x66));
        assert_eq!(theme.accent, Color::Rgb(10, 20, 30));
        assert_eq!(theme.border, Color::Rgb(100, 110, 120));
        assert_eq!(theme.dir_fg, Color::LightBlue);
        assert_eq!(theme.exec_fg, Color::Green);
        assert_eq!(theme.muted, Color::Reset);
        // Unspecified fields fall back to EzaDark
        assert_eq!(theme.code_fg, ThemeName::EzaDark.palette().code_fg);
        assert_eq!(theme.styles, EntryStyles::default_styles());
    }

    #[test]
    fn parses_custom_entry_text_styles_and_conflict_rules() {
        let base = ThemeName::EzaDark.palette();
        let toml_str = r##"
            selected_fg = ["#ffffff", "regular"]
            dir_fg = [[97, 175, 239], "BOLD", "Italic"]
            symlink_fg = ["#56b6c2"]
            broken_symlink_fg = ["Barred"]
            exec_fg = "#98c379"
            hidden_fg = ["regular"]
            file_fg = ["#dce0e8", "italic", "underlined"]
            code_fg = ["#e5c07b", "bold", "italic", "underlined", "barred"]
            config_fg = ["#fab387", "regular", "bold"]
            doc_fg = ["#61afef", "Underlined"]
            archive_fg = ["#e06c75", "bold", "regular", "italic"]
            media_fg = ["rgb(198, 120, 221)", "barred", "bold"]
        "##;

        let theme = Theme::from_toml_str(toml_str).expect("valid styled theme");
        assert_eq!(theme.selected_fg, Color::Rgb(0xff, 0xff, 0xff));
        assert_eq!(theme.styles.selected_fg, Modifier::empty());

        assert_eq!(theme.dir_fg, Color::Rgb(97, 175, 239));
        assert_eq!(theme.styles.dir_fg, Modifier::BOLD | Modifier::ITALIC);

        // Color-only array keeps default style
        assert_eq!(theme.symlink_fg, Color::Rgb(0x56, 0xb6, 0xc2));
        assert_eq!(theme.styles.symlink_fg, Modifier::empty());

        // Style-only array inherits eza-dark color
        assert_eq!(theme.broken_symlink_fg, base.broken_symlink_fg);
        assert_eq!(theme.styles.broken_symlink_fg, Modifier::CROSSED_OUT);

        // Plain color on exec_fg preserves default bold
        assert_eq!(theme.exec_fg, Color::Rgb(0x98, 0xc3, 0x79));
        assert_eq!(theme.styles.exec_fg, Modifier::BOLD);

        assert_eq!(theme.hidden_fg, base.hidden_fg);
        assert_eq!(theme.styles.hidden_fg, Modifier::empty());

        assert_eq!(
            theme.styles.file_fg,
            Modifier::ITALIC | Modifier::UNDERLINED
        );
        assert_eq!(
            theme.styles.code_fg,
            Modifier::BOLD | Modifier::ITALIC | Modifier::UNDERLINED | Modifier::CROSSED_OUT
        );

        // regular + bold ignores bold (both orders) while keeping other styles
        assert_eq!(theme.styles.config_fg, Modifier::empty());
        assert_eq!(theme.styles.doc_fg, Modifier::UNDERLINED);
        assert_eq!(theme.styles.archive_fg, Modifier::ITALIC);
        assert_eq!(theme.media_fg, Color::Rgb(198, 120, 221));
        assert_eq!(theme.styles.media_fg, Modifier::CROSSED_OUT | Modifier::BOLD);

        // Color-only directory override keeps default bold, while explicit regular clears it
        let color_only_dir = Theme::from_toml_str("dir_fg = \"#89b4fa\"\n").unwrap();
        assert_eq!(color_only_dir.styles.dir_fg, Modifier::BOLD);
        let regular_dir = Theme::from_toml_str("dir_fg = [\"#89b4fa\", \"regular\"]\n").unwrap();
        assert_eq!(regular_dir.styles.dir_fg, Modifier::empty());
    }

    #[test]
    fn rejects_invalid_style_arrays_aliases_and_non_targeted_keys() {
        let invalid_cases = [
            "doc_fg = []",
            "doc_fg = [\"#61afef\", \"underline\"]",
            "doc_fg = [\"#61afef\", \"strikethrough\"]",
            "doc_fg = [\"#61afef\", \"normal\"]",
            "doc_fg = [\"#61afef\", \"blink\"]",
            "doc_fg = [\"bold\", \"#ffffff\"]",
            "doc_fg = [\"#ffffff\", [1, 2, 3]]",
            "fg = [\"#ffffff\", \"bold\"]",
            "owner_self = [\"#ffffff\", \"bold\"]",
            "message_success = [\"#00ff00\", \"bold\"]",
        ];

        for case in invalid_cases {
            assert!(
                Theme::from_toml_str(case).is_err(),
                "expected '{case}' to be rejected"
            );
        }
    }

    #[test]
    fn parses_message_colors_and_inherits_defaults() {
        let base = ThemeName::EzaDark.palette();

        // Inherited defaults when omitted
        let inherited = Theme::from_toml_str("fg = \"#ffffff\"\n").unwrap();
        assert_eq!(inherited.message_success, base.message_success);
        assert_eq!(inherited.message_alert, base.message_alert);

        // Hex + RGB array overrides
        let custom_hex_rgb = Theme::from_toml_str(
            r##"
            message_success = "#00ff88"
            message_alert = [255, 64, 64]
        "##,
        )
        .unwrap();
        assert_eq!(custom_hex_rgb.message_success, Color::Rgb(0x00, 0xff, 0x88));
        assert_eq!(custom_hex_rgb.message_alert, Color::Rgb(255, 64, 64));

        // Named terminal colors
        let named = Theme::from_toml_str(
            r#"
            message_success = "green"
            message_alert = "lightred"
        "#,
        )
        .unwrap();
        assert_eq!(named.message_success, Color::Green);
        assert_eq!(named.message_alert, Color::LightRed);
    }

    #[test]
    fn is_light_handles_bright_rgb_without_overflow_and_rejects_multibyte_hex() {
        assert!(ThemeName::SolarizedLight.palette().is_light());
        assert!(!ThemeName::EzaDark.palette().is_light());

        let mut white_theme = ThemeName::EzaDark.palette();
        white_theme.bg = Color::Rgb(255, 255, 255);
        assert!(white_theme.is_light());

        // 6 UTF-8 bytes ("a🎉b" = 1 + 4 + 1) must error cleanly rather than panicking on slice boundaries.
        assert!(parse_color_str("#a🎉b").is_err());
    }
}
