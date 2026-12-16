use gpui_kit::component::Theme;
use gpui_kit::{App, Global, Hsla, black, rgb, white};

/// The colors every view draws with: Discord's Dark or Onyx, or a color
/// theme drawn over a gradient.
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
    /// The main window's own surfaces: the same as `base`, `sidebar` and
    /// `chat`, but see-through with a color theme so its gradient shows.
    /// Popups and modals keep the solid ones.
    pub layer_base: Hsla,
    pub layer_sidebar: Hsla,
    pub layer_chat: Hsla,
    /// A color theme's gradient, top to bottom, behind the whole window.
    pub backdrop: Option<(Hsla, Hsla)>,
}

/// One of the color themes to pick from, as Discord's gradients.
pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    pub from: u32,
    pub to: u32,
}

/// Discord's dark color themes. The light ones are left out.
pub const PRESETS: &[Preset] = &[
    Preset { id: "midnight-blurple", name: "Midnight Blurple", from: 0x5348ca, to: 0x140730 },
    Preset { id: "crimson-moon", name: "Crimson Moon", from: 0x950909, to: 0x000000 },
    Preset { id: "chroma-glow", name: "Chroma Glow", from: 0x0e9dbe, to: 0x7c07d6 },
    Preset { id: "forest", name: "Forest", from: 0x142215, to: 0x5a7c58 },
    Preset { id: "under-the-sea", name: "Under the Sea", from: 0x647962, to: 0x6a8482 },
    Preset { id: "retro-storm", name: "Retro Storm", from: 0x3a7ca1, to: 0x58579a },
    Preset { id: "neon-nights", name: "Neon Nights", from: 0x01a89e, to: 0xb43898 },
    Preset { id: "sepia", name: "Sepia", from: 0x857664, to: 0x5b4421 },
    Preset { id: "dusk", name: "Dusk", from: 0x665069, to: 0x91a3d1 },
    Preset { id: "mars", name: "Mars", from: 0x895240, to: 0x8f4343 },
    Preset { id: "aurora", name: "Aurora", from: 0x062053, to: 0x13b6ec },
    Preset { id: "sunset", name: "Sunset", from: 0x48288c, to: 0xdb7f4b },
    Preset { id: "strawberry-lemonade", name: "Strawberry Lemonade", from: 0xaf1a6c, to: 0xf26d25 },
];

/// Mixes `amount` of `over` into `under`.
fn mix(under: u32, over: u32, amount: f32) -> u32 {
    let channel = |shift: u32| {
        let (a, b) = (((under >> shift) & 0xff) as f32, ((over >> shift) & 0xff) as f32);
        ((a + (b - a) * amount).round() as u32) << shift
    };
    channel(16) | channel(8) | channel(0)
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
            layer_base: rgb(0x111113).into(),
            layer_sidebar: rgb(0x18181c).into(),
            layer_chat: rgb(0x1d1d22).into(),
            backdrop: None,
        }
    }

    /// Discord's darkest theme, close to black.
    pub fn onyx() -> Self {
        Self {
            base: rgb(0x050506).into(),
            sidebar: rgb(0x0b0b0d).into(),
            chat: rgb(0x0f0f11).into(),
            card: rgb(0x17171a).into(),
            tooltip: rgb(0x000000).into(),
            border: rgb(0x1f1f24).into(),
            hover: rgb(0x19191d).into(),
            message_hover: rgb(0x141417).into(),
            selected: rgb(0x212126).into(),
            input: rgb(0x18181c).into(),
            layer_base: rgb(0x050506).into(),
            layer_sidebar: rgb(0x0b0b0d).into(),
            layer_chat: rgb(0x0f0f11).into(),
            ..Self::dark()
        }
    }

    /// A color theme: the gradient from `from` to `to`, with dark see-through
    /// surfaces over it and solid ones tinted by it for popups.
    pub fn gradient(from: u32, to: u32) -> Self {
        let middle = mix(from, to, 0.5);
        let tint = |amount: f32, dark: u32| -> Hsla { rgb(mix(dark, middle, amount)).into() };
        Self {
            base: tint(0.16, 0x0b0b0d),
            sidebar: tint(0.18, 0x121215),
            chat: tint(0.18, 0x17171b),
            card: tint(0.15, 0x1e1e23),
            tooltip: tint(0.1, 0x0a0a0c),
            input: tint(0.15, 0x202026),
            border: white().opacity(0.08),
            hover: white().opacity(0.06),
            selected: white().opacity(0.1),
            message_hover: black().opacity(0.12),
            layer_base: black().opacity(0.45),
            layer_sidebar: black().opacity(0.3),
            layer_chat: black().opacity(0.16),
            backdrop: Some((rgb(from).into(), rgb(to).into())),
            ..Self::dark()
        }
    }

    /// The theme saved under `id`: "onyx", a preset's id or "custom".
    pub fn named(id: &str, custom: Option<[u32; 2]>) -> Self {
        match id {
            "onyx" => Self::onyx(),
            "custom" => custom.map_or_else(Self::dark, |[from, to]| Self::gradient(from, to)),
            id => PRESETS.iter().find(|preset| preset.id == id).map_or_else(Self::dark, |preset| Self::gradient(preset.from, preset.to)),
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
