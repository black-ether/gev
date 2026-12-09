# gev local installer (A9.1a, follow-up hardened) — Windows
# (PowerShell 5.1 or 7).
#
#   install.ps1 [-Channel stable|dev] [-From DIR] [-InstallDir DIR]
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
    [switch]$NoPath
)
$ErrorActionPreference = 'Stop'

# TOML basic-string serialization for path values (literal
# string replace, backslash first; non-ASCII passes through as
# UTF-8, which TOML permits).
function ConvertTo-TomlString([string]$Value) {
    '"' + $Value.Replace('\', '\\').Replace('"', '\"') + '"'
}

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
            throw "the bundle fixes the source directory and channel ($PackageChannel)"
        }
        if ((Get-ReleaseField target) -cne $Triple -or (Get-ReleaseField kind) -cne 'bundle') {
            throw "expected a bundle for $Triple"
        }
        $Channel = $PackageChannel
        $From = Join-Path $PSScriptRoot 'bin'
        $Pkg = Join-Path $PSScriptRoot 'extensions\gev-editor'
        $Editor = Join-Path $Pkg $EditorFile
        if (-not (Test-Path -LiteralPath (Join-Path $Pkg 'extension.toml') -PathType Leaf)) {
            throw 'bundled editor manifest is missing'
        }
    } else {
        if (-not $Channel) { $Channel = 'stable' }
        if (-not $From) { $From = Join-Path $PSScriptRoot '..\..\target\release' }
        $Editor = Join-Path $From $EditorFile
    }
    foreach ($bin in (Join-Path $From 'gev.exe'), (Join-Path $From 'rrg.exe'), $Editor) {
        if (-not (Test-Path -LiteralPath $bin -PathType Leaf)) {
            throw "install.ps1: $bin not found"
        }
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

    $Work = ''
    try {
        # Local build staging. Release bundles already contain the editor package.
        if (-not $Pkg) {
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

        $GevBin = Join-Path $BinDir 'gev.exe'
        # Run gev against the channel's configuration root,
        # explicitly selected - never the ambient environment's.
        function Invoke-ChannelGev {
            $env:GEV_CONFIG_DIR = $ConfigRoot
            & $GevBin @args
            return $LASTEXITCODE
        }
        # Probe `ext list` for a given gev binary. stderr is
        # redirected to capture nothing but the listing; under
        # $ErrorActionPreference='Stop' a native command's stderr
        # would otherwise surface as a terminating
        # NativeCommandError in Windows PowerShell 5.1, so the
        # probe runs with preference lowered and restores it.
        function Get-ExtList([string]$Binary) {
            $env:GEV_CONFIG_DIR = $ConfigRoot
            $prev = $ErrorActionPreference
            $ErrorActionPreference = 'Continue'
            try { return (& $Binary ext list 2>$null) }
            finally { $ErrorActionPreference = $prev }
        }
        function Test-EditorRegistered {
            return [bool]((Get-ExtList $GevBin) -match '(?m)^gev-editor ')
        }

        # Back up the previous usable installation: binaries are
        # set aside by rename (.previous, same directory); the
        # registered editor package is copied into
        # .install-backup under the configuration root.
        $PrevBin = Join-Path $BinDir '.previous'
        $BackupDir = Join-Path $ConfigRoot '.install-backup'
        $PkgBackup = Join-Path $BackupDir 'editor-package'
        Remove-Item -Recurse -Force $PrevBin, $BackupDir -ErrorAction SilentlyContinue
        $HadPrevious = Test-Path $GevBin
        $HadPkgBackup = $false
        if ($HadPrevious) {
            New-Item -ItemType Directory -Force $PrevBin | Out-Null
            Move-Item $GevBin (Join-Path $PrevBin 'gev.exe')
            if (Test-Path (Join-Path $BinDir 'rrg.exe')) {
                Move-Item (Join-Path $BinDir 'rrg.exe') (Join-Path $PrevBin 'rrg.exe')
            }
            # Ask the OLD binary (now in .previous) about the registry.
            $oldList = Get-ExtList (Join-Path $PrevBin 'gev.exe')
            if ($oldList -match '(?m)^gev-editor ') {
                New-Item -ItemType Directory -Force $BackupDir | Out-Null
                Copy-Item -Recurse (Join-Path $ConfigRoot 'extensions\gev-editor\package') $PkgBackup
                $HadPkgBackup = $true
            }
        }
        function Restore-Previous {
            Write-Warning 'registration failed - restoring the previous installation'
            if ($HadPrevious) {
                Remove-Item $GevBin, (Join-Path $BinDir 'rrg.exe') -Force -ErrorAction SilentlyContinue
                Move-Item (Join-Path $PrevBin 'gev.exe') $GevBin
                if (Test-Path (Join-Path $PrevBin 'rrg.exe')) {
                    Move-Item (Join-Path $PrevBin 'rrg.exe') (Join-Path $BinDir 'rrg.exe')
                }
                if ($HadPkgBackup) {
                    # No stderr redirection here: under
                    # $ErrorActionPreference='Stop' a redirected
                    # native stderr can terminate the script
                    # (NativeCommandError) on this failure path.
                    Invoke-ChannelGev ext remove gev-editor | Out-Null
                    Invoke-ChannelGev ext install $PkgBackup --inherit-env | Out-Null
                }
            }
            Remove-Item -Recurse -Force $PrevBin, $BackupDir -ErrorAction SilentlyContinue
        }

        Copy-Item (Join-Path $From 'gev.exe') $GevBin -Force
        Copy-Item (Join-Path $From 'rrg.exe') (Join-Path $BinDir 'rrg.exe') -Force

        if (Test-EditorRegistered) {
            if ((Invoke-ChannelGev ext remove gev-editor) -ne 0) {
                Restore-Previous
                throw 'could not remove the previous editor registration; installation left as it was'
            }
        }
        if ((Invoke-ChannelGev ext install $Pkg --inherit-env) -ne 0) {
            Restore-Previous
            throw 'editor registration failed; no managed-installation manifest was written'
        }
        # Registration succeeded: drop the previous backup.
        Remove-Item -Recurse -Force $PrevBin, $BackupDir -ErrorAction SilentlyContinue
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

    # Managed-installation manifest - written LAST, only after
    # registration succeeded (the A9.2 updater contract).
    $installManifest = @"
# gev managed installation (A9.1a). Written by the installer only
# after a successful install; the A9.2 updater operates only on
# installations carrying this manifest, and rewrites it as the
# final step of an update.
channel = "$Channel"
version = "$Version"
target = "$Triple"
config_root = $(ConvertTo-TomlString $ConfigRoot)
files = ["gev.exe", "rrg.exe"]
editor_package = "gev-editor"
"@
    Set-Content -Path (Join-Path $BinDir 'gev-install.toml') -Value $installManifest -Encoding UTF8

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
