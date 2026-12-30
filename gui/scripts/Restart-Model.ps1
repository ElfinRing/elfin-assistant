param(
    [ValidateSet('', 'voice', 'code', 'vision', 'fit')]
    [string]$Profile = '',
    [string]$Model = ''
)
$ErrorActionPreference = 'Stop'
# Клиент выполняет этот скрипт как scriptblock и передаёт JARVIS_ROOT; тогда $PSScriptRoot пуст.
$common = if ($PSScriptRoot) { Join-Path (Split-Path -Parent (Split-Path -Parent $PSScriptRoot)) 'scripts\common.ps1' }
elseif ($env:JARVIS_ROOT) { Join-Path $env:JARVIS_ROOT 'scripts\common.ps1' }
else { throw 'Не найден каталог JARVIS_ROOT.' }
. $common
$Root = Get-JarvisRoot
$env:JARVIS_ROOT = $Root
$ports = Get-JarvisPorts $Root
$llamaPort = $ports.Llama
$agentPort = $ports.Agent
if (-not $Profile) { $Profile = Get-JarvisProfile $Root }
Save-JarvisProfile $Root $Profile

$logDir = Join-Path $Root 'logs'
New-Item -ItemType Directory -Force -Path $logDir | Out-Null
$logPath = Join-Path $logDir 'restart-model.log'
function Write-RestartLog {
    param([string]$Text)
    $line = '{0} {1}' -f (Get-Date -Format 'yyyy-MM-dd HH:mm:ss'), $Text
    Add-Content -Path $logPath -Value $line -Encoding UTF8
    Write-Host $Text
}

function Stop-ProjectServer {
    param([string]$Kind)
    foreach ($p in @(Get-JarvisServerProcesses -Root $Root -Kind $Kind)) {
        Write-RestartLog "Останавливаю $Kind PID $($p.ProcessId)"
        Stop-Process -Id $p.ProcessId -Force -ErrorAction SilentlyContinue
    }
}

Write-RestartLog "Перезапуск модели, профиль $Profile"
if ($Model) {
    . (Join-Path $Root 'scripts\common.ps1')
    Save-JarvisModelChoice -Root $Root -ModelPath $Model
    Write-RestartLog "Модель $Model"
}
$pids = Read-Pids $Root
$guiPid = $pids.gui
Stop-ProjectServer 'llama'
Stop-ProjectServer 'openjarvis'

$deadline = (Get-Date).AddSeconds(25)
while ((Get-Date) -lt $deadline -and ((Test-PortOpen $llamaPort) -or (Test-PortOpen $agentPort))) {
    Start-Sleep -Milliseconds 400
}
if (Test-PortOpen $llamaPort) { throw "Порт $llamaPort всё ещё занят после остановки llama-server." }
if (Test-PortOpen $agentPort) { throw "Порт $agentPort всё ещё занят после остановки OpenJarvis." }

$fresh = [pscustomobject]@{}
if ($guiPid) { $fresh | Add-Member -NotePropertyName gui -NotePropertyValue $guiPid -Force }
if ($pids.bridge) { $fresh | Add-Member -NotePropertyName bridge -NotePropertyValue $pids.bridge -Force }
Write-Pids $Root $fresh

if ($Model) {
    & (Join-Path $Root 'scripts\Start.ps1') -Profile $Profile -Model $Model -NoGui
} else {
    & (Join-Path $Root 'scripts\Start.ps1') -Profile $Profile -NoGui
}
if ($LASTEXITCODE -and $LASTEXITCODE -ne 0) {
    throw "Start.ps1 завершился с кодом $LASTEXITCODE"
}
if (-not (Test-PortOpen $llamaPort) -or -not (Test-PortOpen $agentPort)) {
    throw "После перезапуска серверы не слушаются на $llamaPort/$agentPort."
}
Write-RestartLog "PROFILE=$Profile"
Write-Host "PROFILE=$Profile"
