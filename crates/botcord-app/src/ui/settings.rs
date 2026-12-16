//! The settings popup: a Discord-style dialog over the app with a list of
//! sections on the left.

use botcord_core::{
    messages::banner_url,
    session::{self, BotUser},
};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Disableable as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;
use std::{cell::Cell, rc::Rc};

use twilight_model::user::User;

use super::DEVELOPER_PORTAL;
use super::tooltip::{Tooltip, TooltipExt as _};
use super::rich_text::RichText;
use super::avatar::{Avatar, fallback_color};
use crate::{
    session::{SessionModel, Status},
    settings::{AppSettings, DEV_BUILD},
    theme::{self, ActiveColors},
    zoom,
};

const RADIUS: f32 = 12.;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    MyBot,
    Appearance,
    Voice,
    Keybinds,
    Notifications,
    Advanced,
    About,
}

impl Section {
    const ALL: [Self; 7] = [Self::MyBot, Self::Appearance, Self::Voice, Self::Keybinds, Self::Notifications, Self::Advanced, Self::About];

    fn title(self) -> &'static str {
        match self {
            Self::MyBot => "My Bot",
            Self::Appearance => "Appearance",
            Self::Voice => "Voice & Audio",
            Self::Keybinds => "Keybinds",
            Self::Notifications => "Notifications",
            Self::Advanced => "Advanced",
            Self::About => "About BotCord",
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::MyBot => IconName::Bot,
            Self::Appearance => IconName::Palette,
            Self::Voice => IconName::Mic,
            Self::Keybinds => IconName::Keyboard,
            Self::Notifications => IconName::Bell,
            Self::Advanced => IconName::CodeXml,
            Self::About => IconName::Info,
        }
    }

    /// What the search box finds it by, besides its title.
    fn keywords(self) -> &'static str {
        match self {
            Self::MyBot => "account profile username user id intents presence members message content",
            Self::Appearance => "zoom scale size interface bigger smaller theme dark onyx color gradient",
            Self::Voice => "microphone mic speakers headphones input output device volume push talk ptt sensitivity voice activity noise suppression",
            Self::Keybinds => "keyboard shortcut hotkey keybind mute deafen push talk global",
            Self::Notifications => "desktop notification mention ping dm mute alert",
            Self::Advanced => "developer mode devtools console gateway api debug",
            Self::About => "version build platform github source",
        }
    }

    fn matches(self, query: &str) -> bool {
        let query = query.trim().to_lowercase();
        query.is_empty()
            || self.title().to_lowercase().contains(&query)
            || self.keywords().split(' ').any(|word| word.starts_with(&query))
    }
}

/// Asks the app to open DevTools.
pub struct OpenDevTools;

pub struct SettingsModal {
    session: Entity<SessionModel>,
    open: bool,
    section: Section,
    search: Entity<InputState>,
    focus: FocusHandle,
    /// The bot's account from the API, for its banner.
    account: Option<User>,
    copied: bool,
    /// The zoom picked while dragging the slider, applied once it's let go:
    /// zooming as it moves would resize the slider under the pointer.
    zoom_drag: Option<u32>,
    /// Where the slider's track was drawn, for working out the zoom under
    /// the pointer.
    zoom_track: Rc<Cell<Bounds<Pixels>>>,
    /// The next key pressed becomes the push-to-talk shortcut.
    recording_key: bool,
    /// The next key pressed becomes this keybind, on the Keybinds page.
    recording_bind: Option<super::keybind_settings::Bind>,
    /// The microphone's level is showing, so it's open.
    testing_mic: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<OpenDevTools> for SettingsModal {}

impl SettingsModal {
    pub fn new(session: Entity<SessionModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        let mut subscriptions = Vec::new();
        // The microphone's level moves as it's heard.
        if let Some(voice) = cx.try_global::<crate::voice::AppVoice>().map(|voice| voice.0.clone()) {
            subscriptions.push(cx.observe(&voice, |_, _, cx| cx.notify()));
        }
        subscriptions.extend([
            cx.subscribe_in(&search, window, |this, _, event: &InputEvent, _, cx| {
                if let InputEvent::Change = event {
                    this.show_first_match(cx);
                }
            }),
            // Logging out closes it, and a different bot starts on its own page.
            cx.observe(&session, |this, session, cx| {
                if !matches!(session.read(cx).status, Status::Ready(_)) {
                    this.open = false;
                    this.account = None;
                }
                cx.notify();
            }),
        ]);
        Self {
            session,
            open: false,
            section: Section::MyBot,
            search,
            focus: cx.focus_handle(),
            account: None,
            copied: false,
            zoom_drag: None,
            zoom_track: Rc::default(),
            recording_key: false,
            recording_bind: None,
            testing_mic: false,
            _subscriptions: subscriptions,
        }
    }

    pub fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = true;
        self.copied = false;
        self.search.update(cx, |search, cx| search.set_value("", window, cx));
        window.focus(&self.focus, cx);
        self.fetch_account(window, cx);
        cx.notify();
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.open {
            self.open = false;
            cx.notify();
        }
    }

    fn fetch_account(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.account.is_some() {
            return;
        }
        let model = self.session.read(cx);
        let (Some(api), Some(viewer)) = (model.api(), model.viewer()) else { return };
        let task = session::runtime().spawn(api.user(viewer));
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(user)) = task.await {
                this.update(cx, |this, cx| {
                    this.account = Some(user);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// Keeps the open page among the ones the search finds.
    fn show_first_match(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value();
        if !self.section.matches(&query)
            && let Some(section) = Section::ALL.into_iter().find(|section| section.matches(&query))
        {
            self.section = section;
        }
        cx.notify();
    }
}

impl Render for SettingsModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The microphone opens while its level shows.
        let testing = self.open && self.section == Section::Voice;
        if testing != self.testing_mic {
            self.testing_mic = testing;
            if !testing {
                self.recording_key = false;
            }
            if let Some(voice) = cx.try_global::<crate::voice::AppVoice>().map(|voice| voice.0.clone()) {
                cx.defer(move |cx| voice.update(cx, |voice, cx| voice.set_testing(testing, cx)));
            }
        }
        if !self.open {
            return div().into_any_element();
        }
        let Status::Ready(user) = &self.session.read(cx).status else {
            return div().into_any_element();
        };
        let user = user.clone();
        let c = cx.colors();

        let dialog = div()
            .id("settings-dialog")
            .size_full()
            .max_w(px(1440.))
            .max_h(px(1000.))
            .flex()
            .rounded(px(RADIUS))
            .border_1()
            .border_color(c.border)
            .shadow_2xl()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(self.render_nav(&user, cx))
            .child(self.render_page(&user, cx));

        div()
            .id("settings-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if let Some(bind) = this.recording_bind.take() {
                    let key = event.keystroke.key.clone();
                    if key != "escape" {
                        bind.set(Some(key), cx);
                    }
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                if this.recording_key {
                    this.recording_key = false;
                    let key = event.keystroke.key.clone();
                    if key != "escape" {
                        AppSettings::set_voice(cx, move |voice| voice.push_to_talk_key = Some(key));
                    }
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                if event.keystroke.key == "escape" {
                    this.close(cx);
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close(cx)))
            .bg(hsla(0., 0., 0., 0.62))
            .px(px(40.))
            .py(px(32.))
            .flex()
            .items_center()
            .justify_center()
            .child(dialog)
            .into_any_element()
    }
}

impl SettingsModal {
    fn render_nav(&self, user: &BotUser, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let query = self.search.read(cx).value();
        let shown = |section: Section| section.matches(&query);

        let label = |text: &'static str| {
            div()
                .px(px(10.))
                .pt(px(12.))
                .pb(px(6.))
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c.text_muted)
                .child(text)
        };

        let mut items: Vec<AnyElement> = Vec::new();
        if shown(Section::MyBot) {
            items.push(label("Bot Settings").into_any_element());
            items.push(self.nav_item(Section::MyBot, cx).into_any_element());
        }
        let app_sections = [Section::Appearance, Section::Voice, Section::Keybinds, Section::Notifications, Section::Advanced, Section::About];
        if app_sections.into_iter().any(shown) {
            items.push(label("App Settings").into_any_element());
        }
        for section in app_sections {
            if shown(section) {
                items.push(self.nav_item(section, cx).into_any_element());
            }
        }
        if items.is_empty() {
            items.push(
                div()
                    .px(px(10.))
                    .pt(px(16.))
                    .text_size(px(14.))
                    .text_color(c.text_muted)
                    .child("No settings match your search.")
                    .into_any_element(),
            );
        }

        let session = self.session.clone();
        div()
            .id("settings-nav")
            .w(px(248.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .p(px(12.))
            .pt(px(16.))
            .bg(c.sidebar)
            .rounded_l(px(RADIUS) - px(1.))
            .overflow_y_scroll()
            .child(
                Input::new(&self.search)
                    .h(px(36.))
                    .cleanable(true)
                    .aria_label("Search settings")
                    .prefix(Icon::new(IconName::Search).size(px(14.)).text_color(c.text_muted)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(10.))
                    .pt(px(14.))
                    .pb(px(6.))
                    .child(Avatar::new(user.avatar_url(64), user.name.clone(), user.id).size(px(36.)))
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).truncate().child(user.name.clone()))
                            .child(div().text_size(px(12.)).text_color(c.text_muted).truncate().child(user.username.clone())),
                    ),
            )
            .children(items)
            .child(div().flex_1().min_h(px(16.)))
            .child(div().h(px(1.)).mx(px(10.)).my(px(8.)).bg(c.border))
            .child(
                nav_button("settings-log-out", IconName::LogOut, "Log Out", c.danger, c.hover)
                    .on_click(move |_, _, cx| session.update(cx, |session, cx| session.log_out(cx))),
            )
    }

    fn nav_item(&self, section: Section, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let selected = self.section == section;
        nav_button(
            SharedString::from(format!("settings-nav-{}", section.title())),
            section.icon(),
            section.title(),
            if selected { c.text } else { c.text_muted },
            c.hover,
        )
        .when(selected, |this| this.bg(c.selected))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.section = section;
            this.recording_bind = None;
            cx.notify();
        }))
    }

    fn render_page(&self, user: &BotUser, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let content = match self.section {
            Section::MyBot => self.render_my_bot(user, cx).into_any_element(),
            Section::Appearance => self.render_appearance(cx).into_any_element(),
            Section::Voice => {
                let this = cx.entity().downgrade();
                let record = move |on: bool, cx: &mut App| {
                    this.update(cx, |this, cx| {
                        this.recording_key = on;
                        cx.notify();
                    })
                    .ok();
                };
                super::voice_settings::render(self.recording_key, record, cx).into_any_element()
            }
            Section::Keybinds => {
                let this = cx.entity().downgrade();
                let record = move |bind, cx: &mut App| {
                    this.update(cx, |this, cx| {
                        this.recording_bind = bind;
                        cx.notify();
                    })
                    .ok();
                };
                super::keybind_settings::render(self.recording_bind, record, cx).into_any_element()
            }
            Section::Notifications => render_notifications(cx).into_any_element(),
            Section::Advanced => self.render_advanced(cx).into_any_element(),
            Section::About => render_about(cx).into_any_element(),
        };

        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(c.chat)
            .rounded_r(px(RADIUS) - px(1.))
            .child(
                div()
                    .id("settings-page")
                    .size_full()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .max_w(px(680.))
                            .pt(px(28.))
                            .pb(px(40.))
                            .pl(px(32.))
                            .pr(px(64.))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .mb(px(20.))
                                    .text_size(px(20.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(self.section.title()),
                            )
                            .child(content),
                    ),
            )
            .child(
                div()
                    .id("settings-close")
                    .absolute()
                    .top(px(16.))
                    .right(px(16.))
                    .size(px(32.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_color(c.text_muted)
                    .hover(move |style| style.bg(c.selected).text_color(c.text))
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx)))
                    .child(Icon::new(IconName::X).size(px(18.))),
            )
    }

    fn render_my_bot(&self, user: &BotUser, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let intents = self.session.read(cx).intents;
        let banner_color: Hsla = match self.account.as_ref().and_then(|account| account.accent_color) {
            Some(color) => rgb(color).into(),
            None => {
                let mut color = fallback_color(user.id);
                color.s *= 0.5;
                color.l = 0.3;
                color
            }
        };
        let banner = self
            .account
            .as_ref()
            .and_then(|account| account.banner.map(|hash| banner_url(account.id, hash, 600)));

        let id = user.id.to_string();
        let copied = self.copied;
        let card = div()
            .rounded(px(8.))
            .bg(c.sidebar)
            .child(
                div()
                    .relative()
                    .h(px(84.))
                    .rounded_t(px(8.))
                    .bg(banner_color)
                    .when_some(banner, |this, url| {
                        this.child(img(url).absolute().inset_0().size_full().rounded_t(px(8.)).object_fit(ObjectFit::Cover))
                    }),
            )
            .child(
                div()
                    .px(px(16.))
                    .pb(px(16.))
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap(px(16.))
                            .mt(px(-38.))
                            .child(
                                div()
                                    .relative()
                                    .size(px(94.))
                                    .rounded_full()
                                    .bg(c.sidebar)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(Avatar::new(user.avatar_url(128), user.name.clone(), user.id).size(px(80.)))
                                    .child(
                                        div()
                                            .absolute()
                                            .right(px(2.))
                                            .bottom(px(2.))
                                            .size(px(26.))
                                            .rounded_full()
                                            .bg(c.sidebar)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(div().size(px(16.)).rounded_full().bg(c.success)),
                                    ),
                            )
                            .child(
                                div()
                                    .pb(px(12.))
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child(user.name.clone()))
                                    .child(super::member_list::app_tag(user.verified, "settings-app-tag")),
                            ),
                    )
                    .child(
                        div()
                            .mt(px(12.))
                            .p(px(16.))
                            .rounded(px(8.))
                            .bg(c.card)
                            .flex()
                            .flex_col()
                            .gap(px(20.))
                            .child(field("Username", user.username.clone(), cx))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(12.))
                                    .child(field("User ID", id.clone(), cx))
                                    .child(
                                        div()
                                            .id("settings-copy-id")
                                            .h(px(32.))
                                            .px(px(16.))
                                            .rounded(px(4.))
                                            .bg(rgb(0x3a3a43))
                                            .hover(|style| style.bg(rgb(0x45454f)))
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .text_size(px(14.))
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(if copied { "Copied!" } else { "Copy" })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(id.clone()));
                                                this.copied = true;
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    ),
            );

        let intent_row = |name: &'static str, on: bool, last: bool| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .px(px(16.))
                .py(px(12.))
                .when(!last, |this| this.border_b_1().border_color(c.border))
                .child(div().text_size(px(15.)).child(name))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if on { rgb(0x57c26d).into() } else { c.text_muted })
                        .child(if on { "Enabled" } else { "Off" }),
                )
        };

        div()
            .flex()
            .flex_col()
            .child(card)
            .child(
                div()
                    .mt(px(32.))
                    .mb(px(6.))
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Privileged Gateway Intents"),
            )
            .child(
                div()
                    .mb(px(12.))
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .text_color(c.text_muted)
                    .child(RichText::new("settings-intents-hint")
                            .text("What this bot connected with. Change them in the ")
                            .link("Developer Portal", DEVELOPER_PORTAL)
                            .text(", then log in again.")),
            )
            .child(
                div()
                    .rounded(px(8.))
                    .bg(c.sidebar)
                    .child(intent_row("Presence", intents.presences, false))
                    .child(intent_row("Server Members", intents.members, false))
                    .child(intent_row("Message Content", intents.message_content, true)),
            )
    }

    fn render_appearance(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        div()
            .flex()
            .flex_col()
            .child(self.render_themes(cx))
            .child(div().mt(px(32.)).text_size(px(16.)).font_weight(FontWeight::MEDIUM).child("Zoom Level"))
            .child(
                div()
                    .mt(px(6.))
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .text_color(c.text_muted)
                    .child("Adjust the size of the interface. You can also change this with Ctrl +/-, and Ctrl 0 puts it back to 100."),
            )
            .child(self.zoom_slider(cx))
    }

    /// Discord's theme circles: Dark and Onyx, then the color themes and a
    /// custom gradient.
    fn render_themes(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let (current, custom) = AppSettings::theme(cx);
        let [top, bottom] = custom.unwrap_or([0x5348ca, 0x140730]);
        let circle = |id: &'static str, name: &'static str, fill: Fill, picked: bool| {
            let value = if id == "dark" { "" } else { id };
            div()
                .id(id)
                .size(px(52.))
                .flex_none()
                .relative()
                .rounded_full()
                .bg(fill)
                .border_2()
                .border_color(if picked { c.accent } else { c.border })
                .cursor_pointer()
                .hover(|style| style.border_color(if picked { c.accent } else { c.text_muted }))
                .when(picked, |this| {
                    this.child(
                        div()
                            .absolute()
                            .top(px(-4.))
                            .right(px(-4.))
                            .size(px(20.))
                            .rounded_full()
                            .bg(c.accent)
                            .border_2()
                            .border_color(c.sidebar)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(Icon::new(IconName::Check).size(px(11.)).text_color(white())),
                    )
                })
                .on_click(move |_, _, cx| AppSettings::set_theme(value, (value == "custom").then_some([top, bottom]), cx))
                .with_tooltip(SharedString::from(format!("theme-tip-{id}")), Tooltip::text(name))
        };
        let gradient = |from: u32, to: u32| -> Fill { linear_gradient(180., linear_color_stop(rgb(from), 0.), linear_color_stop(rgb(to), 1.)).into() };
        let heading = |text: &'static str| div().text_size(px(16.)).font_weight(FontWeight::MEDIUM).child(text);
        let note = |text: &'static str| div().mt(px(6.)).text_size(px(14.)).line_height(px(20.)).text_color(c.text_muted).child(text);
        let picker = |id: &'static str, color: u32, top_side: bool| {
            div()
                .id(id)
                .h(px(36.))
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(8.))
                .border_1()
                .border_color(c.border)
                .cursor_pointer()
                .hover(|style| style.bg(c.hover))
                .child(div().size(px(18.)).rounded(px(4.)).bg(rgb(color)))
                .child(format!("{} #{color:06X}", if top_side { "Top" } else { "Bottom" }))
                .on_click(move |event, window, cx| {
                    super::color_picker::open(
                        event.position() + point(px(0.), px(12.)),
                        Some(color),
                        move |color, _, cx| {
                            let [top, bottom] = AppSettings::theme(cx).1.unwrap_or([0x5348ca, 0x140730]);
                            AppSettings::set_theme("custom", Some(if top_side { [color, bottom] } else { [top, color] }), cx);
                        },
                        window,
                        cx,
                    );
                })
        };
        div()
            .flex()
            .flex_col()
            .child(heading("Theme"))
            .child(note("BotCord only comes in dark. Onyx is the darkest."))
            .child(
                div()
                    .mt(px(14.))
                    .flex()
                    .gap(px(14.))
                    .child(circle("dark", "Dark", rgb(0x1d1d22).into(), current.is_empty()))
                    .child(circle("onyx", "Onyx", rgb(0x050506).into(), current == "onyx")),
            )
            .child(div().mt(px(28.)).child(heading("Color Themes")))
            .child(note("Discord's dark color themes, drawn behind the whole window."))
            .child(div().mt(px(14.)).flex().flex_wrap().gap(px(14.)).children(theme::PRESETS.iter().map(|preset| circle(preset.id, preset.name, gradient(preset.from, preset.to), current == preset.id))).child(circle(
                "custom",
                "Custom",
                gradient(top, bottom),
                current == "custom",
            )))
            .when(current == "custom", |this| {
                this.child(div().mt(px(14.)).flex().gap(px(10.)).text_size(px(14.)).child(picker("custom-top", top, true)).child(picker("custom-bottom", bottom, false)))
            })
    }

    /// Discord's zoom slider: a mark for each step with its number above,
    /// snapping to the nearest one.
    fn zoom_slider(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let (min, max) = (zoom::LEVELS[0] as f32, zoom::LEVELS[zoom::LEVELS.len() - 1] as f32);
        let at = |level: u32| (level as f32 - min) / (max - min);
        let current = self.zoom_drag.unwrap_or_else(zoom::percent);
        let track = self.zoom_track.clone();
        // The step under the pointer.
        let level_at = move |x: Pixels| {
            let bounds = track.get();
            let fraction = (f32::from(x - bounds.left()) / f32::from(bounds.size.width).max(1.)).clamp(0., 1.);
            zoom::nearest((min + fraction * (max - min)).round() as u32)
        };
        let dragging = self.zoom_drag.is_some();
        let entity = cx.entity().downgrade();
        let track = self.zoom_track.clone();

        let marks = zoom::LEVELS.map(|level| {
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(relative(at(level)))
                .w(px(40.))
                .ml(px(-20.))
                .flex()
                .flex_col()
                .items_center()
                .child(
                    div()
                        .h(px(16.))
                        .text_size(px(12.))
                        .text_color(if level == zoom::DEFAULT { c.text } else { c.text_muted })
                        .when(level == zoom::DEFAULT, |this| this.font_weight(FontWeight::SEMIBOLD))
                        .child(level.to_string()),
                )
                .child(div().mt(px(6.)).w(px(2.)).h(px(24.)).rounded(px(1.)).bg(c.border))
        });

        div()
            .id("zoom-slider")
            .mt(px(16.))
            .h(px(56.))
            .px(px(10.))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, cx.listener({
                let level_at = level_at.clone();
                move |this, event: &MouseDownEvent, _, cx| {
                    this.zoom_drag = Some(level_at(event.position.x));
                    cx.notify();
                }
            }))
            // A quick click can be let go before the window-wide listener is
            // in place.
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, cx| {
                if let Some(level) = this.zoom_drag.take() {
                    AppSettings::set_zoom(level, cx);
                }
                cx.notify();
            }))
            .child(
                div()
                    .relative()
                    .size_full()
                    // Its bounds, and while dragging, following the pointer
                    // anywhere in the window until it's let go.
                    .child(
                        canvas(
                            move |bounds, _, _| track.set(bounds),
                            move |_, _, window, _| {
                                if !dragging {
                                    return;
                                }
                                let moved = entity.clone();
                                let level_at = level_at.clone();
                                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                                    if phase == DispatchPhase::Bubble {
                                        moved.update(cx, |this, cx| {
                                            let level = level_at(event.position.x);
                                            if this.zoom_drag != Some(level) {
                                                this.zoom_drag = Some(level);
                                                cx.notify();
                                            }
                                        }).ok();
                                    }
                                });
                                let released = entity.clone();
                                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                                    if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                                        released.update(cx, |this, cx| {
                                            if let Some(level) = this.zoom_drag.take() {
                                                AppSettings::set_zoom(level, cx);
                                            }
                                            cx.notify();
                                        }).ok();
                                    }
                                });
                            },
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .children(marks)
                    // The track, filled up to the knob.
                    .child(div().absolute().left_0().right_0().top(px(30.)).h(px(8.)).rounded_full().bg(c.selected))
                    .child(div().absolute().left_0().top(px(30.)).h(px(8.)).w(relative(at(current))).rounded_full().bg(rgb(0x5865f2)))
                    .child(
                        div()
                            .absolute()
                            .top(px(24.))
                            .left(relative(at(current)))
                            .ml(px(-10.))
                            .size(px(20.))
                            .rounded_full()
                            .bg(white())
                            .shadow_md(),
                    ),
            )
    }

    fn render_advanced(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let on = AppSettings::developer_mode(cx);

        let kbd = |key: &'static str| {
            div()
                .px(px(6.))
                .py(px(1.))
                .rounded(px(4.))
                .bg(c.selected)
                .border_1()
                .border_color(rgb(0x3a3a43))
                .text_size(px(12.))
                .child(key)
        };

        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_start()
                    .gap(px(24.))
                    .pb(px(20.))
                    .border_b_1()
                    .border_color(c.border)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_size(px(16.)).font_weight(FontWeight::MEDIUM).child("Developer Mode"))
                            .child(
                                div()
                                    .mt(px(6.))
                                    .text_size(px(14.))
                                    .line_height(px(20.))
                                    .text_color(c.text_muted)
                                    .child(
                                        "Adds DevTools: a console with logs and REST commands, raw gateway events, every API call, \
                                         a cache inspector and performance stats. Recording all of this uses extra memory and CPU, \
                                         so it stays off unless you need it.",
                                    ),
                            )
                            .when(DEV_BUILD, |this| {
                                this.child(
                                    div()
                                        .mt(px(10.))
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .text_size(px(13.))
                                        .text_color(c.text_muted)
                                        .child(Icon::new(IconName::Lock).size(px(14.)))
                                        .child("Always on in development builds"),
                                )
                            }),
                    )
                    .child(
                        Switch::new("developer-mode")
                            .checked(on)
                            .disabled(DEV_BUILD)
                            .color(c.success)
                            .accessibility_label("Developer Mode")
                            .on_click(|checked, _, cx| AppSettings::set_developer_mode(*checked, cx)),
                    ),
            )
            .when(on, |this| {
                this.child(
                    div()
                        .mt(px(20.))
                        .px(px(16.))
                        .py(px(14.))
                        .rounded(px(8.))
                        .bg(c.sidebar)
                        .flex()
                        .items_center()
                        .gap(px(14.))
                        .child(Icon::new(IconName::SquareTerminal).size(px(20.)).text_color(c.link))
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(4.))
                                .text_size(px(14.))
                                .child("Open DevTools with")
                                .child(kbd("F12"))
                                .child("or")
                                .child(kbd("Ctrl"))
                                .child("+")
                                .child(kbd("Shift"))
                                .child("+")
                                .child(kbd("I")),
                        )
                        .child(
                            div()
                                .id("settings-open-devtools")
                                .h(px(32.))
                                .px(px(16.))
                                .rounded(px(4.))
                                .bg(c.accent)
                                .hover(|style| style.bg(rgb(0x7d84ef)))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .text_size(px(14.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(white())
                                .child("Open DevTools")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.close(cx);
                                    cx.emit(OpenDevTools);
                                })),
                        ),
                )
                .child(
                    div()
                        .mt(px(12.))
                        .text_size(px(13.))
                        .line_height(px(19.))
                        .text_color(c.text_muted)
                        .child("Your bot token is never shown, logged or copyable in DevTools; authorization headers are redacted."),
                )
            })
    }
}

/// Turning desktop notifications on or off, and trying one.
fn render_notifications(cx: &mut App) -> impl IntoElement {
    let c = cx.colors();
    let on = AppSettings::notifications(cx);
    div()
        .flex()
        .flex_col()
        .child(
            div()
                .flex()
                .justify_between()
                .items_start()
                .gap(px(24.))
                .pb(px(20.))
                .border_b_1()
                .border_color(c.border)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(div().text_size(px(16.)).font_weight(FontWeight::MEDIUM).child("Enable Desktop Notifications"))
                        .child(
                            div()
                                .mt(px(6.))
                                .text_size(px(14.))
                                .line_height(px(20.))
                                .text_color(c.text_muted)
                                .child(
                                    "Shows a notification when the bot is mentioned or gets a DM, unless you're already looking at that channel. \
                                     Clicking it opens the message. Servers, channels and DMs can be muted from their right-click menu.",
                                ),
                        ),
                )
                .child(
                    Switch::new("desktop-notifications")
                        .checked(on)
                        .color(c.success)
                        .accessibility_label("Enable Desktop Notifications")
                        .on_click(|checked, _, cx| AppSettings::set_notifications(*checked, cx)),
                ),
        )
        .child(
            div()
                .mt(px(20.))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(24.))
                .child(div().text_size(px(14.)).text_color(c.text_muted).child("Check that notifications show up on this computer."))
                .child(
                    div()
                        .id("settings-test-notification")
                        .h(px(32.))
                        .px(px(16.))
                        .rounded(px(4.))
                        .bg(c.accent)
                        .hover(|style| style.bg(rgb(0x7d84ef)))
                        .cursor_pointer()
                        .flex()
                        .flex_none()
                        .items_center()
                        .text_size(px(14.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(white())
                        .child("Send a Test Notification")
                        .on_click(|_, _, cx| crate::notifications::test(cx)),
                ),
        )
}

fn render_about(cx: &App) -> impl IntoElement {
    let c = cx.colors();
    let row = |name: &'static str, value: AnyElement, last: bool| {
        div()
            .flex()
            .justify_between()
            .px(px(16.))
            .py(px(12.))
            .text_size(px(15.))
            .when(!last, |this| this.border_b_1().border_color(c.border))
            .child(div().text_color(c.text_muted).child(name))
            .child(value)
    };
    let platform = format!("{} {}", platform_name(), std::env::consts::ARCH);
    let build = if DEV_BUILD { "Development" } else { "Release" };
    let source = RichText::new("settings-source").link("github.com/Zynvie/BotCord", "https://github.com/Zynvie/BotCord");

    div()
        .flex()
        .flex_col()
        .child(
            div()
                .rounded(px(8.))
                .bg(c.sidebar)
                .child(row("Version", div().child(env!("CARGO_PKG_VERSION")).into_any_element(), false))
                .child(row("Build", div().child(build).into_any_element(), false))
                .child(row("Platform", div().child(platform).into_any_element(), false))
                .child(row("Source", source.into_any_element(), true)),
        )
        .child(
            div()
                .mt(px(16.))
                .text_size(px(13.))
                .text_color(c.text_muted)
                .child("BotCord logs in with bot tokens only. It isn't made by or affiliated with Discord."),
        )
}

fn platform_name() -> &'static str {
    match std::env::consts::OS {
        "linux" => "Linux",
        "windows" => "Windows",
        "macos" => "macOS",
        other => other,
    }
}

fn field(name: &'static str, value: String, cx: &App) -> impl IntoElement {
    let c = cx.colors();
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .text_size(px(12.))
                .font_weight(FontWeight::BOLD)
                .text_color(c.text_muted)
                .child(name.to_uppercase()),
        )
        .child(div().text_size(px(15.)).child(value))
}

fn nav_button(id: impl Into<ElementId>, icon: IconName, text: &'static str, color: Hsla, hover: Hsla) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(10.))
        .py(px(7.))
        .mb(px(2.))
        .rounded(px(6.))
        .cursor_pointer()
        .text_size(px(15.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .hover(move |style| style.bg(hover))
        .child(Icon::new(icon).size(px(18.)))
        .child(text)
}
