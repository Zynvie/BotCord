use gpui_kit::{App, Global, Hsla, rgb};

/// The colours every view draws with. Only a dark theme for now.
#[derive(Clone, Copy)]
pub struct Colors {
    /// Title bar and server bar.
    pub base: Hsla,
    /// Channel sidebar and member list.
    pub sidebar: Hsla,
    pub chat: Hsla,
    /// Floating cards like the user panel.
    pub card: Hsla,
    pub border: Hsla,
    pub hover: Hsla,
    pub selected: Hsla,
    pub input: Hsla,
    pub text: Hsla,
    pub text_muted: Hsla,
}

impl Global for Colors {}

impl Colors {
    pub fn dark() -> Self {
        Self {
            base: rgb(0x111113).into(),
            sidebar: rgb(0x18181c).into(),
            chat: rgb(0x1d1d22).into(),
            card: rgb(0x232329).into(),
            border: rgb(0x2a2a31).into(),
            hover: rgb(0x26262c).into(),
            selected: rgb(0x2c2c34).into(),
            input: rgb(0x26262c).into(),
            text: rgb(0xececf1).into(),
            text_muted: rgb(0xa3a3ad).into(),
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
