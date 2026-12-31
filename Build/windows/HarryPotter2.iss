; Per-user Windows installer for the packaged game (Inno Setup 6.3 or later).
;
; Built by the hp2_windows_installer CMake target, which passes every input:
;   ISCC /DAppVersion=0.2.2 /DArch=x64|arm64 /DPackageDir=<staged package>
;        /DOutputDir=<dist dir> /DSetupIconFile=<crates/hp2-game/windows/hp2_game.ico>
;        Build/windows/HarryPotter2.iss
; The staged package is the same tree the ZIP contains (HP2Install.cmake).
;
; Installs into %LOCALAPPDATA%\Programs without administrator rights, adds a
; Start-menu shortcut and registers an uninstaller for the current user only.
; Imported game data, settings and saves live outside the install directory
; and are never removed by the uninstaller.

#ifndef AppVersion
  #error Define AppVersion (ISCC /DAppVersion=...).
#endif
#ifndef Arch
  #error Define Arch as x64 or arm64 (ISCC /DArch=...).
#endif
#ifndef PackageDir
  #error Define PackageDir as the staged package directory (ISCC /DPackageDir=...).
#endif
#ifndef OutputDir
  #error Define OutputDir (ISCC /DOutputDir=...).
#endif
#ifndef SetupIconFile
  #error Define SetupIconFile (ISCC /DSetupIconFile=...).
#endif

#if Arch == "x64"
  ; x64 builds also install on Windows 11 on Arm, which runs them emulated.
  #define InstallArchitectures "x64compatible"
#elif Arch == "arm64"
  #define InstallArchitectures "arm64"
#else
  #error Arch must be x64 or arm64.
#endif

#define AppName "Harry Potter and the Chamber of Secrets"
#define GameExe "hp2_game_rust.exe"

[Setup]
; Never change AppId: Windows identifies upgrades and the uninstaller by it.
AppId={{41064084-DA4F-4145-9073-B5A72BCAA011}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisherURL=https://github.com/cefege/harry-potter-2-chamber-of-secrets-pc
AppSupportURL=https://github.com/cefege/harry-potter-2-chamber-of-secrets-pc/issues
VersionInfoVersion={#AppVersion}
PrivilegesRequired=lowest
DefaultDirName={autopf}\{#AppName}
DisableProgramGroupPage=yes
ArchitecturesAllowed={#InstallArchitectures}
ArchitecturesInstallIn64BitMode={#InstallArchitectures}
MinVersion=10.0
OutputDir={#OutputDir}
OutputBaseFilename=HP2-Windows-{#Arch}-Setup
SetupIconFile={#SetupIconFile}
UninstallDisplayIcon={app}\{#GameExe}
UninstallDisplayName={#AppName}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#PackageDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#GameExe}"; WorkingDir: "{app}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#GameExe}"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\README.txt"; Description: "Show how to import your game data"; Flags: postinstall shellexec skipifsilent unchecked
