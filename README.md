# Encore for Matte

Spotify on a [Matte](https://github.com/RichardDorian/Matte) box, made for
the remote. Browse your music, search Spotify, open an album, an artist
or a podcast and play it on the TV, or pick the TV in Spotify on your
phone like any speaker. The sound is Spotify's own player, **Soloist**,
going through Matte's audio.

Every picture below is the real app, rendered headlessly from made-up
music (`tools/screenshots.sh`): no VM, no Spotify account, no network.

## Your records

Encore opens on your music as a collection of records. The one in front is
big, half out of its sleeve and turning, its name across the screen, the
whole room in its cover's colours; Left and Right go along the collection.
**OK plays it where it is**, all of it (a song, in its album). **Down** opens
its songs.

![Your records](docs/screenshots/records.png)

Up goes to the menu:

- **DJ**: Spotify's DJ, started from the TV. It picks the music and talks
  between songs. (Spotify has it for Premium accounts in some countries.)
- **Records**: what played last, here and elsewhere, then your saved albums.
- **Mixes**: your playlists. Spotify doesn't let apps list the mixes it makes
  for you (Daily Mix, Discover Weekly…): play one on this TV from your phone
  once and it stays here.
- **Artists**: those you play most, then those you follow. OK opens one.
- **Library**, **Search** and the settings, as rows.

What plays is always one press away, top right.

| The DJ | Artists |
| --- | --- |
| ![The DJ](docs/screenshots/dj.png) | ![Artists](docs/screenshots/artists.png) |

## Now Playing

The record in front moves over and the player opens beside it. Shuffle,
previous, play/pause, next, repeat (off, all, one), like the song and Up
Next. Up from the controls focuses the bar: Left and Right seek ten seconds.
It opens with the music you pick and waits for it; music that doesn't start
on the TV in 8 seconds closes it, and Encore says so. After two minutes
without the remote only the cover stays, big; any key brings the player back.

![Now Playing](docs/screenshots/playing.png)

| Seeking | Up Next |
| --- | --- |
| ![Seeking](docs/screenshots/seek.png) | ![Up Next](docs/screenshots/queue.png) |

![The cover alone](docs/screenshots/resting.png)

## Albums, playlists, artists, podcasts

Each opens as a page with its picture's colours behind it: Play, Shuffle,
Save to your library, the artist, Follow. Down goes to the songs; the header slides away as the
list takes the screen. OK on a song plays the album or playlist from that
song; Menu adds it to Up Next.

![An album](docs/screenshots/album.png)

| Down the list | An artist |
| --- | --- |
| ![An album's songs](docs/screenshots/album-tracks.png) | ![An artist](docs/screenshots/artist.png) |

Podcasts pick up where they stopped. Encore notes where an episode is
while it plays, so starting it again resumes there, a few seconds back
(from the start once it was played to the end). Episodes Encore hasn't
played take Spotify's own resume point. Their rows show what's left
with a thin bar, or Played; the library has **Continue Listening** with the
ones under way, and so does Matte's Home row.

| A podcast's episodes | Continue Listening |
| --- | --- |
| ![A podcast's episodes](docs/screenshots/podcast.png) | ![Continue Listening](docs/screenshots/continue.png) |

## Search and your library

Search songs, artists, albums, playlists, podcasts and episodes, or paste
an `open.spotify.com` link. Recent searches are kept for a quick repeat.
The library has Liked Songs, your playlists, albums, followed artists,
podcasts and the songs on repeat.

![Search results](docs/screenshots/search.png)

| Recent searches | Your library |
| --- | --- |
| ![Recent searches](docs/screenshots/search-start.png) | ![Your library](docs/screenshots/library.png) |

## On Matte's Home

Encore puts one row on Matte's Home, under the apps, that stays there
while Encore is closed: **Recently Played**, podcasts under way first,
then what played on the TV, then what the account played elsewhere
(**Your Playlists** until anything has played). It's up to date the
moment a song changes, so going Home right after shows it. Each card is
the cover on its own blurred colours. OK on a card opens Encore right
there: a playlist, an album or a podcast on its page, a song playing.
Encore also opens `spotify:` URIs and `open.spotify.com` links that
other apps hand to Matte. Forgetting the account takes the row away.

## Name on Spotify

Encore uses the name from **Matte Settings > System > Name** when it starts.
After renaming your TV, reopen Encore to see the new name in Spotify Connect.
Older Matte versions use the hostname when available, otherwise “TV”.

To use a different name just for Spotify, set **Name on Spotify** in Encore's
settings. Clear the field and save to follow Matte's name again.

## Setting up

One QR code, scanned once, on Wi-Fi or mobile data, and one Spotify
site for everything. The TV lists the four steps and ticks each one off
as it arrives from the phone; it stays on them until the last is done (or
you choose **Finish later**), so nobody takes the first tick for the end:

1. **Soloist's key** makes the TV a Spotify Connect speaker. Open Encore and
   scan the code: the phone page opens your key on Spotify for Developers
   (a Premium account generates one once), you tap **Copy**, come back and
   tap **Paste** and **Send to the TV**. Or type it with the remote.
2. **Your Spotify app**, on the same page and the same Spotify site: the
   page walks you through making a free app named after you (copy buttons
   for every field) and sends its client ID to the TV, which keeps it.
3. **Sign in to Spotify**, still on that page, for your records, search
   and your library. No password is typed on the TV. (Later: Settings >
   Spotify account shows a code for just this step.)
4. **Pick the TV once from a phone.** Soloist signs in through Spotify
   Connect: in Spotify, tap the devices icon and choose the TV. It's the
   only way Spotify lets Soloist sign in (step 3 is for Encore's screens,
   not the player). It keeps that session, so from then on everything can
   start from the remote.

The phone page lives on GitHub Pages (`docs/pair/`). What it sends back,
the key or the sign-in code, goes through a small relay ([relay/](relay/))
on a random topic, sealed with AES-GCM under a key that only the QR code
holds (after its `#`, which browsers never send). The relay sees only
noise, and deletes it once the TV has it; the TV and the phone need not
share a network. Don't share the QR code's address while setting up: it
holds that key.

| The code | The key is in, the rest to go |
| --- | --- |
| ![Setting up](docs/screenshots/setup.png) | ![The steps ticked off](docs/screenshots/setup-key.png) |

| The last step: pick the TV | Signing in again later |
| --- | --- |
| ![Pick the TV in Spotify](docs/screenshots/setup-pick.png) | ![Sign in to Spotify](docs/screenshots/account.png) |

| Before the first pick | Settings |
| --- | --- |
| ![Pick the TV once](docs/screenshots/pair.png) | ![Settings](docs/screenshots/settings.png) |

In Matte's virtual machine (`just run-qemu`), the VM sits on libvirt's
`virbr0` bridge with the host, so Spotify on the host sees the TV's
Spotify Connect speaker over mDNS. Phones on the LAN don't reach that
bridge: pick the TV from Spotify on the host.

### The Spotify Web API client

Search, the library and your records use Spotify's Web API with Authorization Code
+ PKCE. Encore has no client ID of its own: each household makes its own
free app on Spotify for Developers (step 2 above), so nobody waits on
anyone's list, and no secret is involved (PKCE needs none). Spotify allows
a Development Mode app only the accounts added under **User Management**
(up to five), so the phone page has a step for it: add the Spotify account
that will sign in on the TV. Any app needs this redirect URI:

```text
https://ghadisaab.github.io/tvos-encore/oauth-callback/
```

That page hands the code back to the TV through the same sealed relay.

Encore uses only what Spotify's Web API allows apps in Development Mode
since February 2026: an artist's popular songs come from search, saving
and following go through `/me/library`, and Spotify lists the songs of
your own playlists only (others still play). There
is no client secret anywhere, and the refresh token stays on the TV.

## How it works

- **One player.** Every song plays in Soloist, Spotify's official headless
  Connect receiver. When the TV is one of the signed-in account's
  devices, Encore starts music through the Web API so an album plays from
  the song you chose, with its queue; otherwise Soloist plays the URI
  itself. It knows the TV by Soloist's own ID, so another TV with the same
  name, or the TV's own Spotify app, doesn't get the music. Nothing is reverse-engineered.
- **Soloist isn't in the package.** Spotify doesn't allow redistributing
  it: Encore downloads it from Spotify's CDN, about 15 MB, the first time,
  checks for a new build every three days and keeps the last one that
  worked. A build stops working 90 days after it was made; Encore warns
  two weeks before if it can't update.
- **The sound goes through Matte's player**, like a video's: the output
  you chose, Bluetooth, volume, delay. Soloist plays through PulseAudio,
  which Matte doesn't have; Encore carries its own `lib/libpulse.so.0`
  ([pulse-bridge](pulse-bridge/)), the part of PulseAudio's API Soloist
  uses, handing the samples to a Matte live audio stream. Only Soloist
  loads it.
- **Fast on a TV.** The screen's lists are models Encore keeps and changes
  row by row, so a key press moves the focus and rebuilds nothing. Covers
  are fetched four at a time off the UI thread, only near the focus,
  decoded at the size they're drawn, and cached. The vinyl and the shadows
  are pictures drawn once at the start; the light behind is one small
  picture the GPU stretches. What always moves (that light, the record)
  does so 30 times a second, and stands still with Reduce Motion or
  without the GPU.
- **Covers stay as Spotify wants them**
  ([design guidelines](https://developer.spotify.com/documentation/design)):
  whole, never blurred, nothing over them, with Spotify's logo on every
  screen that shows them. What is behind takes their colours only.
- **The music stops when you leave Encore.** Matte apps run only while
  they're on screen.

The code: `src/main.rs` (state, Soloist, the Web API), `src/nav.rs`
(pages and the remote), `src/draw.rs` (the screen), `src/images.rs`
(covers), `src/shapes.rs` (what it draws itself), `src/spotify.rs` (the Web API), `ui/main.slint` (the window).

It needs a Matte with audio streams for apps (decision 0041 in Matte).

## The remote

| Key | Does |
| --- | --- |
| Arrows, OK | Move, open, play |
| Down | On a record: its songs |
| Back | Close a page; in a section, go to the menu; on the menu, go to Records, then leave |
| Menu | On a song: add it to Up Next. In Now Playing: Up Next |
| Play/Pause, ⏩, ⏪ | Anywhere: play or pause, next, previous |
| Info | Now Playing |

## Install

From Matte: **App Store** > Encore > Install. Or add this repository in
**App Store > Repositories > Add**: `GhadiSaab/tvos-encore`.

Encore is a sandboxed Matte app, `ghcr.io/ghadisaab/encore`, signed with
[`cosign.pub`](cosign.pub): it runs in its own container, with no access
to the rest of the TV. It needs a Matte with the audio stream for
sandboxed apps (`audio`,
[RichardDorian/Matte#146](https://github.com/RichardDorian/Matte/pull/146)).
Soloist runs from memory there: nothing an app writes may run.
The `gpu` permission lets Encore draw through Matte's render node. It falls
back to software if the node or GPU surface is unavailable. See the
[offline renderer benchmark](docs/performance.md).

Matte no longer installs the `.tar.gz` package that releases also carry.

## Build

```sh
cargo test --workspace          # the bridge, a made-up Soloist end to end, headless renders
tools/package.sh                # dist/tvos-encore-<version>-x86_64-linux-gnu.tar.gz
tools/screenshots.sh            # docs/screenshots/
cargo run --example pair        # the phone setup from a terminal: QR code, relay, real sign-in
```

Releases are automatic: after each push to main with a `feat` or `fix`
commit (anything but chore, ci, docs, style, test, refactor or build),
`.github/workflows/auto-release.yml` bumps the patch version, moves
[Unreleased] in CHANGELOG.md to it (or lists the commits) and tags it, and
`release.yml` builds, signs and publishes it. To release by hand, bump the
version and push the tag yourself.

`fake-soloist` (src/bin/) is a made-up Soloist for the tests: it serves
the WebSocket API and plays a tone through the bridge. It isn't packaged.
Running Encore with `ENCORE_SOLOIST=/path/to/soloist` uses that Soloist
instead of downloading one.

`cargo run --example pair` runs the phone setup without Matte: it prints
the QR code in the terminal and signs in for real. With no
`--client-id`, the phone page shows what a new TV shows: the guide to
making your Spotify app. `--key` asks for a Soloist key too (it is
only counted, never shown).

### When music doesn't play

`matte-appctl logs dev.ghadisaab.encore` on the TV shows Encore's log. Each
start is numbered and timed, from the press to the first sound
(`src/trace.rs`):

```text
20:14:03.120 tvos-encore info: encore: play 3: Context { .. } from 0 ms, shuffle false
20:14:03.334 tvos-encore info: encore: play 3 +214 ms: Spotify's Web API took it
20:14:03.760 tvos-encore info: encore: play 3 +640 ms: Soloist plays “Night Drive” (spotify:track:1) at 0:00
20:14:03.822 tvos-encore info: encore: play 3 +702 ms: Soloist opened its sound: 44100 Hz, 2 channels
20:14:03.923 tvos-encore info: encore: play 3: sound after 803 ms (Web API 214, Soloist plays 640, stream 702, samples 704, Matte's player 790)
```

A start with no sound after 8 seconds is a warning with the step it's stuck
at. While music plays, a line every 30 seconds says how the sound goes, and
gaps are warnings. `RUST_LOG` in `manifest.json` set to `debug` adds the
commands sent to Soloist and its position, `trace` its whole messages.

## License

GPL-3.0-or-later. Soloist is Spotify's, under Spotify's terms, and isn't
part of this repository or its packages.
