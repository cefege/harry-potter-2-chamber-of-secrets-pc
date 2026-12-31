<#
.SYNOPSIS
Installs, inspects and uninstalls a HP2-Windows-<arch>-Setup.exe silently.

.DESCRIPTION
Checks the per-user installer contract from Build/windows/HarryPotter2.iss:
- installs without elevation into the requested directory;
- installs the same files as the ZIP (compared by SHA-256 against -PackageDir);
- creates the Start-menu shortcut "Harry Potter and the Chamber of Secrets"
  pointing at hp2_game_rust.exe;
- registers an uninstaller for the current user only (HKCU, not HKLM);
- the uninstaller removes the files, the shortcut and its registration.

Writes the Inno Setup logs and a JSON report into -ArtifactDir.

.EXAMPLE
pwsh -File Build/windows/smoke_installer.ps1 -Installer dist\windows-x64\HP2-Windows-x64-Setup.exe `
    -PackageDir dist\windows-x64\HP2-Windows-x64 -ArtifactDir out\installer-smoke
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Installer,
    [Parameter(Mandatory)] [string] $PackageDir,
    [Parameter(Mandatory)] [string] $ArtifactDir
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$appId = '{41064084-DA4F-4145-9073-B5A72BCAA011}_is1'
$appName = 'Harry Potter and the Chamber of Secrets'
$uninstallPath = "Software\Microsoft\Windows\CurrentVersion\Uninstall\$appId"
$shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) "$appName.lnk"

New-Item -ItemType Directory -Force -Path $ArtifactDir | Out-Null
$ArtifactDir = (Resolve-Path $ArtifactDir).Path
$Installer = (Resolve-Path $Installer).Path
$PackageDir = (Resolve-Path $PackageDir).Path
$target = Join-Path $ArtifactDir 'Installed'
$findings = [System.Collections.Generic.List[string]]::new()

function Get-Tree([string] $root) {
    $tree = @{}
    Get-ChildItem -LiteralPath $root -Recurse -File | ForEach-Object {
        $relative = $_.FullName.Substring($root.Length).TrimStart('\')
        $tree[$relative] = (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash
    }
    return $tree
}

foreach ($leftover in @($target, $shortcut)) {
    if (Test-Path -LiteralPath $leftover) { throw "Refusing to run over an existing $leftover." }
}
if (Test-Path "HKCU:\$uninstallPath") { throw "An existing per-user installation is registered ($uninstallPath)." }

$install = Start-Process -FilePath $Installer -Wait -PassThru -ArgumentList @(
    '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/SP-',
    "/DIR=`"$target`"", "/LOG=`"$(Join-Path $ArtifactDir 'install.log')`"")
if ($install.ExitCode -ne 0) { $findings.Add("installer exited $($install.ExitCode)") }

$expected = Get-Tree $PackageDir
$installed = if (Test-Path -LiteralPath $target) { Get-Tree $target } else { @{} }
foreach ($file in $expected.Keys) {
    if (-not $installed.ContainsKey($file)) { $findings.Add("not installed: $file") }
    elseif ($installed[$file] -ne $expected[$file]) { $findings.Add("installed file differs from the package: $file") }
}
$extra = @($installed.Keys | Where-Object { -not $expected.ContainsKey($_) -and $_ -notmatch '^unins\d+\.(exe|dat)$' })
foreach ($file in $extra) { $findings.Add("unexpected installed file: $file") }
if (-not ($installed.Keys | Where-Object { $_ -match '^unins\d+\.exe$' })) { $findings.Add('no uninstaller in the install directory') }

$shortcutTarget = $null
if (Test-Path -LiteralPath $shortcut) {
    $shortcutTarget = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut).TargetPath
    if ($shortcutTarget -ne (Join-Path $target 'hp2_game_rust.exe')) { $findings.Add("shortcut targets $shortcutTarget") }
} else {
    $findings.Add("missing Start-menu shortcut $shortcut")
}

$registration = Get-ItemProperty -Path "HKCU:\$uninstallPath" -ErrorAction SilentlyContinue
if (-not $registration) { $findings.Add('no per-user uninstall registration') }
if (Test-Path "HKLM:\$uninstallPath") { $findings.Add('the installer registered itself machine-wide (HKLM)') }

$uninstallExit = $null
if ($registration) {
    $uninstaller = $registration.UninstallString.Trim('"')
    $uninstall = Start-Process -FilePath $uninstaller -Wait -PassThru -ArgumentList @(
        '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/LOG=`"$(Join-Path $ArtifactDir 'uninstall.log')`"")
    $uninstallExit = $uninstall.ExitCode
    if ($uninstallExit -ne 0) { $findings.Add("uninstaller exited $uninstallExit") }
    # The uninstaller finishes from a temporary copy of itself; allow it a bounded time.
    $deadline = (Get-Date).AddSeconds(120)
    while ((Test-Path -LiteralPath (Join-Path $target 'hp2_game_rust.exe')) -and (Get-Date) -lt $deadline) {
        Start-Sleep -Milliseconds 500
    }
    if (Test-Path -LiteralPath (Join-Path $target 'hp2_game_rust.exe')) { $findings.Add('uninstall left hp2_game_rust.exe behind') }
    if (Test-Path -LiteralPath $shortcut) { $findings.Add('uninstall left the Start-menu shortcut behind') }
    if (Test-Path "HKCU:\$uninstallPath") { $findings.Add('uninstall left its registration behind') }
}

$report = [ordered]@{
    version = 1
    installer = $Installer
    installer_sha256 = (Get-FileHash -LiteralPath $Installer -Algorithm SHA256).Hash
    install_exit = $install.ExitCode
    installed_files = @($installed.Keys | Sort-Object)
    shortcut = $shortcut
    shortcut_target = $shortcutTarget
    uninstall_exit = $uninstallExit
    findings = @($findings)
    ok = ($findings.Count -eq 0)
}
$reportPath = Join-Path $ArtifactDir 'installer-smoke.json'
$report | ConvertTo-Json -Depth 4 | Set-Content -Path $reportPath -Encoding utf8
foreach ($finding in $findings) { Write-Host "FAIL: $finding" }
if ($findings.Count) {
    Write-Host "FAIL: $reportPath"
    exit 1
}
Write-Host "PASS: $reportPath"
