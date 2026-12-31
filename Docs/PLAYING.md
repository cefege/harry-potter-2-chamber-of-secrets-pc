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

## Windows

Extract `HP2-Windows-x64.zip` and double-click `hp2_game_rust.exe`. If
`VCRUNTIME140.dll` is missing, install the
[Microsoft Visual C++ x64 Redistributable](https://aka.ms/vs/17/release/vc_redist.x64.exe).

**First launch.** When the game finds no prepared data and `hp2_import.exe` is in
the same folder as `hp2_game_rust.exe`, it asks for your copy of the original game.
Pick **Choose Game Folder…** for the installed game folder, the one containing
`Maps`, `System`, and `Textures`, or **Choose Archive…** for a `.zip`, `.7z`, or
`.tar` archive of it. A progress window stays open while the game imports;
**Cancel** stops the import and returns to the welcome. The game then opens
straight to the retail title. If `hp2_import.exe` is not beside the game, a message
shows the importer command to run instead (see below).

Where the game keeps its files:

| What | Folder |
| --- | --- |
| Prepared game data | `%LOCALAPPDATA%\Harry Potter 2\Data\Retail` |
| Saves and settings | `%APPDATA%\harry-potter-2\User` (saves in `User\Save`) |
| Crash logs | `%APPDATA%\harry-potter-2\Logs` |

Data prepared by earlier builds in `%APPDATA%\harry-potter-2\Data\Retail` is still
found. After a crash, the game names its crash log; include that file when you
report the problem.

To play from another data folder, name it with `-datadir`. That also skips the
first-launch import. In PowerShell in the extracted directory:

```powershell
.\hp2_game_rust.exe '-datadir=C:\Games\HP2\Retail'
```

The game opens no console window. Started from PowerShell or Command Prompt, it
writes its messages to that console, but the prompt returns at once. To wait for
the game to exit, use
`Start-Process .\hp2_game_rust.exe -NoNewWindow -Wait` in PowerShell or
`start /wait hp2_game_rust.exe` in Command Prompt. For automated checks,
`HP2_FIRST_RUN_SOURCE=<game folder>` replaces the folder chooser, and
`HP2_BACKGROUND=1` or `HP2_ARTIFACT_DIR` suppresses the error dialogs.

## Linux

The Linux download targets x64. Extract `HP2-Linux-x64.tar.gz`. From the
`linux-x64` directory, launch
`./bin/hp2_game_rust "-datadir=/absolute/path/to/Retail"`.

## Preparing data yourself

The Linux package's importer is available as `./bin/hp2_import` after extracting
the archive. Use it or the macOS app to prepare data for the browser. On Windows,
run `hp2_import.exe` the same way, with `--output` set to the prepared-data folder
above:

```sh
./bin/hp2_import --retail-root "/path/to/your/EA installation" \
  --output "$HOME/HP2/Retail" --profile retail-only --link-mode copy
```

The installation folder contains `Maps`, `System`, and `Textures`. To import
a supported archive instead, replace `--retail-root` and its path with
`--archive` and the archive path. Select or copy the complete `Retail` output
directory when starting another build.
