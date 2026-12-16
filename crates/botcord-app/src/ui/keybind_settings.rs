//! Settings > Keybinds: keys that work from anywhere on the desktop, and
//! the shortcuts BotCord always has.

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;

use super::voice_settings::key_label;
use crate::{keybinds::{AppKeybinds, Toggle}, settings::AppSettings, theme::ActiveColors, voice::AppVoice};

/// A key that can be recorded on this page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bind {
    PushToTalk,
    Toggle(Toggle),
}

impl Bind {
    const ALL: [Self; 3] = [Self::PushToTalk, Self::Toggle(Toggle::Mute), Self::Toggle(Toggle::Deafen)];

    fn name(self) -> &'static str {
        match self {
            Self::PushToTalk => "Push to Talk",
            Self::Toggle(toggle) => toggle.name(),
        }
    }

    fn about(self) -> &'static str {
        match self {
            Self::PushToTalk => "Sends your microphone while held, when Input Mode in Voice & Audio is Push to Talk.",
            Self::Toggle(Toggle::Mute) => "Mutes or unmutes your microphone.",
            Self::Toggle(Toggle::Deafen) => "Deafens or undeafens you, so you hear no one.",
        }
    }

    fn key(self, cx: &App) -> Option<String> {
        match self {
            Self::PushToTalk => AppSettings::voice(cx).push_to_talk_key.clone(),
            Self::Toggle(toggle) => toggle.key(cx),
        }
    }

    /// Saves `key`, or takes the key away with `None`.
    pub fn set(self, key: Option<String>, cx: &mut App) {
        match self {
            Self::PushToTalk => AppSettings::set_voice(cx, move |voice| voice.push_to_talk_key = key),
            Self::Toggle(toggle) => toggle.set_key(key, cx),
        }
    }

    /// Why the key works only while BotCord is focused.
    fn error(self, cx: &App) -> Option<SharedString> {
        match self {
            Self::PushToTalk => cx.try_global::<AppVoice>().and_then(|voice| voice.0.read(cx).hotkey_error.clone()),
            Self::Toggle(toggle) => cx.try_global::<AppKeybinds>().and_then(|keybinds| keybinds.0.read(cx).error(toggle)),
        }
    }
}

/// What BotCord always does with these keys.
const BUILT_IN: [(&str, &[&[&str]]); 11] = [
    ("Quick Switcher", &[&["Ctrl", "K"]]),
    ("Send Message", &[&["Enter"]]),
    ("New Line", &[&["Shift", "Enter"]]),
    ("Bold", &[&["Ctrl", "B"]]),
    ("Italic", &[&["Ctrl", "I"]]),
    ("Underline", &[&["Ctrl", "U"]]),
    ("Zoom In", &[&["Ctrl", "+"]]),
    ("Zoom Out", &[&["Ctrl", "-"]]),
    ("Reset Zoom", &[&["Ctrl", "0"]]),
    ("Close a Popup or Cancel a Reply", &[&["Esc"]]),
    ("Open DevTools (Developer Mode)", &[&["F12"], &["Ctrl", "Shift", "I"]]),
];

fn heading(text: &'static str, cx: &App) -> Div {
    let c = cx.colors();
    div().mb(px(8.)).text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(c.text_muted).child(text)
}

/// One key drawn as a keycap.
fn keycap(label: String, cx: &App) -> Div {
    let c = cx.colors();
    div()
        .h(px(24.))
        .min_w(px(24.))
        .px(px(7.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .bg(c.input)
        .border_1()
        .border_b_2()
        .border_color(c.border)
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(label)
}

/// The page. `recording` is the key the next press becomes; `record`
/// starts or stops that.
pub fn render(recording: Option<Bind>, record: impl Fn(Option<Bind>, &mut App) + Clone + 'static, cx: &App) -> impl IntoElement {
    let c = cx.colors();
    let row = |bind: Bind| {
        let key = bind.key(cx);
        let now = recording == Some(bind);
        let error = bind.error(cx).filter(|_| key.is_some());
        let id = SharedString::from(format!("{bind:?}"));
        let (start, clear) = (record.clone(), record.clone());
        div()
            .p(px(16.))
            .rounded(px(8.))
            .bg(c.card)
            .border_1()
            .border_color(if now { c.danger } else { c.border })
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_size(px(16.)).font_weight(FontWeight::MEDIUM).child(bind.name()))
                            .child(div().mt(px(2.)).text_size(px(14.)).line_height(px(20.)).text_color(c.text_muted).child(bind.about())),
                    )
                    .child(
                        div()
                            .id(id.clone())
                            .w(px(180.))
                            .h(px(40.))
                            .px(px(12.))
                            .flex()
                            .items_center()
                            .justify_between()
                            .rounded(px(8.))
                            .bg(c.input)
                            .border_1()
                            .border_color(if now { c.danger } else { c.border })
                            .cursor_pointer()
                            .text_size(px(14.))
                            .on_click(move |_, _, cx| start(if now { None } else { Some(bind) }, cx))
                            .child(match (&key, now) {
                                (_, true) => div().text_color(c.danger).child("Press a key…"),
                                (Some(key), false) => div().font_weight(FontWeight::SEMIBOLD).child(key_label(key)),
                                (None, false) => div().text_color(c.text_muted).child("Record Keybind"),
                            })
                            .child(Icon::new(IconName::Keyboard).size(px(16.)).text_color(if now { c.danger } else { c.text_muted })),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("clear-{id}")))
                            .size(px(32.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .cursor_pointer()
                            .text_color(c.text_muted)
                            .hover(|style| style.bg(c.hover).text_color(c.danger))
                            .when(key.is_none(), |this| this.invisible())
                            .on_click(move |_, _, cx| {
                                clear(None, cx);
                                bind.set(None, cx);
                            })
                            .child(Icon::new(IconName::X).size(px(16.))),
                    ),
            )
            .when_some(error, |this, error| this.child(div().text_size(px(13.)).text_color(c.warning).child(error)))
    };

    div()
        .flex()
        .flex_col()
        .child(heading("GLOBAL KEYBINDS", cx))
        .child(
            div()
                .mb(px(12.))
                .text_size(px(14.))
                .line_height(px(20.))
                .text_color(c.text_muted)
                .child("These work in other apps too, as Discord's do. Click a box and press a key; Esc stops without changing it."),
        )
        .child(div().flex().flex_col().gap(px(8.)).children(Bind::ALL.map(row)))
        .child(div().mt(px(32.)).child(heading("BUILT-IN SHORTCUTS", cx)))
        .children(BUILT_IN.iter().map(|(name, combos)| {
            div()
                .py(px(10.))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(16.))
                .border_b_1()
                .border_color(c.border)
                .text_size(px(14.))
                .child(div().flex_1().min_w_0().child(*name))
                .child(div().flex().items_center().gap(px(10.)).children(combos.iter().enumerate().map(|(i, combo)| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .when(i > 0, |this| this.child(div().mr(px(6.)).text_size(px(12.)).text_color(c.text_muted).child("or")))
                        .children(combo.iter().map(|key| keycap((*key).to_owned(), cx)))
                })))
        }))
}
