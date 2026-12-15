//! Sending as a webhook instead of the bot: picking one of the channel's,
//! or making one, and giving the message its own name and picture.

use botcord_core::integrations::{self, Webhook};
use twilight_model::{channel::ChannelType, guild::Permissions};

use super::*;

/// The uid of the name and picture boxes.
pub(super) const HOOK: u64 = (1 << 39) + 1;

#[derive(Default)]
pub(super) struct SendAsState {
    /// The channel's webhooks that can be posted with, once got.
    list: Option<Result<Vec<Webhook>, SharedString>>,
    /// Bumped on each new look, so an old answer is dropped.
    loads: u64,
    pub chosen: Option<Webhook>,
    pub username: String,
    pub avatar: String,
    /// The webhook whose message is being edited: it can't change.
    wanted: Option<String>,
    /// Who that message shows as, which an edit can't change.
    sent_as: Option<Author>,
}

impl MessageBuilder {
    /// Where webhooks live for this channel: a thread's are its parent's.
    fn hook_channel(&self, cx: &App) -> Option<(Id<ChannelMarker>, Option<Id<ChannelMarker>>)> {
        let channel = self.channel?;
        let model = self.session.read(cx);
        let cache = model.cache()?;
        let found = cache.channel(channel)?;
        found.guild_id?;
        let thread = matches!(found.kind, ChannelType::PublicThread | ChannelType::PrivateThread | ChannelType::AnnouncementThread);
        Some(if thread { (found.parent_id?, Some(channel)) } else { (channel, None) })
    }

    fn can_manage_hooks(&self, cx: &App) -> bool {
        let model = self.session.read(cx);
        let (Some(cache), Some(viewer), Some((channel, _))) = (model.cache(), model.viewer(), self.hook_channel(cx)) else { return false };
        cache.permissions().in_channel(viewer, channel).is_ok_and(|permissions| permissions.contains(Permissions::MANAGE_WEBHOOKS))
    }

    /// Starts over for a newly opened builder.
    pub(super) fn reset_hooks(&mut self, cx: &mut Context<Self>) {
        let loads = self.hooks.loads + 1;
        self.hooks = SendAsState { loads, ..SendAsState::default() };
        self.lines.retain(|(uid, _), _| *uid != HOOK);
        if self.hook_channel(cx).is_none() {
            self.hooks.list = Some(Err("Only server channels have webhooks.".into()));
            return;
        }
        if !self.can_manage_hooks(cx) {
            self.hooks.list = Some(Err("The bot needs the Manage Webhooks permission here to send as a webhook.".into()));
            return;
        }
        let (Some(api), Some((channel, _))) = (self.session.read(cx).api(), self.hook_channel(cx)) else { return };
        let request = session::runtime().spawn(integrations::channel_webhooks(&api, channel));
        cx.spawn(async move |this, cx| {
            let result = request.await.map_err(|error| error.to_string()).and_then(|result| result.map_err(|error| error.to_string()));
            this.update(cx, |this, cx| {
                if this.hooks.loads != loads {
                    return;
                }
                // Only ordinary webhooks come with a token to post with.
                this.hooks.list = Some(result.map(|hooks| hooks.into_iter().filter(|hook| hook.token.is_some()).collect()).map_err(|error| format!("Couldn't get the webhooks: {error}").into()));
                this.match_wanted(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Editing a webhook's message: it's edited as that webhook.
    pub(super) fn want_hook(&mut self, id: String, author: Author, cx: &mut Context<Self>) {
        self.hooks.wanted = Some(id);
        self.hooks.sent_as = Some(author);
        self.match_wanted(cx);
    }

    fn match_wanted(&mut self, cx: &mut Context<Self>) {
        let Some(wanted) = self.hooks.wanted.clone() else { return };
        match &self.hooks.list {
            None => {}
            Some(Ok(list)) => match list.iter().find(|hook| hook.id == wanted) {
                Some(hook) => self.hooks.chosen = Some(hook.clone()),
                None => self.mode = Mode::Failed("This message is from a webhook the bot can't post with, like another app's, so it can't be edited here.".into()),
            },
            Some(Err(error)) => self.mode = Mode::Failed(format!("This message is from a webhook. {error}").into()),
        }
        cx.notify();
    }

    fn choose_hook(&mut self, hook: Option<Webhook>, cx: &mut Context<Self>) {
        self.hooks.chosen = hook;
        self.error = None;
        cx.notify();
    }

    fn new_hook(&mut self, cx: &mut Context<Self>) {
        let (Some(api), Some((channel, _))) = (self.session.read(cx).api(), self.hook_channel(cx)) else { return };
        let taken = match &self.hooks.list {
            Some(Ok(list)) => list.clone(),
            _ => Vec::new(),
        };
        let request = session::runtime().spawn(integrations::create_webhook(&api, channel, &integrations::new_name(&taken)));
        cx.spawn(async move |this, cx| {
            let result = request.await.map_err(|error| error.to_string()).and_then(|result| result.map_err(|error| error.to_string()));
            this.update(cx, |this, cx| {
                match result {
                    Ok(hook) => {
                        if let Some(Ok(list)) = &mut this.hooks.list {
                            list.push(hook.clone());
                        }
                        this.choose_hook(Some(hook), cx);
                    }
                    Err(error) => this.error = Some(format!("Couldn't make a webhook: {error}").into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn set_hook_text(&mut self, key: &'static str, value: String, cx: &mut Context<Self>) {
        match key {
            "username" => self.hooks.username = value,
            _ => self.hooks.avatar = value,
        }
        cx.notify();
    }

    /// Who it goes out as, when that's a webhook.
    pub(super) fn send_as(&self, cx: &App) -> Option<core::SendAs> {
        let hook = self.hooks.chosen.as_ref()?;
        Some(core::SendAs {
            id: hook.id.clone(),
            token: hook.token.clone()?,
            username: if self.hooks.wanted.is_some() { String::new() } else { self.hooks.username.clone() },
            avatar_url: if self.hooks.wanted.is_some() { String::new() } else { self.hooks.avatar.clone() },
            thread: self.hook_channel(cx).and_then(|(_, thread)| thread),
        })
    }

    /// What's wrong with the draft for whoever sends it.
    pub(super) fn all_problems(&self) -> Vec<String> {
        let mut problems = self.draft.problems();
        // An app's own webhook can send buttons; the others can't.
        if self.hooks.chosen.as_ref().is_some_and(|hook| hook.kind != 3) {
            problems.extend(core::webhook_problems(&self.draft));
        }
        let name = self.hooks.username.trim();
        if self.hooks.chosen.is_some() && !name.is_empty() {
            let lower = name.to_lowercase();
            if name.chars().count() > 80 {
                problems.push("A webhook's name can be up to 80 characters.".into());
            } else if lower.contains("discord") || lower.contains("clyde") {
                problems.push("Discord doesn't allow webhook names with \"clyde\" or \"discord\" in them.".into());
            }
        }
        problems
    }

    /// The name and picture the preview shows.
    pub(super) fn hook_author(&self) -> Option<Author> {
        if let Some(author) = &self.hooks.sent_as {
            return Some(author.clone());
        }
        let hook = self.hooks.chosen.as_ref()?;
        let name = Some(self.hooks.username.trim()).filter(|name| !name.is_empty()).map_or_else(|| hook.name().to_owned(), str::to_owned);
        let avatar = Some(self.hooks.avatar.trim())
            .filter(|url| url.starts_with("https://") || url.starts_with("http://"))
            .map(str::to_owned)
            .or_else(|| hook.avatar_url())
            .unwrap_or_else(|| "https://cdn.discordapp.com/embed/avatars/0.png".to_owned());
        Some(Author { id: Id::new(hook.id.parse().unwrap_or(1)), name, avatar_url: avatar, bot: true, verified: false, flair: Default::default() })
    }

    pub(super) fn render_send_as(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let c = cx.colors();
        let locked = self.hooks.wanted.is_some();
        let bot_name = match &self.session.read(cx).status {
            Status::Ready(user) => user.name.clone(),
            _ => "The bot".into(),
        };
        let (chosen_name, chosen_avatar) = match (&self.hooks.chosen, &self.session.read(cx).status) {
            (Some(hook), _) => (hook.name().to_owned(), hook.avatar_url().unwrap_or_else(|| "https://cdn.discordapp.com/embed/avatars/0.png".to_owned())),
            (None, Status::Ready(user)) => (user.name.clone(), user.avatar_url(64)),
            _ => (bot_name.clone(), String::new()),
        };
        let hint: Option<SharedString> = match &self.hooks.list {
            None => Some("Getting this channel's webhooks…".into()),
            Some(Err(error)) => Some(error.clone()),
            Some(Ok(_)) if self.hooks.chosen.is_some() => Some("Webhook messages can only have link buttons, unless the webhook is the bot's own app's.".into()),
            Some(Ok(_)) => None,
        };
        let picker = div()
            .id("builder-send-as")
            .h(px(40.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(10.))
            .rounded(px(4.))
            .bg(c.input)
            .text_size(px(14.))
            .child(crate::ui::avatar::Avatar::new(chosen_avatar, chosen_name.clone(), 0).size(px(24.)))
            .child(div().flex_1().min_w_0().truncate().child(chosen_name))
            .child(div().text_size(px(12.)).text_color(c.text_muted).child(if self.hooks.chosen.is_some() { "WEBHOOK" } else { "BOT" }))
            .when(!locked, |this| {
                this.cursor_pointer().child(Icon::new(IconName::ChevronDown).size(px(16.)).text_color(c.text_muted)).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        let items = this.send_as_items(bot_name.clone(), cx);
                        context_menu::open(items, event.position, window, cx);
                    }),
                )
            });
        // An edit can't change the name or picture a message was sent with.
        let overrides = self.hooks.chosen.clone().filter(|_| !locked).map(|hook| {
            let username = self.hooks.username.clone();
            let avatar = self.hooks.avatar.clone();
            let name_box = self.line(HOOK, "username", &username, "Its own name, this time", window, cx);
            let avatar_box = self.line(HOOK, "avatar", &avatar, "https://… a picture, this time", window, cx);
            div()
                .flex()
                .gap(px(10.))
                .child(div().flex_1().flex().flex_col().gap(px(6.)).child(label("NAME", cx)).child(Input::new(&name_box).h(px(36.)).aria_label(format!("Name instead of {}", hook.name()))))
                .child(div().flex_1().flex().flex_col().gap(px(6.)).child(label("AVATAR URL", cx)).child(Input::new(&avatar_box).h(px(36.)).aria_label("Avatar URL")))
        });
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(label("SEND AS", cx))
            .child(picker)
            .children(overrides)
            .children(hint.map(|hint| div().text_size(px(12.)).text_color(c.text_muted).child(hint)))
            .into_any_element()
    }

    fn send_as_items(&self, bot_name: String, cx: &mut Context<Self>) -> Vec<MenuItem> {
        let entity = cx.entity();
        let mut items = Vec::new();
        let bot = entity.clone();
        items.push(MenuItem::action(bot_name, move |_, cx| bot.update(cx, |this, cx| this.choose_hook(None, cx))).icon(IconName::Bot));
        if let Some(Ok(list)) = &self.hooks.list {
            if !list.is_empty() {
                items.push(MenuItem::Separator);
            }
            for hook in list {
                let (entity, hook) = (entity.clone(), hook.clone());
                items.push(MenuItem::action(hook.name().to_owned(), move |_, cx| entity.update(cx, |this, cx| this.choose_hook(Some(hook.clone()), cx))).icon(IconName::Webhook));
            }
            items.push(MenuItem::Separator);
            let entity = entity.clone();
            items.push(MenuItem::action("New Webhook", move |_, cx| entity.update(cx, |this, cx| this.new_hook(cx))).icon(IconName::Plus));
        }
        items
    }
}
