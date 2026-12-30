param([switch]$DryRun)
$ErrorActionPreference = "Stop"
. (Join-Path (Split-Path -Parent (Split-Path -Parent $PSScriptRoot)) "scripts\common.ps1")
$project = Get-JarvisRoot
$root = Join-Path $project "gui"
# Мост доверяет только клиенту из gui\dist.
$exe = Join-Path $root "dist\elfin.exe"
if ($DryRun) {
    Write-Host "ROOT=$project"
    Write-Host "EXE=$exe"
    exit 0
}
if (-not (Test-Path $exe)) {
    $built = Join-Path $root "target\release\elfin.exe"
    if (-not (Test-Path $built)) {
        if (-not (Test-Path (Join-Path $root "Cargo.toml"))) { throw "Нет $exe. Распакуйте установочный пакет заново." }
        $env:PATH = "$env:USERPROFILE\.cargo\bin;" + $env:PATH
        Push-Location $root
        cargo build --release
        Pop-Location
    }
    if (-not (Test-Path $built) -and $env:CARGO_TARGET_DIR) {
        $built = Join-Path $env:CARGO_TARGET_DIR "release\elfin.exe"
    }
    New-Item -ItemType Directory -Force -Path (Join-Path $root "dist") | Out-Null
    Copy-Item $built (Join-Path $root "dist\elfin.exe") -Force
    $exe = Join-Path $root "dist\elfin.exe"
}
$env:JARVIS_ROOT = $project
# Клиент и его служебные процессы обмениваются текстом в UTF-8.
$env:PYTHONIOENCODING = "utf-8"
powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root "scripts\Start-Bridge.ps1")
if ($LASTEXITCODE -ne 0) { throw "Мост ядра не запустился (код $LASTEXITCODE)." }
# Повторный запуск клиента только показывает уже открытое окно. Сверяем путь к клиенту этой установки.
$known = @($exe, (Join-Path $root "target\release\elfin.exe"))
$running = Get-CimInstance Win32_Process -Filter "Name='elfin.exe'" | Where-Object {
    $_.ExecutablePath -and ($known -contains $_.ExecutablePath) -and ([string]$_.CommandLine -notmatch '--(demo|visual|print-root)')
} | Select-Object -First 1
$started = Start-Process -FilePath $exe -WorkingDirectory $root -PassThru
if ($running) {
    $guiId = [int]$running.ProcessId
    Write-Host "Окно уже запущено, PID $guiId"
} else {
    $guiId = $started.Id
    Write-Host "Окно PID $guiId"
}
New-Item -ItemType Directory -Force -Path (Join-Path $project "runtime") | Out-Null
$pidsPath = Join-Path $project "runtime\pids.json"
$pids = [pscustomobject]@{}
if (Test-Path $pidsPath) {
    $pids = Get-Content $pidsPath -Raw -Encoding UTF8 | ConvertFrom-Json
}
$pids | Add-Member -NotePropertyName gui -NotePropertyValue $guiId -Force
($pids | ConvertTo-Json) | Set-Content -Path $pidsPath -Encoding UTF8
