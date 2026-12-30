param(
    # Остановить только серверы и мост, окно не трогать.
    [switch]$KeepGui
)
$ErrorActionPreference = 'Continue'
. (Join-Path $PSScriptRoot 'common.ps1')
$Root = Get-JarvisRoot
# Журнал запуска читается как UTF-8.
try { [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false) } catch {}
$pids = Read-Pids $Root
if (-not $KeepGui -and $pids.gui) {
    $proc = Get-Process -Id $pids.gui -ErrorAction SilentlyContinue
    if ($proc -and $proc.ProcessName -eq 'elfin') {
        Write-Host "Останавливаю gui PID $($pids.gui)"
        Stop-Process -Id $pids.gui -Force -ErrorAction SilentlyContinue
    }
}
foreach ($name in @('bridge', 'openjarvis', 'llama')) {
    Stop-JarvisServer -Root $Root -Kind $name
}
Start-Sleep -Seconds 1
$left = [pscustomobject]@{}
if ($KeepGui -and $pids.gui) { $left | Add-Member -NotePropertyName gui -NotePropertyValue $pids.gui }
Write-Pids $Root $left
Remove-Item -LiteralPath (Join-Path $Root 'runtime\launch-status.json') -Force -ErrorAction SilentlyContinue
Write-Host 'Остановлены только процессы этого проекта.'
