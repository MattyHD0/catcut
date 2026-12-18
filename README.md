# CatCut

A simple video, audio and image trimmer written in Rust (egui) on top of FFmpeg.
It isn't an editor: you open a file, pick the A–B range and export.

## Requirements

- Rust (stable) — `winget install Rustlang.Rustup`
- FFmpeg: the app downloads it on first launch (see below). For development it also works if it's on the `PATH`
  (`winget install Gyan.FFmpeg`), next to `catcut.exe`, or in a folder set with `CATCUT_FFMPEG_DIR`

## Running

```powershell
cargo run --release
cargo run --release -- "C:\path\to\video.mp4"
```

## Shortcuts

| Key | Action |
|---|---|
| Space | Play / pause |
| I / O | Set A / B at the playhead |
| ← / → | Previous / next frame (Shift: 1 s) |
| Home / End | Go to A / B |
| L | Loop the A–B range |

## Tests

```powershell
cargo test                       # unit tests
cargo test -- --include-ignored  # also real exports with FFmpeg (needs samples/)
```

## Releases

`.github/workflows/release.yml` builds CatCut on GitHub Actions for Windows x64, Linux x64 and macOS (Apple Silicon and Intel):

- **Publishing a release** on GitHub (Releases → Draft a new release → Publish) runs the tests, builds every platform and attaches the bare executable, `catcut-v<version>-<platform>.exe` (Windows) or `catcut-v<version>-<platform>` (Linux, macOS), to that release. On Linux and macOS, mark it as executable after downloading (`chmod +x`).
- **Pushing a tag** `v<version>` does the same and also creates the release, with notes generated from the commits.
- **Run workflow** on the Actions tab builds the same executables and leaves them as downloadable artifacts, without touching any release.

### Versioning

CatCut uses [semantic versioning](https://semver.org) (`MAJOR.MINOR.PATCH`), and the version lives only in `Cargo.toml`. The app shows it next to its name in the top bar, and it's also in the `.exe` properties on Windows.

To publish a new version:

1. Bump `version` in `Cargo.toml`: MAJOR for incompatible changes (for example to saved presets or settings), MINOR for new features, PATCH for fixes.
2. Commit and push it.
3. Push a tag that is that version with a `v` in front (`1.2.3` → `v1.2.3`): `git tag -a v1.2.3 -m "CatCut v1.2.3"` and `git push origin v1.2.3`. Creating a release with that tag on GitHub works too.

If the tag doesn't match `Cargo.toml`, the workflow fails before building anything.

## FFmpeg on first launch

CatCut ships as a single portable executable, with no installer. If it can't find FFmpeg when it starts, it shows a welcome screen that:

1. Reads the manifest `dist/ffmpeg.json`, which is **built into the executable** at compile time.
2. Picks this platform's package (`windows-x86_64`, `linux-x86_64`, `macos-aarch64`…), downloads it with a progress bar and checks its size and SHA-256 hash.
3. Extracts only `ffmpeg` and `ffprobe` (from a `.zip` or `.tar.xz`, in any inner folder) to `bin/` next to the executable. If that folder isn't writable, it uses the user's data folder.

You can also pick a folder that already has FFmpeg; it's remembered in `catcut_config.json`.

On Windows it uses **Gyan 8.1.2 essentials** (about 105 MB) from Gyan's GitHub repository `GyanD/codexffmpeg`, which has a fixed release per version. It includes everything CatCut uses (libx264, libx265, AAC, MP3, Opus, Vorbis, WebP, GIF, PNG, JPG, BMP) and passes every export test. The manifest has no Linux or macOS package yet: on those systems the welcome screen asks you to install FFmpeg with the package manager or to pick its folder.

### Changing or adding a package

URLs must be **permanent and pinned to a version**: if the file behind them changes, the hash no longer matches and the download fails. "Latest" links (such as BtbN's) won't work. For Linux or macOS, it's best to upload the package to a release of your own.

```
python dist/hacer_manifiesto.py --out dist/ffmpeg.json --version 8.1.2 --base-url https://github.com/GyanD/codexffmpeg/releases/download/8.1.2 windows-x86_64=ffmpeg-8.1.2-essentials_build.zip
```

The script computes the size and hash of the local files; the final URL is `<base-url>/<file name>`. Rebuild afterwards. To try another manifest without rebuilding, set the `CATCUT_MANIFEST_URL` variable.

The manifest carries FFmpeg's license (GPL for these builds) and a link to its source code, and the welcome screen shows both.

## Simple and advanced mode

The **Advanced mode** switch (top right) shows every option. When it's off, the app stays in simple mode: it hides the file info, the cut mode, the framing controls, the codec, the speed, the audio options and the FFmpeg command.

Messages have a fixed space reserved, so the interface doesn't shift when they appear or disappear.

## Settings

The language, simple/advanced mode and FFmpeg folder are saved in `catcut_config.json`, and your own presets in `catcut_presets.json`. Both live next to the executable, so the app stays portable. If that folder isn't writable (for example in Program Files, or a read-only macOS app), they're saved in the user's data folder instead (`%LOCALAPPDATA%\CatCut`, `~/Library/Application Support/CatCut` or `~/.local/share/catcut`).

## Languages

The app comes in English and Spanish. It starts in English; the picker in the top bar switches language instantly, and the choice is remembered.

The texts live in `lang/<code>.lang`, as `key = text` lines (`en.lang` is the reference). To add a language, copy `en.lang` as, for example, `pt.lang`, change `@code` and `@name`, and translate the texts without changing the keys or the `{values}`:

- In the project's `lang/` folder it's built into the executable (also add it to `BUILTIN` in `src/i18n.rs`).
- In a `lang` folder next to `catcut.exe` it's loaded at startup, without rebuilding. A file with the code of a built-in language only replaces the texts it contains.

A missing key is shown in English. `cargo test` checks that the built-in languages have the same keys and the same `{values}`.

## App icon

The icon is a cat made of loose characters (`< < : 3 = =`), tilted, dark on yellow. Its source is `assets/app_icon/catcut.svg`, regenerated with `python assets/app_icon/generar.py assets/app_icon` (add `--todas` to also write the variants; the discarded ones are in `assets/app_icon/descartes`).

At build time, `build.rs` renders the SVG with resvg: it's used as the window and taskbar icon, and embedded in the `.exe` as a multi-size `.ico`.

## Icons

The icons are custom SVG glyphs in `assets/icons/` (24 px grid, white fill, rounded corners; inner details are cut out of the fill). They're embedded in the executable at build time, so the folder doesn't need to ship next to the `.exe`. To add one: create the `.svg` in the same style and add its function in `src/icons.rs`.
