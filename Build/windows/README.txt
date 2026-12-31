Harry Potter and the Chamber of Secrets (PC) - Rust engine for Windows
=====================================================================

This package contains:

  hp2_game_rust.exe   the game
  hp2_import.exe      imports your own retail copy of the game
  licenses\           notices for the engine and its third-party components
                      (RUNTIME-LICENSES-WINDOWS.txt adds the Windows-only ones)

It does NOT contain the original game's maps, textures, sounds or
executable. Bring your own retail PC copy.

Requirements
------------

- Windows 10 or 11, 64-bit. The x64 package runs on x64 PCs and, emulated,
  on Windows 11 on Arm; the arm64 package is native for Windows on Arm.
- A graphics driver with Direct3D 12, Vulkan or OpenGL support.
- No Visual C++ Redistributable is needed.

The executables are not code-signed yet. Windows SmartScreen may say
"Windows protected your PC": choose "More info", then "Run anyway".

1. Import your game data (once)
-------------------------------

Open PowerShell in this folder and point the importer at your installed
retail game (or use --archive "<file>" for a supported .zip, .tar or .7z
archive instead of --retail-root):

  .\hp2_import.exe --retail-root "C:\Path\To\Harry Potter Chamber of Secrets" `
      --output "$env:LOCALAPPDATA\HP2\Retail" --profile retail-only --link-mode copy

2. Play
-------

  .\hp2_game_rust.exe "-datadir=$env:LOCALAPPDATA\HP2\Retail"

The game starts in its own main menu; settings are under Options in game.

Source, issues and documentation:
https://github.com/cefege/harry-potter-2-chamber-of-secrets-pc
