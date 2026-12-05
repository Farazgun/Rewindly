$ErrorActionPreference = 'Stop'
$workspaceDir = Split-Path -Parent $PSScriptRoot
$application = Join-Path $workspaceDir 'target\release\rewindly.exe'
$wix = Join-Path $workspaceDir 'target\wix'
if (-not (Test-Path (Join-Path $wix 'candle.exe'))) { throw 'WiX 3 binaries required in target/wix' }
$stage = Join-Path $workspaceDir 'target\release-packages'
New-Item -ItemType Directory -Force -Path (Join-Path $stage 'Portable'),(Join-Path $stage 'Setup') | Out-Null
$portableReady = $true
try { Copy-Item -LiteralPath $application -Destination (Join-Path $stage 'Portable\rewindly.exe') -Force }
catch { $portableReady = $false; Write-Warning "Portable is in use; the new EXE remains at $application" }
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'Portable_README.txt') -Destination (Join-Path $stage 'Portable\README.txt') -Force
foreach ($kind in @('Portable','Setup')) {
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'License.txt') -Destination (Join-Path $stage "$kind\Rewindly-Terms.txt") -Force
    Copy-Item -LiteralPath (Join-Path $workspaceDir 'vendor\ffmpeg\LICENSE.txt') -Destination (Join-Path $stage "$kind\FFmpeg-LICENSE.txt") -Force
    Copy-Item -LiteralPath (Join-Path $workspaceDir 'vendor\ffmpeg\README.txt') -Destination (Join-Path $stage "$kind\FFmpeg-BUILD.txt") -Force
}
& (Join-Path $wix 'candle.exe') -nologo -arch x64 "-dSourceDir=$workspaceDir" -out (Join-Path $stage 'Rewindly.wixobj') (Join-Path $PSScriptRoot 'Rewindly.wxs')
if ($LASTEXITCODE -ne 0) { throw 'WiX compile failed' }
& (Join-Path $wix 'light.exe') -nologo -sval -ext (Join-Path $wix 'WixUIExtension.dll') -out (Join-Path $stage 'Setup\Rewindly.msi') (Join-Path $stage 'Rewindly.wixobj')
if ($LASTEXITCODE -ne 0) { throw 'MSI link failed' }
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'Setup_README.txt') -Destination (Join-Path $stage 'Setup\README.txt') -Force
foreach ($kind in @('Setup','Portable')) {
    if ($kind -eq 'Portable' -and -not $portableReady) { continue }
    $dest=Join-Path $workspaceDir ('Releases\'+$kind)
    New-Item -ItemType Directory -Force -Path $dest | Out-Null
    $files = if ($kind -eq 'Portable') { @('rewindly.exe','README.txt') } else { @('Rewindly.msi','README.txt') }
    $files += @('Rewindly-Terms.txt','FFmpeg-LICENSE.txt','FFmpeg-BUILD.txt')
    foreach ($name in $files) {
        $source = Join-Path (Join-Path $stage $kind) $name
        $destination = Join-Path $dest $name
        if ($name -eq 'rewindly.exe' -and (Test-Path -LiteralPath $destination) -and
            (Get-FileHash -LiteralPath $source).Hash -eq (Get-FileHash -LiteralPath $destination).Hash) { continue }
        Copy-Item -LiteralPath $source -Destination $destination -Force
    }
}
Write-Output ('MSI built. Latest standalone EXE: ' + $application)
