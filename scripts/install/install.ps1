# gev local installer (A9.1a, follow-up hardened) — Windows
# (PowerShell 5.1 or 7).
#
#   install.ps1 [-Channel stable|dev] [-From DIR] [-InstallDir DIR]
#               [-Components core[,rrg][,editor]] [-TakeOver]
#
# Components (A9.3b): gev is always installed; rrg and gev-editor
# are optional. -Components selects the managed set explicitly —
# on an existing installation that is a membership change, which
# discards the retained rollback generation (rollback does not
# undo component choices). Without -Components, a refresh keeps
# the installed set and a first install takes the full set when
# the source provides it. -TakeOver has one narrow meaning: a
# managed binary that was replaced outside the installer is
# adopted as the current state. It never applies to files the
# installation does not own — an unmanaged rrg.exe in the install
# directory blocks its addition outright and is never moved;
# move it away yourself first.
#
# Layout (deliberate, so bare `gev` is always the stable install):
#   stable: %LOCALAPPDATA%\gev\bin holds gev.exe + rrg.exe +
#           gev-install.toml and is added to the user PATH.
#   dev:    %LOCALAPPDATA%\gev-dev\libexec holds the binaries and
#           the manifest (NOT a PATH directory);
#           %LOCALAPPDATA%\gev-dev\bin holds only the gev-dev.cmd
#           launcher and is what gets added to the user PATH.
#           There is no development gev.exe on PATH to compete
#           with the stable one, regardless of install order.
#
# Editor registration always runs with GEV_CONFIG_DIR set
# explicitly to the channel's own configuration root; the
# caller's previous GEV_CONFIG_DIR value (set or unset) is
# restored on exit. Registration failure aborts the install:
# previous binaries and the previous editor registration are
# restored where they existed, and gev-install.toml is written
# only after registration succeeds.
param(
    [ValidateSet('stable', 'dev')]
    [string]$Channel,
    [string]$From = '',
    [string]$InstallDir = '',
    [string]$Components = '',
    [switch]$TakeOver,
    [switch]$NoPath
)
$ErrorActionPreference = 'Stop'

$HadConfigDir = Test-Path Env:GEV_CONFIG_DIR
$SavedConfigDir = $env:GEV_CONFIG_DIR
try {
    $Triple = 'x86_64-pc-windows-msvc'
    $EditorFile = 'gev-editor.exe'
    $Pkg = ''
    $ReleaseManifest = Join-Path $PSScriptRoot 'release.toml'
    if (Test-Path -LiteralPath $ReleaseManifest) {
        $Release = Get-Content -Raw -LiteralPath $ReleaseManifest
        function Get-ReleaseField([string]$Name) {
            $fields = [regex]::Matches($Release, ('(?m)^' + $Name + ' = "([a-zA-Z0-9._-]*)"\r?$'))
            if ($fields.Count -ne 1) { throw "invalid release metadata field: $Name" }
            $fields[0].Groups[1].Value
        }
        $PackageChannel = Get-ReleaseField channel
        if ($PackageChannel -cnotin 'stable', 'dev') { throw 'invalid release channel' }
        if ($From -or ($Channel -and $Channel -ne $PackageChannel)) {
            throw "the package fixes the source directory and channel ($PackageChannel)"
        }
        if ((Get-ReleaseField target) -cne $Triple) {
            throw "expected a package for $Triple"
        }
        $PackageKind = Get-ReleaseField kind
        if ($PackageKind -cnotin 'bundle', 'gev') {
            throw "a $PackageKind package has no installer; use the gev-core or bundle package"
        }
        $Channel = $PackageChannel
        $From = Join-Path $PSScriptRoot 'bin'
        $editorDir = Join-Path $PSScriptRoot 'extensions\gev-editor'
        if (Test-Path -LiteralPath $editorDir -PathType Container) {
            $Pkg = $editorDir
            $Editor = Join-Path $Pkg $EditorFile
        }
    } else {
        if (-not $Channel) { $Channel = 'stable' }
        if (-not $From) { $From = Join-Path $PSScriptRoot '..\..\target\release' }
        $Editor = Join-Path $From $EditorFile
        $PackageKind = ''
    }
    if (-not (Test-Path -LiteralPath (Join-Path $From 'gev.exe') -PathType Leaf)) {
        throw "install.ps1: $(Join-Path $From 'gev.exe') not found"
    }
    $Version = & (Join-Path $From 'gev.exe') --version
    if ($LASTEXITCODE -ne 0 -or $Version -cnotmatch '^gev ([0-9][a-zA-Z0-9.+_-]*)$') {
        throw 'could not read the core version'
    }
    $Version = $Matches[1]
    if ($Pkg -and $Version -cne (Get-ReleaseField version)) {
        throw 'core version does not match release metadata'
    }

    # Home resolution must match gev's own paths chain, which
    # reads the HOME environment variable: use $env:HOME when set
    # and fall back to the automatic $HOME profile directory.
    # (Using $HOME alone would ignore a HOME override and could
    # register into a different root than gev itself uses.)
    $HomeDir = if ($env:HOME) { $env:HOME } else { $HOME }
    if ($Channel -eq 'dev') {
        $RootDir = if ($InstallDir) { $InstallDir } else { Join-Path $env:LOCALAPPDATA 'gev-dev' }
        $BinDir = Join-Path $RootDir 'libexec'
        $LauncherDir = Join-Path $RootDir 'bin'
        $ConfigRoot = Join-Path $HomeDir '.config\gev-dev'
    } else {
        $BinDir = if ($InstallDir) { $InstallDir } else { Join-Path $env:LOCALAPPDATA 'gev\bin' }
        $LauncherDir = ''
        $ConfigRoot = Join-Path $HomeDir '.config\gev'
    }
    New-Item -ItemType Directory -Force $BinDir | Out-Null
    if ($LauncherDir) { New-Item -ItemType Directory -Force $LauncherDir | Out-Null }

    Write-Host "installing gev $Version ($Triple, $Channel) into $BinDir"

    # Resolve the component set (A9.3b), mirroring install.sh: an
    # explicit -Components list is authoritative; otherwise a
    # refresh keeps the set the existing manifest records, and a
    # first install takes what the source provides.
    $WantRrg = $false
    $WantEditor = $false
    $manifestPath = Join-Path $BinDir 'gev-install.toml'
    if ($Components) {
        # An unquoted core,rrg,editor argument arrives as an array
        # and binds space-joined; accept commas and whitespace.
        $parts = @($Components -split '[,\s]+' | Where-Object { $_ })
        if ($parts -notcontains 'core') { throw '-Components must include core' }
        $WantRrg = $parts -contains 'rrg'
        $WantEditor = $parts -contains 'editor'
    } elseif (Test-Path -LiteralPath $manifestPath -PathType Leaf) {
        $existing = Get-Content -Raw -LiteralPath $manifestPath
        $WantRrg = $existing -match '(?m)^files = \[[^\]]*rrg'
        $WantEditor = $existing -match '(?m)^editor_package = "gev-editor"'
    } else {
        $WantRrg = $true
        $WantEditor = $true
        if ($PackageKind -ceq 'gev' -and -not (Test-Path -LiteralPath (Join-Path $From 'rrg.exe') -PathType Leaf) -and -not $Pkg) {
            $WantRrg = $false
            $WantEditor = $false
        }
    }
    if ($WantRrg -and -not (Test-Path -LiteralPath (Join-Path $From 'rrg.exe') -PathType Leaf)) {
        throw "install.ps1: $(Join-Path $From 'rrg.exe') not found (required by the component set)"
    }
    if ($WantEditor) {
        if ($Pkg) {
            if (-not (Test-Path -LiteralPath (Join-Path $Pkg 'extension.toml') -PathType Leaf) -or
                -not (Test-Path -LiteralPath $Editor -PathType Leaf)) {
                throw 'bundled editor package is incomplete'
            }
        } elseif (-not (Test-Path -LiteralPath $Editor -PathType Leaf)) {
            throw "install.ps1: $Editor not found (required by the component set)"
        }
    }

    $Work = ''
    try {
        # Local build staging. Release packages already contain the editor package.
        if ($WantEditor -and -not $Pkg) {
            $Work = Join-Path ([System.IO.Path]::GetTempPath()) ("gev-install-" + [System.Guid]::NewGuid().ToString('N'))
            $Pkg = Join-Path $Work 'pkg'
            New-Item -ItemType Directory -Force $Pkg | Out-Null
            Copy-Item -LiteralPath $Editor -Destination (Join-Path $Pkg $EditorFile)
            $pkgManifest = @"
contract = 1
id = "gev-editor"
version = "$Version"

[executables]
$Triple = "$EditorFile"

[commands]
open = []
new = ["new"]
"@
            Set-Content -Path (Join-Path $Pkg 'extension.toml') -Value $pkgManifest -Encoding Ascii
        }

        $EditorArg = if ($WantEditor) { $Pkg } else { 'none' }
        # Always name the resolved set explicitly: the script's
        # defaults (a gev-core package installs core-only) are not
        # the raw command's legacy defaults.
        $Resolved = 'core'
        if ($WantRrg) { $Resolved += ',rrg' }
        if ($WantEditor) { $Resolved += ',editor' }
        # A successful managed install may still write notes to
        # stderr (a membership change reports the discarded
        # rollback generation there). Under ErrorActionPreference
        # Stop, PowerShell would turn that note into a terminating
        # NativeCommandError, so relax it for the call and judge
        # the result by the exit code alone.
        $prevPreference = $ErrorActionPreference
        $ErrorActionPreference = 'Continue'
        try {
            if ($TakeOver) {
                & (Join-Path $From 'gev.exe') --managed-install $Channel $BinDir $From $EditorArg $Resolved takeover
            } else {
                & (Join-Path $From 'gev.exe') --managed-install $Channel $BinDir $From $EditorArg $Resolved
            }
            $installCode = $LASTEXITCODE
        } finally {
            $ErrorActionPreference = $prevPreference
        }
        if ($installCode -ne 0) { throw 'managed installation failed' }
    } finally {
        if ($Work) { Remove-Item -LiteralPath $Work -Recurse -Force -ErrorAction SilentlyContinue }
    }

    # The gev-dev launcher (development channel only).
    if ($Channel -eq 'dev') {
        $cmdRoot = $ConfigRoot.Replace('%', '%%')
        $cmdBin = $BinDir.Replace('%', '%%')
        $launcher = @"
@echo off
rem gev-dev launcher (generated by install.ps1, A9.1a): runs the
rem development installation's gev with the development
rem configuration root.
set "GEV_CONFIG_DIR=$cmdRoot"
"$cmdBin\gev.exe" %*
"@
        Set-Content -Path (Join-Path $LauncherDir 'gev-dev.cmd') -Value $launcher -Encoding Ascii
    }

    # PATH: stable adds its bin dir; dev adds only the launcher dir.
    $PathDir = if ($Channel -eq 'dev') { $LauncherDir } else { $BinDir }
    $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    if (-not $NoPath -and ($userPath -split ';') -notcontains $PathDir) {
        [Environment]::SetEnvironmentVariable('Path', ($userPath.TrimEnd(';') + ';' + $PathDir), 'User')
        Write-Host "added $PathDir to your user PATH (new terminals will see it)"
    }
    Write-Host "installed gev $Version ($Channel)."
    if ($Channel -eq 'dev') {
        Write-Host 'Invoke the development installation as: gev-dev'
        Write-Host "Its configuration root is: $ConfigRoot"
    }
} finally {
    # Restore the caller's GEV_CONFIG_DIR exactly.
    if ($HadConfigDir) {
        $env:GEV_CONFIG_DIR = $SavedConfigDir
    } else {
        Remove-Item Env:GEV_CONFIG_DIR -ErrorAction SilentlyContinue
    }
}
