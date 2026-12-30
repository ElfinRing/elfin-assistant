param(
    [switch]$Restart,
    [switch]$DryRun
)
$ErrorActionPreference = "Stop"
. (Join-Path (Split-Path -Parent (Split-Path -Parent $PSScriptRoot)) "scripts\common.ps1")
$root = Get-JarvisRoot
$py = Join-Path $root ".venv-voice\Scripts\python.exe"
if ($DryRun) {
    Write-Host "ROOT=$root"
    Write-Host "PYTHON=$py"
    exit 0
}
if (-not (Test-Path -LiteralPath $py)) { throw "Нет $py. Запустите scripts\Setup.ps1." }
$env:JARVIS_ROOT = $root
$env:PYTHONPATH = Join-Path $root "src"
$env:PYTHONIOENCODING = "utf-8"
$bridgePort = (Get-JarvisPorts $root).Bridge
$health = "http://127.0.0.1:$bridgePort/health"

if ($Restart) {
    Stop-JarvisServer -Root $root -Kind 'bridge'
    $stopBy = (Get-Date).AddSeconds(10)
    while ((Get-Date) -lt $stopBy -and (Test-PortOpen $bridgePort)) { Start-Sleep -Milliseconds 300 }
    if (Test-PortOpen $bridgePort) { throw "Порт $bridgePort всё ещё занят." }
}

try {
    $r = Invoke-WebRequest -Uri $health -UseBasicParsing -TimeoutSec 2
    if ($r.StatusCode -eq 200) {
        Write-Host "Мост уже запущен"
        exit 0
    }
} catch {}
$logDir = Join-Path $root "logs"
New-Item -ItemType Directory -Force -Path $logDir, (Join-Path $root "runtime") | Out-Null
$proc = Start-Process -FilePath $py -ArgumentList @("-m", "jarvis_local.bridge") -WorkingDirectory $root -PassThru -WindowStyle Hidden -RedirectStandardOutput (Join-Path $logDir "bridge.out.log") -RedirectStandardError (Join-Path $logDir "bridge.err.log")
$deadline = (Get-Date).AddSeconds(60)
while ((Get-Date) -lt $deadline) {
    try {
        $r = Invoke-WebRequest -Uri $health -UseBasicParsing -TimeoutSec 2
        if ($r.StatusCode -eq 200) {
            Write-Host "Мост PID $($proc.Id)"
            $pidsPath = Join-Path $root "runtime\pids.json"
            $pids = [pscustomobject]@{}
            if (Test-Path $pidsPath) {
                $pids = Get-Content $pidsPath -Raw -Encoding UTF8 | ConvertFrom-Json
            }
            $pids | Add-Member -NotePropertyName bridge -NotePropertyValue $proc.Id -Force
            ($pids | ConvertTo-Json) | Set-Content -Path $pidsPath -Encoding UTF8
            exit 0
        }
    } catch {}
    if ($proc.HasExited) { throw "Мост ядра завершился при запуске. Смотрите logs\bridge.err.log" }
    Start-Sleep -Milliseconds 400
}
throw "Мост ядра не ответил на $health"
