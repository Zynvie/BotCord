//! The app's view of the login: which screen to show, and the running
//! gateway connection behind it.

use botcord_core::{
    accounts::{self, Accounts, SavedAccount},
    session::{self, BotUser, LoginError, Session, SessionEvent},
};
use gpui_kit::*;

pub enum Status {
    LoggedOut { error: Option<SharedString> },
    Connecting,
    Ready(BotUser),
}

pub struct SessionModel {
    pub status: Status,
    session: Option<Session>,
    events: Option<Task<()>>,
}

impl SessionModel {
    /// Starts logged out, or connects with the saved account if there is one.
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            status: Status::LoggedOut { error: None },
            session: None,
            events: None,
        };

        let saved = Accounts::load()
            .inspect_err(|error| tracing::warn!(%error, "could not load accounts"))
            .ok()
            .and_then(|accounts| accounts.current);
        if let Some(id) = saved {
            this.status = Status::Connecting;
            cx.spawn(async move |this, cx| {
                let token = session::runtime()
                    .spawn_blocking(move || accounts::load_token(id))
                    .await
                    .map_err(|error| error.to_string())
                    .and_then(|result| result.map_err(|error| error.to_string()));
                this.update(cx, |this, cx| match token {
                    Ok(token) => this.connect(token, cx),
                    Err(error) => {
                        tracing::warn!(%error, "could not read the saved token");
                        this.status = Status::LoggedOut { error: None };
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }

        this
    }

    pub fn is_busy(&self) -> bool {
        matches!(self.status, Status::Connecting)
    }

    pub fn log_in(&mut self, token: &str, cx: &mut Context<Self>) {
        let token = session::clean_token(token);
        if token.is_empty() || self.is_busy() {
            return;
        }
        self.status = Status::Connecting;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = match session::check_token(token.clone()).await {
                Ok(result) => result,
                Err(error) => Err(LoginError::Network(error.to_string())),
            };
            let user = match result {
                Ok(user) => user,
                Err(error) => {
                    this.update(cx, |this, cx| this.fail(error, cx)).ok();
                    return;
                }
            };

            let saved = SavedAccount { id: user.id, name: user.name.clone(), avatar: user.avatar.clone() };
            let save_token = token.clone();
            let stored = session::runtime()
                .spawn_blocking(move || -> Result<(), accounts::AccountsError> {
                    accounts::save_token(saved.id, &save_token)?;
                    let mut accounts = Accounts::load()?;
                    accounts.set_current(saved);
                    accounts.save()
                })
                .await;
            match stored {
                Ok(Ok(())) => {}
                Ok(Err(error)) => tracing::warn!(%error, "logged in, but could not remember the account"),
                Err(error) => tracing::warn!(%error, "logged in, but could not remember the account"),
            }

            this.update(cx, |this, cx| this.connect(token, cx)).ok();
        })
        .detach();
    }

    pub fn log_out(&mut self, cx: &mut Context<Self>) {
        let id = match &self.status {
            Status::Ready(user) => Some(user.id),
            _ => None,
        };
        self.session = None;
        self.events = None;
        self.status = Status::LoggedOut { error: None };
        cx.notify();
        if let Some(id) = id {
            forget_account(id);
        }
    }

    fn connect(&mut self, token: String, cx: &mut Context<Self>) {
        let (session, mut events) = Session::connect(token);
        self.session = Some(session);
        self.status = Status::Connecting;
        self.events = Some(cx.spawn(async move |this, cx| {
            while let Some(event) = events.recv().await {
                if this.update(cx, |this, cx| this.handle(event, cx)).is_err() {
                    break;
                }
            }
        }));
        cx.notify();
    }

    fn handle(&mut self, event: SessionEvent, cx: &mut Context<Self>) {
        match event {
            SessionEvent::Ready(user) => {
                self.status = Status::Ready(user);
                cx.notify();
            }
            SessionEvent::Failed(error) => {
                if error == LoginError::InvalidToken
                    && let Ok(Some(id)) = Accounts::load().map(|accounts| accounts.current)
                {
                    forget_account(id);
                }
                self.fail(error, cx);
            }
        }
    }

    fn fail(&mut self, error: LoginError, cx: &mut Context<Self>) {
        self.session = None;
        self.events = None;
        self.status = Status::LoggedOut { error: Some(error.to_string().into()) };
        cx.notify();
    }
}

/// Removes the token from the keyring and stops logging in on startup.
fn forget_account(id: u64) {
    session::runtime().spawn_blocking(move || {
        if let Err(error) = accounts::delete_token(id) {
            tracing::warn!(%error, "could not delete the saved token");
        }
        match Accounts::load() {
            Ok(mut accounts) => {
                accounts.current = None;
                if let Err(error) = accounts.save() {
                    tracing::warn!(%error, "could not save accounts");
                }
            }
            Err(error) => tracing::warn!(%error, "could not load accounts"),
        }
    });
}
