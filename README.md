<p align="center">
  <img src="packaging/icons/juttusihti-256.png" width="128" height="128" alt="Juttusihti logo: a news page going through a funnel">
</p>

<h1 align="center">Juttusihti</h1>

<p align="center"><b>Don't take the bait. Take back your news.</b><br>
Your sources. Your rules. No tracking.<br>
<sub>A private RSS reader for Windows and Linux.</sub></p>

<p align="center">
  <a href="https://github.com/tero-k/juttusihti/actions/workflows/ci.yml"><img src="https://github.com/tero-k/juttusihti/actions/workflows/ci.yml/badge.svg?branch=master" alt="CI"></a>
  <a href="https://github.com/tero-k/juttusihti/releases"><img src="https://img.shields.io/github/v/release/tero-k/juttusihti?include_prereleases&sort=semver" alt="Release"></a>
  <a href="#license"><img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue" alt="License: MIT OR Apache-2.0"></a>
</p>

Most news reaches us through feeds someone else arranges: ranked to keep us scrolling, with
headlines written to be clicked and our reading habits sold on. Juttusihti is built for the
opposite.

- **You choose the sources.** Subscribe to the sites you trust. Nothing is ranked, promoted or
  hidden for you; the newest article is simply on top.
- **Clickbait loses its grip.** Headlines that tease can be rewritten from what the article
  actually says, with the original shown underneath.
- **Claims can be checked.** False information spreads through news in almost any media,
  sometimes by accident and sometimes on purpose. So Juttusihti has a fact check: one button
  has an AI check an article's factual claims against other sources and show you what it
  found, with links.
- **Your news can answer questions.** Ask what the papers disagree about, or what changed in a
  story, and get an answer from the articles you chose, each point with its sources.
- **Your reading stays yours.** Everything is stored in one database on your own computer.
  There is no account, no ads and no tracking of what you read.

The name is Finnish: *juttu* is a story, *sihti* a sieve.

![Reading an article, with categories on the left](docs/screenshots/reader.png)

## What you can do with it

- **Read in peace.** Add a site and Juttusihti finds its feeds. Folders, unread and saved
  views, keyboard shortcuts, offline reading, OPML import and export.
- **Read the whole article.** When a feed gives only a teaser, one click fetches the full text
  in a throwaway private browser that blocks known trackers and ads, then deletes itself.
- **Find things again.** Fast full-text search on your own computer, with phrases, `OR`,
  `NOT` and field filters.
- **Sort the news your way.** Categories and groups in a sidebar, built from the section names
  publishers already send. Choose how detailed the list is (Simple, Balanced or Detailed), and
  have AI propose a shorter one that you review before it applies and can undo. A feed can have a
  default category, and a feed can sit in a group. Hide a category with one click to keep its
  articles out of your news.
- **See through headlines.** Clickbait headlines rewritten from the article text, always marked
  as AI, with the original underneath.
- **Check a claim.** One button has an AI check an article's factual claims against web
  sources, Wikipedia and published fact checks, and shows its sources.
  ([How it works](docs/fact-check.md))
- **Ask your own question.** AI analysis goes through many articles at once: a written summary,
  every article on a topic, or the answer to a question of yours, in the articles' language or in
  English.
- **Follow a story.** The relationship map shows each story as a row, from its first article to the
  latest, with how the articles are linked and why.
- **Step back and see the picture.** A timeline of how much news each category got and when, a map
  of the places in the news with the stories behind each, and reports of what your sources write
  about.

| | |
| --- | --- |
| ![Relationship map: each story as a row of linked articles](docs/screenshots/relationship-map.png) | ![Map: places in the news and the stories behind one](docs/screenshots/map.png) |
| ![Timeline: news by category and day](docs/screenshots/timeline.png) | ![The answer to a question, with the articles behind each point](docs/screenshots/answer.png) |
| ![A fact check result](docs/screenshots/fact-check.png) | ![Organising categories](docs/screenshots/categories.png) |

Screenshots use made-up demo news.

## Your privacy

Juttusihti talks to the network only when it has to, and only for what you asked:

- **Your feeds**: it fetches them from the publishers, like any reader.
- **A full article**: only when you press the button, in a fresh browser profile that is
  deleted afterwards. The site still sees your IP address, as with any visit.
- **AI**: article text is sent only when you start a run (see below). Opening AI setup asks your
  default provider and every server you have saved for their lists of models. In AI analysis,
  opening the settings under "3 How?" asks only the provider chosen there. Your API key goes along,
  but no articles are sent, and each list is kept for a day unless you press Refresh. With a
  ChatGPT plan, your sign-in goes instead of a key: each time AI setup opens, and in AI analysis
  only when you press "Load my plan's models".
- **Map tiles**: off until you turn them on; the tile server then sees which area you view.
- **Places on the map**: off until you turn it on. Names of places that AI found are then looked up
  on Wikidata: only the name and the language to search in are sent, never article text.
- **New versions**: once a day it asks GitHub for the newest release, to show a small notice
  when there is one. GitHub sees your IP address; nothing else is sent. Turn it off under
  Settings → Updates.

Everything else, including search, categories and reports, happens on your computer. Your
data is one SQLite file you can copy, back up or delete.

## AI is optional, and you stay in charge

Juttusihti works fully without AI. If you want it, connect your own provider: sign in with
ChatGPT, or use an OpenAI, Anthropic, Gemini or Mistral API key (kept in your system's secret store),
or point it at your own OpenAI-compatible server such as Ollama, llama.cpp or vLLM, at home or
anywhere you can reach.

- **Nothing is sent until you press the button.** Before every run you see what will be sent,
  to whom, and an estimate of the cost.
- **Spending limits** stop a run before it goes over.
- **AI suggests, you decide.** What AI produces stays a suggestion you can correct, and it never
  overrides a choice you have made. The one exception is the ✨ on Uncategorized, which files articles
  into categories directly.
- **The original is never changed.** Rewritten headlines and summaries sit beside the
  publisher's text, marked as AI.

## Download

Get the latest version from [GitHub Releases](https://github.com/tero-k/juttusihti/releases).
What changed in each version: [CHANGELOG.md](CHANGELOG.md).

| System | File | Install |
| --- | --- | --- |
| Windows 10/11 (x64) | `juttusihti_X.Y.Z_x64-setup.exe` | Run it. Installs for the current user; no administrator rights needed. |
| Windows, portable | `juttusihti-X.Y.Z-x86_64-windows.zip` | Unzip and run `juttusihti.exe`. |
| Debian, Ubuntu 22.04+ | `juttusihti_X.Y.Z_amd64.deb` | `sudo apt install ./juttusihti_X.Y.Z_amd64.deb` |
| Fedora, openSUSE, RHEL 10 and other RPM systems | `juttusihti-X.Y.Z-1.x86_64.rpm` | `sudo dnf install ./juttusihti-X.Y.Z-1.x86_64.rpm` (openSUSE: `sudo zypper install`) |
| Other Linux (x86_64) | `juttusihti_X.Y.Z_x86_64.AppImage` | `chmod +x` it and run it. |
| Linux, plain binary | `juttusihti-X.Y.Z-x86_64-linux.tar.gz` | Unpack and run `juttusihti`; needs the libraries listed under [Build from source](#build-from-source). |

Windows files are code-signed. Every release lists SHA-256 checksums in
`SHA256SUMS-linux.txt` and `SHA256SUMS-windows.txt`:

```sh
sha256sum -c SHA256SUMS-linux.txt --ignore-missing
```

Linux packages are built by GitHub Actions and carry
[build provenance attestations](https://docs.github.com/actions/security-for-github-actions/using-artifact-attestations):

```sh
gh attestation verify juttusihti_X.Y.Z_amd64.deb --repo tero-k/juttusihti
```

## Getting started

1. Install Juttusihti and open it.
2. Open the feed menu at the top left of the article list, paste a site address or a feed URL
   into **Add a site or feed** and press **Add**.
3. Coming from another reader? Export OPML there and use **Import OPML** in the feed menu.
4. Read. Press **F1** any time for the built-in guide.

## Learn more

- [User guide](docs/guide.md): reading, categories, full articles, search, AI, reports,
  settings. The same guide is in the app under **?** or **F1**.
- [Fact check](docs/fact-check.md): what is checked, what is sent where, and its limits.
- [Changelog](CHANGELOG.md): what changed in each version.
- [Development](docs/development.md): the code, tests, packaging and project status.
- [Benchmarks](BENCHMARKS.md): speed at 10,000 to 1,000,000 articles.

## Build from source

Requirements: Rust 1.89+ (2024 edition) and a C/C++ toolchain, because SQLite and DuckDB are
bundled and compiled from source. On Windows this means MSVC (VS 2022 Build Tools); CMake and
NASM are not needed. A first build of bundled DuckDB takes several minutes.

On Linux, install the development libraries first:
- Debian/Ubuntu: `libdbus-1-dev libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev
  libxi-dev libxrandr-dev libfontconfig1-dev libfreetype-dev`
- Fedora: `dbus-devel libxkbcommon-devel wayland-devel libX11-devel libXcursor-devel libXi-devel
  libXrandr-devel fontconfig-devel freetype-devel`

```sh
git clone https://github.com/tero-k/juttusihti.git
cd juttusihti
cargo run --release -p juttusihti
```

**Full articles need one more build command.** The app's browser engine, based on
[Servo](https://servo.org), is built as `juttusihti-browser` from its own cargo workspace
(`crates/browser`, with its own `Cargo.lock`), so `cargo build --workspace` does not
build it. Build it into the same `target` folder, so the app finds it next to itself (or point
`JUTTUSIHTI_BROWSER` at it):

```sh
cargo build --release --locked --manifest-path crates/browser/Cargo.toml --target-dir target
```

Servo pins exact versions of two crates with security advisories, so the helper builds patched
copies of them from `crates/browser/vendor` (see its README). Servo also needs LLVM/clang (set `LIBCLANG_PATH` if it is not found) and, for the first build, network
access to download a prebuilt SpiderMonkey; the first build takes a few minutes. On Windows it
needs a working OpenGL driver at run time. On Debian/Ubuntu add `clang libclang-dev cmake
pkg-config python3 libegl1-mesa-dev libgles2-mesa-dev libglib2.0-dev libharfbuzz-dev
libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev`; at run time it needs `libegl1`, and
with no GPU or display Mesa's `libegl-mesa0` and `libgl1-mesa-dri` (software OpenGL). The Linux
dependency list is checked in CI on Ubuntu 22.04 but not yet on a clean desktop machine. Without
the browser engine the rest of the app works as before: the **Read full article** button is
still shown, and pressing it reports that the browser engine is missing.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Bug reports, ideas and pull requests are welcome in
[GitHub Issues](https://github.com/tero-k/juttusihti/issues). Before opening a pull request,
run `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings` and
`cargo test --workspace`; CI runs the same checks. Keep the [invariants](docs/development.md#invariants-enforced-in-code-and-tests) intact, and
update the in-app Help (`crates/app/src/help.rs`) and the [user guide](docs/guide.md) when you
change how something is used. [docs/development.md](docs/development.md) describes the crates,
CI, releases and packaging.

## Security

Please report vulnerabilities privately, not in public issues: see [SECURITY.md](SECURITY.md),
which also holds the threat model and the latest dependency audit.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT), at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion
in this work, as defined in the Apache-2.0 license, shall be dual licensed as above, without
any additional terms or conditions.

The bundled [Lucide](https://lucide.dev) icon font is under the ISC license, with some icons
under MIT (`crates/app/assets/LUCIDE-LICENSE.txt`). Map data © OpenStreetMap contributors.

The full-article browser engine embeds Servo (MPL-2.0) and bundles Readability.js (Apache-2.0), the
EasyList and EasyPrivacy filter lists (CC BY-SA 3.0) and autoconsent (MPL-2.0); see
[crates/browser/assets/LICENSES.md](crates/browser/assets/LICENSES.md), which every package
ships as `LICENSES-browser.md` next to `LICENSE-MIT` and `LICENSE-APACHE`.
