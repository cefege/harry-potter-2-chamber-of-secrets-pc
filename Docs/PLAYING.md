# Play Harry Potter and the Chamber of Secrets

Use the **[browser player](https://cefege.github.io/harry-potter-2-chamber-of-secrets-pc/)**
or download the **[compiled Rust player](https://github.com/cefege/harry-potter-2-chamber-of-secrets-pc/releases/tag/compiled-rust-player-preview-2026-12-24)**.
You need your own copy of the 2002 retail PC game. The player does not include game data.

## Browser

Open the browser player in compatible Chromium and select your prepared `Retail`
folder, the one with `overlay-manifest.json`. After the title appears, click
**Enable sound**. The browser reads the retail files locally and stores saves
in this site's browser storage.

The WebAssembly ZIP also includes a local server. Extract the ZIP, run
`python3 serve_web.py --root public --port 8000` in the extracted directory,
and open <http://127.0.0.1:8000/>. The hosted player and local server use
separate browser storage.

## macOS

On Apple silicon running macOS 15 or later, extract `HP2-macOS-arm64.zip`
and move **HarryPotter2.app** into Applications. If macOS blocks the
ad-hoc signed preview, use **System Settings → Privacy & Security → Open Anyway**.

On first launch, choose your installed retail PC game folder or a supported
archive of it. The bundled importer prepares
`~/Library/Application Support/Harry Potter 2/Data/Retail`. The game opens
straight to the retail title. Use **New Game**, **Load Game**, and **Options**
there. Saves live in `~/Library/Application Support/Harry Potter 2/User/Save`.

## Linux and Windows

The desktop downloads target x64 on both platforms.

- **Linux:** Extract `HP2-Linux-x64.tar.gz`. From the `linux-x64` directory,
  launch `./bin/hp2_game_rust "-datadir=/absolute/path/to/Retail"`.
- **Windows:** Extract `HP2-Windows-x64.zip`. In PowerShell in the extracted
  directory, launch `.\hp2_game_rust.exe '-datadir=C:\Games\HP2\Retail'`.
  If `VCRUNTIME140.dll` is missing, install the
  [Microsoft Visual C++ x64 Redistributable](https://aka.ms/vs/17/release/vc_redist.x64.exe).

The Linux package's importer is available as `./bin/hp2_import` after extracting
the archive. Use it or the macOS app to prepare data for Windows and the browser:

```sh
./bin/hp2_import --retail-root "/path/to/your/EA installation" \
  --output "$HOME/HP2/Retail" --profile retail-only --link-mode copy
```

The installation folder contains `Maps`, `System`, and `Textures`. To import
a supported archive instead, replace `--retail-root` and its path with
`--archive` and the archive path. Select or copy the complete `Retail` output
directory when starting another build.
