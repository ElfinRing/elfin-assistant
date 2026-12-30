# Запуск серверов и моста из окна Элфина. Ход работы пишется в runtime\launch-status.json.
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'common.ps1')
$Root = Get-JarvisRoot
$env:JARVIS_ROOT = $Root
$env:PYTHONIOENCODING = 'utf-8'
# Журнал запуска читается как UTF-8.
try { [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false) } catch {}

$sha = [Security.Cryptography.SHA256]::Create()
$key = ([BitConverter]::ToString($sha.ComputeHash([Text.Encoding]::UTF8.GetBytes($Root.ToLowerInvariant()))) -replace '-', '').Substring(0, 16)
$mutex = New-Object Threading.Mutex($false, "Local\ElfinLaunch-$key")
try { [void]$mutex.WaitOne() } catch [Threading.AbandonedMutexException] {}
try {
    Set-JarvisStage $Root 'prepare' 'Проверяю компьютер'
    if (Test-Path -LiteralPath (Join-Path $Root 'config\update-components.json')) {
        Set-JarvisStage $Root 'prepare' 'Обновляю компоненты'
        & powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File (Join-Path $Root 'scripts\Update-Components.ps1')
        if ($LASTEXITCODE -ne 0) { throw 'Не удалось обновить компоненты. Проверьте подключение к интернету и повторите запуск.' }
        Set-JarvisStage $Root 'prepare' 'Проверяю компьютер'
    }
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $Root 'scripts\Start.ps1') -NoGui -AllowNoModel
    if ($LASTEXITCODE -ne 0) {
        $status = Read-JarvisJson (Join-Path $Root 'runtime\launch-status.json')
        if ($status -and $status.stage -eq 'error') { exit 1 }
        throw "Серверы не запустились (код $LASTEXITCODE). Подробности в logs\launch.log."
    }
    Set-JarvisStage $Root 'bridge' 'Запускаю Elfin Core'
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $Root 'gui\scripts\Start-Bridge.ps1')
    $code = $LASTEXITCODE
    if ($code -ne 0) { throw "Ядро помощника не запустилось (код $code). Подробности в logs\bridge.err.log." }
    Set-JarvisStage $Root 'ready' 'Готово'
} catch {
    Set-JarvisStage $Root 'error' ([string]$_.Exception.Message)
    Write-Host $_.Exception.Message
    exit 1
} finally {
    $mutex.ReleaseMutex()
}
