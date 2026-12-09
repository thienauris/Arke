<#
.SYNOPSIS
Installs HyperDownload on its own, without rustyfiles, for the current user.
.DESCRIPTION
Copies the program to %LOCALAPPDATA%\HyperDownload, links its "tools" folder to the ffmpeg folder, and runs
"hyperdownload.exe --register" so Chrome, Edge and the other browsers start this copy. The old registry keys and files are
saved to D:\dev\backup\<time> first; uninstall-standalone.ps1 puts them back. No running process is stopped, and the
rustyfiles copy and its download lists are not touched.
.EXAMPLE
powershell -NoProfile -ExecutionPolicy Bypass -File install-standalone.ps1 -WhatIf
#>
[CmdletBinding(SupportsShouldProcess = $true)]
param(
    [string]$Source = 'D:\dev\hyperdownload-go\dist\hyperdownload.exe',
    [string]$ToolsTarget = 'D:\dev\hd-tools',
    [string]$Downloads   # default: what is configured now, else %USERPROFILE%\Downloads
)

. (Join-Path $PSScriptRoot 'common.ps1')

$ctx = Get-HdContext
if ($ctx.Sandbox) { Write-Host "SANDBOX: $($ctx.Dir)  registry $($ctx.RegRoot)" } else { Write-Host "REAL INSTALL: $($ctx.Dir)" }

# --- checks: nothing is changed before all of them pass ---
if (-not (Test-Path -LiteralPath $Source -PathType Leaf)) { throw "program not found: $Source" }
$Source = (Resolve-Path -LiteralPath $Source).ProviderPath
if (-not $ctx.Sandbox) {
    $product = (Get-Item -LiteralPath $Source).VersionInfo.ProductName
    if ($product -ne 'HyperDownload') { throw "not a HyperDownload program (ProductName '$product'): $Source" }
}
if (-not (Test-Path -LiteralPath (Join-Path $ToolsTarget 'ffmpeg.exe'))) { throw "no ffmpeg.exe in $ToolsTarget" }
$ToolsTarget = (Resolve-Path -LiteralPath $ToolsTarget).ProviderPath.TrimEnd('\')

# what the browsers start now: its download folder and extension IDs are carried over
$oldManifestPath = Get-HdValue "$($ctx.RegRoot)\Google\Chrome\NativeMessagingHosts\$HostName" ''
$oldManifest = Read-HdJson $oldManifestPath
if (-not $Downloads) {
    $places = @((Join-Path $ctx.Dir 'host.json'))
    if ($oldManifestPath) { $places += Join-Path (Split-Path -Parent $oldManifestPath) 'host.json' }
    foreach ($p in $places) {
        $h = Read-HdJson $p
        if ($h -and $h.PSObject.Properties['downloads'] -and $h.downloads) { $Downloads = $h.downloads; break }
    }
}
if (-not $Downloads) { $Downloads = Join-Path $env:USERPROFILE 'Downloads' }

Write-Host "program   $Source"
Write-Host "downloads $Downloads"
Write-Host "tools     $ToolsTarget"
if (-not $PSCmdlet.ShouldProcess($ctx.Dir, 'install HyperDownload and register it with the browsers')) { return }

# --- backup ---
$backup = Join-Path $ctx.BackupRoot (Get-Date -Format 'yyyyMMdd-HHmmss')
if (Test-Path -LiteralPath $backup) { throw "backup folder already exists: $backup (try again in a second)" }
New-Item -ItemType Directory -Force (Join-Path $backup 'files') | Out-Null
$had = @()
foreach ($name in $InstallFiles) {
    $p = Join-Path $ctx.Dir $name
    if (Test-Path -LiteralPath $p) { Copy-Item -LiteralPath $p -Destination (Join-Path $backup "files\$name"); $had += $name }
}
$registry = Backup-HdRegistry $ctx $backup
$meta = @{
    dir = $ctx.Dir; regRoot = $ctx.RegRoot; files = $had; registry = $registry
    tools = 'kept'; toolsOldTarget = $null; toolsMovedTo = $null
}
$metaPath = Join-Path $backup 'hd-standalone-backup.json'
Write-HdJson $metaPath $meta
Write-Host "backup    $backup"
$undo = "powershell -NoProfile -ExecutionPolicy Bypass -File `"$(Join-Path $PSScriptRoot 'uninstall-standalone.ps1')`" -Backup `"$backup`""
Write-Host "undo with $undo"

# --- program ---
New-Item -ItemType Directory -Force $ctx.Dir | Out-Null
if (Test-Path -LiteralPath $ctx.Exe) {
    # renamed, not overwritten: a running copy keeps its file
    Move-Item -LiteralPath $ctx.Exe -Destination "$($ctx.Exe).old-$(Split-Path -Leaf $backup)"
}
Copy-Item -LiteralPath $Source -Destination $ctx.Exe
Write-HdJson (Join-Path $ctx.Dir 'host.json') @{ data = $ctx.Dir; downloads = $Downloads }

# --- tools junction ---
$link = $true
if (Test-Path -LiteralPath $ctx.Tools) {
    $target = Get-HdLinkTarget $ctx.Tools
    if ($target -and $target.TrimEnd('\') -ieq $ToolsTarget) { $link = $false }
    elseif ($target) { $meta.toolsOldTarget = $target; Remove-HdLink $ctx.Tools }
    else {
        $meta.toolsMovedTo = "$($ctx.Tools).old-$(Split-Path -Leaf $backup)"
        Move-Item -LiteralPath $ctx.Tools -Destination $meta.toolsMovedTo
    }
}
if ($link) {
    New-Item -ItemType Junction -Path $ctx.Tools -Target $ToolsTarget | Out-Null
    $meta.tools = 'linked'
}
Write-HdJson $metaPath $meta

# --- register ---
if ($ctx.Sandbox) {
    # the program always writes the real HKCU, so the sandbox writes the browser keys itself
    $chrome = Join-Path $ctx.Dir 'native-host.json'
    $firefox = Join-Path $ctx.Dir 'native-host-firefox.json'
    Write-HdJson $chrome @{ name = $HostName; path = $ctx.Exe; type = 'stdio'; allowed_origins = @('chrome-extension://sandbox/') }
    Write-HdJson $firefox @{ name = $HostName; path = $ctx.Exe; type = 'stdio' }
    foreach ($k in $BrowserKeys) {
        $path = "$($ctx.RegRoot)\$k\$HostName"
        if (-not (Test-Path -LiteralPath $path)) { New-Item -Path $path -Force | Out-Null }
        $value = $chrome
        if ($k -like 'Mozilla*') { $value = $firefox }
        Set-Item -LiteralPath $path -Value $value
    }
} else {
    $p = Start-Process -FilePath $ctx.Exe -ArgumentList '--register' -Wait -PassThru
    if ($p.ExitCode -ne 0) { throw "--register failed ($($p.ExitCode)); undo with: $undo" }
}

# extension IDs the old manifest allowed stay allowed
$newManifestPath = Join-Path $ctx.Dir 'native-host.json'
$new = Read-HdJson $newManifestPath
if (-not $new) { throw "no browser manifest was written: $newManifestPath; undo with: $undo" }
if ($oldManifest -and $oldManifest.PSObject.Properties['allowed_origins']) {
    $new.allowed_origins = @(@($new.allowed_origins) + @($oldManifest.allowed_origins) | Select-Object -Unique)
    Write-HdJson $newManifestPath $new
}

foreach ($k in $BrowserKeys) {
    $value = Get-HdValue "$($ctx.RegRoot)\$k\$HostName" ''
    if (-not $value -or (Split-Path -Parent $value) -ine $ctx.Dir) { Write-Warning "$k does not point at this install: $value" }
}
Write-Host "installed. Restart the browser so it starts the new copy."
Write-Host "undo with $undo"
