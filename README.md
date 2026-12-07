# Encore for TV OS

Spotify on a [TV OS](https://github.com/RichardDorian/tvos) box: Encore turns the
TV into a Spotify Connect speaker. Pick the TV in the Spotify app on your
phone and the music plays here, with the cover, where it is and what comes
next on screen.

## A music app on the TV

Encore keeps the receiver simple and fast, then adds a TV-first interface
around it: Home for recently played music, a full queue, item details and
the now-playing player.

| Home | What plays |
| --- | --- |
| ![Encore Home](docs/screenshots/home.png) | ![Encore now playing](docs/screenshots/playing.png) |

| Item details | Up next |
| --- | --- |
| ![Encore item details](docs/screenshots/detail.png) | ![Encore queue](docs/screenshots/queue.png) |

Open a Spotify track, album, playlist, artist, show or episode by pasting
an `open.spotify.com` link. The TV resolves playback through Soloist;
there is no unofficial Spotify client or embedded account token.

![Open a Spotify link](docs/screenshots/link.png)

It runs **Soloist**, Spotify's own headless Connect player, and is its
screen. No reverse-engineered client, no Web API quota: the TV is a
speaker like any other, and anyone at home can play on it, Free or
Premium.

## Setting up

Soloist logs in with a key, made once by a Spotify Premium account:

1. Open Encore. The TV shows a QR code.
2. Scan it with your phone. It opens a small page the TV serves on your
   home network.
3. On [Spotify for Developers](https://developer.spotify.com/dashboard),
   open **Spotify Soloist API Key**, accept the terms and generate a key.
   Paste it on the TV's page.

Or choose **Type the key on the TV** and type it with the remote.

Then open Spotify on any phone at home, tap the devices icon and pick the
TV.

On a physical TV OS device, the QR and Spotify Connect use the TV's LAN
address. With QEMU user networking, launch TV OS with `./test-spotify.sh`
from the TV OS repository. It forwards setup to the host LAN address and
advertises the VM's Connect device there. Soloist appears in Spotify once
Encore has a key and has started it.

![Setting up](docs/screenshots/setup.png)

The key is kept in Encore's data on the TV, readable by Encore only, and
never logged. **Settings > Forget the account** removes it.

## How it works

- **Soloist isn't in Encore's package.** Spotify doesn't allow
  redistributing it, so Encore downloads it from Spotify's CDN on the TV,
  about 15 MB, the first time it opens. It looks for a new build every
  three days and keeps the last one that worked. A Soloist build stops
  working 90 days after it was made: Encore warns two weeks before if it
  can't update.
- **The sound goes through TV OS's player**, like a video's: the output
  you chose, Bluetooth, each device's volume and delay. Soloist plays
  through PulseAudio, which TV OS doesn't have. Encore's package carries
  its own `lib/libpulse.so.0` ([pulse-bridge](pulse-bridge/)), a small
  library with the part of PulseAudio's API Soloist uses. It hands the
  samples to Encore, which writes them into a TV OS live audio stream.
  The bridge and TV OS cap their queued sound rather than using the
  player's two-second video buffer. Only Soloist loads it.
- **Encore talks to Soloist** over its WebSocket API on `127.0.0.1`: what
  plays, and the controls.
- **Encore is a TV music app around the receiver.** Home keeps recently
  played music, the queue can be browsed and opened, and a Spotify link or
  URI can be pasted to open an item on the TV. Play and Add to queue are
  sent to Soloist, so audio still uses the one official playback engine.
- **The music stops when you leave Encore.** TV OS apps run only while
  they're on screen.

It needs a TV OS with audio streams for apps (decision 0034 in TV OS).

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
