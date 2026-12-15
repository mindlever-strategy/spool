# For disposable GitHub-hosted Windows runners only. Never run against a personal profile.
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or !$IsWindows) {
    throw 'This test requires a disposable GitHub-hosted Windows runner.'
}
$version = (Get-Content "$PSScriptRoot/../package.json" -Raw | ConvertFrom-Json).version
$release = (Resolve-Path "$PSScriptRoot/../src-tauri/target/release").Path
$setup = Join-Path $release "bundle/nsis/RecallOS_$($version)_x64-setup.exe"
$install = Join-Path $env:LOCALAPPDATA 'RecallOS'
$data = Join-Path $env:APPDATA 'com.recallos.app'
$key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\RecallOS'
$link = Join-Path ([Environment]::GetFolderPath('Programs')) 'RecallOS.lnk'
$desktop = Join-Path ([Environment]::GetFolderPath('DesktopDirectory')) 'RecallOS.lnk'
$exe = Join-Path $install 'recallos.exe'
$helper = Join-Path $install 'recallos-mcp.exe'
$db = Join-Path $data 'recallos.db'
foreach ($path in @($install, $data, $key, $link, $desktop, 'HKCU:\Software\recallos\RecallOS')) {
    if (Test-Path -LiteralPath $path) { throw "Expected a clean profile. Found $path" }
}

function Invoke-SilentSetup([string]$Path) {
    $proc = Start-Process -FilePath $Path -ArgumentList '/S' -WindowStyle Hidden -PassThru -Wait
    if ($proc.ExitCode -ne 0) { throw "Setup exited with $($proc.ExitCode)" }
}

function Test-InstalledApp {
    if ((Get-ItemPropertyValue -LiteralPath $key -Name DisplayVersion) -ne $version) {
        throw 'Unexpected registered version.'
    }
    # Tauri patches the bundle marker during NSIS packaging, then restores
    # the build output. Require exactly that change and compare every byte.
    $compare = @'
from pathlib import Path
import sys

release, install = map(Path, sys.argv[1:])
original = (release / "recallos.exe").read_bytes()
marker = b"__TAURI_BUNDLE_TYPE_VAR_UNK"
if original.count(marker) != 1:
    raise SystemExit("Expected one Tauri bundle marker")
expected = original.replace(marker, b"__TAURI_BUNDLE_TYPE_VAR_NSS")
if expected != (install / "recallos.exe").read_bytes():
    raise SystemExit("Unexpected bytes in installed NSIS app")
'@
    python -c $compare $release $install
    if ($LASTEXITCODE) { throw 'Installed application check failed.' }
    if ((Get-FileHash $helper).Hash -ne (Get-FileHash "$release\recallos-mcp.exe").Hash) {
        throw 'Installed helper differs from the build.'
    }
    foreach ($shortcut in @($link,$desktop)) {
        if (!(Test-Path -LiteralPath $shortcut)) { throw "Missing shortcut $shortcut" }
        $shell = New-Object -ComObject WScript.Shell
        if ($shell.CreateShortcut($shortcut).TargetPath -ne $exe) { throw 'Wrong shortcut target.' }
    }
    Write-Output 'Version, shortcuts and both executable contents verified.'
    # Launch outside the source tree. Keep only the PID started by this test.
    $app = Start-Process -FilePath $exe -WorkingDirectory $env:RUNNER_TEMP -WindowStyle Hidden -PassThru
    try {
        $ready = $false
        for ($attempt=0; $attempt -lt 45; $attempt++) {
            Start-Sleep -Seconds 1
            if ($app.HasExited) { throw "Premature exit $($app.ExitCode)" }
            if ((Test-Path -LiteralPath $db) -and (Get-CimInstance Win32_Process -Filter "ParentProcessId=$($app.Id) AND Name='msedgewebview2.exe'")) {
                $ready = $true
                break
            }
        }
        if (!$ready) { throw 'Database or WebView2 child missing.' }
        # A default install must not expose notes to an unpaired client.
        $probe = Start-Process -FilePath $helper -WindowStyle Hidden -PassThru -RedirectStandardError "$env:RUNNER_TEMP\bridge-stderr.txt"
        if (!$probe.WaitForExit(15000) -or $probe.ExitCode -eq 0) { throw 'Unpaired helper did not fail closed.' }
        if ((Get-Content "$env:RUNNER_TEMP\bridge-stderr.txt" -Raw) -notmatch 'AI app access is off') {
            throw 'Expected the memory service to be off on first launch.'
        }
        if ($app.HasExited) { throw 'App exited during helper check.' }
        python -c "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); assert c.execute('pragma integrity_check').fetchone()==('ok',); assert c.execute('select count(*) from mcp_grants').fetchone()==(0,); assert c.execute('select count(*) from items').fetchone()==(0,)" $db
        if ($LASTEXITCODE) { throw 'Library integrity or privacy check failed.' }
        Write-Output 'App, WebView2, SQLite integrity and default-off helper verified.'
    } finally {
        if (!$app.HasExited) { $app.Kill(); $app.WaitForExit() }
    }
}

foreach ($cycle in 1,2) {
    Write-Output "Installation cycle $cycle"
    Invoke-SilentSetup $setup
    Test-InstalledApp
    Invoke-SilentSetup "$install\uninstall.exe"
    foreach ($path in @($exe,$helper,$key,$link,$desktop)) {
        if (Test-Path -LiteralPath $path) { throw "Left behind after uninstall: $path" }
    }
    if (!(Test-Path -LiteralPath $db)) { throw 'Default uninstall removed the library.' }
    Write-Output 'Default uninstall removed the application and retained its library.'
}
