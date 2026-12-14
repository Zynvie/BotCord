//! "Leaving BotCord": like Discord, a link opens only once you've seen the
//! whole address and said yes, unless it's to a site you chose to trust.

use std::ops::Range;

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;

use crate::{settings::AppSettings, theme::ActiveColors};

/// Sites Discord opens without asking: its own.
const DISCORD_DOMAINS: &[&str] = &["discord.com", "discord.gg", "discordapp.com", "discordapp.net", "discord.new", "discord.gift", "discord.media"];

struct Links(Entity<LinkModal>);

impl Global for Links {}

/// Opens `url` in the browser, after asking unless its site is trusted.
/// Every link in the app goes through here.
pub fn open_link(url: &str, window: &mut Window, cx: &mut App) {
    if go_to_link(url, cx) {
        return;
    }
    let Some(domain) = host(url).map(|range| url[range].to_lowercase()) else {
        // Not a web address: nothing to show the person, so nothing opens.
        tracing::warn!(url, "not opening a link that isn't a web address");
        return;
    };
    if is_discord(&domain) || AppSettings::trusts(&domain, cx) {
        cx.open_url(url);
        return;
    }
    match cx.try_global::<Links>().map(|links| links.0.clone()) {
        Some(modal) => modal.update(cx, |modal, cx| modal.show(url, domain, window, cx)),
        None => cx.open_url(url),
    }
}

/// Opens a link to a channel or message the bot can see in BotCord itself,
/// as Discord does. Says whether it did.
fn go_to_link(url: &str, cx: &mut App) -> bool {
    let Some((guild, channel, message)) = botcord_core::guilds::parse_link(url) else { return false };
    let Some(session) = cx.try_global::<crate::session::AppSession>().map(|session| session.0.clone()) else { return false };
    let model = session.read(cx);
    let channel = twilight_model::id::Id::new(channel);
    let known = match guild {
        None => model.is_dm(channel),
        Some(guild) => model.cache().and_then(|cache| cache.channel(channel)).is_some_and(|found| found.guild_id.map(|id| id.get()) == Some(guild)),
    };
    if !known {
        return false;
    }
    let guild = guild.map(twilight_model::id::Id::new);
    let message = message.map(twilight_model::id::Id::new);
    session.update(cx, |session, cx| session.go_to(guild, channel, message, cx));
    true
}

fn is_discord(domain: &str) -> bool {
    DISCORD_DOMAINS.iter().any(|discord| domain == *discord || domain.strip_suffix(discord).is_some_and(|rest| rest.ends_with('.')))
}

/// Where the site's name is in an http(s) link, without any user name or
/// port.
fn host(url: &str) -> Option<Range<usize>> {
    let scheme_end = url.find("://")?;
    if !matches!(url[..scheme_end].to_ascii_lowercase().as_str(), "http" | "https") {
        return None;
    }
    let start = scheme_end + 3;
    let end = url[start..].find(['/', '?', '#']).map_or(url.len(), |ix| start + ix);
    let authority = &url[start..end];
    let host_start = authority.rfind('@').map_or(start, |ix| start + ix + 1);
    let host = &url[host_start..end];
    // A port comes after the last colon, unless it's an IPv6 address's.
    let host_end = match host.rfind(':') {
        Some(ix) if !host[ix..].contains(']') => host_start + ix,
        _ => end,
    };
    (host_start < host_end).then_some(host_start..host_end)
}

pub struct LinkModal {
    shown: Option<Shown>,
    focus: FocusHandle,
}

struct Shown {
    url: SharedString,
    domain: String,
    trust: bool,
}

impl LinkModal {
    /// Makes the box and lets [`open_link`] find it.
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.set_global(Links(cx.entity()));
        Self { shown: None, focus: cx.focus_handle() }
    }

    fn show(&mut self, url: &str, domain: String, window: &mut Window, cx: &mut Context<Self>) {
        self.shown = Some(Shown { url: url.to_owned().into(), domain, trust: false });
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.shown.take().is_some() {
            cx.notify();
        }
    }

    fn visit(&mut self, cx: &mut Context<Self>) {
        let Some(shown) = self.shown.take() else { return };
        if shown.trust {
            AppSettings::trust(&shown.domain, cx);
        }
        cx.open_url(&shown.url);
        cx.notify();
    }
}

impl Render for LinkModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(shown) = &self.shown else {
            return div().into_any_element();
        };
        let c = cx.colors();
        // The site's name stands out, so a look-alike address is easy to spot.
        let address = {
            let mut highlights = vec![(0..shown.url.len(), HighlightStyle { color: Some(c.text_muted), ..Default::default() })];
            if let Some(range) = host(&shown.url) {
                highlights = vec![
                    (0..range.start, HighlightStyle { color: Some(c.text_muted), ..Default::default() }),
                    (range.clone(), HighlightStyle { color: Some(c.text), font_weight: Some(FontWeight::BOLD), ..Default::default() }),
                    (range.end..shown.url.len(), HighlightStyle { color: Some(c.text_muted), ..Default::default() }),
                ];
                highlights.retain(|(range, _)| !range.is_empty());
            }
            StyledText::new(shown.url.clone()).with_highlights(highlights)
        };
        let trust = shown.trust;
        let checkbox = div()
            .id("link-trust")
            .mt_4()
            .flex()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .text_size(px(14.))
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(shown) = &mut this.shown {
                    shown.trust = !shown.trust;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .size(px(20.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .border_1()
                    .border_color(if trust { c.accent } else { c.text_muted })
                    .when(trust, |this| this.bg(c.accent).child(Icon::new(IconName::Check).size(px(14.)).text_color(gpui_kit::white()))),
            )
            .child(format!("Trust {} links from now on", shown.domain));

        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .h(px(38.))
                .px_4()
                .flex()
                .items_center()
                .rounded(px(8.))
                .cursor_pointer()
                .font_weight(FontWeight::MEDIUM)
                .text_size(px(14.))
                .child(label)
        };
        let dialog = div()
            .id("link-dialog")
            .w(px(440.))
            .max_w_full()
            .rounded(px(12.))
            .bg(c.card)
            .border_1()
            .border_color(c.border)
            .shadow_lg()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .p_4()
                    .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child("Leaving BotCord"))
                    .child(div().mt_2().text_color(c.text_muted).child("This link is taking you to the following website"))
                    .child(div().mt_4().p_3().rounded(px(8.)).bg(c.sidebar).border_1().border_color(c.border).text_size(px(14.)).child(address))
                    .child(checkbox),
            )
            .child(
                div()
                    .p_4()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .bg(c.sidebar)
                    .child(button("link-back", "Go Back").hover(|this| this.underline()).on_click(cx.listener(|this, _, _, cx| this.close(cx))))
                    .child(
                        button("link-visit", "Visit Site")
                            .bg(c.accent)
                            .text_color(gpui_kit::white())
                            .hover(|this| this.opacity(0.85))
                            .on_click(cx.listener(|this, _, _, cx| this.visit(cx))),
                    ),
            );

        div()
            .id("link-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| match event.keystroke.key.as_str() {
                "escape" => {
                    this.close(cx);
                    cx.stop_propagation();
                }
                "enter" => {
                    this.visit(cx);
                    cx.stop_propagation();
                }
                _ => {}
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close(cx)))
            .bg(hsla(0., 0., 0., 0.62))
            .flex()
            .items_center()
            .justify_center()
            .child(dialog)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{host, is_discord};

    #[test]
    fn finds_the_site() {
        let site = |url: &str| host(url).map(|range| url[range].to_owned());
        assert_eq!(site("https://example.com/a?b#c").as_deref(), Some("example.com"));
        assert_eq!(site("http://user:pw@evil.example:8080/x").as_deref(), Some("evil.example"));
        assert_eq!(site("https://[::1]:3000/").as_deref(), Some("[::1]"));
        assert_eq!(site("HTTPS://Example.com").as_deref(), Some("Example.com"));
        assert_eq!(site("file:///etc/passwd"), None);
        assert_eq!(site("javascript:alert(1)"), None);
        assert!(is_discord("discord.com") && is_discord("cdn.discordapp.com"));
        assert!(!is_discord("notdiscord.com") && !is_discord("discord.com.evil.example"));
    }
}
