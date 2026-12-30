# Удаление Элфина. Вызывается файлом elfin-uninstall.exe или напрямую.
# Модели и данные пользователя остаются, если не указаны ключи.
param(
    [switch]$RemoveModels,
    [switch]$RemoveData,
    # Только показать, что будет удалено.
    [switch]$DryRun
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$env:JARVIS_ROOT = Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'common.ps1')
. (Join-Path $PSScriptRoot 'language.ps1')
. (Join-Path $PSScriptRoot 'registration.ps1')
$Root = (Get-JarvisRoot).TrimEnd('\')
$packs = @(Get-JarvisLangPacks $Root)
Use-JarvisLanguage $packs (Select-JarvisLanguage -Packs $packs -Saved (Get-JarvisSavedLanguage $Root) -Quiet)
trap {
    Write-Host ([string]$_.Exception.Message) -ForegroundColor Red
    exit 1
}

$sums = Join-Path $Root 'SHA256SUMS.txt'
if (-not (Test-Path -LiteralPath $sums) -or (Test-Path -LiteralPath (Join-Path $Root '.git')) -or (Test-Path -LiteralPath (Join-Path $Root 'gui\Cargo.toml'))) {
    throw "Папка $Root не похожа на установку Элфина из пакета. Удаление отменено."
}
Set-Location -LiteralPath $env:SystemRoot
[Environment]::CurrentDirectory = $env:SystemRoot
$prefix = "$Root\"

function Test-Link($Item) { return [bool]($Item.Attributes -band [IO.FileAttributes]::ReparsePoint) }

function Remove-Tree {
    # Ссылки на другие папки снимаются, их содержимое не трогается.
    param([string]$Path)
    $item = Get-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue
    if (-not $item) { return }
    if ($DryRun) { Write-Host "Будет удалено: $Path"; return }
    if (-not $item.PSIsContainer) {
        $item.Attributes = 'Normal'
        [IO.File]::Delete($Path)
        return
    }
    if (Test-Link $item) { [IO.Directory]::Delete($Path); return }
    $stack = New-Object System.Collections.Stack
    $order = New-Object System.Collections.Generic.List[string]
    $stack.Push($item)
    while ($stack.Count) {
        $dir = $stack.Pop()
        $order.Add($dir.FullName)
        foreach ($child in $dir.GetFileSystemInfos()) {
            if ($child -is [IO.DirectoryInfo]) {
                if (Test-Link $child) { [IO.Directory]::Delete($child.FullName) } else { $stack.Push($child) }
            } else {
                if ($child.Attributes -band [IO.FileAttributes]::ReadOnly) { $child.Attributes = 'Normal' }
                $child.Delete()
            }
        }
    }
    for ($i = $order.Count - 1; $i -ge 0; $i--) { [IO.Directory]::Delete($order[$i]) }
}

function Remove-Empty([string]$Path) {
    $item = Get-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue
    if (-not $item -or -not $item.PSIsContainer -or (Test-Link $item)) { return }
    foreach ($d in $item.GetDirectories()) { Remove-Empty $d.FullName }
    if (-not $item.GetFileSystemInfos().Count) { [IO.Directory]::Delete($Path) }
}

# Останавливаем только процессы, запущенные из этой папки.
$mine = @(Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -and $_.ExecutablePath.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase) })
$ids = @{}
foreach ($p in $mine) { $ids[[int]$p.ProcessId] = $true }
$kids = @(Get-CimInstance Win32_Process | Where-Object { $ids.ContainsKey([int]$_.ParentProcessId) -and $_.Name -like 'python*.exe' })
foreach ($p in @($mine + $kids)) {
    Write-Host "Останавливаю $($p.Name) PID $($p.ProcessId)"
    if (-not $DryRun) { Stop-Process -Id $p.ProcessId -Force -ErrorAction SilentlyContinue }
}
if ($mine.Count -and -not $DryRun) { Start-Sleep -Seconds 2 }

foreach ($lnk in @(Get-ElfinShortcuts $Root)) {
    Write-Host "Удаляю ярлык $lnk"
    if (-not $DryRun) { Remove-Item -LiteralPath $lnk -Force }
}

$failed = New-Object System.Collections.ArrayList
function Remove-Safe([string]$Path) {
    for ($i = 0; $i -lt 5; $i++) {
        try { Remove-Tree $Path; return } catch { Start-Sleep -Milliseconds 500 }
    }
    [void]$failed.Add($Path)
}

$program = @('.venv-voice', '.venv-spk', 'vendor', 'downloads', 'src')
# В runtime лежат чаты, задачи, расписание и макросы.
$data = @('runtime', 'memory', 'secure', 'skills', 'documents', 'reports', 'artifacts', 'openjarvis-home', 'logs', 'config')
foreach ($d in $program) { Remove-Safe (Join-Path $Root $d) }
foreach ($f in 'pids.json', 'launch-plan.json', 'launch-status.json') { Remove-Safe (Join-Path $Root "runtime\$f") }
if ($RemoveModels) { Remove-Safe (Join-Path $Root 'models') }
if ($RemoveData) {
    foreach ($d in $data) { Remove-Safe (Join-Path $Root $d) }
    foreach ($f in @(Get-ChildItem -LiteralPath (Join-Path $Root 'gui\dist') -Filter '*.json' -File -Force -ErrorAction SilentlyContinue)) { Remove-Safe $f.FullName }
}

# Файлы пакета удаляются по списку; чужие файлы в папке остаются.
$files = @(foreach ($line in [IO.File]::ReadAllLines($sums)) {
    if ($line -match '^([0-9a-fA-F]{64})  (.+)$') {
        $hash = $Matches[1]; $rel = $Matches[2] -replace '/', '\'
        # Изменённые пользователем настройки относятся к его данным.
        if (-not $RemoveData -and $rel -like 'config\*' -and $rel -notmatch '\.\.') {
            $full = Join-Path $Root $rel
            if ((Test-Path -LiteralPath $full -PathType Leaf) -and (Get-FileSha256 $full) -ne $hash.ToLowerInvariant()) { continue }
        }
        $rel
    }
})
function Remove-Listed([string]$Rel) {
    $full = [IO.Path]::GetFullPath((Join-Path $Root $Rel))
    if ($full.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) { Remove-Safe $full }
}
function Assert-Removed {
    if ($failed.Count) { throw "Не удалось удалить: $(@($failed | Select-Object -First 3) -join ', '). Закройте Элфина и повторите удаление." }
}
# Средства удаления уходят последними, чтобы неудачную попытку можно было повторить.
$last = '^(elfin-uninstall\.exe|manifest\.json|scripts\\|locales\\)'
foreach ($rel in $files) { if ($rel -notmatch $last) { Remove-Listed $rel } }
foreach ($d in @(Get-ChildItem -LiteralPath (Join-Path $Root 'gui') -Recurse -Directory -Filter '__pycache__' -Force -ErrorAction SilentlyContinue)) { Remove-Safe $d.FullName }
Assert-Removed
foreach ($rel in $files) { if ($rel -match $last) { Remove-Listed $rel } }
Remove-Safe (Join-Path $Root 'elfin-uninstall.exe')
Remove-Safe (Join-Path $Root 'config\install.json')
Assert-Removed

$key = Get-ElfinRegistryKey $Root
$have = Get-ItemProperty -LiteralPath $key -ErrorAction SilentlyContinue
if ($have -and $have.InstallLocation -eq $Root) {
    Write-Host 'Удаляю запись из списка установленных приложений.'
    if (-not $DryRun) { Remove-Item -LiteralPath $key -Recurse -Force }
}
if (-not $DryRun) {
    Remove-Safe $sums
    Remove-Empty $Root
}
Write-Host 'Элфин удалён.'
exit 0
