# Encore for TV OS

The TV as a Spotify Connect speaker, on [TV OS](https://github.com/DimMarr/tvos).
Encore runs **Spotify Soloist**, Spotify's own headless Connect player, and
is its screen: choose the TV in the Spotify app on your phone, and the
music plays here with the cover, the progress and the queue on screen.

![Now playing](docs/screenshots/playing.png)

| Setup | Up next | Ambient |
|---|---|---|
| ![Setup](docs/screenshots/setup.png) | ![Up next](docs/screenshots/queue.png) | ![Ambient](docs/screenshots/ambient.png) |

Encore is not made or endorsed by Spotify. Its art is its own.

## Using it

1. **Set up once.** Soloist needs a key made with your Spotify account
   (Premium is needed to make the key; once set up, Free and Premium
   accounts can listen). Encore shows a QR code: scan it with your phone,
   follow the link to Spotify's Soloist page, make a key and paste it on
   the page. The key stays on the box, in Encore's data folder (mode 0600).
   Meanwhile Encore downloads Soloist from Spotify.
2. **Play.** Encore says *Ready to play*. Open Spotify on your phone,
   tap the devices button and choose the TV.

On the remote:

| Key | |
|---|---|
| OK, Play/Pause | Play or pause |
| ← → | Previous, next (held: seek back, forward) |
| ↑ | Shuffle, previous, play, next, repeat: ← → to choose, OK |
| ↓ | Up next (↑ or Back closes it) |
| ⏪ ⏩ | 15 s back, forward |
| Back | Hide the controls, then leave |

The controls fade after 5 seconds; after 3 minutes without a key, the
cover drifts slowly on its own colours (ambient mode) until a key is pressed.
What you played shows on Home, in **Recently played**: a card plays it again.

**Music stops when you leave Encore.** TV OS runs apps only while they are
on screen ([decision 0022](https://github.com/DimMarr/tvos/blob/main/docs/decisions/0022-apps.md)).

## How it works

```
 phone ──Spotify Connect──▶ Soloist ──WebSocket (127.0.0.1)──▶ Encore (UI)
                               │                                  │
                         libpulse.so.0 (ours) ──Unix socket──▶ bridge ──▶ TV OS player
```

- **Soloist** is downloaded at first start from Spotify's CDN into
  Encore's data folder, never shipped: Spotify forbids passing it on. A
  build stops working 90 days after it was made, so Encore checks for a
  newer one every 3 days (with its ETag: nothing is downloaded when it is
  current), verifies it (an x86-64 program in the archive), swaps it in one
  rename, keeps the last good one when an update fails, and warns two
  weeks ahead when updates keep failing. Its licences
  (`THIRD_PARTY_LICENSES.txt`) are kept with it. It runs as Encore's child
  (`--ws 127.0.0.1:0`), and ends with it.
- **Sound.** TV OS has no sound server: only its player makes sound
  ([decision 0001](https://github.com/DimMarr/tvos/blob/main/docs/decisions/0001-no-pipewire.md)).
  Soloist plays through PulseAudio, which it loads with `dlopen`; Encore
  puts its own minimal `libpulse.so.0` ([pulse/](pulse/)) first on
  Soloist's library path. It has exactly the functions Soloist imports,
  with libpulse's behaviour where Soloist sees it (the threaded main loop
  and its lock, states and callbacks in order, timing that says what was
  heard), and sends the samples to Encore, which hands them to the TV OS
  player's audio stream ([docs/apps/audio.md](https://github.com/DimMarr/tvos/blob/main/docs/apps/audio.md),
  decision 0034). Pause and seek go on a connection of their own, so they
  act at once.
- **Certificates.** The box has no CA bundle: the package carries
  Mozilla's (`share/cacert.pem`, from [curl](https://curl.se/docs/caextract.html),
  MPL 2.0) and Soloist gets it through `SSL_CERT_FILE`.

## Building

Like every TV OS app ([building](https://github.com/DimMarr/tvos/blob/main/docs/apps/building.md)):

```sh
cargo test --workspace     # unit tests, the libpulse tests, the headless renders
tools/package.sh           # dist/: the package, its SHA-256, tvos-package.toml
tools/screenshots.sh       # docs/screenshots, from the render tests
```

Until TV OS's audio stream (decision 0034) is in DimMarr/tvos, the SDK
comes from a TV OS checkout with that change next to this one
(`../tvos`, the `[patch]` in `Cargo.toml`). CI clones it from the
repository and branch in the `TVOS_REPO` and `TVOS_REF` variables
(default `DimMarr/tvos`, `main`). Once it is upstream, drop the `[patch]`
and bump the `rev`s.

Run it headless with made-up states and a fake Soloist
([TV OS testing](https://github.com/DimMarr/tvos/blob/main/docs/apps/testing.md)):
the steps are in [src/demo.rs](src/demo.rs), the fake Soloist in
[tests/fake_soloist](tests/fake_soloist/mod.rs). Neither ever reaches
Spotify.

## Licence

GPL-3.0-or-later. Soloist is Spotify's, under Spotify's terms, and is not
part of this repository or its packages.
