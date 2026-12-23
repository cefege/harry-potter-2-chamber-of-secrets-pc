# Harry Potter and the Chamber of Secrets

Play the 2002 PC game with a Rust engine and compiled Rust gameplay. The game
opens directly to its retail title menu, with rebuilt menus and HUD using
the original artwork.

## Play

**[Play in Chromium](https://cefege.github.io/harry-potter-2-chamber-of-secrets-pc/)**
— open the browser player and select your verified `Retail` folder. The
browser reads the files locally.

**[Download the compiled Rust player](https://github.com/cefege/harry-potter-2-chamber-of-secrets-pc/releases/tag/compiled-rust-player-preview-2026-12-24)**
— macOS ARM64, Windows x64, Linux x64, and self-hosted WebAssembly. This is the
recommended release and is currently labeled a preview.

**You need your own copy of the retail PC game.** The downloads and browser
site do not include its maps, textures, sounds, or other game data. The macOS
app can import your copy on first launch. [Setup and import instructions](Docs/PLAYING.md)
cover all four builds.

## Building from source

The shipping executables (`hp2_game_rust`, `hp2_import`, `hp2_ucc_rust`) are Rust crates built
through CMake. On macOS:

```sh
cmake --preset macos-arm64
cmake --build --preset macos-arm64 --target hp2_verification_binaries
./out/macos-arm64/hp2_game_rust
```

See [Docs/BUILDING.md](Docs/BUILDING.md) for Windows, Linux, and WebAssembly
builds. This branch builds the same compiled Rust player as the downloads above.

## Troubleshooting

- **It says the folder doesn't look like the game:** choose the folder where the game is
  installed (it contains `Maps`, `System` and `Textures`), not the CD drive or the installer.
- **Command line:** the importer is also available as
  `/Applications/HarryPotter2.app/Contents/MacOS/hp2_import --retail-root DIR --profile retail-only --output "$HOME/Library/Application Support/Harry Potter 2/Data/Retail"`.
- **Where are saves?** `~/Library/Application Support/Harry Potter 2/User/Save`.
- **Need the original look?** `HP2_STOCK_MENUS=1` and `HP2_STOCK_HUD=1` bring back the original
  menu and HUD drawing; the Advanced options can turn each image-quality feature off.
- **Need help?** Open an [issue](https://github.com/cefege/harry-potter-2-chamber-of-secrets-pc/issues)
  with your operating system or browser version and the steps that caused the
  problem. Do not upload game files.

## Contributions

Contributions are welcome, including AI-assisted ones. Describe what changed, disclose AI
assistance, include the checks you ran, and follow [AGENTS.md](AGENTS.md).

## License

The code is [MIT licensed](LICENSE). Third-party software credits are in [NOTICE.md](NOTICE.md).
Original game content is not included; you must supply your own copy.
