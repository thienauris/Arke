# Install, install again, then undo both, in a temporary folder and a scratch registry key. Never touches the real install.
param([string]$Work = (Join-Path $env:TEMP "hd-standalone-test-$PID"))

Set-StrictMode -Version 2.0
$ErrorActionPreference = 'Stop'

function Assert-Hd($Condition, [string]$What) {
    if (-not $Condition) { throw "FAILED: $What" }
    Write-Host "ok  $What"
}

$reg = "HKCU:\Software\HDStandaloneTest-$PID"
$saved = @($env:HD_STANDALONE_DIR, $env:HD_BACKUP_ROOT, $env:HD_REG_ROOT)
try {
    $Work = [IO.Path]::GetFullPath($Work)
    $env:HD_STANDALONE_DIR = Join-Path $Work 'install'
    $env:HD_BACKUP_ROOT = Join-Path $Work 'backup'
    $env:HD_REG_ROOT = $reg
    $old = Join-Path $Work 'rustyfiles'
    $tools = Join-Path $Work 'hd-tools'
    New-Item -ItemType Directory -Force $old, $tools | Out-Null
    Set-Content -LiteralPath (Join-Path $tools 'ffmpeg.exe') -Value 'fake'
    $source = Join-Path $Work 'new.exe'
    Set-Content -LiteralPath $source -Value 'fake program'
    Set-Content -LiteralPath (Join-Path $old 'host.json') -Value '{"downloads":"C:\\somewhere"}' -Encoding ASCII
    $oldManifest = Join-Path $old 'native-host.json'
    Set-Content -LiteralPath $oldManifest -Value '{"allowed_origins":["chrome-extension://mine/"]}' -Encoding ASCII
    $chrome = "$reg\Google\Chrome\NativeMessagingHosts\com.gelenmedya.hyperdownload"
    $edge = "$reg\Microsoft\Edge\NativeMessagingHosts\com.gelenmedya.hyperdownload"
    New-Item -Path $chrome -Force | Out-Null
    Set-Item -LiteralPath $chrome -Value $oldManifest
    New-Item -Path "$reg\RegisteredApplications" -Force | Out-Null
    Set-ItemProperty -LiteralPath "$reg\RegisteredApplications" -Name 'Other' -Value 'keep'

    $install = Join-Path $PSScriptRoot 'install-standalone.ps1'
    $uninstall = Join-Path $PSScriptRoot 'uninstall-standalone.ps1'
    $dir = $env:HD_STANDALONE_DIR

    & $install -Source $source -ToolsTarget $tools -WhatIf
    Assert-Hd (-not (Test-Path -LiteralPath $dir)) '-WhatIf changes nothing'

    & $install -Source $source -ToolsTarget $tools
    Assert-Hd (Test-Path -LiteralPath (Join-Path $dir 'hyperdownload.exe')) 'program copied'
    Assert-Hd (Test-Path -LiteralPath (Join-Path $dir 'tools\ffmpeg.exe')) 'tools linked'
    Assert-Hd ((Get-Item -LiteralPath $chrome).GetValue('') -eq (Join-Path $dir 'native-host.json')) 'Chrome points at the install'
    $hostBytes = [IO.File]::ReadAllBytes((Join-Path $dir 'host.json'))
    Assert-Hd ($hostBytes[0] -eq [byte][char]'{') 'host.json has no BOM'
    $h = [IO.File]::ReadAllText((Join-Path $dir 'host.json')) | ConvertFrom-Json
    Assert-Hd ($h.downloads -eq 'C:\somewhere') 'download folder carried over'
    $m = [IO.File]::ReadAllText((Join-Path $dir 'native-host.json')) | ConvertFrom-Json
    Assert-Hd (@($m.allowed_origins) -contains 'chrome-extension://mine/') 'extension ID carried over'

    Start-Sleep -Milliseconds 1100
    & $install -Source $source -ToolsTarget $tools
    Assert-Hd (Test-Path -LiteralPath (Join-Path $dir 'tools\ffmpeg.exe')) 'second install keeps the link'

    & $uninstall
    Assert-Hd (Test-Path -LiteralPath (Join-Path $dir 'hyperdownload.exe')) 'first undo leaves the first install'
    $first = Get-ChildItem -LiteralPath $env:HD_BACKUP_ROOT -Directory | Sort-Object Name | Select-Object -First 1
    & $uninstall -Backup $first.FullName
    Assert-Hd ((Get-Item -LiteralPath $chrome).GetValue('') -eq $oldManifest) 'Chrome key is back'
    Assert-Hd (-not (Test-Path -LiteralPath $edge)) 'Edge key that did not exist is gone'
    Assert-Hd ((Get-ItemProperty -LiteralPath "$reg\RegisteredApplications").Other -eq 'keep') 'other programs left alone'
    Assert-Hd (-not (Test-Path -LiteralPath (Join-Path $dir 'hyperdownload.exe'))) 'program removed'
    Assert-Hd (-not (Test-Path -LiteralPath (Join-Path $dir 'tools'))) 'link removed'
    Assert-Hd (Test-Path -LiteralPath (Join-Path $tools 'ffmpeg.exe')) 'link target untouched'
    Write-Host 'all sandbox checks passed'
} finally {
    $env:HD_STANDALONE_DIR, $env:HD_BACKUP_ROOT, $env:HD_REG_ROOT = $saved
    if (Test-Path -LiteralPath $reg) { Remove-Item -LiteralPath $reg -Recurse -Force -Confirm:$false }
}
