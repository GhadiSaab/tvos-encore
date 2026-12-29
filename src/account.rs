//! Setting up and the Spotify account: the phone's page (its QR code and
//! what comes back through the relay), Soloist's key, the household's
//! Spotify app, signing in and out, forgetting everything.

use crate::nav::Page;
use crate::{post, Encore};
use matte_app::Tone;
use tvos_encore::catalog::{self, Library};
use tvos_encore::error::Error;
use tvos_encore::manager::{self, Ask, Status};
use tvos_encore::oauth;
use tvos_encore::pair::{self, Pairing, Steps};

/// Set once setting up was finished, or left for later.
pub const SETUP_DONE_KEY: &str = "setup-done";

/// The phone's page for signing in alone.
const SIGN_IN: Steps = Steps { key: false, account: true };

pub struct Account {
    /// The session every Web API request uses (see `oauth::Shared`).
    pub session: oauth::Shared,
    /// Whether there is one: the UI thread's copy, never waiting on a
    /// refresh.
    signed_in: bool,
    /// Whose session it is, once Spotify told.
    pub user: Option<String>,
    /// Someone else's phone took the TV: Soloist plays with their account.
    guest: Option<String>,
    /// What the last look at Soloist's account said: twice the same counts.
    looked: Option<String>,
    /// Bumped on every sign-in and sign-out: what was asked for one
    /// account is never shown to the next.
    pub generation: u64,
    /// The household's own Spotify app.
    pub client_id: String,
    /// The phone's page, listening, and its address for the QR code.
    pub pairing: Option<Pairing>,
    /// The page before it, for a phone that scanned that one: a key typed
    /// on the TV changes the code while the phone may be halfway.
    scanned: Option<Pairing>,
    pub url: String,
    /// Setting up: the steps stay on screen, ticked off as the phone
    /// sends each, until the last is done or the viewer leaves it for later.
    pub setup: bool,
    /// Setting a new key while one works.
    pub changing_key: bool,
    /// Asking Spotify for `user`.
    asking: bool,
}

/// One step of setting up, as the screen lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct SetupStep {
    pub title: String,
    pub detail: String,
    pub done: bool,
}

impl Account {
    pub fn new(session: Option<oauth::Session>, client_id: String, setup: bool) -> Account {
        Account {
            signed_in: session.is_some(),
            user: None,
            guest: None,
            looked: None,
            generation: 0,
            session: oauth::Shared::new(session),
            client_id,
            pairing: None,
            scanned: None,
            url: String::new(),
            setup,
            changing_key: false,
            asking: false,
        }
    }

    /// Whether the account's music is there to browse: not while a guest has
    /// the TV.
    pub fn signed_in(&self) -> bool {
        self.signed_in && !self.guest()
    }

    /// Whether this TV is signed in to an account, guest or not.
    pub fn has_session(&self) -> bool {
        self.signed_in
    }

    pub fn guest(&self) -> bool {
        self.guest.is_some()
    }

    /// For the demo steps.
    pub fn be_guest(&mut self, name: &str) {
        self.guest = Some(name.into());
    }

    /// `playing` is the account Soloist plays with, if known. Whether a guest
    /// came or left.
    fn look(&mut self, playing: Option<&str>) -> bool {
        let own = self.user.as_deref().filter(|_| self.signed_in);
        let guest = playing.filter(|p| own.is_some_and(|own| !manager::same_user(own, p))).map(String::from);
        // Twice in a row: one account's files may be written last as the
        // other comes.
        let sure = self.looked == guest;
        self.looked = guest.clone();
        sure && std::mem::replace(&mut self.guest, guest.clone()) != guest
    }

    /// Signed in with `session`, or out with `None`.
    pub fn set_session(&mut self, session: Option<oauth::Session>) {
        self.signed_in = session.is_some();
        (self.user, self.guest, self.looked, self.asking) = (None, None, None, false);
        self.generation += 1;
        self.session.set(session);
    }

    fn unpair(&mut self) {
        if !self.url.is_empty() {
            log::info!("encore: the phone's page is closed");
        }
        self.pairing = None;
        self.scanned = None;
        self.url.clear();
    }
}

impl Encore {
    /// Soloist's state changed: setting up follows it.
    pub fn soloist_changed(&mut self) {
        if self.player.need_key() {
            self.open_setup_page();
        } else if self.account.setup
            && !self.account.has_session()
            && self.account.pairing.is_none()
            && matches!(self.player.status, Status::Downloading { .. } | Status::Starting | Status::Running { .. })
        {
            // Back in the middle of setting up: the phone's steps left.
            self.pair(SIGN_IN);
        }
    }

    /// The setup screen's QR code: the key, and, setting up, the sign-in if
    /// not yet.
    fn open_setup_page(&mut self) {
        self.pair_for(Steps { key: true, account: self.account.setup && !self.account.has_session() });
    }

    /// Listen for the phone, unless its page asks for just that already.
    fn pair_for(&mut self, steps: Steps) {
        if self.account.pairing.as_ref().map(Pairing::steps) != Some(steps) {
            self.pair(steps);
        }
    }

    /// Listen for the phone, asking it for `steps`.
    fn pair(&mut self, steps: Steps) {
        log::info!("encore: the phone's page asks for: {steps:?}");
        self.account.pairing = None;
        self.account.scanned = None;
        if matte_app::headless() {
            self.account.url = crate::demo::PAIR_URL.into();
            return;
        }
        match Pairing::start(&self.player.device_name, steps, self.account.client_id.trim(), |m, verifier| {
            let verifier = verifier.to_string();
            post(move |e| e.paired(m, &verifier))
        }) {
            Ok(p) => {
                self.account.url = p.url().to_string();
                self.account.pairing = Some(p);
            }
            Err(err) => {
                log::error!("encore: the phone's page: {err}");
                self.account.url.clear();
            }
        }
    }

    pub fn unpair(&mut self) {
        self.account.unpair();
    }

    /// What the phone sent, from the page with this `verifier`.
    fn paired(&mut self, m: pair::Message, verifier: &str) {
        if let Some(key) = m.key {
            self.save_key(key);
        }
        if let Some(id) = m.client_id.map(|c| c.trim().to_string()).filter(|c| !c.is_empty()) {
            self.save_client_id(id);
        }
        if let Some(code) = m.code {
            self.sign_in(code, verifier);
        }
    }

    /// A key typed on the TV.
    pub fn key(&mut self, key: String) {
        // Setting up, the phone's page still asks for it: only signing in is
        // left. The page before still counts: a phone may have it open. (A
        // key from the phone keeps its page: the sign-in comes from there
        // next, for the same code.)
        if self.save_key(key) && self.account.setup && !self.account.has_session() {
            let page = self.account.pairing.take_if(|p| p.steps() != SIGN_IN);
            self.pair_for(SIGN_IN);
            self.account.scanned = page;
        }
    }

    /// A key, from the phone or the keyboard; whether it looks like one.
    fn save_key(&mut self, key: String) -> bool {
        if !manager::plausible_key(&key) {
            self.app.flash("That doesn't look like a key", Tone::Warning);
            return false;
        }
        self.account.changing_key = false;
        // Nothing more to ask the phone for.
        if !self.account.setup || self.account.has_session() {
            self.unpair();
        }
        // Setting up, the steps on screen say so.
        if !self.account.setup {
            self.app.flash("Key saved", Tone::Success);
        }
        self.player.ask(Ask::Key(key));
        true
    }

    pub fn change_key(&mut self) {
        self.account.changing_key = true;
        self.open_setup_page();
    }

    /// The steps of setting up, in order: each one's title, what it's at,
    /// and whether it's done.
    pub fn setup_steps(&self) -> [SetupStep; 4] {
        let status = &self.player.status;
        let key = *status != Status::NeedKey && !self.account.changing_key;
        let signed_in = self.account.has_session();
        let app = !self.account.client_id.trim().is_empty() || signed_in;
        let picked = self.player.playback.logged_in;
        let key_detail = match status {
            Status::NeedKey => "From Spotify for Developers, on the phone's page".to_string(),
            Status::Downloading { bytes } if *bytes > 0 => format!("Saved. Getting Spotify's player, {:.1} MB so far…", *bytes as f64 / 1e6),
            Status::Downloading { .. } => "Saved. Getting Spotify's player…".into(),
            Status::Starting => "Saved. Starting Spotify's player…".into(),
            _ => "Saved".into(),
        };
        let pick_detail = if picked {
            "Done: it plays from the remote now".to_string()
        } else if signed_in && !self.player.running() {
            "Once Spotify's player is ready".into()
        } else {
            "In Spotify on your phone, tap the devices icon and choose it. Only once.".into()
        };
        [
            SetupStep { title: "Your Soloist key".into(), detail: key_detail, done: key },
            SetupStep {
                title: "Your Spotify app".into(),
                detail: if app { "Sent to the TV".into() } else { "Made once on Spotify's site, then sent to the TV".into() },
                done: app,
            },
            SetupStep {
                title: "Sign in to Spotify".into(),
                detail: if signed_in { "Signed in".into() } else { "For Home, search and your library".into() },
                done: signed_in,
            },
            SetupStep { title: format!("Pick “{}” in Spotify", self.player.device_name), detail: pick_detail, done: picked },
        ]
    }

    /// Setting up is over, done or left for later: Home.
    pub fn finish_setup(&mut self) {
        self.account.setup = false;
        self.unpair();
        if let Err(err) = self.app.local_storage().set(SETUP_DONE_KEY, b"1") {
            log::warn!("encore: setting up couldn't be marked done: {err}");
        }
        self.nav.pages.retain(|p| !matches!(p, Page::Account));
        self.nav.home();
        self.open_pending_link();
    }

    /// Forget the key, the account and what played here.
    pub fn forget(&mut self) {
        self.nav.confirm_forget = false;
        self.unpair();
        self.app.flash("The account was forgotten", Tone::Info);
        self.music.recent = Library::default();
        self.music.mixes = Library::default();
        self.music.search.history.clear();
        self.music.episodes = Default::default();
        self.music.episodes_saved = None;
        // What plays goes with Soloist: an episode would be noted again
        // until then, and on the way out.
        self.player.client = None;
        self.player.playback = Default::default();
        self.switch_account(None);
        self.forget_cache();
        self.forget_home();
        self.nav.pages.clear();
        self.images.clear();
        self.nav.home();
        let store = self.app.local_storage();
        self.account.client_id.clear();
        self.account.setup = true;
        for key in [
            catalog::RECENT_KEY,
            crate::music::MIXES_KEY,
            tvos_encore::episodes::KEY,
            oauth::SESSION_KEY,
            oauth::CLIENT_ID_KEY,
            crate::music::SEARCHES_KEY,
            SETUP_DONE_KEY,
        ] {
            if let Err(err) = store.remove(key) {
                log::warn!("encore: {key} couldn't be removed: {err}");
            }
        }
        self.player.ask(Ask::Forget);
        if self.player.manager.is_none() {
            // Headless: nothing else will say so.
            self.status(Status::NeedKey);
        }
    }

    /// Sign in, or out.
    pub fn spotify_account(&mut self) {
        if self.account.has_session() {
            self.sign_out();
            self.app.flash("Signed out of Spotify", Tone::Info);
            return;
        }
        self.pair_for(SIGN_IN);
        self.open(Page::Account);
    }

    /// Once in a while: whose account Soloist plays with, the one this TV is
    /// signed in to or a guest's.
    pub fn look_for_guests(&mut self) {
        if !self.account.has_session() || !self.player.playback.logged_in {
            return;
        }
        if self.account.user.is_none() {
            return self.ask_user();
        }
        let playing = manager::user(self.app.data_dir());
        if self.account.look(playing.as_deref()) {
            self.guest_changed();
        }
    }

    /// Whose session this TV has.
    fn ask_user(&mut self) {
        if self.account.asking {
            return;
        }
        self.account.asking = true;
        self.web(
            |api| api.user(),
            |e, r| {
                e.account.asking = false;
                match r {
                    Ok(id) => e.account.user = Some(id),
                    Err(err) => log::info!("encore: whose account it is: {err}"),
                }
            },
        );
    }

    pub fn guest_changed(&mut self) {
        let guest = self.account.guest();
        log::info!("encore: {}", if guest { "a guest's account has the TV" } else { "the TV is back with its own account" });
        // The account's pages go with its music.
        self.nav.pages.retain(|p| matches!(p, Page::NowPlaying { .. }));
        self.nav.guest(guest);
        // What the one before played goes with them.
        self.music.guest = Library::default();
        self.music.touch();
        self.remember_playing();
    }

    /// Another account's session, or none: nothing of the one before stays.
    fn switch_account(&mut self, session: Option<oauth::Session>) {
        self.account.set_session(session);
        self.music.forget_account();
        for page in &mut self.nav.pages {
            if let Page::Detail(d) = page {
                d.loading = false;
            }
        }
    }

    fn sign_out(&mut self) {
        self.switch_account(None);
        self.forget_cache();
        self.publish_home();
        if let Err(err) = self.app.local_storage().remove(oauth::SESSION_KEY) {
            log::warn!("encore: the sign-out couldn't be saved: {err}");
        }
    }

    /// The user's own Spotify app, from the phone: kept for signing in
    /// again later.
    fn save_client_id(&mut self, id: String) {
        if id == self.account.client_id {
            return;
        }
        if let Err(err) = self.app.local_storage().set(oauth::CLIENT_ID_KEY, id.as_bytes()) {
            log::warn!("encore: the client ID couldn't be saved: {err}");
        }
        self.account.client_id = id;
    }

    /// The phone's sign-in code, for a session.
    fn sign_in(&mut self, code: String, verifier: &str) {
        // Its page was closed meanwhile.
        if ![&self.account.pairing, &self.account.scanned].into_iter().flatten().any(|p| p.verifier() == verifier) {
            return;
        }
        let verifier = verifier.to_string();
        let client_id = self.account.client_id.trim().to_string();
        self.web.run(move || {
            let result = oauth::exchange(&client_id, &verifier, &code);
            post(move |e| match result {
                Ok(session) => {
                    e.nav.pages.retain(|p| !matches!(p, Page::Account));
                    if !e.player.need_key() {
                        e.unpair();
                    }
                    e.save_session(&session);
                    e.switch_account(Some(session));
                    if !e.account.setup {
                        e.app.flash("Signed in to Spotify", Tone::Success);
                    }
                    e.load_catalog();
                }
                Err(err) => {
                    log::warn!("encore: Spotify sign-in failed: {err}");
                    e.app.flash("Spotify sign-in failed: try again from the phone", Tone::Warning);
                }
            });
        });
    }

    /// What was kept of the account's music (its catalog, its pages, the
    /// covers): never shown to another account.
    fn forget_cache(&self) {
        if let Err(err) = self.app.cache_storage().clear() {
            log::warn!("encore: the cache couldn't be emptied: {err}");
        }
    }

    fn save_session(&self, session: &oauth::Session) {
        if let Err(err) = self.app.local_storage().set_json(oauth::SESSION_KEY, session) {
            log::warn!("encore: the Spotify session couldn't be saved: {err}");
        }
    }

    /// A request refreshed the session: keep the new one, unless the
    /// viewer signed out meanwhile.
    pub fn session_refreshed(&mut self, session: oauth::Session) {
        if self.account.has_session() {
            self.save_session(&session);
        }
    }

    /// A request couldn't get a session.
    pub fn session_failed(&mut self, err: &Error) {
        if matches!(err, Error::SignIn(_)) && self.account.has_session() {
            // The refresh token is spent: the account has to sign in again,
            // and the screens offer it once signed out.
            log::warn!("encore: the Spotify session ended: {err}");
            self.sign_out();
            self.app.notify("Spotify signed this TV out. Sign in again from Home.", Tone::Warning);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_guest_hides_the_account_s_music_and_not_the_account() {
        let session = oauth::Session { client_id: String::new(), access_token: String::new(), refresh_token: String::new(), expires_at: 0 };
        let mut a = Account::new(Some(session.clone()), String::new(), false);
        assert!(!a.look(Some("friend")) && !a.look(Some("friend")), "whose session it is isn't known yet");
        a.user = Some("me".into());
        assert!(!a.look(Some("friend")), "once may be a file written late");
        assert!(a.look(Some("friend")) && !a.look(Some("friend")), "said once");
        assert!(a.guest() && !a.signed_in() && a.has_session());
        assert!(!a.look(Some("cousin")) && a.look(Some("cousin")), "another guest");
        assert!(!a.look(Some("me")) && a.look(Some("me")));
        assert!(a.signed_in());
        // Soloist doesn't tell any more: the account's own.
        assert!(!a.look(None) && !a.look(None) && a.signed_in());
        // Another session: nothing is known of it.
        a.look(Some("friend"));
        a.look(Some("friend"));
        a.set_session(Some(session));
        assert!(!a.guest() && a.user.is_none());
    }
}
