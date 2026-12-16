//! Settings > Voice & Audio: devices, volumes, and when the microphone
//! sends.

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;

use botcord_voice::SILENCE_DB;

use super::{context_menu::{self, MenuItem}, slider::Slider};
use crate::{settings::AppSettings, theme::ActiveColors, voice::AppVoice};

/// Which device list a dropdown shows.
#[derive(Clone, Copy)]
enum Device {
    Input,
    Output,
}

fn heading(text: &'static str, cx: &App) -> Div {
    let c = cx.colors();
    div().mb(px(8.)).text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(c.text_muted).child(text)
}

fn device_picker(kind: Device, cx: &App) -> impl IntoElement {
    let c = cx.colors();
    let voice = AppSettings::voice(cx);
    let current = match kind {
        Device::Input => voice.input_device.clone(),
        Device::Output => voice.output_device.clone(),
    };
    let id = match kind {
        Device::Input => "input-device",
        Device::Output => "output-device",
    };
    div()
        .id(id)
        .h(px(40.))
        .px(px(12.))
        .flex()
        .items_center()
        .gap_2()
        .rounded(px(8.))
        .bg(c.input)
        .border_1()
        .border_color(c.border)
        .cursor_pointer()
        .hover(|style| style.border_color(c.text_muted))
        .on_click(move |event, window, cx| {
            // Asked for each time, so a device plugged in since shows up.
            let names = match kind {
                Device::Input => botcord_voice::input_devices(),
                Device::Output => botcord_voice::output_devices(),
            };
            let choose = move |name: Option<String>| {
                move |_: &mut Window, cx: &mut App| {
                    let name = name.clone();
                    AppSettings::set_voice(cx, move |voice| match kind {
                        Device::Input => voice.input_device = name,
                        Device::Output => voice.output_device = name,
                    });
                }
            };
            let mut items = vec![MenuItem::action("Default", choose(None))];
            items.extend(names.into_iter().map(|name| MenuItem::action(name.clone(), choose(Some(name)))));
            context_menu::open(items, event.position(), window, cx);
        })
        .child(div().flex_1().truncate().text_size(px(14.)).child(current.unwrap_or_else(|| "Default".into())))
        .child(Icon::new(IconName::ChevronDown).size(px(16.)).text_color(c.text_muted))
}

fn volume_slider(kind: Device, cx: &App) -> impl IntoElement {
    let c = cx.colors();
    let voice = AppSettings::voice(cx);
    let percent = match kind {
        Device::Input => voice.input_volume,
        Device::Output => voice.output_volume,
    };
    let id = match kind {
        Device::Input => "input-volume",
        Device::Output => "output-volume",
    };
    div()
        .flex()
        .items_center()
        .gap_3()
        .child(Slider::new(id, percent as f32 / 200., move |value, _, cx| {
            let percent = (value * 200.).round() as u32;
            // Snaps to 100% near the middle.
            let percent = if percent.abs_diff(100) <= 4 { 100 } else { percent };
            AppSettings::set_voice(cx, move |voice| match kind {
                Device::Input => voice.input_volume = percent,
                Device::Output => voice.output_volume = percent,
            });
        }))
        .child(div().w(px(44.)).text_right().text_size(px(13.)).text_color(c.text_muted).child(format!("{percent}%")))
}

fn mode_row(push_to_talk: bool, cx: &App) -> impl IntoElement {
    let c = cx.colors();
    let picked = AppSettings::voice(cx).push_to_talk == push_to_talk;
    let (title, about) = if push_to_talk {
        ("Push to Talk", "Sends only while you hold the shortcut, in BotCord or any other app.")
    } else {
        ("Voice Activity", "Sends whenever the microphone hears something louder than the sensitivity below.")
    };
    div()
        .id(if push_to_talk { "mode-ptt" } else { "mode-vad" })
        .p(px(12.))
        .flex()
        .items_center()
        .gap_3()
        .rounded(px(8.))
        .bg(if picked { c.selected } else { c.card })
        .cursor_pointer()
        .hover(|style| style.bg(c.selected))
        .on_click(move |_, _, cx| AppSettings::set_voice(cx, move |voice| voice.push_to_talk = push_to_talk))
        .child(
            div()
                .size(px(20.))
                .flex_none()
                .rounded_full()
                .border_2()
                .border_color(if picked { c.accent } else { c.text_muted })
                .flex()
                .items_center()
                .justify_center()
                .when(picked, |this| this.child(div().size(px(10.)).rounded_full().bg(c.accent))),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .child(div().text_size(px(15.)).font_weight(FontWeight::MEDIUM).child(title))
                .child(div().text_size(px(13.)).text_color(c.text_muted).child(about)),
        )
}

/// Shows a key the way it's printed on keyboards.
pub(super) fn key_label(key: &str) -> String {
    match key {
        "space" => "Space".into(),
        "`" => "`".into(),
        key if key.len() == 1 => key.to_uppercase(),
        key => {
            let mut chars = key.chars();
            chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
        }
    }
}

/// The page. `recording` is whether the next key pressed becomes the
/// push-to-talk shortcut; `record` starts or stops that.
pub fn render(recording: bool, record: impl Fn(bool, &mut App) + 'static, cx: &App) -> impl IntoElement {
    let c = cx.colors();
    let settings = AppSettings::voice(cx).clone();
    let voice = cx.try_global::<AppVoice>().map(|voice| voice.0.read(cx));
    let level = voice.and_then(|voice| voice.mic_level()).unwrap_or(SILENCE_DB);
    let transmitting = voice.is_some_and(|voice| voice.mic_transmitting());
    let speaker_error = voice.and_then(|voice| voice.speaker_error.clone());
    let errors: Vec<SharedString> = voice.and_then(|voice| voice.mic_error.clone()).into_iter().chain(speaker_error).collect();
    let fraction = |db: f32| ((db - SILENCE_DB) / -SILENCE_DB).clamp(0., 1.);

    let sensitivity = settings.sensitivity;
    let meter = move || div().h_full().w(relative(fraction(level))).bg(if transmitting { c.success } else { c.warning });

    let two = |left: AnyElement, right: AnyElement| div().flex().gap(px(16.)).child(div().flex_1().min_w_0().child(left)).child(div().flex_1().min_w_0().child(right));

    div()
        .flex()
        .flex_col()
        .gap(px(24.))
        .child(two(
            div().child(heading("INPUT DEVICE", cx)).child(device_picker(Device::Input, cx)).into_any_element(),
            div().child(heading("OUTPUT DEVICE", cx)).child(device_picker(Device::Output, cx)).into_any_element(),
        ))
        .child(two(
            div().child(heading("INPUT VOLUME", cx)).child(volume_slider(Device::Input, cx)).into_any_element(),
            div().child(heading("OUTPUT VOLUME", cx)).child(volume_slider(Device::Output, cx)).into_any_element(),
        ))
        .children(errors.into_iter().map(|error| {
            div()
                .p(px(12.))
                .flex()
                .items_center()
                .gap_2()
                .rounded(px(8.))
                .bg(c.danger.opacity(0.12))
                .text_size(px(14.))
                .text_color(c.danger)
                .child(Icon::new(IconName::CircleAlert).size(px(16.)).flex_none())
                .child(div().flex_1().min_w_0().child(error))
        }))
        .child(div().h(px(1.)).bg(c.border))
        .child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(heading("INPUT MODE", cx).mb(px(0.)))
                .child(mode_row(false, cx))
                .child(mode_row(true, cx)),
        )
        .when(settings.push_to_talk, |this| {
            let key = settings.push_to_talk_key.clone();
            let hotkey_error = voice.and_then(|voice| voice.hotkey_error.clone()).filter(|_| key.is_some());
            let hotkey_trigger = voice.and_then(|voice| voice.hotkey_trigger.clone()).filter(|_| key.is_some());
            this.child(
                div()
                    .child(heading("SHORTCUT", cx))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .h(px(40.))
                                    .px(px(12.))
                                    .flex()
                                    .items_center()
                                    .rounded(px(8.))
                                    .bg(c.input)
                                    .border_1()
                                    .border_color(if recording { c.danger } else { c.border })
                                    .text_size(px(14.))
                                    .when(recording, |this| this.text_color(c.danger).child("Press a key…"))
                                    .when(!recording, |this| match &key {
                                        Some(key) => this.font_weight(FontWeight::SEMIBOLD).child(key_label(key)),
                                        None => this.text_color(c.text_muted).child("No shortcut yet"),
                                    }),
                            )
                            .child(
                                div()
                                    .id("record-shortcut")
                                    .h(px(40.))
                                    .px(px(16.))
                                    .flex()
                                    .items_center()
                                    .rounded(px(8.))
                                    .bg(if recording { c.danger } else { c.selected })
                                    .text_color(if recording { white() } else { c.text })
                                    .cursor_pointer()
                                    .hover(|style| style.opacity(0.85))
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .on_click(move |_, _, cx| record(!recording, cx))
                                    .child(if recording { "Stop Recording" } else if key.is_some() { "Edit Keybind" } else { "Record Keybind" }),
                            ),
                    )
                    .when_some(hotkey_error, |this, error| this.child(div().mt(px(8.)).text_size(px(13.)).text_color(c.warning).child(error)))
                    .when_some(hotkey_trigger, |this, (trigger, configurable)| {
                        let said = if trigger.is_empty() { "Your desktop hasn't given this shortcut a key yet.".to_string() } else { format!("Your desktop sets it off with {trigger}.") };
                        this.child(
                            div()
                                .mt(px(8.))
                                .flex()
                                .items_center()
                                .gap_2()
                                .text_size(px(13.))
                                .text_color(c.text_muted)
                                .child(said)
                                .when(configurable, |this| {
                                    this.child(
                                        div()
                                            .id("configure-shortcut")
                                            .text_color(c.link)
                                            .cursor_pointer()
                                            .hover(|style| style.underline())
                                            .on_click(|_, _, cx| {
                                                if let Some(voice) = cx.try_global::<AppVoice>() {
                                                    voice.0.read(cx).configure_hotkey();
                                                }
                                            })
                                            .child("Change in System Settings"),
                                    )
                                }),
                        )
                    }),
            )
            .child(
                div()
                    .child(heading("INPUT LEVEL", cx))
                    .child(div().h(px(6.)).rounded_full().bg(c.selected).overflow_hidden().child(meter()))
                    .child(div().mt(px(8.)).text_size(px(13.)).text_color(c.text_muted).child("Hold the shortcut and speak: the bar turns green while it sends.")),
            )
        })
        .when(!settings.push_to_talk, |this| {
            this.child(
                div()
                    .child(heading("INPUT SENSITIVITY", cx))
                    .child(
                        div().flex().items_center().gap_3().child(
                            Slider::new("input-sensitivity", fraction(sensitivity as f32), |value, _, cx| {
                                let db = (SILENCE_DB + value * -SILENCE_DB).round() as i32;
                                AppSettings::set_voice(cx, move |voice| voice.sensitivity = db);
                            })
                            .behind(meter()),
                        )
                        .child(div().w(px(64.)).text_right().text_size(px(13.)).text_color(c.text_muted).child(format!("{sensitivity} dB"))),
                    )
                    .child(
                        div()
                            .mt(px(8.))
                            .text_size(px(13.))
                            .text_color(c.text_muted)
                            .child("Speak to see the level: green sends, yellow stays quiet. Move the knob to where only your voice goes past it."),
                    ),
            )
        })
        .child(div().h(px(1.)).bg(c.border))
        .child(noise_suppression(settings.noise_suppression, cx))
        .child(div().h(px(1.)).bg(c.border))
        .child(spotify(cx))
}

/// RNNoise, in place of Discord's Krisp, which can't be used outside it.
fn noise_suppression(on: bool, cx: &App) -> impl IntoElement {
    let c = cx.colors();
    div().child(heading("NOISE SUPPRESSION", cx)).child(
        div()
            .flex()
            .items_center()
            .gap(px(16.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .text_color(c.text_muted)
                    .child("Takes out background noise like fans, typing and traffic before your mic sends, so only your voice goes through. Uses RNNoise, and works with microphones running at 48 kHz."),
            )
            .child(
                Switch::new("noise-suppression")
                    .checked(on)
                    .color(c.success)
                    .accessibility_label("Noise Suppression")
                    .on_click(|checked, _, cx| {
                        let on = *checked;
                        AppSettings::set_voice(cx, move |voice| voice.noise_suppression = on);
                    }),
            ),
    )
}

/// Connecting a Spotify Premium account, so Spotify links play Spotify's own
/// audio, albums and playlists included.
fn spotify(cx: &App) -> impl IntoElement {
    let c = cx.colors();
    let voice = cx.try_global::<AppVoice>().map(|voice| voice.0.clone());
    let (connecting, error) = voice.as_ref().map(|voice| { let voice = voice.read(cx); (voice.spotify_connecting, voice.spotify_error.clone()) }).unwrap_or_default();
    let connected = botcord_voice::spotify_account::connected();
    let (label, about) = if connected {
        ("Disconnect", "Connected. Spotify links play from Spotify itself, albums and playlists too.")
    } else if connecting {
        ("Connecting…", "Log in on the page that opened in your browser, then come back.")
    } else {
        ("Connect", "Without it, Spotify songs are matched on YouTube, which can pick the wrong one, and albums and playlists can't play.")
    };
    div()
        .child(heading("SPOTIFY", cx))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(16.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_size(px(16.)).text_color(c.text).child("Spotify Premium"))
                        .child(div().mt(px(4.)).text_size(px(14.)).text_color(c.text_muted).child(about)),
                )
                .child(
                    div()
                        .id("spotify-connect")
                        .flex_none()
                        .h(px(38.))
                        .px(px(16.))
                        .flex()
                        .items_center()
                        .rounded(px(8.))
                        .bg(if connected { c.selected } else { rgb(0x1db954).into() })
                        .text_color(if connected { c.text } else { white() })
                        .text_size(px(14.))
                        .font_weight(FontWeight::MEDIUM)
                        .when(!connecting, |this| this.cursor_pointer().hover(|style| style.opacity(0.85)))
                        .when(connecting, |this| this.opacity(0.6))
                        .on_click(move |_, _, cx| {
                            let Some(voice) = &voice else { return };
                            if connected {
                                voice.update(cx, |voice, cx| voice.disconnect_spotify(cx));
                            } else if !connecting {
                                voice.update(cx, |voice, cx| voice.connect_spotify(cx));
                            }
                        })
                        .child(label),
                ),
        )
        .when_some(error, |this, error| this.child(div().mt(px(8.)).text_size(px(13.)).text_color(c.danger).child(error)))
        .child(div().mt(px(8.)).text_size(px(12.)).text_color(c.text_muted).child("BotCord logs in like Spotify's desktop app does, through librespot. This isn't approved by Spotify."))
}
