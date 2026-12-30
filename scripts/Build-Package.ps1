# Собирает установочный пакет в dist-package. Никуда его не публикует.
param(
    # Пересобрать клиент и установщик перед упаковкой.
    [switch]$Rebuild,
    [string]$Client = '',
    [string]$OutFile = ''
)
$ErrorActionPreference = 'Stop'
$env:JARVIS_ROOT = ''
$Root = Split-Path -Parent $PSScriptRoot
if ($Rebuild) {
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot 'Build-Client.ps1')
    if ($LASTEXITCODE -ne 0) { throw 'Клиент не собран.' }
}
$py = Join-Path $Root '.venv-voice\Scripts\python.exe'
if (-not (Test-Path -LiteralPath $py)) { throw "Нет $py" }
$buildArgs = @('-B', (Join-Path $PSScriptRoot 'package\build_package.py'))
if ($Client) { $buildArgs += @('--client', $Client) }
if ($OutFile) { $buildArgs += @('--out', $OutFile) }
& $py @buildArgs
exit $LASTEXITCODE
