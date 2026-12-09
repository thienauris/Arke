# Shared by install-standalone.ps1 and uninstall-standalone.ps1 (Windows PowerShell 5.1+). ASCII only on purpose.
#
# Environment (for the sandbox; set the first and the third together, or neither):
#   HD_STANDALONE_DIR  install and data folder (default %LOCALAPPDATA%\HyperDownload)
#   HD_BACKUP_ROOT     where backups go        (default D:\dev\backup)
#   HD_REG_ROOT        registry root standing in for HKCU:\Software

Set-StrictMode -Version 2.0
$ErrorActionPreference = 'Stop'

$HostName = 'com.gelenmedya.hyperdownload'
$BrowserKeys = @(
    'Google\Chrome\NativeMessagingHosts',
    'Microsoft\Edge\NativeMessagingHosts',
    'BraveSoftware\Brave-Browser\NativeMessagingHosts',
    'Chromium\NativeMessagingHosts',
    'Mozilla\NativeMessagingHosts'
)
# Key trees "hyperdownload.exe --register" writes that belong to HyperDownload alone.
$OwnTrees = @($BrowserKeys | ForEach-Object { "$_\$HostName" }) + @(
    'Classes\Applications\hyperdownload.exe',
    'Classes\HyperDownload.Torrent',
    'Classes\HyperDownload.Magnet',
    'HyperDownload'
)
# Values it writes into keys other programs share.
$SharedValues = @(
    @{ Key = 'RegisteredApplications'; Name = 'HyperDownload' },
    @{ Key = 'Classes\.torrent\OpenWithProgids'; Name = 'HyperDownload.Torrent' }
)
$MagnetTree = 'Classes\magnet'   # written only when nothing else handles magnet: links
$InstallFiles = @('hyperdownload.exe', 'host.json', 'native-host.json', 'native-host-firefox.json')

function Get-HdContext {
    $realDir = Join-Path $env:LOCALAPPDATA 'HyperDownload'
    $dir = $realDir
    if ($env:HD_STANDALONE_DIR) { $dir = $env:HD_STANDALONE_DIR }
    $dir = [IO.Path]::GetFullPath($dir).TrimEnd('\')
    $regRoot = 'HKCU:\Software'
    if ($env:HD_REG_ROOT) { $regRoot = $env:HD_REG_ROOT.TrimEnd('\') }
    $fakeDir = $dir -ine $realDir
    $fakeReg = $regRoot -ine 'HKCU:\Software'
    if ($fakeDir -ne $fakeReg) { throw 'for a sandbox set both HD_STANDALONE_DIR and HD_REG_ROOT, for the real install neither' }
    $backupRoot = 'D:\dev\backup'
    if ($env:HD_BACKUP_ROOT) { $backupRoot = $env:HD_BACKUP_ROOT }
    New-Object psobject -Property @{
        Dir        = $dir
        Exe        = Join-Path $dir 'hyperdownload.exe'
        Tools      = Join-Path $dir 'tools'
        RegRoot    = $regRoot
        BackupRoot = $backupRoot
        Sandbox    = $fakeDir
    }
}

# No BOM: the Go program and the browsers cannot read JSON that starts with one.
function Write-HdJson([string]$Path, $Value) {
    [IO.File]::WriteAllText($Path, ($Value | ConvertTo-Json -Depth 6), (New-Object Text.UTF8Encoding($false)))
}

function Read-HdJson([string]$Path) {
    if (-not $Path -or -not (Test-Path -LiteralPath $Path -PathType Leaf)) { return $null }
    try { [IO.File]::ReadAllText($Path) | ConvertFrom-Json } catch { $null }
}

# $null when the key or the value is not there.
function Get-HdValue([string]$Key, [string]$Name) {
    if (-not (Test-Path -LiteralPath $Key)) { return $null }
    $item = Get-Item -LiteralPath $Key
    if ($item.GetValueNames() -notcontains $Name) { return $null }
    $v = $item.GetValue($Name)
    if ($null -eq $v) { return '' }
    $v
}

function Invoke-HdReg([string[]]$Arguments) {
    $line = ($Arguments | ForEach-Object { '"' + $_ + '"' }) -join ' '
    $p = Start-Process -FilePath "$env:SystemRoot\System32\reg.exe" -ArgumentList $line -WindowStyle Hidden -Wait -PassThru
    if ($p.ExitCode -ne 0) { throw "reg.exe $line failed ($($p.ExitCode))" }
}

# Saves what --register may overwrite; returns the record uninstall reads.
function Backup-HdRegistry($Ctx, [string]$Backup) {
    $trees = @()
    $n = 0
    foreach ($rel in ($OwnTrees + $MagnetTree)) {
        $n++
        $file = $null
        $path = "$($Ctx.RegRoot)\$rel"
        if (Test-Path -LiteralPath $path) {
            $file = "key$n.reg"
            Invoke-HdReg @('export', ($path -replace '^HKCU:', 'HKCU'), (Join-Path $Backup $file), '/y')
        }
        $trees += @{ key = $rel; file = $file }
    }
    $values = @()
    foreach ($v in $SharedValues) {
        $old = Get-HdValue "$($Ctx.RegRoot)\$($v.Key)" $v.Name
        $values += @{ key = $v.Key; name = $v.Name; existed = ($null -ne $old); value = [string]$old }
    }
    @{ trees = $trees; values = $values }
}

function Restore-HdRegistry($Ctx, [string]$Backup, $Saved) {
    foreach ($t in $Saved.trees) {
        $path = "$($Ctx.RegRoot)\$($t.key)"
        if ($t.key -eq $MagnetTree) {
            # leave a magnet: handler alone unless it is the program installed here
            $cmd = Get-HdValue "$path\shell\open\command" ''
            if (-not $cmd -or $cmd.ToLowerInvariant().IndexOf($Ctx.Exe.ToLowerInvariant()) -lt 0) { continue }
        }
        if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path -Recurse -Force -Confirm:$false }
        if ($t.file) { Invoke-HdReg @('import', (Join-Path $Backup $t.file)) }
    }
    foreach ($v in $Saved.values) {
        $path = "$($Ctx.RegRoot)\$($v.key)"
        if (-not (Test-Path -LiteralPath $path)) { continue }
        if (-not $v.existed) {
            Remove-ItemProperty -LiteralPath $path -Name $v.name -ErrorAction SilentlyContinue -Confirm:$false
        } elseif ($v.key -eq 'RegisteredApplications') {
            Set-ItemProperty -LiteralPath $path -Name $v.name -Value $v.value
        }
    }
}

# The target of a junction, or $null for a plain folder.
function Get-HdLinkTarget([string]$Path) {
    $item = Get-Item -LiteralPath $Path -Force
    if (-not ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) { return $null }
    [string](@($item.Target)[0])
}

# Removes a junction itself, never what it points to.
function Remove-HdLink([string]$Path) {
    if (-not (Get-HdLinkTarget $Path)) { throw "not a link, left alone: $Path" }
    [IO.Directory]::Delete($Path, $false)
}
