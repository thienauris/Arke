<#
.SYNOPSIS
Undoes install-standalone.ps1: puts the browser registration, program files and tools link back as they were.
.DESCRIPTION
Without -Backup the newest backup of this install folder is used; after installing more than once, undo the newest first.
Download lists (jobs.json, seeding.json, torrent\) and downloaded files are never touched, and no process is stopped.
#>
[CmdletBinding(SupportsShouldProcess = $true)]
param([string]$Backup)

. (Join-Path $PSScriptRoot 'common.ps1')

$ctx = Get-HdContext
if ($ctx.Sandbox) { Write-Host "SANDBOX: $($ctx.Dir)  registry $($ctx.RegRoot)" } else { Write-Host "REAL INSTALL: $($ctx.Dir)" }

if (-not $Backup) {
    $Backup = Get-ChildItem -LiteralPath $ctx.BackupRoot -Directory | Sort-Object Name -Descending |
        Where-Object { $m = Read-HdJson (Join-Path $_.FullName 'hd-standalone-backup.json'); $m -and $m.dir -ieq $ctx.Dir } |
        Select-Object -First 1 -ExpandProperty FullName
    if (-not $Backup) { throw "no backup of $($ctx.Dir) under $($ctx.BackupRoot)" }
}
$Backup = (Resolve-Path -LiteralPath $Backup).ProviderPath
$meta = Read-HdJson (Join-Path $Backup 'hd-standalone-backup.json')
if (-not $meta) { throw "not a backup folder: $Backup" }
if ($meta.dir -ine $ctx.Dir -or $meta.regRoot -ine $ctx.RegRoot) { throw "this backup belongs to $($meta.dir) / $($meta.regRoot)" }
Write-Host "backup    $Backup"
if (-not $PSCmdlet.ShouldProcess($ctx.Dir, "restore from $Backup")) { return }

Restore-HdRegistry $ctx $Backup $meta.registry

foreach ($name in $InstallFiles) {
    $p = Join-Path $ctx.Dir $name
    if (Test-Path -LiteralPath $p) {
        try {
            if ($name -eq 'hyperdownload.exe') {
                # moved aside first: a running copy cannot be deleted
                $aside = "$p.removed-$(Get-Date -Format 'yyyyMMdd-HHmmss-fff')"
                Move-Item -LiteralPath $p -Destination $aside
                Remove-Item -LiteralPath $aside -Force -Confirm:$false
            } else { Remove-Item -LiteralPath $p -Force -Confirm:$false }
        } catch { Write-Warning "still in use, left on disk: $name ($($_.Exception.Message))" }
    }
    if (@($meta.files) -contains $name) { Copy-Item -LiteralPath (Join-Path $Backup "files\$name") -Destination $p -Force }
}

if ($meta.tools -eq 'linked') {
    if (Test-Path -LiteralPath $ctx.Tools) { Remove-HdLink $ctx.Tools }
    if ($meta.toolsOldTarget) { New-Item -ItemType Junction -Path $ctx.Tools -Target $meta.toolsOldTarget | Out-Null }
    elseif ($meta.toolsMovedTo) { Move-Item -LiteralPath $meta.toolsMovedTo -Destination $ctx.Tools }
}
Write-Host 'restored. Restart the browser.'
