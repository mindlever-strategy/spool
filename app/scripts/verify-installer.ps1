# Build validation is not authorization to distribute. By default all three signatures must be valid.
[CmdletBinding()]
param([switch]$AllowUnsignedCandidate, [string]$PublisherThumbprint)

$ErrorActionPreference = 'Stop'
$app = Split-Path -Parent $PSScriptRoot
$version = (Get-Content -Raw -LiteralPath "$app/package.json" | ConvertFrom-Json).version
$config = Get-Content -Raw -LiteralPath "$app/src-tauri/tauri.conf.json" | ConvertFrom-Json
if ($version -ne $config.version) { throw 'Tauri and npm version mismatch.' }
$crate = Get-Content -Raw -LiteralPath "$app/src-tauri/Cargo.toml"
if ($crate -notmatch ('(?m)^version = "' + [regex]::Escape($version) + '"\s*$')) { throw 'Cargo version mismatch.' }
$target = Join-Path $app 'src-tauri/target'
if ($env:CARGO_TARGET_DIR) {
    if (![IO.Path]::IsPathRooted($env:CARGO_TARGET_DIR)) { throw 'Use an absolute CARGO_TARGET_DIR.' }
    $target = $env:CARGO_TARGET_DIR
}
$release = Join-Path $target 'release'
$installer = Join-Path $release "bundle/nsis/RecallOS_$($version)_x64-setup.exe"
$script = Get-Content -Raw -LiteralPath "$release/nsis/x64/installer.nsi"
if ($script -notmatch '(?im)^\s*File\s+.*recallos-mcp\.exe' -or $script -notmatch 'MAINBINARYSRCPATH') {
    throw 'NSIS must bundle both the application and the MCP helper.'
}
$setup = Get-Item -LiteralPath $installer
$files = @("$release/recallos.exe", "$release/recallos-mcp.exe", $installer)
foreach ($path in $files) {
    $item = Get-Item -LiteralPath $path
    if ($item.Length -eq 0 -or $item.LastWriteTimeUtc -gt $setup.LastWriteTimeUtc.AddSeconds(2)) {
        throw "Empty file or stale installer relative to $path"
    }
    $sig = Get-AuthenticodeSignature -LiteralPath $path
    if (!$AllowUnsignedCandidate) {
        if (!$PublisherThumbprint -or $sig.Status -ne 'Valid' -or !$sig.TimeStamperCertificate -or
            $sig.SignerCertificate.Thumbprint -ne $PublisherThumbprint) {
            throw "Release blocked. Expected timestamped signature from the specified publisher on $path"
        }
    }
    $hash = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash
    Write-Output "$hash  $($item.Name)  $($sig.Status)"
}
if ($AllowUnsignedCandidate) {
    Write-Warning 'Local/CI candidate only. No signature gate applied. Do not distribute.'
} else {
    $checksum = (Get-FileHash -LiteralPath $installer -Algorithm SHA256).Hash
    Set-Content -LiteralPath "$installer.sha256" -Encoding ascii -Value "$checksum  $($setup.Name)"
}
