# LRCGet++

**LRCGet++** is a fork of [LRCGET](https://github.com/tranxuanthang/lrcget) by tranxuanthang, the official
[LRCLIB](https://lrclib.net) client, that adds:

1. **Album search**: find the lyrics for a whole album, including releases whose tracklist was uploaded
   under a disambiguated name such as *"Hail to the Thief (Bonus Tracks)"*. Every track shows a
   **duration match %** against your file (100% within ±1 s, 0% at ±15 s) and a title match %,
   and you can pick another candidate per track. LRC files are always saved with the same name as the audio file.
2. **More providers**, on single tracks and on whole albums: LRCLIB, NetEase Cloud Music, Spotify,
   Apple Music, TIDAL, Deezer, Musixmatch and Genius (plain lyrics only). The lyrics flows follow the
   [OrpheusDL](https://github.com/OrfiTeam/OrpheusDL) modules (only the lyrics parts, no audio download).
   Bulk "Download lyrics" tries LRCLIB first, then your fallback providers in the order you choose.
3. **AI sync with Whisper**: when only plain lyrics exist (also from Genius), a local
   [whisper.cpp](https://github.com/ggerganov/whisper.cpp) model listens to the track and syncs the
   lyrics line by line. It runs offline on the CPU. Models are downloaded on demand.

## Download (Windows)

Get the latest `LRCGet++_x.y.z_x64-setup.exe` (recommended) or `.msi` from the
[release page](https://github.com/PPatavini/LRCGet-PlusPlus/releases).

LRCGet++ uses its own app identifier and data folder, so it can be installed next to the original LRCGET.

## Language

The interface is available in **English** and **Italian**. It follows the system language, and you can change it in ⋮ → *Providers & AI sync* → *Language*.

## Using the new features

| Where | What |
|-------|------|
| ⋮ menu → **Providers & AI sync** | Fallback order, credentials, TIDAL login, Whisper models |
| Album page → **Album lyrics search** | Pick a provider → *Find album* (exact tracklist) or *Track by track* → review the match % → *Download selected* |
| Right-click a track → **Search all providers…** | Search/preview/apply from any provider |
| Right-click a track → **AI sync (Whisper)…** | Sync plain lyrics (found automatically or pasted) and review the result before saving |

### Provider credentials

| Provider | Needs | Notes |
|----------|-------|-------|
| LRCLIB, NetEase, Genius | nothing | Searching Deezer, Apple Music and NetEase catalogues needs no account |
| Musixmatch | your personal `usertoken` | Musixmatch's guest token returns scrambled lyrics, so it is rejected |
| Spotify | lyrics: the **web player token** (Settings → Spotify → *Paste token*; open.spotify.com → F12 → Network → `color-lyrics` → `authorization`, the part after `Bearer `). Valid about one hour; LRCGet++ asks for a new one when it expires. Optional: your own developer app (Client ID + Redirect URI) for search/albums | Same method as [multiplatform-lyric-downloader](https://github.com/tappyduckmancodes/multiplatform-lyric-downloader): Spotify blocks automated `sp_dc` token exchange |
| Apple Music | `media-user-token` cookie from music.apple.com + storefront | Needs an active subscription |
| TIDAL | in-app device login (link.tidal.com) | Tokens are refreshed automatically. Lyrics come from TIDAL's v2 API (synced when available) |
| Deezer | `arl` cookie from deezer.com | Lyrics come from Deezer's GraphQL API (the old `song.getLyrics` method no longer returns lyrics) |

Credentials are stored only in the local LRCGet++ database and are only sent to their own service.
Unofficial endpoints can change at any time, and using them may go against a service's terms: use them with your own account.

### Whisper AI sync: what to expect

| Model | Download | Time for a 4-min song (mid-range 8-thread CPU) | RAM |
|-------|----------|------------------------------------------------|-----|
| base | 148 MB | ~10–25 s | ~400 MB |
| small-q5_1 (default) | 190 MB | ~30–75 s | ~700 MB |
| medium-q5_0 | 539 MB | ~2–4 min | ~1.5 GB |
| large-v3-turbo-q5_0 | 574 MB | ~2–5 min | ~2 GB |

Whisper **only syncs plain lyrics that already exist** (in your library, from a provider or pasted by you): it never writes
lyrics itself. It also does not need to transcribe perfectly, because its words are only used as a timing reference. The known lyrics are
aligned to them with fuzzy matching, and lines it could not hear are interpolated. Clear vocals give
line timings within a few tenths of a second. Dense mixes, screaming or heavily processed vocals give
weaker results (the dialog shows how many words were matched). Always check important tracks in the editor.

### Building

Requirements: Rust, Node.js, Visual Studio Build Tools (MSVC + CMake), and LLVM/libclang for the whisper.cpp bindings
(`LIBCLANG_PATH` pointing to the folder containing `libclang.dll`).

```bash
npm ci
npx tauri build
```

Optional: register your own app on LRCLIB and build with `LRCGETPP_LRCLIB_APP_ID=<id>` to get higher rate limits.

---

*Below: the original LRCGET README.*

# LRCGET

Utility for mass-downloading LRC synced lyrics for your offline music library.

LRCGET will scan every files in your chosen directory for music files, then and try to download lyrics to a LRC files having the same name and save them to the same directory as your music files.

## Screenshots

![01.png](https://raw.githubusercontent.com/tranxuanthang/lrcget/9e0578bd9411fcc024a56d2f1108701751c5ec3a/screenshots/01.png)

<details>
<summary>Click to expand more screenshots</summary>

![02.png](https://raw.githubusercontent.com/tranxuanthang/lrcget/9e0578bd9411fcc024a56d2f1108701751c5ec3a/screenshots/02.png)

![03.png](https://raw.githubusercontent.com/tranxuanthang/lrcget/9e0578bd9411fcc024a56d2f1108701751c5ec3a/screenshots/03.png)

![04.png](https://raw.githubusercontent.com/tranxuanthang/lrcget/9e0578bd9411fcc024a56d2f1108701751c5ec3a/screenshots/04.png)

</details>

## Donation

Toss a coin to your developer?

**GitHub Sponsors (Recommended - 100% of your support goes to the developer):**

https://github.com/sponsors/tranxuanthang

**Buy Me a Coffee:**

https://www.buymeacoffee.com/thangtran

**Paypal:**

https://paypal.me/tranxuanthang98

**Monero (XMR):**

```
43ZN5qDdGQhPGthFnngD8rjCHYLsEFBcyJjDC1GPZzVxWSfT8R48QCLNGyy6Z9LvatF5j8kSgv23DgJpixJg8bnmMnKm3b7
```

**Litecoin (LTC):**

```
ltc1q7texq5qsp59gclqlwf6asrqmhm98gruvz94a48
```

## Troubleshooting

**Audio cannot be played in Linux (Ubuntu and other distros)**

Try to install `pipewire-alsa` package. For example, in Ubuntu or Debian-based distros:

```
sudo apt install pipewire-alsa
```

**App won't open in Windows 10/11**

If you are using Windows 10 LTSC, or have tried running some scripts to debloat Windows 10 (which will uninstall Microsoft Edge and its webview component), you might have issues as LRCGET depends on WebView2. Reinstalling Microsoft Edge might fix the problem (see issue https://github.com/tranxuanthang/lrcget/issues/45).

**Scrollbar is invisible in Linux (KDE Plasma 5/6)**

The exact cause is still unknown, but it can be fixed by going to System Settings > Appearance > Global Theme > Application Style > Configure GNOME/GTK Application Style... > Change to something other than breeze (Awaita or Default) > Apply (see comment https://github.com/tranxuanthang/lrcget/issues/44#issuecomment-1962998268)

## Contact

If you prefer to contact by email:

[hoangtudevops@protonmail.com](mailto:hoangtudevops@protonmail.com)

## Development

LRCGET is made with [Tauri](https://tauri.app).

To start developing the application, you need to do the [prerequisites](https://tauri.app/v1/guides/getting-started/prerequisites) steps according to your operating system.

For example, you need the following components to start the development in Windows:

- Microsoft Visual Studio C++ Build Tools
- Rust 1.81.0 or higher
- NodeJS v16.18.0 or higher

Start the development window with the following command:

```shell
cd lrcget
npm install
npm run tauri dev
```

## Building

Start the build process with the following command:

```shell
cd lrcget
npm install
npm run tauri build
```

Your built binaries are located at:

```
./src-tauri/target/release/
```

For more detailed instruction, follow the [building guide](https://tauri.app/v1/guides/building/) to build the application according to your OS platform.
