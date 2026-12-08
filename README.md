# Encore for TV OS

Spotify on a [TV OS](https://github.com/RichardDorian/tvos) box, made for
the remote. Browse your music, search Spotify, open an album, an artist
or a podcast and play it on the TV, or pick the TV in Spotify on your
phone like any speaker. The sound is Spotify's own player, **Soloist**,
going through TV OS's audio.

Every picture below is the real app, rendered headlessly from made-up
music (`tools/screenshots.sh`): no VM, no Spotify account, no network.

## Home

Shelves of your music: what you played recently, your playlists, what's
on repeat, your top artists, saved albums and podcasts. The focused tile
lifts and grows; the tab bar slides away as you scroll down and comes
back when you go up. What plays is always one press away, top right.

![Home](docs/screenshots/home.png)

![Home, further down: your songs and top artists](docs/screenshots/home-shelves.png)

## Now Playing

The cover over a blurred, dimmed copy of itself. Shuffle, previous,
play/pause, next, repeat (off, all, one), like the song and Up Next. Up
from the controls focuses the bar: Left and Right seek ten seconds.

![Now Playing](docs/screenshots/playing.png)

| Seeking | Up Next |
| --- | --- |
| ![Seeking](docs/screenshots/seek.png) | ![Up Next](docs/screenshots/queue.png) |

## Albums, playlists, artists, podcasts

Each opens as a page with its picture's colours behind it: Play, Shuffle,
Save to your library, the artist, Follow. Down goes to the songs; the header slides away as the
list takes the screen. OK on a song plays the album or playlist from that
song; Menu adds it to Up Next.

![An album](docs/screenshots/album.png)

| Down the list | An artist |
| --- | --- |
| ![An album's songs](docs/screenshots/album-tracks.png) | ![An artist](docs/screenshots/artist.png) |

## Search and your library

Search songs, artists, albums, playlists, podcasts and episodes, or paste
an `open.spotify.com` link. Recent searches are kept for a quick repeat.
The library has Liked Songs, your playlists, albums, followed artists and
podcasts.

![Search results](docs/screenshots/search.png)

| Recent searches | Your library |
| --- | --- |
| ![Recent searches](docs/screenshots/search-start.png) | ![Your library](docs/screenshots/library.png) |

## Setting up

Three things, once each:

1. **Soloist's key** makes the TV a Spotify Connect speaker. Open Encore:
   the TV shows a QR code. Scan it, and on
   [Spotify for Developers](https://developer.spotify.com/dashboard) a
   Premium account generates a **Spotify Soloist API Key**; paste it on the
   page the code opens. Or type it with the remote.
2. **Pick the TV once from a phone.** Soloist signs in through Spotify
   Connect: in Spotify, tap the devices icon and choose the TV. It keeps
   that session, so from then on everything can start from the remote.
3. **Sign in to Spotify** (Home or Settings) for Home's shelves, search and
   your library: scan the code and approve Encore on your phone. No
   password is typed on the TV.

| The key | Signing in |
| --- | --- |
| ![Setting up](docs/screenshots/setup.png) | ![Sign in to Spotify](docs/screenshots/account.png) |

| Before the first pick | Settings |
| --- | --- |
| ![Pick the TV once](docs/screenshots/pair.png) | ![Settings](docs/screenshots/settings.png) |

With QEMU user networking, launch TV OS with `./test-spotify.sh` from the
TV OS repository: it forwards setup to the host's LAN address and
advertises the VM's Connect device there.

### The Spotify Web API client

Search, the library and Home use Spotify's Web API with Authorization Code
+ PKCE. Releases embed Encore's public client ID (repository variable
`ENCORE_SPOTIFY_CLIENT_ID`), so signing in is: Settings > Spotify account,
scan the code, agree on the phone. The Spotify app is in Development Mode:
only accounts added under User Management in its dashboard can sign in.
A build without an ID asks for one once; register an app on Spotify for
Developers with this redirect URI:

```text
https://ghadisaab.github.io/tvos-encore/oauth-callback/
```

The page there hands the code back to the TV on your home network.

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
  itself. Nothing is reverse-engineered.
- **Soloist isn't in the package.** Spotify doesn't allow redistributing
  it: Encore downloads it from Spotify's CDN, about 15 MB, the first time,
  checks for a new build every three days and keeps the last one that
  worked. A build stops working 90 days after it was made; Encore warns
  two weeks before if it can't update.
- **The sound goes through TV OS's player**, like a video's: the output
  you chose, Bluetooth, volume, delay. Soloist plays through PulseAudio,
  which TV OS doesn't have; Encore carries its own `lib/libpulse.so.0`
  ([pulse-bridge](pulse-bridge/)), the part of PulseAudio's API Soloist
  uses, handing the samples to a TV OS live audio stream. Only Soloist
  loads it.
- **Fast on a TV.** The screen's lists are models Encore keeps and changes
  row by row, so a key press moves the focus and rebuilds nothing. Covers
  are fetched four at a time off the UI thread, only near the focus,
  decoded at the size they're drawn, and cached. Only geometry animates,
  on TV OS's motion curve, and Reduce Motion is honoured.
- **The music stops when you leave Encore.** TV OS apps run only while
  they're on screen.

The code: `src/main.rs` (state, Soloist, the Web API), `src/nav.rs`
(pages and the remote), `src/draw.rs` (the screen), `src/images.rs`
(covers), `src/spotify.rs` (the Web API), `ui/main.slint` (the window).

It needs a TV OS with audio streams for apps (decision 0034 in TV OS).

## The remote

| Key | Does |
| --- | --- |
| Arrows, OK | Move, open, play |
| Back | Close a page; on a tab, go to the tab bar; on Home's bar, leave |
| Menu | On a song: add it to Up Next. In Now Playing: Up Next |
| Play/Pause, ⏩, ⏪ | Anywhere: play or pause, next, previous |
| Info | Now Playing |

## Install

From TV OS: **App Store** > Encore > Install. Or add this repository in
**App Store > Repositories > Add**: `GhadiSaab/tvos-encore`.

## Build

```sh
cargo test --workspace          # the bridge, a made-up Soloist end to end, headless renders
tools/package.sh                # dist/tvos-encore-<version>-x86_64-linux-gnu.tar.gz
tools/screenshots.sh            # docs/screenshots/
```

`fake-soloist` (src/bin/) is a made-up Soloist for the tests: it serves
the WebSocket API and plays a tone through the bridge. It isn't packaged.
Running Encore with `ENCORE_SOLOIST=/path/to/soloist` uses that Soloist
instead of downloading one.

## License

GPL-3.0-or-later. Soloist is Spotify's, under Spotify's terms, and isn't
part of this repository or its packages.
