# Installer smoke test (A9.1a follow-up) - Windows.
# Exercises scripts\install\install.ps1 under a sandboxed HOME and
# LOCALAPPDATA: both channel installation orders, PATH layout
# (bare gev is stable; the dev channel exposes no gev.exe),
# GEV_CONFIG_DIR preservation in the calling session, explicit
# registration roots under a hostile ambient value, refresh
# preservation, and failed-registration behaviour.
#
# Prerequisite: release binaries in target\release (or $env:GEV_FROM).
# Run:  powershell -File scripts\install\smoke-test.ps1
$ErrorActionPreference = 'Stop'
$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$Install = Join-Path $ScriptDir 'install.ps1'
$From = if ($env:GEV_FROM) { $env:GEV_FROM } else { Join-Path $ScriptDir '..\..\target\release' }

$script:Failures = 0
function Check([string]$Desc, [bool]$Ok) {
    if ($Ok) { Write-Host "PASS $Desc" } else { Write-Host "FAIL $Desc"; $script:Failures++ }
}

function Run-Scenario([string]$Order) {
    $SB = Join-Path ([System.IO.Path]::GetTempPath()) ("gev-smoke-" + [System.Guid]::NewGuid().ToString('N'))
    $FakeHome = Join-Path $SB 'home'
    $FakeLocal = Join-Path $SB 'localappdata'
    New-Item -ItemType Directory -Force $FakeHome, $FakeLocal | Out-Null
    $oldHome = $env:HOME
    $oldLocal = $env:LOCALAPPDATA
    # Hostile ambient value: registration must ignore it, and the
    # installer must hand it back untouched.
    $env:GEV_CONFIG_DIR = Join-Path $SB 'ambient-junk'
    try {
        $env:HOME = $FakeHome
        $env:LOCALAPPDATA = $FakeLocal
        if ($Order -eq 'dev-first') {
            & $Install -NoPath -Channel dev -From $From | Out-Null
            & $Install -NoPath -Channel stable -From $From | Out-Null
        } else {
            & $Install -NoPath -Channel stable -From $From | Out-Null
            & $Install -NoPath -Channel dev -From $From | Out-Null
        }
        Check "$Order`: installer preserved ambient GEV_CONFIG_DIR" ($env:GEV_CONFIG_DIR -eq (Join-Path $SB 'ambient-junk'))

        $StableBin = Join-Path $FakeLocal 'gev\bin'
        $DevRoot = Join-Path $FakeLocal 'gev-dev'
        $DevBin = Join-Path $DevRoot 'bin'
        Check "$Order`: stable gev runs" ((& (Join-Path $StableBin 'gev.exe') --version) -match '^gev ')
        Check "$Order`: gev-dev launcher runs" ((& (Join-Path $DevBin 'gev-dev.cmd') --version) -match '^gev ')
        Check "$Order`: no dev gev.exe in the launcher dir" (-not (Test-Path (Join-Path $DevBin 'gev.exe')))
        Check "$Order`: dev binaries live in libexec" (Test-Path (Join-Path $DevRoot 'libexec\gev.exe'))
        Check "$Order`: stable manifest written" (Test-Path (Join-Path $StableBin 'gev-install.toml'))
        Check "$Order`: dev manifest written" (Test-Path (Join-Path $DevRoot 'libexec\gev-install.toml'))

        $env:GEV_CONFIG_DIR = Join-Path $FakeHome '.config\gev'
        $stableList = & (Join-Path $StableBin 'gev.exe') ext list
        Check "$Order`: stable registry has the editor" ([bool]($stableList -match '(?m)^gev-editor '))
        $devList = & (Join-Path $DevBin 'gev-dev.cmd') ext list
        Check "$Order`: dev registry has the editor" ([bool]($devList -match '(?m)^gev-editor '))
        Check "$Order`: ambient root got no registry" (-not (Test-Path (Join-Path $SB 'ambient-junk\extensions')))
        $env:GEV_CONFIG_DIR = Join-Path $SB 'ambient-junk'

        # Refresh preservation.
        $DataDir = Join-Path $FakeHome '.config\gev-dev\extension-data\gev-editor'
        New-Item -ItemType Directory -Force $DataDir | Out-Null
        Set-Content (Join-Path $DataDir 'marker.txt') 'keep'
        Set-Content (Join-Path $FakeHome '.config\gev-dev\ai.toml') '# marker'
        & $Install -NoPath -Channel dev -From $From | Out-Null
        Check "$Order`: refresh preserves extension data" ((Get-Content (Join-Path $DataDir 'marker.txt')) -eq 'keep')
        Check "$Order`: refresh preserves configuration" ((Get-Content (Join-Path $FakeHome '.config\gev-dev\ai.toml')) -eq '# marker')

        $DevRegistration = Join-Path $FakeHome '.config\gev-dev\extensions\gev-editor'
        $EditorPackage = Join-Path $SB 'editor-package'
        Copy-Item -Recurse (Join-Path $DevRegistration 'package') $EditorPackage
        $DevCommand = Join-Path $DevBin 'gev-dev.cmd'
        & $DevCommand ext remove gev-editor
        if ($LASTEXITCODE -ne 0) { throw 'could not remove the editor for the restricted fixture' }
        & $DevCommand ext install $EditorPackage
        if ($LASTEXITCODE -ne 0) { throw 'could not register the restricted fixture' }
        & $Install -NoPath -Channel dev -From $From | Out-Null
        Check "$Order`: refresh preserves restricted editor" (-not (Test-Path (Join-Path $DevRegistration '.inherit-environment')))
        & $DevCommand --rollback
        Check "$Order`: rollback restores retained images" ($LASTEXITCODE -eq 0)
        Check "$Order`: rollback preserves restricted editor" (-not (Test-Path (Join-Path $DevRegistration '.inherit-environment')))
        & $DevCommand ext remove gev-editor
        if ($LASTEXITCODE -ne 0) { throw 'could not remove the editor for the absent fixture' }
        & $Install -NoPath -Channel dev -From $From | Out-Null
        Check "$Order`: refresh preserves removed editor" (-not (Test-Path $DevRegistration))
        & $DevCommand --rollback
        Check "$Order`: rollback succeeds with the editor removed" ($LASTEXITCODE -eq 0)
        Check "$Order`: rollback preserves removed editor" (-not (Test-Path $DevRegistration))
        $Previous = @(Get-ChildItem (Join-Path $DevRoot 'libexec\backup') -Directory)
        Check "$Order`: only one previous native generation is retained" ($Previous.Count -eq 1 -and (Test-Path (Join-Path $Previous[0].FullName 'before\gev.exe')))

        # Failed registration: block the registry path with a file.
        $FailHome = Join-Path $SB 'fail-home'
        New-Item -ItemType Directory -Force (Join-Path $FailHome '.config\gev') | Out-Null
        New-Item -ItemType File (Join-Path $FailHome '.config\gev\extensions') | Out-Null
        $FailLocal = Join-Path $SB 'fail-localappdata'
        New-Item -ItemType Directory -Force $FailLocal | Out-Null
        $env:HOME = $FailHome
        $env:LOCALAPPDATA = $FailLocal
        $failed = $false
        try { & $Install -NoPath -Channel stable -From $From | Out-Null } catch { $failed = $true }
        Check "$Order`: blocked registration fails the install" $failed
        Check "$Order`: failed install writes no manifest" (-not (Test-Path (Join-Path $FailLocal 'gev\bin\gev-install.toml')))
        Check "$Order`: failed install left no partial registry" (-not (Test-Path (Join-Path $FailHome '.config\gev\extensions\gev-editor')))

        # Failed REFRESH: restore the scenario home, block the
        # stable registry, re-run. Previous binaries and the
        # manifest must survive untouched (rollback).
        $env:HOME = $FakeHome
        $env:LOCALAPPDATA = $FakeLocal
        $ManifestHash = (Get-FileHash (Join-Path $StableBin 'gev-install.toml')).Hash
        $GevHash = (Get-FileHash (Join-Path $StableBin 'gev.exe')).Hash
        Remove-Item -Recurse -Force (Join-Path $FakeHome '.config\gev\extensions')
        New-Item -ItemType File (Join-Path $FakeHome '.config\gev\extensions') | Out-Null
        $refreshFailed = $false
        try { & $Install -NoPath -Channel stable -From $From | Out-Null } catch { $refreshFailed = $true }
        Check "$Order`: blocked refresh fails the install" $refreshFailed
        Check "$Order`: rollback keeps the previous manifest" ((Get-FileHash (Join-Path $StableBin 'gev-install.toml')).Hash -eq $ManifestHash)
        Check "$Order`: rollback keeps the previous binary" ((Get-FileHash (Join-Path $StableBin 'gev.exe')).Hash -eq $GevHash)
        Check "$Order`: rolled-back gev still runs" ((& (Join-Path $StableBin 'gev.exe') --version) -match '^gev ')
    } finally {
        $env:HOME = $oldHome
        $env:LOCALAPPDATA = $oldLocal
        Remove-Item -Recurse -Force $SB -ErrorAction SilentlyContinue
    }
}

# Component sets (A9.3b): a core-only install is first-class,
# membership changes go through the installer, a plain refresh
# keeps the set, and rollback restores the previous set.
function Run-Components {
    $SB = Join-Path ([System.IO.Path]::GetTempPath()) ("gev-smoke-" + [System.Guid]::NewGuid().ToString('N'))
    $FakeHome = Join-Path $SB 'home'
    $FakeLocal = Join-Path $SB 'localappdata'
    New-Item -ItemType Directory -Force $FakeHome, $FakeLocal | Out-Null
    $oldHome = $env:HOME
    $oldLocal = $env:LOCALAPPDATA
    $env:GEV_CONFIG_DIR = Join-Path $SB 'ambient-junk'
    try {
        $env:HOME = $FakeHome
        $env:LOCALAPPDATA = $FakeLocal
        $Bin = Join-Path $FakeLocal 'gev\bin'
        $Reg = Join-Path $FakeHome '.config\gev\extensions\gev-editor'

        & $Install -NoPath -Channel stable -From $From -Components core | Out-Null
        Check 'components: core-only gev runs' ((& (Join-Path $Bin 'gev.exe') --version) -match '^gev ')
        Check 'components: core-only has no rrg' (-not (Test-Path (Join-Path $Bin 'rrg.exe')))
        Check 'components: core-only has no editor' (-not (Test-Path $Reg))
        $manifest = Get-Content -Raw (Join-Path $Bin 'gev-install.toml')
        Check 'components: core-only manifest lists only gev' ($manifest -match '(?m)^files = \["gev\.exe"\]')
        Check 'components: core-only manifest has no editor' ($manifest -match '(?m)^editor_package = ""')

        & $Install -NoPath -Channel stable -From $From | Out-Null
        Check 'components: refresh keeps core-only set' (-not (Test-Path (Join-Path $Bin 'rrg.exe')))

        & $Install -NoPath -Channel stable -From $From -Components core,rrg,editor | Out-Null
        Check 'components: addition installs rrg' (Test-Path (Join-Path $Bin 'rrg.exe'))
        $env:GEV_CONFIG_DIR = Join-Path $FakeHome '.config\gev'
        $list = & (Join-Path $Bin 'gev.exe') ext list
        Check 'components: addition registers the editor' ([bool]($list -match '(?m)^gev-editor '))
        $env:GEV_CONFIG_DIR = Join-Path $SB 'ambient-junk'

        & $Install -NoPath -Channel stable -From $From -Components core | Out-Null
        Check 'components: removal drops rrg' (-not (Test-Path (Join-Path $Bin 'rrg.exe')))
        Check 'components: removal unregisters the editor' (-not (Test-Path $Reg))
        & (Join-Path $Bin 'gev.exe') --rollback | Out-Null
        Check 'components: rollback restores the full set' ($LASTEXITCODE -eq 0)
        Check 'components: rolled-back rrg is back' (Test-Path (Join-Path $Bin 'rrg.exe'))
        $env:GEV_CONFIG_DIR = Join-Path $FakeHome '.config\gev'
        $list = & (Join-Path $Bin 'gev.exe') ext list
        Check 'components: rolled-back editor is back' ([bool]($list -match '(?m)^gev-editor '))
    } finally {
        $env:HOME = $oldHome
        $env:LOCALAPPDATA = $oldLocal
        Remove-Item -Recurse -Force $SB -ErrorAction SilentlyContinue
    }
}

Run-Scenario 'stable-first'
Run-Scenario 'dev-first'
Run-Components

if ($script:Failures -gt 0) {
    Write-Host "smoke-test: $script:Failures failure(s)"
    exit 1
}
Write-Host 'smoke-test: all checks passed'
