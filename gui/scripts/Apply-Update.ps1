# Обновление установленной программы. Скрипт встроен в клиент и запускается из downloads\update.
# -Prepare: распаковать и проверить пакет. -Apply: после выхода клиента заменить файлы программы.
param(
    [Parameter(Mandatory = $true)][string]$Root,
    [switch]$Prepare,
    [switch]$Apply,
    [string]$Package = '',
    [string]$Version = '',
    [int]$WaitPid = 0,
    [switch]$NoLaunch
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$Root = [IO.Path]::GetFullPath($Root).TrimEnd('\')
$Work = Join-Path $Root 'downloads\update'
$Stage = Join-Path $Work 'stage'
$Backup = Join-Path $Work 'backup'
$Ready = Join-Path $Work 'ready.json'
$Result = Join-Path $Root 'config\update-result.json'
$Utf8 = New-Object System.Text.UTF8Encoding($false)

function Write-Json([string]$Path, $Object) {
    [IO.Directory]::CreateDirectory((Split-Path -Parent $Path)) | Out-Null
    [IO.File]::WriteAllText($Path, (ConvertTo-Json -InputObject $Object -Compress), $Utf8)
}

function Get-Sha([string]$Path) {
    $sha = [Security.Cryptography.SHA256]::Create()
    $s = [IO.File]::OpenRead($Path)
    try { return ([BitConverter]::ToString($sha.ComputeHash($s)) -replace '-', '').ToLowerInvariant() }
    finally { $s.Dispose(); $sha.Dispose() }
}

function Remove-Dir([string]$Path) {
    if ([IO.Directory]::Exists($Path)) { [IO.Directory]::Delete($Path, $true) }
}

function Stop-With([string]$Code, [string]$Detail = '') { throw "$Code|$Detail" }

# Данные пользователя, модели и скачанные компоненты обновление не трогает.
$Protected = '^((models|runtime|memory|secure|skills|documents|reports|artifacts|openjarvis-home|logs|downloads|vendor|\.venv[^/]*|\.git)(/|$)|gui/dist/[^/]+\.json$)'

function Test-RelPath([string]$Rel) {
    if (-not $Rel -or $Rel -match '[\\:*?"<>|]' -or $Rel.StartsWith('/')) { return $false }
    foreach ($part in $Rel.Split('/')) {
        if (-not $part -or $part -match '[. ]$' -or $part -match '^(con|prn|aux|nul|com\d|lpt\d)(\.|$)') { return $false }
    }
    return $Rel -notmatch $Protected
}

function Get-Full([string]$Base, [string]$Rel) { Join-Path $Base ($Rel -replace '/', '\') }

function Read-Sums([string]$Base, [switch]$Lenient) {
    $file = Join-Path $Base 'SHA256SUMS.txt'
    if (-not [IO.File]::Exists($file)) { Stop-With 'package' 'SHA256SUMS.txt' }
    $map = [ordered]@{}
    foreach ($line in [IO.File]::ReadAllLines($file, $Utf8)) {
        if (-not $line.Trim()) { continue }
        if ($line -notmatch '^([0-9a-fA-F]{64})  (.+)$') { Stop-With 'package' 'SHA256SUMS.txt' }
        $hash = $Matches[1].ToLowerInvariant(); $rel = $Matches[2]
        if (-not (Test-RelPath $rel)) { if ($Lenient) { continue }; Stop-With 'path' $rel }
        $map[$rel] = $hash
    }
    return $map
}

function Test-Staged {
    $map = Read-Sums $Stage
    foreach ($need in 'gui/dist/elfin.exe', 'manifest.json', 'src/jarvis_local/__init__.py', 'scripts/common.ps1') {
        if (-not $map.Contains($need)) { Stop-With 'package' $need }
    }
    foreach ($rel in $map.Keys) {
        $full = Get-Full $Stage $rel
        if (-not [IO.File]::Exists($full)) { Stop-With 'package' $rel }
        if ((Get-Sha $full) -ne $map[$rel]) { Stop-With 'hash' $rel }
    }
    $init = [IO.File]::ReadAllText((Get-Full $Stage 'src/jarvis_local/__init__.py'))
    $found = if ($init -match '__version__\s*=\s*"([^"]+)"') { $Matches[1] } else { '' }
    if (-not $Version -or $found -ne $Version) { Stop-With 'version' $found }
    return $map
}

function Assert-Installed {
    if (-not [IO.File]::Exists((Join-Path $Root 'SHA256SUMS.txt')) -or (Test-Path -LiteralPath (Join-Path $Root 'gui\Cargo.toml')) -or (Test-Path -LiteralPath (Join-Path $Root '.git'))) {
        Stop-With 'source'
    }
}

function Get-Failure($Err) {
    $text = [string]$Err.Exception.Message
    if ($text -match '^([a-z]+)\|(.*)$') { return @{ code = $Matches[1]; detail = $Matches[2] } }
    return @{ code = 'io'; detail = $text }
}

# Содержимое установочного EXE: после программы идут сжатые блоки, оглавление JSON и 64-байтовый хвост.
# Скачанный файл не запускается, из него только читаются данные.
function Read-Package([string]$Path) {
    if (-not ('ElfinLzms' -as [type])) {
        Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class ElfinLzms {
    [DllImport("cabinet.dll")] static extern bool CreateDecompressor(uint alg, IntPtr routines, out IntPtr h);
    [DllImport("cabinet.dll")] static extern bool Decompress(IntPtr h, byte[] data, UIntPtr len, byte[] buf, UIntPtr size, out UIntPtr done);
    [DllImport("cabinet.dll")] static extern bool CloseDecompressor(IntPtr h);
    public static byte[] Unpack(byte[] src, int offset, int len, int size) {
        IntPtr h;
        if (!CreateDecompressor(5, IntPtr.Zero, out h)) return null;
        try {
            byte[] data = new byte[len];
            Buffer.BlockCopy(src, offset, data, 0, len);
            byte[] buf = new byte[size];
            UIntPtr done;
            if (!Decompress(h, data, (UIntPtr)(uint)len, buf, (UIntPtr)(uint)size, out done)) return null;
            return done.ToUInt64() == (ulong)size ? buf : null;
        } finally { CloseDecompressor(h); }
    }
    public static void Save(string path, byte[] src, int offset, int len) {
        using (var f = new System.IO.FileStream(path, System.IO.FileMode.CreateNew)) f.Write(src, offset, len);
    }
}
'@
    }
    $info = New-Object IO.FileInfo $Path
    if (-not $info.Exists -or $info.Length -lt 64 -or $info.Length -gt 1GB) { Stop-With 'package' 'exe' }
    $all = [IO.File]::ReadAllBytes($Path)
    $tail = $all.Length - 64
    if ([Text.Encoding]::ASCII.GetString($all, $tail + 56, 8) -cne 'ELFINSFX') { Stop-With 'package' 'exe' }
    $start = [BitConverter]::ToInt64($all, $tail)
    $indexLen = [BitConverter]::ToInt64($all, $tail + 8)
    if ([BitConverter]::ToUInt32($all, $tail + 16) -ne 1 -or [BitConverter]::ToUInt32($all, $tail + 20) -ne 5) { Stop-With 'package' 'format' }
    if ($start -lt 0 -or $start -gt $tail -or $indexLen -le 0 -or $indexLen -gt $tail - $start -or $indexLen -gt 8MB) { Stop-With 'package' 'exe' }
    $sha = [Security.Cryptography.SHA256]::Create()
    $have = [BitConverter]::ToString($sha.ComputeHash($all, [int]$start, [int]($tail - $start)))
    $sha.Dispose()
    if ($have -ne [BitConverter]::ToString($all, $tail + 24, 32)) { Stop-With 'hash' 'exe' }
    $dataLen = $tail - $start - $indexLen
    try { $index = ConvertFrom-Json $Utf8.GetString($all, [int]($tail - $indexLen), [int]$indexLen) } catch { Stop-With 'package' 'index' }
    $blocks = New-Object Collections.ArrayList
    $total = [long]0
    foreach ($b in @($index.blocks)) {
        $b = @($b)
        if ($b.Count -ne 3) { Stop-With 'package' 'index' }
        $off = [long]$b[0]; $len = [long]$b[1]; $size = [long]$b[2]
        if ($off -lt 0 -or $len -le 0 -or $off -gt $dataLen -or $len -gt $dataLen - $off -or $size -le 0 -or $size -gt 1GB) { Stop-With 'package' 'index' }
        $total += $size
        if ($total -gt 1GB) { Stop-With 'package' 'size' }
        $raw = [ElfinLzms]::Unpack($all, [int]($start + $off), [int]$len, [int]$size)
        if ($null -eq $raw) { Stop-With 'package' 'data' }
        [void]$blocks.Add($raw)
    }
    $seen = @{}
    $total = [long]0
    foreach ($f in @($index.files)) {
        $f = @($f)
        if ($f.Count -ne 4) { Stop-With 'package' 'index' }
        $rel = [string]$f[0]; $n = [long]$f[1]; $off = [long]$f[2]; $len = [long]$f[3]
        if (-not (Test-RelPath $rel)) { Stop-With 'path' $rel }
        if ($seen.ContainsKey($rel)) { Stop-With 'package' $rel }
        $seen[$rel] = $true
        if ($n -lt 0 -or $n -ge $blocks.Count) { Stop-With 'package' 'index' }
        $raw = $blocks[[int]$n]
        if ($off -lt 0 -or $len -lt 0 -or $off -gt $raw.Length -or $len -gt $raw.Length - $off) { Stop-With 'package' 'index' }
        $total += $len
        if ($total -gt 1GB) { Stop-With 'package' 'size' }
        $full = Get-Full $Stage $rel
        [IO.Directory]::CreateDirectory((Split-Path -Parent $full)) | Out-Null
        [ElfinLzms]::Save($full, $raw, [int]$off, [int]$len)
    }
}

if ($Prepare) {
    try {
        Assert-Installed
        Remove-Item -LiteralPath $Ready -Force -ErrorAction SilentlyContinue
        Remove-Dir $Stage
        [IO.Directory]::CreateDirectory($Stage) | Out-Null
        Read-Package $Package
        $map = Test-Staged
        $count = @(Get-ChildItem -LiteralPath $Stage -Recurse -File -Force).Count
        if ($count -ne $map.Count + 1) { Stop-With 'package' 'unlisted files' }
        Write-Json $Ready ([ordered]@{ version = $Version })
        Write-Output 'ok'
        exit 0
    } catch {
        $f = Get-Failure $_
        try { Remove-Dir $Stage } catch { }
        if ($f.code -ne 'source') { Write-Json (Join-Path $Work 'error.json') $f }
        exit 1
    }
}

if (-not $Apply) { exit 2 }

try { Assert-Installed } catch { exit 2 }
$Log = Join-Path $Root 'logs\update.log'
[IO.Directory]::CreateDirectory((Split-Path -Parent $Log)) | Out-Null
function Write-Log([string]$Text) { [IO.File]::AppendAllText($Log, "$(Get-Date -Format s) $Text`r`n", $Utf8) }

function Invoke-Retry([scriptblock]$Action) {
    for ($i = 0; ; $i++) {
        try { & $Action; return } catch { if ($i -ge 20) { throw }; Start-Sleep -Milliseconds 500 }
    }
}

function Invoke-Script([string]$Rel, [string[]]$Arguments = @()) {
    $ErrorActionPreference = 'Continue'
    try { [Console]::OutputEncoding = $Utf8 } catch { }
    & powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File (Get-Full $Root $Rel) @Arguments 2>&1 | ForEach-Object { Write-Log "$_" }
}

function Stop-Program {
    if (Test-Path -LiteralPath (Join-Path $Root 'scripts\Stop.ps1')) { Invoke-Script 'scripts/Stop.ps1' @('-KeepGui') }
    $prefix = "$Root\"
    $all = @(Get-CimInstance Win32_Process)
    $ids = @{}
    foreach ($p in $all) {
        if ($p.ProcessId -ne $PID -and $p.Name -match '^(elfin.*|python.*|llama.*|jarvis|uv)\.exe$' -and $p.ExecutablePath -and $p.ExecutablePath.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) { $ids[[int]$p.ProcessId] = $true }
    }
    foreach ($p in $all) {
        if ($ids.ContainsKey([int]$p.ProcessId) -or ($ids.ContainsKey([int]$p.ParentProcessId) -and $p.Name -like 'python*.exe')) {
            Write-Log "stop $($p.Name) $($p.ProcessId)"
            Stop-Process -Id $p.ProcessId -Force -ErrorAction SilentlyContinue
        }
    }
    if ($ids.Count) { Start-Sleep -Seconds 1 }
}

function Get-ChangedComponents {
    # Компоненты, которые Setup.ps1 сам не заменяет, перечисляются явно.
    $a = [IO.File]::ReadAllText((Join-Path $Root 'manifest.json'), $Utf8) | ConvertFrom-Json
    $b = [IO.File]::ReadAllText((Join-Path $Stage 'manifest.json'), $Utf8) | ConvertFrom-Json
    $list = @()
    if ([string]$a.uv.sha256 -ne [string]$b.uv.sha256) { $list += 'uv' }
    if ([string]$a.llama_cpp.sha256 -ne [string]$b.llama_cpp.sha256) { $list += 'llama.cpp' }
    if ([string]$a.openjarvis.commit -ne [string]$b.openjarvis.commit) { $list += 'OpenJarvis' }
    if ((ConvertTo-Json -InputObject $a.models -Depth 10 -Compress) -ne (ConvertTo-Json -InputObject $b.models -Depth 10 -Compress) -or [string]$a.python -ne [string]$b.python) { $list += 'models' }
    foreach ($f in 'requirements-voice.lock.txt', 'requirements-spk.lock.txt', 'uv.lock.openjarvis') {
        if ([string]$old[$f] -ne [string]$new[$f]) { $list += $(if ($f -eq 'uv.lock.openjarvis') { 'OpenJarvis' } else { 'python' }) }
    }
    return @($list | Select-Object -Unique)
}

$env:JARVIS_ROOT = $Root
Remove-Item Env:JARVIS_SETUP_EVENTS -ErrorAction SilentlyContinue
$done = New-Object System.Collections.ArrayList

function Save-Old([string]$Rel) {
    $full = Get-Full $Root $Rel
    $had = [IO.File]::Exists($full)
    if ($had) {
        $copy = Get-Full $Backup $Rel
        [IO.Directory]::CreateDirectory((Split-Path -Parent $copy)) | Out-Null
        Invoke-Retry { [IO.File]::Copy($full, $copy, $true) }
    }
    [void]$done.Add(@{ Rel = $Rel; Had = $had })
}

function Set-File([string]$From, [string]$Rel) {
    $full = Get-Full $Root $Rel
    Save-Old $Rel
    [IO.Directory]::CreateDirectory((Split-Path -Parent $full)) | Out-Null
    Invoke-Retry {
        if ([IO.File]::Exists($full)) { [IO.File]::SetAttributes($full, 'Normal') }
        [IO.File]::Copy($From, $full, $true)
    }
}

try {
    Write-Log "update to $Version"
    if ($WaitPid) {
        $proc = Get-Process -Id $WaitPid -ErrorAction SilentlyContinue
        if ($proc -and -not $proc.WaitForExit(60000)) { Stop-With 'busy' }
    }
    $new = Test-Staged
    $old = Read-Sums $Root -Lenient
    $components = @(Get-ChangedComponents)
    Stop-Program
    Remove-Dir $Backup
    [IO.Directory]::CreateDirectory($Backup) | Out-Null

    foreach ($rel in $new.Keys) {
        $full = Get-Full $Root $rel
        if ([IO.File]::Exists($full)) {
            $have = Get-Sha $full
            if ($have -eq $new[$rel]) { continue }
            # Настройки, изменённые пользователем, остаются как есть.
            if ($rel -like 'config/*' -and $have -ne [string]$old[$rel]) { continue }
        }
        Set-File (Get-Full $Stage $rel) $rel
    }
    foreach ($rel in $old.Keys) {
        if ($new.Contains($rel) -or $rel -like 'config/*') { continue }
        $full = Get-Full $Root $rel
        # Убираем только нетронутые файлы прежней версии.
        if ([IO.File]::Exists($full) -and (Get-Sha $full) -eq $old[$rel]) {
            Save-Old $rel
            Invoke-Retry { [IO.File]::SetAttributes($full, 'Normal'); [IO.File]::Delete($full) }
        }
    }
    Set-File (Join-Path $Stage 'SHA256SUMS.txt') 'SHA256SUMS.txt'
    $setup = Join-Path $Root 'elfin-setup.exe'
    if ([IO.File]::Exists($setup)) { Set-File $setup 'elfin-uninstall.exe' }
} catch {
    $f = Get-Failure $_
    Write-Log "failed: $($f.code) $($f.detail)"
    $restored = $true
    for ($i = $done.Count - 1; $i -ge 0; $i--) {
        $d = $done[$i]; $full = Get-Full $Root $d.Rel
        try {
            if ($d.Had) { $copy = Get-Full $Backup $d.Rel; Invoke-Retry { [IO.File]::Copy($copy, $full, $true) } }
            elseif ([IO.File]::Exists($full)) { [IO.File]::Delete($full) }
        } catch { $restored = $false; Write-Log "rollback failed: $($d.Rel)" }
    }
    if ($restored -and $done.Count) { try { Remove-Dir $Backup } catch { } }
    Write-Json $Result ([ordered]@{ ok = $false; version = $Version; code = $f.code; detail = $f.detail })
    if (-not $NoLaunch -and $f.code -ne 'busy') { Start-Process -FilePath (Join-Path $Root 'gui\dist\elfin.exe') -WorkingDirectory (Join-Path $Root 'gui') }
    exit 1
}

try {
    Get-ChildItem -LiteralPath (Join-Path $Root 'src') -Recurse -Directory -Filter '__pycache__' -Force -ErrorAction SilentlyContinue | Remove-Item -Recurse -Force -ErrorAction SilentlyContinue
    if ($components.Count) {
        $marker = Join-Path $Root 'config\update-components.json'
        if ([IO.File]::Exists($marker)) { $components = @(@($components) + @(([IO.File]::ReadAllText($marker) | ConvertFrom-Json).replace) | Select-Object -Unique) }
        Write-Json $marker ([ordered]@{ version = $Version; replace = @($components) })
    }
    $reg = Join-Path $Root 'scripts\registration.ps1'
    if ([IO.File]::Exists($reg)) {
        . (Join-Path $Root 'scripts\common.ps1')
        . $reg
        $script:ElfinVersion = $Version
        Register-ElfinApp $Root | Out-Null
    }
} catch { Write-Log "after update: $($_.Exception.Message)" }
Write-Json $Result ([ordered]@{ ok = $true; version = $Version; components = [bool]$components.Count })
Write-Log 'done'
try { Remove-Dir $Stage; Remove-Dir $Backup; Remove-Item -LiteralPath $Ready -Force -ErrorAction SilentlyContinue; Remove-Item -LiteralPath (Join-Path $Work 'package.exe') -Force -ErrorAction SilentlyContinue } catch { }
if (-not $NoLaunch) { Start-Process -FilePath (Join-Path $Root 'gui\dist\elfin.exe') -WorkingDirectory (Join-Path $Root 'gui') }
exit 0
