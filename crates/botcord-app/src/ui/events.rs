//! A server's scheduled events, opened from the top of the channel list:
//! their cards, making and changing them, starting, ending and canceling
//! them, and who is interested.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use botcord_core::{
    events::{self, Draft, REPEATS, Repeat},
    messages::avatar_url,
    session::{self, ApiError, ApiFuture},
};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::tz::TimeZone;
use twilight_model::{
    channel::ChannelType,
    guild::scheduled_event::{EntityType, GuildScheduledEvent, GuildScheduledEventUser, Status},
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker, ScheduledEventMarker},
    },
};

use super::{
    avatar::Avatar,
    context_menu::{self, MenuItem},
    scroll_list::ScrollList,
};
use crate::{
    session::{EventInterest, SessionModel},
    settings::AppSettings,
    soundboard::Load,
    theme::ActiveColors,
    zoom::px,
};

struct Modals(Entity<EventsModal>);

impl Global for Modals {}

/// Shows a server's events.
pub fn open(guild: Id<GuildMarker>, window: &mut Window, cx: &mut App) {
    if let Some(modal) = cx.try_global::<Modals>().map(|modal| modal.0.clone()) {
        modal.update(cx, |modal, cx| modal.show(guild, window, cx));
    }
}

/// How many events a server has coming up or going on, for the channel list.
pub fn count(session: &Entity<SessionModel>, guild: Id<GuildMarker>, cx: &App) -> (usize, Option<String>) {
    let Some(cache) = session.read(cx).cache() else { return (0, None) };
    let list = events::upcoming(cache, guild);
    let live = list.iter().find(|event| event.status == Status::Active).map(|event| event.name.clone());
    (list.len(), live)
}

enum View {
    List,
    /// Making one, or changing the one given.
    Form(Option<Id<ScheduledEventMarker>>),
    Interested(Id<ScheduledEventMarker>, Load<Vec<GuildScheduledEventUser>>),
}

type Confirmed = Rc<dyn Fn(&mut EventsModal, &mut Context<EventsModal>)>;

/// A question asked before canceling or deleting.
struct Ask {
    title: SharedString,
    text: SharedString,
    button: SharedString,
    then: Confirmed,
}

struct Form {
    kind: EntityType,
    channel: Option<Id<ChannelMarker>>,
    /// A new cover picked, or `Some(None)` to remove the one it has.
    image: Option<Option<(Vec<u8>, String)>>,
    picture: Option<Arc<Image>>,
    /// The cover it had, when changing an event.
    old_cover: Option<String>,
    /// The start it had, which can stay in the past when changing a live one.
    old_start: Option<i64>,
    repeat: Repeat,
}

pub struct EventsModal {
    session: Entity<SessionModel>,
    guild: Option<Id<GuildMarker>>,
    view: View,
    /// How many are interested in each event, from Discord.
    counts: HashMap<Id<ScheduledEventMarker>, u64>,
    /// Covers picked here, shown until the CDN has them.
    covers: HashMap<Id<ScheduledEventMarker>, Arc<Image>>,
    busy: bool,
    /// Counts views shown, so each starts scrolled to the top.
    shown: usize,
    error: Option<SharedString>,
    ask: Option<Ask>,
    form: Form,
    name: Entity<InputState>,
    location: Entity<InputState>,
    start_date: Entity<InputState>,
    start_time: Entity<InputState>,
    end_date: Entity<InputState>,
    end_time: Entity<InputState>,
    description: Entity<TextareaState>,
    /// Where the frequency box is, to open its choices under it.
    repeat_box: Rc<Cell<Option<Bounds<Pixels>>>>,
    focus: FocusHandle,
}

impl EventsModal {
    pub fn new(session: Entity<SessionModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.set_global(Modals(cx.entity()));
        cx.observe(&session, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&session, |this, _, interest: &EventInterest, cx| {
            let id = Id::new(interest.event);
            if let Some(count) = this.counts.get_mut(&id) {
                *count = count.saturating_add_signed(interest.change);
                cx.notify();
            }
        })
        .detach();
        let input = |placeholder: &'static str, window: &mut Window, cx: &mut Context<Self>| cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        Self {
            name: input("What's your event?", window, cx),
            location: input("Add a location, link, or something.", window, cx),
            start_date: input("YYYY-MM-DD", window, cx),
            start_time: input("HH:MM", window, cx),
            end_date: input("YYYY-MM-DD", window, cx),
            end_time: input("HH:MM", window, cx),
            description: cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 6).placeholder("Tell people a little more about your event.")),
            session,
            guild: None,
            view: View::List,
            counts: HashMap::new(),
            covers: HashMap::new(),
            busy: false,
            shown: 0,
            error: None,
            ask: None,
            form: Form { kind: EntityType::Voice, channel: None, image: None, picture: None, old_cover: None, old_start: None, repeat: Repeat::Never },
            repeat_box: Rc::default(),
            focus: cx.focus_handle(),
        }
    }

    fn show(&mut self, guild: Id<GuildMarker>, window: &mut Window, cx: &mut Context<Self>) {
        self.guild = Some(guild);
        self.view = View::List;
        self.shown += 1;
        self.error = None;
        self.ask = None;
        self.busy = false;
        self.counts.clear();
        window.focus(&self.focus, cx);
        self.load_counts(cx);
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.guild.take().is_some() {
            cx.notify();
        }
    }

    /// Asks Discord how many are interested in each event.
    fn load_counts(&mut self, cx: &mut Context<Self>) {
        let (Some(guild), Some(api)) = (self.guild, self.session.read(cx).api()) else { return };
        let task = session::runtime().spawn(events::list(&api, guild));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(list)) = task.await else { return };
            this.update(cx, |this, cx| {
                this.counts = list.into_iter().filter_map(|event| Some((event.id, event.user_count?))).collect();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Sends `call`, then runs `done` with what came back, or shows the error.
    fn run<T: Send + 'static>(&mut self, call: ApiFuture<T>, done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        let task = session::runtime().spawn(call);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(Ok(value)) => done(this, value, cx),
                    Ok(Err(ApiError::Forbidden)) => this.error = Some("Discord says the bot doesn't have permission to do that.".into()),
                    Ok(Err(error)) => this.error = Some(error.to_string().into()),
                    Err(_) => this.error = Some("Something went wrong.".into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn event(&self, id: Id<ScheduledEventMarker>, cx: &App) -> Option<GuildScheduledEvent> {
        self.session.read(cx).cache()?.scheduled_event(id).map(|event| event.resource().clone())
    }

    fn set_status(&mut self, id: Id<ScheduledEventMarker>, status: Status, cx: &mut Context<Self>) {
        let (Some(guild), Some(api)) = (self.guild, self.session.read(cx).api()) else { return };
        self.run(events::set_status(&api, guild, id, status), |_, _, _| {}, cx);
    }

    fn delete(&mut self, id: Id<ScheduledEventMarker>, cx: &mut Context<Self>) {
        let (Some(guild), Some(api)) = (self.guild, self.session.read(cx).api()) else { return };
        self.run(events::delete(&api, guild, id), |_, _, _| {}, cx);
    }

    fn confirm(&mut self, title: &str, text: String, button: &str, then: impl Fn(&mut Self, &mut Context<Self>) + 'static, cx: &mut Context<Self>) {
        self.ask = Some(Ask { title: title.to_owned().into(), text: text.into(), button: button.to_owned().into(), then: Rc::new(then) });
        cx.notify();
    }

    fn show_interested(&mut self, id: Id<ScheduledEventMarker>, cx: &mut Context<Self>) {
        let (Some(guild), Some(api)) = (self.guild, self.session.read(cx).api()) else { return };
        self.view = View::Interested(id, Load::Loading);
        self.shown += 1;
        self.error = None;
        let task = session::runtime().spawn(events::interested(&api, guild, id));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                let load = match result {
                    Ok(Ok(users)) => Load::Ready(users),
                    Ok(Err(error)) => Load::Failed(error.to_string().into()),
                    Err(_) => Load::Failed("Something went wrong.".into()),
                };
                if let View::Interested(shown, _) = this.view
                    && shown == id
                {
                    this.view = View::Interested(id, load);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Opens the form, empty or filled with an event to change.
    fn open_form(&mut self, event: Option<GuildScheduledEvent>, window: &mut Window, cx: &mut Context<Self>) {
        let tz = TimeZone::system();
        let now = jiff::Timestamp::now().as_second();
        let draft = event.as_ref().map(Draft::of);
        let start = draft.as_ref().map_or_else(|| events::default_start(now), |draft| draft.start);
        let end = draft.as_ref().and_then(|draft| draft.end);
        let (start_date, start_time) = events::local_parts(start, &tz);
        let (end_date, end_time) = end.map(|end| events::local_parts(end, &tz)).unwrap_or_default();
        let set = |input: &Entity<InputState>, value: String, window: &mut Window, cx: &mut Context<Self>| input.update(cx, |input, cx| input.set_value(value, window, cx));
        set(&self.name, draft.as_ref().map(|draft| draft.name.clone()).unwrap_or_default(), window, cx);
        set(&self.location, draft.as_ref().map(|draft| draft.location.clone()).unwrap_or_default(), window, cx);
        set(&self.start_date, start_date, window, cx);
        set(&self.start_time, start_time, window, cx);
        set(&self.end_date, end_date, window, cx);
        set(&self.end_time, end_time, window, cx);
        let description = draft.as_ref().map(|draft| draft.description.clone()).unwrap_or_default();
        self.description.update(cx, |input, cx| input.set_value(description, window, cx));
        let kind = draft.as_ref().map_or(EntityType::Voice, |draft| draft.kind);
        let channel = draft.as_ref().and_then(|draft| draft.channel).or_else(|| self.channels(kind, cx).first().map(|(id, _)| *id));
        self.form = Form {
            kind,
            channel,
            image: None,
            picture: event.as_ref().and_then(|event| self.covers.get(&event.id).cloned()),
            old_cover: event.as_ref().and_then(|event| events::cover_url(event, 600)),
            old_start: draft.as_ref().map(|draft| draft.start),
            repeat: draft.as_ref().map_or(Repeat::Never, |draft| draft.repeat),
        };
        self.view = View::Form(event.map(|event| event.id));
        self.shown += 1;
        self.error = None;
        self.name.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// The server's channels an event of `kind` can be in.
    fn channels(&self, kind: EntityType, cx: &App) -> Vec<(Id<ChannelMarker>, String)> {
        let wanted = match kind {
            EntityType::StageInstance => ChannelType::GuildStageVoice,
            EntityType::Voice => ChannelType::GuildVoice,
            _ => return Vec::new(),
        };
        let model = self.session.read(cx);
        let (Some(cache), Some(guild)) = (model.cache(), self.guild) else { return Vec::new() };
        let Some(ids) = cache.guild_channels(guild) else { return Vec::new() };
        let mut channels: Vec<(i32, Id<ChannelMarker>, String)> = ids
            .iter()
            .filter_map(|id| cache.channel(*id))
            .filter(|channel| channel.kind == wanted)
            .map(|channel| (channel.position.unwrap_or_default(), channel.id, channel.name.clone().unwrap_or_default()))
            .collect();
        channels.sort();
        channels.into_iter().map(|(_, id, name)| (id, name)).collect()
    }

    fn set_kind(&mut self, kind: EntityType, window: &mut Window, cx: &mut Context<Self>) {
        self.form.kind = kind;
        // Events somewhere else need an end, so one is filled in an hour on.
        let tz = TimeZone::system();
        let read = |input: &Entity<InputState>, cx: &App| input.read(cx).value().trim().to_owned();
        if kind == EntityType::External
            && read(&self.end_date, cx).is_empty()
            && read(&self.end_time, cx).is_empty()
            && let Ok(start) = events::parse_local(&read(&self.start_date, cx), &read(&self.start_time, cx), &tz)
        {
            let (date, time) = events::local_parts(start + 3600, &tz);
            self.end_date.update(cx, |input, cx| input.set_value(date, window, cx));
            self.end_time.update(cx, |input, cx| input.set_value(time, window, cx));
        }
        let channels = self.channels(kind, cx);
        if !self.form.channel.is_some_and(|channel| channels.iter().any(|(id, _)| *id == channel)) {
            self.form.channel = channels.first().map(|(id, _)| *id);
        }
        cx.notify();
    }

    fn pick_cover(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Cover Image".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let file_name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            let read = cx.background_spawn(async move { std::fs::read(&path) }).await;
            this.update(cx, |this, cx| {
                let format = super::uploads::picture_format(&file_name).filter(|format| !matches!(format, ImageFormat::Bmp));
                match (read, format) {
                    (Err(error), _) => this.error = Some(format!("Couldn't read that file: {error}").into()),
                    (Ok(_), None) => this.error = Some("That file type can't be used. Use PNG, JPG, GIF or WEBP.".into()),
                    (Ok(bytes), _) if bytes.len() > events::IMAGE_MAX_BYTES => this.error = Some("That picture is too big. The limit is 10 MB.".into()),
                    (Ok(bytes), Some(format)) => {
                        this.error = None;
                        this.form.picture = Some(Arc::new(Image::from_bytes(format, bytes.clone())));
                        this.form.image = Some(Some((bytes, file_name)));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn remove_cover(&mut self, cx: &mut Context<Self>) {
        self.form.picture = None;
        self.form.image = self.form.old_cover.is_some().then_some(None);
        self.form.old_cover = None;
        cx.notify();
    }

    /// Reads the form, or says what's wrong with it.
    fn draft(&self, cx: &App) -> Result<Draft, String> {
        let tz = TimeZone::system();
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        let start = events::parse_local(&text(&self.start_date), &text(&self.start_time), &tz)?;
        let (end_date, end_time) = (text(&self.end_date), text(&self.end_time));
        let end = match (end_date.is_empty(), end_time.is_empty()) {
            (true, true) => None,
            (true, false) => Some(events::parse_local(&text(&self.start_date), &end_time, &tz)?),
            _ => Some(events::parse_local(&end_date, &end_time, &tz)?),
        };
        let draft = Draft {
            name: text(&self.name),
            description: self.description.read(cx).value().trim().to_owned(),
            kind: self.form.kind,
            channel: (self.form.kind != EntityType::External).then_some(self.form.channel).flatten(),
            location: text(&self.location),
            start,
            end,
            image: self.form.image.clone(),
            repeat: self.form.repeat,
        };
        let check_start = self.form.old_start != Some(start);
        match draft.problem(jiff::Timestamp::now().as_second(), check_start) {
            Some(problem) => Err(problem),
            None => Ok(draft),
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let View::Form(editing) = self.view else { return };
        let (Some(guild), Some(api)) = (self.guild, self.session.read(cx).api()) else { return };
        let draft = match self.draft(cx) {
            Ok(draft) => draft,
            Err(problem) => {
                self.error = Some(problem.into());
                cx.notify();
                return;
            }
        };
        let call = match editing {
            Some(id) => events::edit(&api, guild, id, &draft),
            None => events::create(&api, guild, &draft),
        };
        let picture = self.form.picture.clone();
        let removed = matches!(self.form.image, Some(None));
        self.run(
            call,
            move |this, event, _| {
                this.counts.entry(event.id).or_insert(event.user_count.unwrap_or(0));
                match picture {
                    Some(picture) => drop(this.covers.insert(event.id, picture)),
                    None if removed => drop(this.covers.remove(&event.id)),
                    None => {}
                }
                this.view = View::List;
                this.shown += 1;
            },
            cx,
        );
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        match self.view {
            View::List => self.close(cx),
            _ => {
                self.view = View::List;
                self.shown += 1;
                self.error = None;
                cx.notify();
            }
        }
    }

    fn menu(&self, event: &GuildScheduledEvent, manage: bool, cx: &mut Context<Self>) -> Vec<MenuItem> {
        let this = cx.entity();
        let id = event.id;
        let name = event.name.clone();
        let mut items = Vec::new();
        if manage {
            if event.status == Status::Scheduled {
                let modal = this.clone();
                items.push(
                    MenuItem::action("Edit Event", move |window, cx| {
                        modal.update(cx, |this, cx| {
                            if let Some(event) = this.event(id, cx) {
                                this.open_form(Some(event), window, cx);
                            }
                        })
                    })
                    .icon(IconName::Pencil),
                );
                let modal = this.clone();
                let what = name.clone();
                items.push(
                    MenuItem::action("Cancel Event", move |_, cx| {
                        modal.update(cx, |this, cx| {
                            this.confirm("Cancel Event?", format!("Are you sure you want to cancel {what}? This can't be undone."), "Cancel Event", move |this, cx| this.set_status(id, Status::Cancelled, cx), cx)
                        })
                    })
                    .icon(IconName::CircleX)
                    .danger(),
                );
            }
            let modal = this.clone();
            items.push(
                MenuItem::action("Delete Event", move |_, cx| {
                    let what = name.clone();
                    modal.update(cx, |this, cx| this.confirm("Delete Event?", format!("Are you sure you want to delete {what}? This can't be undone."), "Delete Event", move |this, cx| this.delete(id, cx), cx))
                })
                .icon(IconName::Trash)
                .danger(),
            );
            items.push(MenuItem::Separator);
        }
        items.push(MenuItem::copy("Copy Event Link", events::link(event.guild_id, id)).icon(IconName::Link));
        if AppSettings::developer_mode(cx) {
            items.push(MenuItem::copy("Copy Event ID", id.to_string()));
        }
        items
    }
}

/// A button in Discord's style: filled, or quiet for secondary ones.
fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, fill: Option<Hsla>, cx: &App) -> Stateful<Div> {
    let c = cx.colors();
    div()
        .id(id.into())
        .h(px(32.))
        .px_4()
        .flex()
        .items_center()
        .justify_center()
        .gap_1()
        .rounded(px(8.))
        .cursor_pointer()
        .text_size(px(14.))
        .font_weight(FontWeight::MEDIUM)
        .map(|this| match fill {
            Some(fill) => this.bg(fill).text_color(white()).hover(|style| style.opacity(0.85)),
            None => this.bg(c.hover).hover(|style| style.bg(c.border)),
        })
        .child(label.into())
}

fn label(text: &'static str, cx: &App) -> Div {
    div().mt_4().mb_2().text_size(px(12.)).font_weight(FontWeight::BOLD).text_color(cx.colors().text_muted).child(text)
}

impl EventsModal {
    fn render_card(&self, event: &GuildScheduledEvent, now: i64, tz: &TimeZone, cx: &mut Context<Self>) -> AnyElement {
        let c = cx.colors();
        let model = self.session.read(cx);
        let viewer = model.viewer();
        let cache = model.cache();
        let manage = matches!((cache, viewer), (Some(cache), Some(viewer)) if events::can_manage(cache, event, viewer));
        let channel_name = event.channel_id.and_then(|channel| cache.and_then(|cache| cache.channel(channel)).and_then(|channel| channel.name.clone()));
        let creator = event.creator_id.and_then(|user| cache.and_then(|cache| cache.user(user)).map(|user| user.global_name.clone().unwrap_or_else(|| user.name.clone())));
        let live = event.status == Status::Active;
        let start = events::start(event);
        let (when_icon, when_text, when_color) = if live {
            (IconName::RadioTower, "Happening now".to_owned(), c.success)
        } else if let Some(soon) = events::format_starts_in(start, now) {
            (IconName::Clock, soon, c.accent)
        } else {
            (IconName::CalendarDays, events::format_when(start, now, tz), c.text_muted)
        };
        let (place_icon, place) = match event.entity_type {
            EntityType::StageInstance => (IconName::RadioTower, channel_name.unwrap_or_else(|| "Stage channel".into())),
            EntityType::Voice => (IconName::Volume2, channel_name.unwrap_or_else(|| "Voice channel".into())),
            _ => (IconName::MapPin, events::location(event).unwrap_or("Somewhere else").to_owned()),
        };
        let repeat = Repeat::of(event.recurrence_rule.as_ref());
        let repeat_text = repeat.label(start, tz);
        let id = event.id;
        let count = self.counts.get(&id).copied().or(event.user_count);
        let modal = cx.entity();
        let menu_event = event.clone();
        let actions = div()
            .flex()
            .items_center()
            .gap_2()
            .when(manage && event.status == Status::Scheduled, |this| {
                this.child(button(("event-start", id.get()), "Start", Some(c.success), cx).on_click(cx.listener(move |this, _, _, cx| this.set_status(id, Status::Active, cx))))
            })
            .when(manage && live, |this| {
                this.child(button(("event-end", id.get()), "End Event", None, cx).on_click(cx.listener(move |this, _, _, cx| {
                    let what = this.event(id, cx).map(|event| event.name).unwrap_or_default();
                    this.confirm("End Event?", format!("Are you sure you want to end {what}?"), "End Event", move |this, cx| this.set_status(id, Status::Completed, cx), cx);
                })))
            })
            .child(
                div()
                    .id(("event-menu", id.get()))
                    .size(px(32.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.))
                    .bg(c.hover)
                    .cursor_pointer()
                    .hover(|style| style.bg(c.border))
                    .child(Icon::new(IconName::Ellipsis).size(px(18.)))
                    .on_click(move |click, window, cx| {
                        let items = modal.update(cx, |this, cx| this.menu(&menu_event, manage, cx));
                        context_menu::open(items, click.position(), window, cx);
                    }),
            );
        div()
            .id(("event-card", id.get()))
            .flex_none()
            .rounded(px(10.))
            .border_1()
            .border_color(if live { c.success.opacity(0.6) } else { c.border })
            .bg(c.card)
            .overflow_hidden()
            .map(|this| match (self.covers.get(&id), events::cover_url(event, 600)) {
                (Some(picture), _) => this.child(div().w_full().h(px(150.)).overflow_hidden().child(img(picture.clone()).size_full().object_fit(ObjectFit::Cover))),
                (None, Some(url)) => this.child(div().w_full().h(px(150.)).overflow_hidden().bg(c.hover).child(img(url).size_full().object_fit(ObjectFit::Cover))),
                (None, None) => this,
            })
            .child(
                div()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(when_color)
                            .child(Icon::new(when_icon).size(px(16.)))
                            .child(when_text)
                            .when(repeat != Repeat::Never, |this| this.child(Icon::empty().path("icons/repeat.svg").size(px(14.))).child(div().font_weight(FontWeight::NORMAL).child(repeat_text)))
                            .when_some(creator, |this, creator| this.child(div().flex_1()).child(div().font_weight(FontWeight::NORMAL).text_color(c.text_muted).child(format!("by {creator}")))),
                    )
                    .child(div().mt_1().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(event.name.clone()))
                    .when_some(event.description.clone().filter(|text| !text.trim().is_empty()), |this, text| {
                        this.child(div().text_size(px(14.)).text_color(c.text_muted).line_clamp(3).child(text))
                    }),
            )
            .child(
                div()
                    .mx_4()
                    .py_3()
                    .border_t_1()
                    .border_color(c.border)
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(px(14.))
                            .text_color(c.text_muted)
                            .child(Icon::new(place_icon).size(px(16.)))
                            .child(div().truncate().child(place)),
                    )
                    .child(
                        div()
                            .id(("event-interested", id.get()))
                            .flex()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .h(px(28.))
                            .rounded(px(6.))
                            .text_size(px(13.))
                            .text_color(c.text_muted)
                            .cursor_pointer()
                            .hover(|style| style.bg(c.hover).text_color(c.text))
                            .child(Icon::new(IconName::Users).size(px(16.)))
                            .child(count.map_or_else(|| "Interested".to_owned(), |count| format!("{count} Interested")))
                            .on_click(cx.listener(move |this, _, _, cx| this.show_interested(id, cx))),
                    )
                    .child(actions),
            )
            .into_any_element()
    }

    fn render_list(&self, cx: &mut Context<Self>) -> (SharedString, AnyElement, Option<AnyElement>) {
        let c = cx.colors();
        let model = self.session.read(cx);
        let (list, can_create) = match (model.cache(), self.guild, model.viewer()) {
            (Some(cache), Some(guild), Some(viewer)) => (events::upcoming(cache, guild), events::can_create(cache, guild, None, viewer)),
            _ => (Vec::new(), false),
        };
        let now = jiff::Timestamp::now().as_second();
        let tz = TimeZone::system();
        let title = match list.len() {
            0 => "Events".to_owned(),
            1 => "1 Event".to_owned(),
            count => format!("{count} Events"),
        };
        let body = if list.is_empty() {
            div()
                .py_10()
                .flex()
                .flex_col()
                .items_center()
                .gap_3()
                .child(div().size(px(64.)).rounded_full().bg(c.hover).flex().items_center().justify_center().child(Icon::new(IconName::CalendarDays).size(px(30.)).text_color(c.text_muted)))
                .child(div().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).child("There are no upcoming events."))
                .child(div().text_size(px(14.)).text_color(c.text_muted).child("Schedule an event for any planned activity in your server."))
                .into_any_element()
        } else {
            div().flex().flex_col().gap_3().children(list.iter().map(|event| self.render_card(event, now, &tz, cx))).into_any_element()
        };
        let footer = can_create.then(|| {
            div()
                .flex()
                .justify_end()
                .child(button("event-create", "Create Event", Some(c.accent), cx).on_click(cx.listener(|this, _, window, cx| this.open_form(None, window, cx))))
                .into_any_element()
        });
        (title.into(), body, footer)
    }

    fn render_form(&self, editing: bool, cx: &mut Context<Self>) -> (SharedString, AnyElement, Option<AnyElement>) {
        let c = cx.colors();
        let kinds = [
            (EntityType::StageInstance, IconName::RadioTower, "Stage Channel", "Speak to an audience, with some on stage."),
            (EntityType::Voice, IconName::Volume2, "Voice Channel", "Hang out with voice, video and screen share."),
            (EntityType::External, IconName::MapPin, "Somewhere Else", "A text channel, a link or a place in person."),
        ];
        let picked = self.form.kind;
        let options = div().flex().flex_col().gap_2().children(kinds.into_iter().enumerate().map(|(ix, (kind, icon, name, text))| {
            let on = kind == picked;
            div()
                .id(("event-kind", ix))
                .p_3()
                .flex()
                .items_center()
                .gap_3()
                .rounded(px(8.))
                .border_1()
                .cursor_pointer()
                .when(on, |this| this.bg(c.accent.opacity(0.12)).border_color(c.accent))
                .when(!on, |this| this.border_color(c.border).hover(|style| style.bg(c.hover)))
                .child(Icon::new(icon).size(px(22.)).text_color(if on { c.text } else { c.text_muted }))
                .child(div().flex_1().child(div().font_weight(FontWeight::SEMIBOLD).child(name)).child(div().text_size(px(13.)).text_color(c.text_muted).child(text)))
                .child(
                    div()
                        .size(px(18.))
                        .rounded_full()
                        .border_2()
                        .border_color(if on { c.accent } else { c.text_muted })
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(on, |this| this.child(div().size(px(8.)).rounded_full().bg(c.accent))),
                )
                .on_click(cx.listener(move |this, _, window, cx| this.set_kind(kind, window, cx)))
        }));
        let place = if picked == EntityType::External {
            div().child(label("WHERE IS IT?", cx)).child(Input::new(&self.location)).into_any_element()
        } else {
            let channels = self.channels(picked, cx);
            let chosen = self.form.channel;
            div()
                .child(label("SELECT A CHANNEL", cx))
                .child(if channels.is_empty() {
                    div().text_size(px(14.)).text_color(c.text_muted).child(if picked == EntityType::StageInstance { "This server has no stage channels." } else { "This server has no voice channels." }).into_any_element()
                } else {
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .children(channels.into_iter().map(|(id, name)| {
                            let on = chosen == Some(id);
                            div()
                                .id(("event-channel", id.get()))
                                .h(px(32.))
                                .px_3()
                                .flex()
                                .items_center()
                                .gap_1()
                                .rounded(px(8.))
                                .border_1()
                                .cursor_pointer()
                                .text_size(px(14.))
                                .when(on, |this| this.bg(c.accent.opacity(0.18)).border_color(c.accent))
                                .when(!on, |this| this.border_color(c.border).hover(|style| style.bg(c.hover)))
                                .child(Icon::new(if picked == EntityType::StageInstance { IconName::RadioTower } else { IconName::Volume2 }).size(px(14.)))
                                .child(name)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.form.channel = Some(id);
                                    cx.notify();
                                }))
                        }))
                        .into_any_element()
                })
                .into_any_element()
        };
        let pair = |left: &Entity<InputState>, right: &Entity<InputState>| div().flex().gap_3().child(div().flex_1().child(Input::new(left))).child(div().w(px(140.)).child(Input::new(right)));
        let end_label = if picked == EntityType::External { "END DATE AND TIME" } else { "END DATE AND TIME (OPTIONAL)" };
        let cover = match (&self.form.picture, &self.form.old_cover) {
            (Some(picture), _) => Some(img(picture.clone()).w_full().h(px(150.)).object_fit(ObjectFit::Cover).rounded(px(8.)).into_any_element()),
            (None, Some(url)) => Some(img(url.clone()).w_full().h(px(150.)).object_fit(ObjectFit::Cover).rounded(px(8.)).into_any_element()),
            _ => None,
        };
        let has_cover = cover.is_some();
        let body = div()
            .flex()
            .flex_col()
            .child(div().mb_2().text_size(px(12.)).font_weight(FontWeight::BOLD).text_color(c.text_muted).child("WHERE IS YOUR EVENT?"))
            .child(options)
            .child(place)
            .child(label("EVENT TOPIC", cx))
            .child(Input::new(&self.name))
            .child(label("START DATE AND TIME", cx))
            .child(pair(&self.start_date, &self.start_time))
            .child(label("EVENT FREQUENCY", cx))
            .child(self.render_repeat(cx))
            .child(label(end_label, cx))
            .child(pair(&self.end_date, &self.end_time))
            .child(div().mt_1().text_size(px(12.)).text_color(c.text_muted).child("Dates are YYYY-MM-DD and times 20:00 or 8:00 PM, in your time zone."))
            .child(label("DESCRIPTION", cx))
            .child(div().rounded(px(8.)).border_1().border_color(c.border).px_2().py_1().child(Textarea::new(&self.description).appearance(false)))
            .child(label("COVER IMAGE", cx))
            .children(cover)
            .child(
                div()
                    .mt_2()
                    .flex()
                    .gap_2()
                    .child(button("event-cover", if has_cover { "Change Image" } else { "Upload Image" }, None, cx).on_click(cx.listener(|this, _, _, cx| this.pick_cover(cx))))
                    .when(has_cover, |this| this.child(button("event-cover-remove", "Remove", None, cx).text_color(c.danger).on_click(cx.listener(|this, _, _, cx| this.remove_cover(cx))))),
            )
            .into_any_element();
        let footer = div()
            .flex()
            .justify_end()
            .gap_2()
            .child(button("event-back", "Back", None, cx).on_click(cx.listener(|this, _, _, cx| this.back(cx))))
            .child(
                button("event-save", if self.busy { "Saving…" } else if editing { "Save Event" } else { "Create Event" }, Some(c.accent), cx)
                    .when(self.busy, |this| this.opacity(0.5))
                    .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
            )
            .into_any_element();
        ((if editing { "Edit Event" } else { "Create Event" }).into(), body, Some(footer))
    }

    /// The frequency box: its choices are worked out from the start typed in.
    fn render_repeat(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = cx.colors();
        let tz = TimeZone::system();
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        let start = events::parse_local(&text(&self.start_date), &text(&self.start_time), &tz).ok();
        let shown = match (self.form.repeat, start) {
            (repeat, Some(start)) => repeat.label(start, &tz),
            (Repeat::Never, None) => "Does not repeat".into(),
            (_, None) => "Repeats".into(),
        };
        let cell = self.repeat_box.clone();
        let at = cell.clone();
        let modal = cx.entity();
        div()
            .id("event-repeat")
            .h(px(40.))
            .px(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(c.border)
            .flex()
            .items_center()
            .justify_between()
            .cursor_pointer()
            .hover(|style| style.bg(c.hover))
            .child(div().truncate().child(shown))
            .child(Icon::new(IconName::ChevronDown).size(px(16.)).text_color(c.text_muted))
            .child(canvas(move |bounds, _, _| cell.set(Some(bounds)), |_, _, _, _| {}).absolute().inset_0())
            .on_click(move |_, window, cx| {
                let Some(start) = start else {
                    modal.update(cx, |this, cx| {
                        this.error = Some("Fill in the start date and time first.".into());
                        cx.notify();
                    });
                    return;
                };
                let tz = TimeZone::system();
                let items = REPEATS
                    .iter()
                    .map(|repeat| {
                        let (repeat, modal) = (*repeat, modal.clone());
                        MenuItem::action(repeat.label(start, &tz), move |_, cx| {
                            modal.update(cx, |this, cx| {
                                this.form.repeat = repeat;
                                cx.notify();
                            });
                        })
                    })
                    .collect();
                if let Some(bounds) = at.get() {
                    context_menu::open_under(items, bounds, window, cx);
                }
            })
            .into_any_element()
    }

    fn render_interested(&self, id: Id<ScheduledEventMarker>, load: &Load<Vec<GuildScheduledEventUser>>, cx: &mut Context<Self>) -> (SharedString, AnyElement, Option<AnyElement>) {
        let c = cx.colors();
        let name = self.event(id, cx).map(|event| event.name).unwrap_or_default();
        let body = match load {
            Load::Loading => div().py_6().flex().justify_center().text_color(c.text_muted).child("Loading…").into_any_element(),
            Load::Failed(error) => div().py_6().text_color(c.danger).child(format!("Couldn't load who's interested: {error}")).into_any_element(),
            Load::Ready(users) if users.is_empty() => div().py_6().flex().justify_center().text_color(c.text_muted).child("No one is interested yet.").into_any_element(),
            Load::Ready(users) => div()
                .flex()
                .flex_col()
                .gap_1()
                .children(users.iter().map(|entry| {
                    let user = &entry.user;
                    let shown = entry.member.as_ref().and_then(|member| member.nick.clone()).or_else(|| user.global_name.clone()).unwrap_or_else(|| user.name.clone());
                    let avatar = match (entry.member.as_ref().and_then(|member| member.avatar), self.guild) {
                        (Some(hash), Some(guild)) => format!("https://cdn.discordapp.com/guilds/{guild}/users/{}/avatars/{hash}.png?size=64", user.id),
                        _ => avatar_url(user.id, user.avatar, 64),
                    };
                    div()
                        .px_2()
                        .py_1()
                        .flex()
                        .items_center()
                        .gap_3()
                        .rounded(px(6.))
                        .hover(|style| style.bg(c.hover))
                        .child(Avatar::new(avatar, shown.clone(), user.id.get()).size(px(32.)))
                        .child(div().flex_1().min_w_0().child(div().font_weight(FontWeight::MEDIUM).truncate().child(shown)).child(div().text_size(px(12.)).text_color(c.text_muted).child(user.name.clone())))
                }))
                .into_any_element(),
        };
        let footer = div().flex().justify_end().child(button("event-back", "Back", None, cx).on_click(cx.listener(|this, _, _, cx| this.back(cx)))).into_any_element();
        (format!("Interested in {name}").into(), body, Some(footer))
    }
}

impl Render for EventsModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(guild) = self.guild else { return div().into_any_element() };
        let c = cx.colors();
        // A question takes the keys, after a menu had them.
        if self.ask.is_some() && !self.focus.is_focused(window) {
            window.focus(&self.focus, cx);
        }
        if self.session.read(cx).cache().and_then(|cache| cache.guild(guild)).is_none() {
            return div().into_any_element();
        }
        let body_id = match self.view {
            View::List => "events-list",
            View::Form(_) => "events-form",
            View::Interested(..) => "events-interested",
        };
        let (title, body, footer) = match &self.view {
            View::List => self.render_list(cx),
            View::Form(editing) => self.render_form(editing.is_some(), cx),
            View::Interested(id, load) => self.render_interested(*id, load, cx),
        };
        let ask = self.ask.as_ref().map(|ask| {
            let then = ask.then.clone();
            div()
                .id("event-ask")
                .absolute()
                .inset_0()
                .occlude()
                .bg(hsla(0., 0., 0., 0.5))
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.ask = None;
                    cx.notify();
                    cx.stop_propagation();
                }))
                .child(
                    div()
                        .w(px(400.))
                        .rounded(px(12.))
                        .bg(c.card)
                        .border_1()
                        .border_color(c.border)
                        .overflow_hidden()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(div().p_4().child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child(ask.title.clone())).child(div().mt_2().text_color(c.text_muted).child(ask.text.clone())))
                        .child(
                            div()
                                .p_4()
                                .bg(c.sidebar)
                                .flex()
                                .justify_end()
                                .gap_2()
                                .child(button("event-ask-no", "Never Mind", None, cx).on_click(cx.listener(|this, _, _, cx| {
                                    this.ask = None;
                                    cx.notify();
                                })))
                                .child(button("event-ask-yes", ask.button.clone(), Some(c.danger), cx).on_click(cx.listener(move |this, _, _, cx| {
                                    this.ask = None;
                                    then(this, cx);
                                }))),
                        ),
                )
        });
        let dialog = div()
            .id("events-dialog")
            .relative()
            .w(px(560.))
            .max_w_full()
            .h(px(680.))
            .max_h(relative(0.92))
            .flex()
            .flex_col()
            .rounded(px(12.))
            .bg(c.base)
            .border_1()
            .border_color(c.border)
            .shadow_lg()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .h(px(56.))
                    .flex_none()
                    .px_4()
                    .flex()
                    .items_center()
                    .gap_2()
                    .border_b_1()
                    .border_color(c.border)
                    .child(Icon::new(IconName::CalendarDays).size(px(20.)).text_color(c.text_muted))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(
                        div()
                            .id("events-close")
                            .size(px(28.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(6.))
                            .cursor_pointer()
                            .text_color(c.text_muted)
                            .hover(|style| style.bg(c.hover).text_color(c.text))
                            .child(Icon::new(IconName::X).size(px(18.)))
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    ),
            )
            .child(div().flex_1().min_h_0().child(ScrollList::new((body_id, self.shown), div().p_4().child(body))))
            .when(self.error.is_some() || footer.is_some(), |this| {
                this.child(
                    div()
                        .flex_none()
                        .p_4()
                        .bg(c.sidebar)
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(div().flex_1().text_size(px(13.)).text_color(c.danger).children(self.error.clone()))
                        .children(footer),
                )
            })
            .children(ask);

        div()
            .id("events-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "enter"
                    && let Some(ask) = this.ask.take()
                {
                    (ask.then)(this, cx);
                    cx.notify();
                    cx.stop_propagation();
                } else if event.keystroke.key == "escape" {
                    if this.ask.take().is_some() {
                        cx.notify();
                    } else {
                        this.back(cx);
                    }
                    cx.stop_propagation();
                }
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
