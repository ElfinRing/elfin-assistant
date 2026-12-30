$ErrorActionPreference = 'Continue'
. (Join-Path $PSScriptRoot 'common.ps1')
$Root = Get-JarvisRoot
$ports = Get-JarvisPorts $Root
$llamaPort = $ports.Llama
$agentPort = $ports.Agent
$bridgePort = $ports.Bridge
$env:PYTHONIOENCODING = 'utf-8'
Write-Host "ROOT=$Root"
Write-Host '=== llama-server ==='
$llama = Join-Path $Root 'vendor\llama.cpp\llama-server.exe'
if (Test-Path $llama) {
    & $llama --version
    & $llama --list-devices
} else { Write-Host 'llama-server.exe отсутствует' }
Write-Host '=== model ==='
Get-ChildItem (Join-Path $Root 'models\abliterated') -ErrorAction SilentlyContinue | ForEach-Object { "{0} {1}" -f $_.Name, $_.Length }
Get-ChildItem (Join-Path $Root 'models\qwen') -ErrorAction SilentlyContinue | ForEach-Object { "{0} {1}" -f $_.Name, $_.Length }
$selected = Resolve-JarvisModel -Root $Root
Write-Host "selected=$selected"
if (Test-Path -LiteralPath $selected) {
    Write-Host ("selected SHA256=" + (Get-FileHash -Algorithm SHA256 -LiteralPath $selected).Hash)
}
Write-Host '=== owner ==='
whoami /user
Write-Host ("profile=" + (Test-Path (Join-Path $Root 'secure\owner\profile.dpapi')))
Write-Host ("spk_venv=" + (Test-Path (Join-Path $Root '.venv-spk\Scripts\python.exe')))
Write-Host '=== ports ==='
Write-Host ("$llamaPort listen=" + (Test-PortOpen $llamaPort))
Write-Host ("$agentPort listen=" + (Test-PortOpen $agentPort))
Write-Host ("$bridgePort listen=" + (Test-PortOpen $bridgePort))
Write-Host '=== health ==='
foreach ($url in @("http://127.0.0.1:$llamaPort/health", "http://127.0.0.1:$agentPort/health")) {
    try { Write-Host "$url -> $((Invoke-WebRequest $url -UseBasicParsing -TimeoutSec 3).Content)" } catch { Write-Host "$url недоступен" }
}
Write-Host '=== OpenJarvis ==='
$jarvis = Join-Path $Root 'vendor\OpenJarvis\.venv\Scripts\jarvis.exe'
if (Test-Path $jarvis) { & $jarvis --version } else { Write-Host 'jarvis.exe отсутствует' }
Write-Host '=== audio ==='
$py = Join-Path $Root '.venv-voice\Scripts\python.exe'
if (Test-Path $py) {
    $env:PYTHONPATH = Join-Path $Root 'src'
    & $py -c "from jarvis_local.audio_io import list_devices; print(list_devices())"
}
Write-Host '=== disk ==='
Get-PSDrive -Name ([IO.Path]::GetPathRoot($Root).TrimEnd(':', '\')) -ErrorAction SilentlyContinue | Select-Object Name, Free
