//! Encore's state on screen.
//!
//! Every list the window shows is a model Encore keeps: drawing compares
//! each row with what is there (a hash of what it shows) and changes only
//! the rows that differ. So a key press moves the focus and nothing is
//! rebuilt; a cover arriving changes one tile; a new tab's rows replace
//! the old ones in the same tiles. The records of a section are all in
//! their model, only the ones near the focus with their pictures: moving
//! along them changes one number.

use crate::images::Size;
use crate::nav::{Button, Entry, Page, RowKind, Screen, Tab, NOW_PLAYING};
use crate::palette::Palette;
use crate::{shapes, BrowseView, Card, Encore, EncoreWindow, Layout, PageView, SetupView, Shapes, StatusView, TrackView, Ui};
use slint::{ComponentHandle, Global, Model, ModelRc, Rgb8Pixel, SharedPixelBuffer, VecModel};
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use tvos_encore::catalog::{Item, Kind};
use tvos_encore::episodes::{self, Progress};
use tvos_encore::manager::{self, Status};
use tvos_encore::soloist::{clock, Repeat};
use tvos_encore::spotify;

/// A model, and a hash of each row it holds.
pub struct List<T> {
    model: Rc<VecModel<T>>,
    keys: Vec<u64>,
}

impl<T: Clone + 'static> List<T> {
    fn new() -> Self {
        Self { model: Rc::new(VecModel::default()), keys: Vec::new() }
    }

    fn rc(&self) -> ModelRc<T> {
        ModelRc::from(self.model.clone())
    }

    /// Make it `rows`, touching only rows whose key changed.
    fn sync(&mut self, rows: Vec<(u64, T)>) {
        let len = rows.len();
        for (i, (key, row)) in rows.into_iter().enumerate() {
            match self.keys.get(i) {
                Some(&k) if k == key => {}
                Some(_) => {
                    self.keys[i] = key;
                    self.model.set_row_data(i, row);
                }
                None => {
                    self.keys.push(key);
                    self.model.push(row);
                }
            }
        }
        self.keys.truncate(len);
        while self.model.row_count() > len {
            self.model.remove(self.model.row_count() - 1);
        }
    }
}

fn key(parts: impl Hash) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    parts.hash(&mut h);
    h.finish()
}

fn card_key(c: &Card) -> u64 {
    let pictures = (c.has_picture, c.has_big, c.has_songs);
    key((c.title.as_str(), c.subtitle.as_str(), c.kind, pictures, c.playing, c.explicit, c.number.as_str(), c.duration.as_str()))
}

/// The window's models.
pub struct View {
    records: List<Card>,
    /// The rows the records were made from.
    collection: Option<Rc<Vec<crate::nav::Row>>>,
    /// Ends `still` once the records are in their places.
    settle: slint::Timer,
    rows: List<crate::Row>,
    shelves: Vec<List<Card>>,
    firsts: List<i32>,
    settings: List<crate::SettingRow>,
    page_tracks: List<Card>,
    page_buttons: List<crate::Button>,
    up_next: List<Card>,
    setup_steps: List<crate::SetupRow>,
    /// What the QR codes say now.
    qr_url: String,
}

impl View {
    pub fn new(ui: &EncoreWindow) -> View {
        let v = View {
            records: List::new(),
            collection: None,
            settle: slint::Timer::default(),
            rows: List::new(),
            shelves: Vec::new(),
            firsts: List::new(),
            settings: List::new(),
            page_tracks: List::new(),
            page_buttons: List::new(),
            up_next: List::new(),
            setup_steps: List::new(),
            qr_url: String::new(),
        };
        let browse = BrowseView::get(ui);
        browse.set_records(v.records.rc());
        browse.set_rows(v.rows.rc());
        browse.set_firsts(v.firsts.rc());
        browse.set_settings(v.settings.rc());
        let page = PageView::get(ui);
        page.set_tracks(v.page_tracks.rc());
        page.set_buttons(v.page_buttons.rc());
        TrackView::get(ui).set_up_next(v.up_next.rc());
        SetupView::get(ui).set_steps(v.setup_steps.rc());
        let drawn = Shapes::get(ui);
        drawn.set_vinyl(shapes::vinyl());
        drawn.set_label(shapes::label());
        drawn.set_shadow(shapes::shadow(false));
        drawn.set_shadow_round(shapes::shadow(true));
        drawn.set_dj_1(shapes::dj_light(0));
        drawn.set_dj_2(shapes::dj_light(1));
        drawn.set_dj_3(shapes::dj_light(2));
        v
    }
}

/// Records this far from the focus have their picture: what shows, and the
/// next few on their way in. The ones either side of it have it big.
const NEAR_RECORDS: usize = 7;

/// Tiles this far off the focus don't ask for their pictures yet.
const NEAR_ROWS: usize = 2;

impl Encore {
    pub fn draw(&mut self) {
        let place = self.screen();
        let ui = self.ui.clone_strong();
        ui.set_place(place as i32);
        let setup = SetupView::get(&ui);
        setup.set_device_name(self.player.device_name.as_str().into());
        setup.set_url(self.account.url.as_str().into());
        self.draw_track();
        if matches!(place, Screen::Setup | Screen::Account) && self.view.qr_url != self.account.url {
            self.view.qr_url = self.account.url.clone();
            if let Some(img) = qr_image(&self.account.url) {
                setup.set_qr(img);
            }
        }
        match place {
            Screen::Status => {
                let (title, text, busy, action) = status_words(&self.player.status);
                let status = StatusView::get(&ui);
                status.set_title(title.into());
                status.set_text(text.as_str().into());
                status.set_busy(busy);
                status.set_action(action.into());
            }
            Screen::Browse => self.draw_browse(),
            Screen::Detail => self.draw_detail(),
            Screen::NowPlaying => {
                // Its records stay under the player.
                if self.nav.tab.collection() {
                    self.draw_collection();
                }
                if let Some(Page::NowPlaying { row, col }) = self.nav.pages.last() {
                    let track = TrackView::get(&ui);
                    track.set_row(*row as i32);
                    track.set_focus((*col).min(if self.player.dj_plays() { 5 } else { 6 }) as i32);
                    track.set_resting(self.nav.resting);
                }
            }
            Screen::Queue => self.draw_queue(),
            Screen::Setup => self.draw_setup(),
            Screen::Account => {}
        }
        self.fetch_pictures();
    }

    /// Setting up: the steps, what the screen's right half shows, the button.
    fn draw_setup(&mut self) {
        let steps = self.setup_steps();
        let current = steps.iter().position(|s| !s.done);
        let rows: Vec<(u64, crate::SetupRow)> = steps
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let state = if s.done {
                    2
                } else if Some(i) == current {
                    1
                } else {
                    0
                };
                (key((s.title.as_str(), s.detail.as_str(), state)), crate::SetupRow { title: s.title.as_str().into(), detail: s.detail.as_str().into(), state })
            })
            .collect();
        self.view.setup_steps.sync(rows);
        let phone_left = steps[..3].iter().any(|s| !s.done);
        // 0 the code, 1 pick the TV, 2 all set.
        let stage = if phone_left || self.account.changing_key {
            0
        } else if current.is_some() {
            1
        } else {
            2
        };
        let need_key = self.player.status == Status::NeedKey || self.account.changing_key;
        let button = if need_key {
            "Type the key on the TV"
        } else if current.is_none() {
            "Start listening"
        } else {
            "Finish later"
        };
        let setup = SetupView::get(&self.ui);
        setup.set_stage(stage);
        setup.set_button(button.into());
        setup.set_button_icon(if need_key {
            0
        } else if current.is_none() {
            2
        } else {
            1
        });
    }

    /// A picture, asked for if it isn't here yet (fetched once the draw
    /// is done).
    pub fn picture(&mut self, url: &str, size: Size) -> Option<crate::images::Picture> {
        self.images.want(url, size)
    }

    /// A row's card: music, or one that does something.
    fn entry_card(&mut self, entry: &Entry, size: Size, near: bool) -> Card {
        match entry {
            Entry::Music(item) => self.card(item, size, near),
            Entry::Act { title, subtitle, .. } => {
                let mut c = self.card(&Item { title: title.clone(), subtitle: subtitle.clone(), ..Default::default() }, size, false);
                c.kind = 3;
                c
            }
            Entry::Field => self.card(&Item::default(), size, false),
        }
    }

    /// A tile, a row or a chip for `item`; its picture asked for if `near`.
    fn card(&mut self, item: &Item, size: Size, near: bool) -> Card {
        let size = if item.kind == Kind::Artist { size.round() } else { size };
        let picture = if near { self.picture(&item.image_url, size) } else { self.images.get(&item.image_url, size).cloned() };
        let playing = !item.uri.is_empty() && self.player.playback.item.as_ref().is_some_and(|p| p.uri == item.uri);
        let progress = self.music.episodes.progress(item);
        Card {
            title: item.title.as_str().into(),
            subtitle: item.subtitle.as_str().into(),
            kind: if item.kind == Kind::Artist { 1 } else { 0 },
            mono: item.mono().into(),
            color: picture.as_ref().map(|p| p.palette.a).unwrap_or(kind_color(item.kind)),
            has_big: false,
            big: Default::default(),
            has_songs: false,
            has_picture: picture.is_some(),
            picture: picture.map(|p| p.image).unwrap_or_default(),
            playing,
            explicit: item.explicit,
            number: String::new().into(),
            duration: match progress {
                Progress::Played => "Played".into(),
                Progress::Started { left_ms, .. } => episodes::left(left_ms).into(),
                Progress::NotStarted => spotify::clock(item.duration_ms).into(),
            },
            progress: match progress {
                Progress::Started { fraction, .. } => fraction,
                _ => 0.0,
            },
        }
    }

    fn draw_browse(&mut self) {
        let ui = self.ui.clone_strong();
        let browse = BrowseView::get(&ui);
        browse.set_tab(self.nav.tab as i32);
        browse.set_on_bar(self.nav.on_bar);
        browse.set_bar_focus(self.nav.bar_focus.min(if self.player.playback.has_track() { NOW_PLAYING } else { Tab::Settings as usize }) as i32);
        let guest = self.guest_page(self.nav.tab);
        browse.set_guest(guest);
        browse.set_guest_menu(self.account.guest());
        if self.nav.tab.collection() || self.nav.tab == Tab::Dj || guest {
            return self.draw_collection();
        }
        self.set_mood(self.playing_mood());
        if self.nav.tab == Tab::Settings {
            browse.set_row_focus(self.nav.settings_focus as i32);
            browse.set_scroll(0.0);
            let rows: Vec<_> = self.setting_rows().into_iter().map(|r| (key((r.label.as_str(), r.value.as_str(), r.tone)), r)).collect();
            self.view.settings.sync(rows);
            browse.set_about(self.about().into());
            return;
        }
        let rows = self.rows(self.nav.tab);
        let lens: Vec<usize> = rows.iter().map(crate::nav::Row::len).collect();
        let mut grid = self.nav.grids[self.nav.tab as usize].clone();
        if !lens.is_empty() {
            grid.row = grid.row.min(lens.len() - 1);
        }
        let focus_row = if self.nav.on_bar { 0 } else { grid.row };
        // Each row's place, top to bottom.
        let layout = Layout::get(&ui);
        let step = |kind: RowKind| match kind {
            RowKind::Shelf => layout.get_shelf(),
            RowKind::Field => layout.get_field(),
            RowKind::Words => layout.get_words(),
            RowKind::Card => layout.get_card(),
        };
        let mut y = 0.0;
        let mut tops = Vec::with_capacity(rows.len());
        for r in rows.iter() {
            tops.push(y);
            y += step(r.kind);
        }
        let mut out = Vec::with_capacity(rows.len());
        while self.view.shelves.len() < rows.len() {
            self.view.shelves.push(List::new());
        }
        for (i, r) in rows.iter().enumerate() {
            let near_row = i + NEAR_ROWS >= focus_row && i <= focus_row + NEAR_ROWS;
            let first = grid.first(i);
            // A shelf holds the tiles that show and one more each side, so
            // that sliding brings in a tile already drawn.
            let (lo, n) = if r.kind == RowKind::Shelf { (first.saturating_sub(1), crate::nav::SHELF_SPAN + 3) } else { (0, r.entries.len()) };
            let cards: Vec<(u64, Card)> = r
                .entries
                .iter()
                .enumerate()
                .skip(lo)
                .take(n)
                .map(|(c, entry)| {
                    let near = near_row && c + 1 >= first && c <= first + crate::nav::SHELF_SPAN + 1;
                    let card = self.entry_card(entry, Size::Tile, near);
                    (card_key(&card), card)
                })
                .collect();
            self.view.shelves[i].sync(cards);
            let row = crate::Row { kind: r.kind as i32, title: r.title.as_str().into(), y: tops[i], first: lo as i32, cards: self.view.shelves[i].rc() };
            out.push((key((r.kind as i32, r.title.as_str(), tops[i] as i64, i, lo)), row));
        }
        self.view.rows.sync(out);
        let firsts: Vec<(u64, i32)> = (0..rows.len()).map(|i| (grid.first(i) as u64, grid.first(i) as i32)).collect();
        self.view.firsts.sync(firsts);
        browse.set_row_focus(grid.row as i32);
        browse.set_col_focus(grid.col(grid.row) as i32);
        // The focused row scrolls up under where the bar was.
        // Rows that fit under the bar stay put; past the screen's foot, the
        // focused row rises to the top and the bar slides away.
        let top = tops.get(grid.row).copied().unwrap_or(0.0);
        let fits = top + rows.get(grid.row).map(|r| step(r.kind)).unwrap_or(0.0) + layout.get_rows_top() <= layout.get_rows_foot();
        let scroll = if self.nav.on_bar || fits { 0.0 } else { top + layout.get_rows_top() - layout.get_scrolled_top() };
        browse.set_scroll(scroll.max(0.0));
        browse.set_note(self.rows_note(self.nav.tab).into());
    }

    /// Records, Mixes and Artists (and the DJ, a section of one).
    fn draw_collection(&mut self) {
        let ui = self.ui.clone_strong();
        let browse = BrowseView::get(&ui);
        let tab = self.nav.tab;
        // The player over them: they stay as they were, so the record that
        // plays doesn't move under it.
        let kept = self.view.collection.clone().filter(|_| self.screen() == Screen::NowPlaying);
        let rows = kept.unwrap_or_else(|| self.rows(tab));
        let entries = rows.first().map(|r| r.entries.as_slice()).unwrap_or_default();
        if !self.view.collection.as_ref().is_some_and(|before| Rc::ptr_eq(before, &rows)) {
            self.nav.grids[tab as usize].follow(entries);
            self.view.collection = Some(rows.clone());
            browse.set_still(true);
            self.view.settle.start(slint::TimerMode::SingleShot, std::time::Duration::from_millis(100), || {
                crate::with(|e| BrowseView::get(&e.ui).set_still(false));
            });
        }
        let focus = self.nav.grids[tab as usize].col(0).min(entries.len().saturating_sub(1));
        let mut palette = None;
        let mut cards = Vec::with_capacity(entries.len());
        for (i, entry) in entries.iter().enumerate() {
            let away = i.abs_diff(focus);
            let mut card = match entry {
                Entry::Music(item) if away > NEAR_RECORDS => {
                    Card { title: item.title.as_str().into(), kind: i32::from(item.kind == Kind::Artist), ..Default::default() }
                }
                _ => self.entry_card(entry, Size::Tile, away <= NEAR_RECORDS),
            };
            if let Some(item) = entry.item().filter(|_| away <= 1) {
                let size = if item.kind == Kind::Artist { Size::RoundArt } else { Size::Art };
                let big = self.picture(item.big_image(), size);
                if let Some(big) = &big {
                    (card.has_big, card.big, card.color) = (true, big.image.clone(), big.palette.a);
                }
                card.has_songs = self.has_songs(item);
                if away == 0 {
                    let tile = self.images.get(&item.image_url, if item.kind == Kind::Artist { Size::Round } else { Size::Tile });
                    palette = big.map(|p| p.palette).or_else(|| tile.map(|p| p.palette));
                }
            }
            cards.push((card_key(&card), card));
        }
        self.view.records.sync(cards);
        browse.set_col_focus(focus as i32);
        browse.set_note(if self.guest_page(tab) { Default::default() } else { self.rows_note(tab).into() });
        browse.set_dj_button(if !self.player.playback.logged_in {
            "Pick this TV on your phone first".into()
        } else if self.player.dj_plays() {
            "Go to DJ".into()
        } else {
            "Start DJ".into()
        });
        let focused = entries.get(focus).and_then(Entry::item);
        browse.set_hands_over(tab.collection() && focused.is_some_and(|i| i.kind != Kind::Artist) && !TrackView::get(&ui).get_talking());
        if self.screen() == Screen::NowPlaying {
            return;
        }
        self.set_mood(if tab == Tab::Dj {
            Some(Palette::dj())
        } else if self.guest_page(tab) {
            self.playing_mood()
        } else if focused.is_none() {
            Some(Palette::default())
        } else {
            palette
        });
    }

    /// The colours of what plays, or Encore's own.
    fn playing_mood(&self) -> Option<Palette> {
        let url = self.player.playback.item.as_ref().filter(|_| self.player.playback.has_track()).and_then(|i| i.cover("large")).unwrap_or_default();
        let p = self.images.get(url, Size::Art).or_else(|| self.images.get(url, Size::Tile)).map(|p| p.palette);
        Some(p.unwrap_or_default())
    }

    /// The colours behind the screen; none: as they are, until a cover
    /// comes with its own.
    fn set_mood(&mut self, palette: Option<Palette>) {
        // Behind lists of words the lights go down.
        let dim = match self.screen() {
            Screen::Detail | Screen::Queue => true,
            Screen::Browse => !self.nav.tab.collection() && self.nav.tab != Tab::Dj,
            _ => false,
        };
        self.mood.set(palette, dim);
        if !self.moves() {
            if let Some(picture) = self.mood.still() {
                Ui::get(&self.ui).set_mood(picture);
            }
        }
    }

    /// Whether the light drifts and records turn: with the GPU, unless the
    /// viewer wants less motion.
    fn moves(&self) -> bool {
        Ui::get(&self.ui).get_gpu() && !self.ui.get_reduce_motion()
    }

    /// 30 times a second: what always moves.
    pub fn tick(&mut self) {
        let screen = self.screen();
        if !self.visible || !self.moves() || !matches!(screen, Screen::Browse | Screen::Detail | Screen::NowPlaying | Screen::Queue) {
            return;
        }
        let ui = Ui::get(&self.ui);
        ui.set_mood(self.mood.tick());
        let seconds = crate::mood::TICK.as_secs_f32();
        ui.set_phase(ui.get_phase() + seconds);
        // A turn in four seconds; the player's record stops with the music.
        if screen == Screen::Browse || self.player.playback.playing() {
            ui.set_turn((ui.get_turn() + 90.0 * seconds) % 360.0);
        }
    }

    fn about(&self) -> String {
        let version = env!("CARGO_PKG_VERSION");
        match &self.player.status {
            Status::Running { version: soloist, days_left, .. } => {
                let left = days_left.map(|d| format!("\nThis build stops working in {d} days; Encore gets the next one by itself.")).unwrap_or_default();
                format!("Encore {version}\nSpotify Soloist {soloist}{left}\n\nSpotify plays while Encore is open. Pick “{}” in Spotify on any phone at home, or play from here.", self.player.device_name)
            }
            _ => format!("Encore {version}"),
        }
    }

    fn draw_detail(&mut self) {
        let ui = self.ui.clone_strong();
        let page = PageView::get(&ui);
        let Some(Page::Detail(d)) = self.nav.pages.last().cloned() else { return };
        let header = d.header().clone();
        let big = d.data.as_ref().map(|x| x.image_url.clone()).filter(|u| !u.is_empty()).unwrap_or_else(|| header.big_image().to_string());
        let art = self.picture(&big, if header.kind == Kind::Artist { Size::RoundArt } else { Size::Art });
        let mut card = self.card(&header, Size::Tile, false);
        if header.kind == Kind::Artist {
            card.subtitle = Default::default();
        }
        card.has_picture = art.is_some();
        if let Some(a) = &art {
            card.picture = a.image.clone();
        }
        page.set_card(card);
        page.set_kind(header.kind.label().to_uppercase().into());
        page.set_meta(d.data.as_ref().map(|x| x.meta.as_str()).unwrap_or("").into());
        page.set_text(d.data.as_ref().map(|x| x.description.as_str()).unwrap_or("").into());
        self.set_mood(art.as_ref().map(|a| a.palette));
        page.set_note(d.note(self.account.has_session()).into());
        page.set_on_list(d.on_list);
        page.set_focus(d.focus as i32);
        let numbered = header.kind == Kind::Album || (header.kind == Kind::Track && d.data.as_ref().is_some_and(|x| !x.context_uri.is_empty()));
        page.set_numbered(numbered);
        page.set_albums_at(d.albums_at().map(|a| a as i32).unwrap_or(-1));

        let saved = self.music.is_saved(&header.uri);
        let icons = crate::Icons::get(&self.ui);
        let glyphs = crate::Glyphs::get(&self.ui);
        let buttons: Vec<(u64, crate::Button)> = d
            .buttons(self.account.signed_in())
            .into_iter()
            .map(|b| {
                let (label, icon, filled) = match b {
                    Button::Play => ("Play", icons.get_play(), true),
                    Button::Shuffle => ("Shuffle", glyphs.get_shuffle(), false),
                    Button::Like if header.kind == Kind::Track => (if saved { "Liked" } else { "Like" }, glyphs.get_heart(), saved),
                    Button::Like => (if saved { "Saved" } else { "Save" }, glyphs.get_heart(), saved),
                    Button::Queue => ("Add to Up Next", glyphs.get_queue(), false),
                    Button::Album if header.kind == Kind::Episode => ("Show", glyphs.get_album(), false),
                    Button::Album => ("Album", glyphs.get_album(), false),
                    Button::Artist => ("Artist", glyphs.get_person(), false),
                    Button::Follow => (if saved { "Following" } else { "Follow" }, glyphs.get_follow(), saved),
                };
                (key((label, filled)), crate::Button { label: label.into(), icon, filled })
            })
            .collect();
        self.view.page_buttons.sync(buttons);

        // Only the rows that can show: a screen's worth above and below.
        let focus = if d.on_list { d.focus } else { 0 };
        let list: Vec<Item> = d.list().into_iter().cloned().collect();
        let first = focus.saturating_sub(LIST_AROUND);
        let rows: Vec<(u64, Card)> = list
            .iter()
            .enumerate()
            .skip(first)
            .take(2 * LIST_AROUND)
            .map(|(i, item)| {
                let near = i + 4 >= focus && i <= focus + 14;
                let mut c = self.card(item, Size::Thumb, near && !numbered);
                c.number = (i + 1).to_string().into();
                (key((i, card_key(&c))), c)
            })
            .collect();
        page.set_first(first as i32);
        self.view.page_tracks.sync(rows);
    }

    fn draw_queue(&mut self) {
        let focus = match self.nav.pages.last() {
            Some(Page::Queue { focus }) => *focus,
            _ => 0,
        };
        TrackView::get(&self.ui).set_queue_focus(focus as i32);
        let items: Vec<Item> = self.player.playback.upcoming.iter().filter_map(|q| Item::from_entity(&q.item)).collect();
        let rows: Vec<(u64, Card)> = items
            .iter()
            .enumerate()
            .map(|(i, item)| {
                let mut c = self.card(item, Size::Thumb, i <= focus + 12);
                c.playing = false;
                (card_key(&c), c)
            })
            .collect();
        self.view.up_next.sync(rows);
    }

    /// The music asked for, in the player until it comes: whether there is.
    fn draw_on_its_way(&mut self) -> bool {
        if self.screen() != Screen::NowPlaying {
            return false;
        }
        let Some(item) = self.player.on_its_way(self.now()).cloned() else { return false };
        let art = self.picture(item.big_image(), Size::Art).or_else(|| self.images.get(&item.image_url, Size::Tile).cloned());
        let track = TrackView::get(&self.ui);
        track.set_title(item.title.as_str().into());
        track.set_by(item.subtitle.as_str().into());
        track.set_album(Default::default());
        track.set_from(Default::default());
        track.set_explicit(item.explicit);
        track.set_talking(item.uri == crate::music::DJ);
        track.set_dj(item.uri == crate::music::DJ);
        track.set_playing(true);
        track.set_can_like(false);
        track.set_liked(false);
        self.draw_cover(art);
        true
    }

    /// The player's cover and its colours.
    fn draw_cover(&mut self, art: Option<crate::images::Picture>) {
        let track = TrackView::get(&self.ui);
        track.set_has_cover(art.is_some());
        let palette = if track.get_talking() { Some(Palette::dj()) } else { art.as_ref().map(|a| a.palette) };
        track.set_color(palette.unwrap_or_default().a);
        if let Some(a) = art {
            track.set_cover(a.image);
        }
        if matches!(self.screen(), Screen::NowPlaying | Screen::Queue) {
            self.set_mood(palette);
        }
    }

    /// What plays: the menu's pill, Now Playing, Up Next.
    fn draw_track(&mut self) {
        if self.draw_on_its_way() {
            return self.draw_position();
        }
        let ui = self.ui.clone_strong();
        let track = TrackView::get(&ui);
        track.set_talking(self.player.dj_talks());
        track.set_dj(self.player.dj_plays());
        let p = &self.player.playback;
        let item = p.item.clone().unwrap_or_default();
        track.set_has_track(p.has_track());
        track.set_title(item.name().into());
        track.set_by(item.by().as_str().into());
        track.set_album(item.parent().map(|a| a.name().to_string()).unwrap_or_default().as_str().into());
        track.set_from(
            p.context
                .as_ref()
                .map(|c| c.name())
                .filter(|n| !n.is_empty())
                .map(|n| format!("PLAYING FROM {}", n.to_uppercase()))
                .unwrap_or_default()
                .as_str()
                .into(),
        );
        track.set_explicit(item.explicit());
        track.set_playing(p.playing());
        track.set_shuffle(p.shuffle);
        track.set_repeat(match Repeat::parse(&p.repeat) {
            Repeat::Off => 0,
            Repeat::Context => 1,
            Repeat::Track => 2,
        });
        let uri = item.uri.clone();
        track.set_can_like(self.account.signed_in() && uri.starts_with("spotify:track:"));
        track.set_liked(self.music.is_saved(&uri));
        let url = item.cover("large").unwrap_or_default().to_string();
        let big = matches!(self.screen(), Screen::NowPlaying | Screen::Queue);
        let art = if big { self.picture(&url, Size::Art) } else { self.picture(&url, Size::Tile) };
        // Until it comes, whichever there is.
        let art = art.or_else(|| [Size::Art, Size::Tile].iter().find_map(|&s| self.images.get(&url, s).cloned()));
        self.draw_cover(art);
        // The next song's cover, ready for when it starts.
        if big {
            let next = self.player.playback.upcoming.first().and_then(|q| q.item.cover("large")).unwrap_or_default().to_string();
            self.picture(&next, Size::Art);
        }
        let warning = match &self.player.status {
            Status::Running { days_left: Some(d), .. } if *d <= manager::WARN_DAYS => crate::player::expiry_text(*d),
            _ => String::new(),
        };
        track.set_warning(warning.into());
        self.draw_position();
    }

    pub fn draw_position(&self) {
        if !self.visible || !matches!(self.screen(), Screen::NowPlaying) {
            return;
        }
        let track = TrackView::get(&self.ui);
        if self.player.on_its_way(self.now()).is_some() {
            track.set_elapsed(Default::default());
            track.set_remaining(Default::default());
            track.set_progress(0.0);
            return;
        }
        let dur = self.player.playback.item.as_ref().and_then(|i| i.duration_ms()).unwrap_or(0) as f64;
        let mut at = self.player.playback.position.at(self.now());
        if dur > 0.0 {
            at = at.min(dur);
        }
        track.set_elapsed(clock(at).into());
        track.set_remaining(if dur > 0.0 { format!("-{}", clock(dur - at)).into() } else { "".into() });
        track.set_progress(if dur > 0.0 { (at / dur) as f32 } else { 0.0 });
    }
}

/// Rows of a long list kept above and below the focus: more than a
/// screen (twelve rows) each way.
const LIST_AROUND: usize = 20;

fn kind_color(kind: Kind) -> slint::Color {
    match kind {
        Kind::Album => slint::Color::from_rgb_u8(0x6D, 0x4A, 0xC8),
        Kind::Playlist => slint::Color::from_rgb_u8(0x2A, 0x5C, 0xB8),
        Kind::Collection => slint::Color::from_rgb_u8(0x50, 0x38, 0xED),
        Kind::Artist => slint::Color::from_rgb_u8(0x9C, 0x2F, 0x6E),
        Kind::Show | Kind::Episode => slint::Color::from_rgb_u8(0x0F, 0x76, 0x78),
        _ => slint::Color::from_rgb_u8(0x1D, 0x8F, 0x4B),
    }
}

/// What the status screen says: a title, words, busy, a button.
fn status_words(s: &Status) -> (&'static str, String, bool, &'static str) {
    match s {
        Status::Downloading { bytes } => {
            let so_far = if *bytes > 0 { format!(" {:.1} MB so far.", *bytes as f64 / 1e6) } else { String::new() };
            ("Getting Spotify's player", format!("Encore downloads Soloist from Spotify once, about 15 MB, and keeps it up to date.{so_far}"), true, "")
        }
        Status::Starting => ("Starting Spotify's player", "A moment.".into(), true, ""),
        Status::BadKey => {
            ("Spotify didn't take the key", "Make a new Soloist key on Spotify for Developers and set it again.".into(), false, "Set the key again")
        }
        Status::Failed(why) => ("Spotify doesn't play right now", why.clone(), false, "Try again"),
        Status::Stopped => ("Stopped", String::new(), false, ""),
        Status::NeedKey | Status::Running { .. } => ("", String::new(), false, ""),
    }
}

/// A QR code as a picture, drawn at the size it shows (460 px) so the
/// renderer never scales it: dark modules on white.
fn qr_image(url: &str) -> Option<slint::Image> {
    if url.is_empty() {
        return None;
    }
    let (n, modules) = tvos_encore::pair::qr(url)?;
    const SIDE: usize = 460;
    let mut buf = SharedPixelBuffer::<Rgb8Pixel>::new(SIDE as u32, SIDE as u32);
    let px = buf.make_mut_slice();
    for y in 0..SIDE {
        for x in 0..SIDE {
            let v = if modules[(y * n / SIDE) * n + x * n / SIDE] { 0 } else { 255 };
            px[y * SIDE + x] = Rgb8Pixel { r: v, g: v, b: v };
        }
    }
    Some(slint::Image::from_rgb8(buf))
}
