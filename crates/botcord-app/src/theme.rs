use gpui_kit::component::Theme;
use gpui_kit::{App, Global, Hsla, rgb, white};

/// The colors every view draws with. Only a dark theme for now.
#[derive(Clone, Copy)]
pub struct Colors {
    /// Title bar and server bar.
    pub base: Hsla,
    /// Channel sidebar and member list.
    pub sidebar: Hsla,
    pub chat: Hsla,
    /// Floating cards like the user panel.
    pub card: Hsla,
    pub tooltip: Hsla,
    pub border: Hsla,
    pub hover: Hsla,
    /// Behind a message under the mouse.
    pub message_hover: Hsla,
    pub selected: Hsla,
    pub input: Hsla,
    pub text: Hsla,
    pub text_muted: Hsla,
    pub accent: Hsla,
    pub link: Hsla,
    pub danger: Hsla,
    pub success: Hsla,
    /// Waiting, like a call still connecting.
    pub warning: Hsla,
}

impl Global for Colors {}

impl Colors {
    pub fn dark() -> Self {
        Self {
            base: rgb(0x111113).into(),
            sidebar: rgb(0x18181c).into(),
            chat: rgb(0x1d1d22).into(),
            card: rgb(0x232329).into(),
            tooltip: rgb(0x0e0e10).into(),
            border: rgb(0x2a2a31).into(),
            hover: rgb(0x26262c).into(),
            message_hover: rgb(0x232329).into(),
            selected: rgb(0x2c2c34).into(),
            input: rgb(0x26262c).into(),
            text: rgb(0xececf1).into(),
            text_muted: rgb(0xa3a3ad).into(),
            accent: rgb(0x6d74e8).into(),
            link: rgb(0x8f9bff).into(),
            danger: rgb(0xf2606a).into(),
            success: rgb(0x43a25a).into(),
            warning: rgb(0xf0b232).into(),
        }
    }
}

pub trait ActiveColors {
    fn colors(&self) -> Colors;
}

impl ActiveColors for App {
    fn colors(&self) -> Colors {
        *self.global::<Colors>()
    }
}

/// Makes GPUI Kit's buttons, inputs and focus rings use our accent color.
pub fn apply_to_components(colors: &Colors, cx: &mut App) {
    let accent = colors.accent;
    Theme::update(cx, |theme| {
        let hover = rgb(0x7d84ef).into();
        let active = rgb(0x5f66d9).into();
        theme.primary = accent;
        theme.primary_hover = hover;
        theme.primary_active = active;
        theme.primary_foreground = white();
        theme.button_primary = accent;
        theme.button_primary_hover = hover;
        theme.button_primary_active = active;
        theme.button_primary_foreground = white();
        theme.ring = accent;
        theme.font_family = crate::assets::UI_FONT.into();
    });
}
