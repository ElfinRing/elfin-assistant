param(
    # Без ключа берётся профиль, выбранный в прошлый раз.
    [ValidateSet('', 'voice', 'code', 'vision', 'fit')]
    [string]$Profile = '',
    [string]$Model = '',
    [switch]$NoGui,
    # Если языковой модели нет, запуститься без неё (используется окном Элфина).
    [switch]$AllowNoModel,
    # Только показать выбранные модель и параметры, ничего не запуская.
    [switch]$DryRun,
    # JSON с описанием другого железа для -DryRun: devices, ram_mib, cores, logical.
    [string]$SimulateHardware = ''
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'common.ps1')
. (Join-Path $PSScriptRoot 'hardware.ps1')
$Root = Get-JarvisRoot
$pids = Read-Pids $Root
$ports = Get-JarvisPorts $Root
$llamaPort = $ports.Llama
$agentPort = $ports.Agent
if (-not $Profile) { $Profile = Get-JarvisProfile $Root }
elseif (-not $DryRun) { Save-JarvisProfile $Root $Profile }
if (-not $DryRun) { Set-JarvisStage $Root 'prepare' 'Проверяю компьютер' }
trap {
    if (-not $DryRun) { Set-JarvisStage $Root 'error' ([string]$_.Exception.Message) }
    break
}
if ($SimulateHardware -and -not $DryRun) { throw '-SimulateHardware работает только вместе с -DryRun.' }

if (-not $DryRun -and ((Test-PortOpen $llamaPort) -or (Test-PortOpen $agentPort))) {
    $alive = $false
    if ($pids.llama) {
        $alive = [bool](Get-Process -Id $pids.llama -ErrorAction SilentlyContinue)
    }
    if (-not $alive) {
        # Модель могла упасть, пока OpenJarvis этой установки продолжает работать.
        $alive = -not ((Test-PortOpen $llamaPort) -and -not @(Get-JarvisServerProcesses -Root $Root -Kind 'llama').Count) -and
            -not ((Test-PortOpen $agentPort) -and -not @(Get-JarvisServerProcesses -Root $Root -Kind 'openjarvis').Count)
    }
    if (-not $alive) {
        throw "Порт $llamaPort или $agentPort уже занят чужим процессом. Start не перехватывает чужие серверы."
    }
    Write-Host 'Серверы этого проекта уже запущены.'
}

$llamaExe = Join-Path $Root 'vendor\llama.cpp\llama-server.exe'
if (-not $DryRun -and -not (Test-Path -LiteralPath $llamaExe)) { throw "Нет $llamaExe. Запустите scripts\Setup.ps1." }
$manifest = Get-JarvisManifest $Root
$hw = Get-JarvisHardware -Root $Root -Simulate $SimulateHardware
Write-Host "Железо: $(Format-JarvisHardware $hw)"

$chosenModel = $null
foreach ($candidate in @($Model, (Get-JarvisSavedModel $Root))) {
    if ($candidate -and (Test-JarvisChatModel -Root $Root -Path $candidate)) {
        $chosenModel = Resolve-JarvisModel -Root $Root -Requested $candidate
        break
    }
}
if (-not $chosenModel -and -not $Model -and ($AllowNoModel -or (-not $NoGui -and (Test-JarvisModelLater $Root))) -and (Test-JarvisNoModel $Root)) {
    Write-Host 'Языковая модель не установлена. Запуск без неё.'
    if ($DryRun) { Write-Host 'MODE=none'; return }
    # По этому плану окно и ядро узнают, что серверы модели запускать не нужно.
    Write-JarvisJson (Join-Path $Root 'runtime\launch-plan.json') ([ordered]@{
        pid = $null; mode = 'none'; profile = $Profile; model = ''
        gpu = $(if ($hw.Gpu) { $hw.Gpu.Name } else { '' }); vendor = $(if ($hw.Gpu) { $hw.Gpu.Vendor } else { '' })
        vram_mib = $hw.VramMiB; ram_mib = $hw.RamMiB
    })
    if (-not $NoGui) {
        $env:JARVIS_ROOT = $Root
        powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $Root 'gui\scripts\Start.ps1')
        if ($LASTEXITCODE -ne 0) { throw "Не удалось запустить окно (код $LASTEXITCODE)." }
    }
    return
}
if ($chosenModel) { $model = $chosenModel }
elseif (Test-JarvisTunedHardware $manifest $hw) { $model = Resolve-JarvisModel -Root $Root }
else { $model = Select-JarvisInstalledModel -Root $Root -Manifest $manifest -Hw $hw }
$modelName = [System.IO.Path]::GetFileName($model)
$isQwen4 = $modelName -like '*Qwen4*'
$tuned = Test-JarvisTunedHardware $manifest $hw $modelName
if ($Model -and -not $DryRun) { Save-JarvisModelChoice -Root $Root -ModelPath $model }
Write-Host "Модель: $model"

$profilePath = Join-Path $Root 'config\profiles.json'
$ctx = 14336
$threads = 6
$threadsBatch = 8
$fit = 'on'
$ngl = $null
$nCpuMoe = $null
$flash = 'auto'
if (Test-Path $profilePath) {
    $profiles = Get-Content $profilePath -Raw -Encoding UTF8 | ConvertFrom-Json
    $chosen = $profiles.$Profile
    if ($chosen) {
        if ($chosen.ctx) { $ctx = [int]$chosen.ctx }
        if ($chosen.threads) { $threads = [int]$chosen.threads }
        if ($chosen.threads_batch) { $threadsBatch = [int]$chosen.threads_batch }
        if ($chosen.fit) { $fit = [string]$chosen.fit }
        if ($null -ne $chosen.ngl) { $ngl = [int]$chosen.ngl }
        if ($null -ne $chosen.n_cpu_moe) { $nCpuMoe = [int]$chosen.n_cpu_moe }
        if ($chosen.flash_attn) { $flash = [string]$chosen.flash_attn }
    }
}

$ownCtx = Get-JarvisSavedContext $Root $model
if ($ownCtx) { $ctx = $ownCtx }

$fitTarget = 1536
$lazy = $isQwen4
$mmproj = $null
$projectorOnCpu = $false
if ($tuned) {
    # Проверенное размещение слоёв для видеокарты из manifest.json (tuned_hardware).
    $mode = 'tuned'
    $deviceId = $hw.Gpu.Id
    $note = 'проверенное размещение из config\profiles.json'
    if ($isQwen4 -and $fit -eq 'off' -and $null -ne $nCpuMoe) {
        # Таблица n-gram читается с диска, поэтому можно держать больше экспертов, чем у Qwen3.5.
        if ($Profile -eq 'vision') { $nCpuMoe = 18 }
        elseif ($Profile -eq 'voice') { $nCpuMoe = 14 }
        elseif ($Profile -eq 'code') { $nCpuMoe = 10 }
    }
    if ($Profile -eq 'vision') {
        $mmproj = Join-Path $Root 'models\qwen\mmproj-F16.gguf'
        if ($isQwen4) {
            $mmproj = Join-Path $Root 'models\abliterated\mmproj-Qwen4-35B-A3B-Uncensored-HauhauCS-Aggressive-f16.gguf'
        }
        if (-not (Test-Path $mmproj)) { throw "Нет проектора: $mmproj" }
    }
} else {
    $entry = Get-JarvisCatalogEntry $manifest $model
    $info = Get-JarvisModelInfo $model $entry
    # Чужая модель не запускается с контекстом длиннее того, на котором обучена.
    if (-not $entry -and -not $ownCtx -and $info.Context -ge 512) { $ctx = [Math]::Min($ctx, $info.Context) }
    $lazy = $isQwen4 -or $info.Lazy
    $projectorMiB = 0
    if ($Profile -eq 'vision') {
        $mmproj = Find-JarvisProjector -Root $Root -Manifest $manifest -ModelPath $model
        if ($mmproj) { $projectorMiB = [int]((Get-Item -LiteralPath $mmproj).Length / 1MB) }
        else { Write-Warning "Для $modelName нет проектора mmproj. Модель запускается без зрения." }
    }
    $running = (-not $SimulateHardware) -and (Test-PortOpen $llamaPort)
    $place = Get-JarvisAutoPlacement -Hw $hw -Info $info -ProfileName $Profile -Ctx $ctx -ProjectorMiB $projectorMiB -Running $running
    $mode = $place.Mode
    $deviceId = $place.Device
    $ctx = if ($ownCtx) { $ownCtx } else { $place.Ctx }
    $threads = $place.Threads
    $threadsBatch = $place.ThreadsBatch
    $fit = $place.Fit
    $fitTarget = $place.FitTarget
    $ngl = $place.Ngl
    $nCpuMoe = $place.NCpuMoe
    $projectorOnCpu = $place.ProjectorOnCpu
    $note = $place.Note
    if ($info.ResidentMiB -gt ($hw.VramMiB + $hw.RamMiB * 0.8)) {
        Write-Warning "Модели нужно около $([int]($info.ResidentMiB / 1024)) ГБ памяти, на этом компьютере она будет работать медленно."
    }
}
Write-Host "Размещение: $note"

function Get-ServerArgs {
    $list = @(
        '-m', $model, '--alias', 'jarvis35',
        '--host', '127.0.0.1', '--port', "$llamaPort",
        '--device', $deviceId, '-c', "$ctx", '-np', '1',
        '-t', "$threads", '-tb', "$threadsBatch", '-fa', $flash,
        '--fit', $fit, '--fit-target', "$fitTarget",
        '--jinja', '--reasoning', 'off',
        '--no-webui', '-lv', '4',
        '--load-mode', 'mmap'
    )
    # Таблица n-gram у Qwen4 около 22 ГБ: читаем строки с диска, mmap уже включён.
    if ($lazy) { $list += @('--lazy-mode', 'on') }
    if ($fit -eq 'off') {
        if ($null -ne $ngl) { $list += @('-ngl', "$ngl") }
        if ($null -ne $nCpuMoe) { $list += @('--n-cpu-moe', "$nCpuMoe") }
    }
    if ($mmproj) {
        $list += @('--mmproj', $mmproj)
        if ($projectorOnCpu) { $list += '--no-mmproj-offload' }
    }
    return $list
}
$serverArgs = Get-ServerArgs

if ($DryRun) {
    Write-Host "ROOT=$Root"
    Write-Host "MODE=$mode"
    Write-Host "ARGS=$($serverArgs -join ' ')"
    return
}

function Save-LaunchPlan {
    param($ProcessId)
    $plan = [ordered]@{
        pid = $ProcessId
        mode = $mode
        profile = $Profile
        model = ConvertTo-JarvisModelRef $Root $model
        device = $deviceId
        gpu = $(if ($hw.Gpu) { $hw.Gpu.Name } else { '' })
        vendor = $(if ($hw.Gpu) { $hw.Gpu.Vendor } else { '' })
        vram_mib = $hw.VramMiB
        ram_mib = $hw.RamMiB
        ctx = $ctx
        ngl = $ngl
        n_cpu_moe = $nCpuMoe
        note = $note
    }
    [IO.File]::WriteAllText((Join-Path $Root 'runtime\launch-plan.json'), ($plan | ConvertTo-Json), (New-Object System.Text.UTF8Encoding($false)))
}

$logDir = Join-Path $Root 'logs'
New-Item -ItemType Directory -Force -Path $logDir, (Join-Path $Root 'runtime') | Out-Null
$llamaOut = Join-Path $logDir 'llama-server.out.log'
$llamaErr = Join-Path $logDir 'llama-server.err.log'

Set-JarvisStage $Root 'model' "Загружаю модель $([IO.Path]::GetFileNameWithoutExtension($model))"
$startedHere = $false
function Start-LlamaServer {
    $proc = Start-Process -FilePath $llamaExe -ArgumentList (ConvertTo-JarvisArgList $script:serverArgs) -WorkingDirectory (Join-Path $Root 'vendor\llama.cpp') -RedirectStandardOutput $llamaOut -RedirectStandardError $llamaErr -PassThru -WindowStyle Hidden
    $script:pids | Add-Member -NotePropertyName llama -NotePropertyValue $proc.Id -Force
    Write-Pids $Root $script:pids
    Save-LaunchPlan $proc.Id
}
if (-not (Test-PortOpen $llamaPort)) {
    Start-LlamaServer
    $startedHere = $true
} elseif ($pids.llama -and (-not (Test-Path -LiteralPath (Join-Path $Root 'runtime\launch-plan.json')) -or (Read-JarvisJson (Join-Path $Root 'runtime\launch-plan.json')).mode -eq 'none')) {
    Save-LaunchPlan $null
}

$llamaDeadline = (Get-Date).AddSeconds(900)
$llamaReady = $false
while ((Get-Date) -lt $llamaDeadline) {
    if ($pids.llama -and -not (Get-Process -Id $pids.llama -ErrorAction SilentlyContinue)) {
        if ($startedHere -and $mode -eq 'auto' -and $fit -eq 'off') {
            # Расчёт не угадал: отдаём подбор слоёв самому llama.cpp.
            Write-Warning 'Модель не загрузилась с рассчитанным размещением, повторяю с автоподбором llama.cpp.'
            Copy-Item -LiteralPath $llamaErr -Destination (Join-Path $logDir 'llama-server.failed.log') -Force -ErrorAction SilentlyContinue
            $fit = 'on'; $ngl = $null; $nCpuMoe = $null; $note = 'слои подбирает llama.cpp'
            $serverArgs = Get-ServerArgs
            Start-LlamaServer
            continue
        }
        $tail = (@(Get-Content -LiteralPath $llamaErr -Tail 80 -ErrorAction SilentlyContinue) -join "`n")
        if ($tail -match 'out of memory|OutOfDeviceMemory|OutOfHostMemory|failed to allocate|unable to allocate|bad_alloc|insufficient memory') {
            throw 'Не хватило памяти для модели. Уменьшите контекст или выберите модель поменьше.'
        }
        if ($tail -match 'unknown model architecture|unsupported model architecture') {
            throw 'Эта версия llama.cpp не поддерживает архитектуру выбранной модели.'
        }
        throw 'llama-server завершился при загрузке. Смотри logs\llama-server.err.log'
    }
    try {
        $health = Invoke-WebRequest -Uri "http://127.0.0.1:$llamaPort/health" -UseBasicParsing -TimeoutSec 3
        if ($health.StatusCode -ge 200 -and $health.StatusCode -lt 300) {
            $llamaReady = $true
            break
        }
    } catch {}
    Start-Sleep -Seconds 2
}
if (-not $llamaReady) {
    throw 'llama-server не стал healthy. Смотри logs\llama-server.err.log'
}
Set-JarvisStage $Root 'warmup' 'Прогреваю модель'
try {
    $warm = '{"model":"jarvis35","messages":[{"role":"system","content":"Ты Элфин, локальный помощник на этом компьютере. Отвечай по-русски, на ты. На приветствие отвечай одной короткой фразой. На вопрос сначала разберись в условии, затем дай прямой ответ."},{"role":"user","content":"ping"}],"max_tokens":16,"temperature":0}'
    Invoke-RestMethod -Uri "http://127.0.0.1:$llamaPort/v1/chat/completions" -Method POST -Body ([System.Text.Encoding]::UTF8.GetBytes($warm)) -ContentType 'application/json; charset=utf-8' -TimeoutSec 180 | Out-Null
    Write-Host 'Прогрев модели выполнен'
} catch {
    Write-Host "Прогрев модели не удался: $($_.Exception.Message)"
}

Set-JarvisStage $Root 'agent' 'Запускаю Elfin Agent'
$ojHome = Join-Path $Root 'openjarvis-home'
New-Item -ItemType Directory -Force -Path $ojHome | Out-Null
$ojPidFile = Join-Path $ojHome 'server.pid'
if (Test-Path $ojPidFile) {
    $oldOjPid = 0
    [void][int]::TryParse(((Get-Content $ojPidFile -Raw).Trim()), [ref]$oldOjPid)
    $oldOj = if ($oldOjPid) { Get-CimInstance Win32_Process -Filter "ProcessId=$oldOjPid" } else { $null }
    $oldCmd = if ($oldOj) { [string]$oldOj.CommandLine } else { '' }
    if (-not $oldOj -or $oldCmd -notlike '*serve*') {
        Remove-Item $ojPidFile, (Join-Path $ojHome 'server.json') -Force -ErrorAction SilentlyContinue
    }
}
Write-JarvisOpenJarvisConfig -Root $Root | Out-Null
$env:OPENJARVIS_HOME = $ojHome
$env:OPENJARVIS_CONFIG = Join-Path $ojHome 'config.toml'
$env:PYTHONUTF8 = '1'
$env:PYTHONIOENCODING = 'utf-8'
$jarvisExe = Join-Path $Root 'vendor\OpenJarvis\.venv\Scripts\jarvis.exe'
$jarvisArgs = @('serve', '--host', '127.0.0.1', '--port', "$agentPort", '--engine', 'llamacpp', '--model', 'jarvis35', '--agent', 'simple')
$ojOut = Join-Path $logDir 'openjarvis.out.log'
$ojErr = Join-Path $logDir 'openjarvis.err.log'
if (-not (Test-PortOpen $agentPort)) {
    $ojProc = Start-Process -FilePath $jarvisExe -ArgumentList $jarvisArgs -WorkingDirectory (Join-Path $Root 'vendor\OpenJarvis') -RedirectStandardOutput $ojOut -RedirectStandardError $ojErr -PassThru -WindowStyle Hidden
    $pids = Read-Pids $Root
    $pids | Add-Member -NotePropertyName openjarvis -NotePropertyValue $ojProc.Id -Force
    Write-Pids $Root $pids
}

if (-not (Wait-HttpOk "http://127.0.0.1:$agentPort/health" 300)) {
    throw 'OpenJarvis не стал healthy. Смотри logs\openjarvis.err.log'
}

Write-Host "llama-server: http://127.0.0.1:$llamaPort"
Write-Host "OpenJarvis:   http://127.0.0.1:$agentPort"
Set-JarvisStage $Root 'servers' 'Серверы запущены'

if (-not $NoGui) {
    # Мост ядра и окно на Rust. Уже открытое окно второй раз не запускается.
    $env:JARVIS_ROOT = $Root
    powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $Root 'gui\scripts\Start.ps1')
    if ($LASTEXITCODE -ne 0) { throw "Не удалось запустить окно (код $LASTEXITCODE). Серверы продолжают работать." }
}
