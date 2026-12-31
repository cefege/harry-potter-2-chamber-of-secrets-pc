<#
.SYNOPSIS
Selects the MSVC developer environment for a windows-* CMake preset.

.DESCRIPTION
Finds the newest Visual Studio installation with C++ tools for the requested
target, runs its vcvarsall.bat and applies every variable it changes to the
current PowerShell session (-Apply) or appends them to a GitHub Actions
environment file (-GitHubEnv, defaults to $env:GITHUB_ENV).

It also names the MSVC linker for Cargo with an absolute path
(CARGO_TARGET_<TRIPLE>_LINKER). rustc otherwise takes the first link.exe on
PATH inside a developer environment, and Git for Windows' POSIX `link` can
shadow the MSVC linker in Git Bash.

.EXAMPLE
pwsh -File Build/windows/msvc_env.ps1 -Arch x64            # GitHub Actions
. ./Build/windows/msvc_env.ps1 -Arch arm64 -Apply          # local session
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [ValidateSet('x64', 'arm64')]
    [string] $Arch,

    [switch] $Apply,

    [string] $GitHubEnv = $env:GITHUB_ENV
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

if (-not $Apply -and -not $GitHubEnv) {
    throw 'Pass -Apply to change this session, or -GitHubEnv (or set GITHUB_ENV).'
}

$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
if (-not (Test-Path $vswhere)) {
    throw "vswhere.exe not found at $vswhere; install Visual Studio or the Build Tools with C++ tools."
}
$component = if ($Arch -eq 'arm64') {
    'Microsoft.VisualStudio.Component.VC.Tools.ARM64'
} else {
    'Microsoft.VisualStudio.Component.VC.Tools.x86.x64'
}
$installation = & $vswhere -latest -products * -requires $component -property installationPath
if (-not $installation) {
    throw "No Visual Studio installation provides $component."
}
$vcvarsall = Join-Path $installation 'VC\Auxiliary\Build\vcvarsall.bat'
if (-not (Test-Path $vcvarsall)) {
    throw "vcvarsall.bat not found at $vcvarsall."
}

# Use host-native compilers: an ARM64 machine building x64 uses arm64_x64.
$hostArch = if ($env:PROCESSOR_ARCHITECTURE -eq 'ARM64') { 'arm64' } else { 'x64' }
$vcvarsArch = if ($hostArch -eq $Arch) { $Arch } else { "${hostArch}_${Arch}" }

$before = @{}
Get-ChildItem Env: | ForEach-Object { $before[$_.Name] = $_.Value }

$output = & cmd.exe /d /s /c "`"$vcvarsall`" $vcvarsArch >NUL && set"
if ($LASTEXITCODE -ne 0) {
    throw "vcvarsall.bat $vcvarsArch failed with exit code $LASTEXITCODE."
}

$changed = [ordered]@{}
foreach ($line in $output) {
    $separator = $line.IndexOf('=')
    if ($separator -le 0) { continue }
    $name = $line.Substring(0, $separator)
    $value = $line.Substring($separator + 1)
    if (-not $before.ContainsKey($name) -or $before[$name] -cne $value) {
        $changed[$name] = $value
    }
}

foreach ($required in 'VCToolsInstallDir', 'VSCMD_ARG_HOST_ARCH', 'VSCMD_ARG_TGT_ARCH') {
    if (-not $changed.Contains($required)) {
        throw "vcvarsall.bat $vcvarsArch did not set $required."
    }
}
if ($changed['VSCMD_ARG_TGT_ARCH'] -ne $Arch) {
    throw "vcvarsall.bat selected target $($changed['VSCMD_ARG_TGT_ARCH']), expected $Arch."
}

$linker = Join-Path $changed['VCToolsInstallDir'] (
    "bin\Host$($changed['VSCMD_ARG_HOST_ARCH'])\$($changed['VSCMD_ARG_TGT_ARCH'])\link.exe")
if (-not (Test-Path $linker)) {
    throw "MSVC linker not found at $linker."
}
$triple = if ($Arch -eq 'arm64') { 'AARCH64_PC_WINDOWS_MSVC' } else { 'X86_64_PC_WINDOWS_MSVC' }
$changed["CARGO_TARGET_${triple}_LINKER"] = $linker

foreach ($entry in $changed.GetEnumerator()) {
    if ($entry.Value -match "[`r`n]") {
        throw "Environment variable $($entry.Key) contains a line break."
    }
    if ($Apply) {
        Set-Item -Path "Env:$($entry.Key)" -Value $entry.Value
    }
    if ($GitHubEnv) {
        Add-Content -Path $GitHubEnv -Value "$($entry.Key)=$($entry.Value)" -Encoding utf8
    }
}

Write-Host "MSVC $vcvarsArch environment from $installation"
Write-Host "Cargo linker: $linker"
