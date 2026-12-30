param(
    [ValidateSet('', 'voice', 'code', 'vision', 'fit')]
    [string]$Profile = ''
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

$logDir = Join-Path $Root 'logs'
New-Item -ItemType Directory -Force -Path $logDir | Out-Null
$logPath = Join-Path $logDir 'restart-model.log'
function Write-RestartLog {
    param([string]$Text)
    $line = '{0} {1}' -f (Get-Date -Format 'yyyy-MM-dd HH:mm:ss'), $Text
    Add-Content -Path $logPath -Value $line -Encoding UTF8
    Write-Host $Text
}

Write-RestartLog "Перезапуск OpenJarvis, профиль $Profile"
$pids = Read-Pids $Root
foreach ($p in @(Get-JarvisServerProcesses -Root $Root -Kind 'openjarvis')) {
    Write-RestartLog "Останавливаю openjarvis PID $($p.ProcessId)"
    Stop-Process -Id $p.ProcessId -Force -ErrorAction SilentlyContinue
}

$deadline = (Get-Date).AddSeconds(20)
while ((Get-Date) -lt $deadline -and (Test-PortOpen $agentPort)) {
    Start-Sleep -Milliseconds 300
}
if (Test-PortOpen $agentPort) { throw "Порт $agentPort всё ещё занят после остановки OpenJarvis." }

$fresh = [pscustomobject]@{}
if ($pids.gui) { $fresh | Add-Member -NotePropertyName gui -NotePropertyValue $pids.gui -Force }
if ($pids.llama) { $fresh | Add-Member -NotePropertyName llama -NotePropertyValue $pids.llama -Force }
if ($pids.bridge) { $fresh | Add-Member -NotePropertyName bridge -NotePropertyValue $pids.bridge -Force }
Write-Pids $Root $fresh

# Профиль не передаём: перезапуск OpenJarvis не меняет выбор пользователя.
& (Join-Path $Root 'scripts\Start.ps1') -NoGui
if ($LASTEXITCODE -and $LASTEXITCODE -ne 0) {
    throw "Start.ps1 завершился с кодом $LASTEXITCODE"
}
if (-not (Test-PortOpen $agentPort)) {
    throw "После перезапуска OpenJarvis порт $agentPort не слушается."
}
Write-RestartLog "AGENT=$Profile"
Write-Host "AGENT=$Profile"
