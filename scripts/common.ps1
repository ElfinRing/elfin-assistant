$ErrorActionPreference = 'Stop'

$script:JarvisScriptsDir = $PSScriptRoot

function Get-JarvisRoot {
    # JARVIS_ROOT имеет приоритет, иначе корень определяется по расположению скрипта.
    $envRoot = [Environment]::GetEnvironmentVariable('JARVIS_ROOT')
    if ($envRoot -and $envRoot.Trim()) {
        $envRoot = $envRoot.Trim().Trim('"')
        if (Test-Path -LiteralPath $envRoot -PathType Container) {
            return (Resolve-Path -LiteralPath $envRoot).ProviderPath.TrimEnd('\')
        }
        Write-Warning "JARVIS_ROOT указывает на несуществующий каталог: $envRoot"
    }
    $dir = if ($script:JarvisScriptsDir) { $script:JarvisScriptsDir } else { $PSScriptRoot }
    if (-not $dir) { throw 'Не удалось определить корень проекта. Задайте JARVIS_ROOT.' }
    return (Split-Path -Parent $dir)
}

function Write-JarvisOpenJarvisConfig {
    param([string]$Root)
    $ojHome = Join-Path $Root 'openjarvis-home'
    New-Item -ItemType Directory -Force -Path $ojHome | Out-Null
    $utf8 = New-Object System.Text.UTF8Encoding($false)
    $text = [IO.File]::ReadAllText((Join-Path $Root 'config\openjarvis.toml'), $utf8)
    $value = ($Root -replace '\\', '/').Replace('"', '\"')
    $text = $text.Replace('"${JARVIS_ROOT}/', '"' + $value + '/')
    $ports = Get-JarvisPorts $Root
    $text = $text.Replace('http://127.0.0.1:8080', "http://127.0.0.1:$($ports.Llama)") -replace '(?m)^port = 8000', "port = $($ports.Agent)"
    $target = Join-Path $ojHome 'config.toml'
    [IO.File]::WriteAllText($target, $text, $utf8)
    return $target
}

function Get-JarvisSavedModel {
    param([string]$Root)
    $cfgPath = Join-Path $Root 'config\selected-model.json'
    if (-not (Test-Path -LiteralPath $cfgPath)) { return '' }
    try {
        $cfg = Get-Content -LiteralPath $cfgPath -Raw -Encoding UTF8 | ConvertFrom-Json
        return [string]$cfg.path
    } catch { return '' }
}

function ConvertTo-JarvisArgList {
    # Start-Process в PowerShell 5.1 не берёт в кавычки аргументы с пробелами.
    param([string[]]$Arguments)
    return @($Arguments | ForEach-Object { if ($_ -match '\s' -and $_ -notmatch '^".*"$') { '"' + $_ + '"' } else { $_ } })
}

function Test-JarvisInsideModels {
    param([string]$Root, [string]$Full)
    $modelsRoot = [IO.Path]::GetFullPath((Join-Path $Root 'models')).TrimEnd('\')
    return $Full.StartsWith($modelsRoot + '\', [System.StringComparison]::OrdinalIgnoreCase)
}

function ConvertTo-JarvisModelRef {
    # Модель из папки models хранится относительным путём, остальные — полным.
    param([string]$Root, [string]$Full)
    if (-not (Test-JarvisInsideModels $Root $Full)) { return $Full }
    $rootFull = [IO.Path]::GetFullPath($Root).TrimEnd('\')
    return $Full.Substring($rootFull.Length).TrimStart('\')
}

function Get-JarvisSavedContext {
    # Свой размер контекста действует только для той модели, для которой он выбран.
    param([string]$Root, [string]$Full)
    $cfg = Read-JarvisJson (Join-Path $Root 'config\selected-model.json')
    if (-not $cfg -or -not $cfg.path -or -not $cfg.ctx) { return 0 }
    $saved = [string]$cfg.path
    if (-not [IO.Path]::IsPathRooted($saved)) { $saved = Join-Path $Root $saved }
    $value = 0
    if ([IO.Path]::GetFullPath($saved) -ne [IO.Path]::GetFullPath($Full)) { return 0 }
    if (-not [int]::TryParse([string]$cfg.ctx, [ref]$value) -or $value -lt 512 -or $value -gt 1048576) { return 0 }
    return $value
}

function Test-JarvisChatModel {
    param([string]$Root, [string]$Path)
    if (-not $Path) { return $false }
    $full = $Path
    if (-not [System.IO.Path]::IsPathRooted($full)) {
        $full = Join-Path $Root $full
    }
    if (-not (Test-Path -LiteralPath $full -PathType Leaf)) { return $false }
    $resolved = (Resolve-Path -LiteralPath $full).ProviderPath
    # Полный путь разрешает модель из любой папки, относительный — только внутри models.
    $outside = $Path -match '^([A-Za-z]:[\\/]|\\\\)'
    if (-not $outside -and -not (Test-JarvisInsideModels $Root $resolved)) { return $false }
    $name = [System.IO.Path]::GetFileName($resolved)
    if ($name -notlike '*.gguf') { return $false }
    if ($name -like '*mmproj*') { return $false }
    return $true
}

function Get-JarvisChatModels {
    param([string]$Root)
    $modelsRoot = Join-Path $Root 'models'
    if (-not (Test-Path $modelsRoot)) { return @() }
    return @(Get-ChildItem -LiteralPath $modelsRoot -Recurse -Filter *.gguf -File -ErrorAction SilentlyContinue |
        Where-Object { $_.Name -notlike '*mmproj*' -and $_.Name -notmatch '-(?!00001-)\d{5}-of-\d{5}' } |
        Sort-Object FullName)
}

function Resolve-JarvisModel {
    param([string]$Root, [string]$Requested = '')
    $candidates = @()
    if ($Requested) { $candidates += $Requested }
    $cfgPath = Join-Path $Root 'config\selected-model.json'
    if (Test-Path $cfgPath) {
        try {
            $cfg = Get-Content $cfgPath -Raw -Encoding UTF8 | ConvertFrom-Json
            if ($cfg.path) { $candidates += [string]$cfg.path }
        } catch {}
    }
    $candidates += 'models\abliterated\Qwen3.5-35B-A3B-Uncensored-HauhauCS-Aggressive-Q4_K_M.gguf'
    foreach ($item in $candidates) {
        if (Test-JarvisChatModel -Root $Root -Path $item) {
            $full = $item
            if (-not [System.IO.Path]::IsPathRooted($full)) { $full = Join-Path $Root $full }
            return (Resolve-Path -LiteralPath $full).ProviderPath
        }
    }
    $found = @(Get-JarvisChatModels -Root $Root)
    if ($found.Count -gt 0) { return $found[0].FullName }
    throw 'В каталоге models нет языковой GGUF-модели.'
}

function Save-JarvisModelChoice {
    param([string]$Root, [string]$ModelPath)
    if (-not (Test-JarvisChatModel -Root $Root -Path $ModelPath)) {
        throw "Нельзя выбрать эту модель: $ModelPath"
    }
    $full = $ModelPath
    if (-not [System.IO.Path]::IsPathRooted($full)) { $full = Join-Path $Root $full }
    $resolved = (Resolve-Path -LiteralPath $full).ProviderPath
    $rel = ConvertTo-JarvisModelRef $Root $resolved
    $cfgDir = Join-Path $Root 'config'
    New-Item -ItemType Directory -Force -Path $cfgDir | Out-Null
    $choice = [ordered]@{ path = $rel }
    $savedCtx = Get-JarvisSavedContext $Root $resolved
    if ($savedCtx) { $choice.ctx = $savedCtx }
    $payload = $choice | ConvertTo-Json
    Set-Content -Path (Join-Path $cfgDir 'selected-model.json') -Value $payload -Encoding UTF8
}

function Test-JarvisNoModel {
    # Ни выбранной, ни скачанной языковой модели нет.
    param([string]$Root)
    $saved = Get-JarvisSavedModel $Root
    if ($saved -and (Test-JarvisChatModel -Root $Root -Path $saved)) { return $false }
    return @(Get-JarvisChatModels -Root $Root).Count -eq 0
}

function Test-JarvisModelLater {
    # При установке выбран вариант «Будут установлены позднее». Выбор модели заменяет эту запись.
    param([string]$Root)
    $cfg = Read-JarvisJson (Join-Path $Root 'config\selected-model.json')
    return [bool]($cfg -and $cfg.later) -and (Test-JarvisNoModel $Root)
}

function Save-JarvisModelLater {
    param([string]$Root)
    if (Test-JarvisNoModel $Root) { Write-JarvisJson (Join-Path $Root 'config\selected-model.json') ([ordered]@{ later = $true }) }
}

function Get-PidsPath {
    param([string]$Root)
    return (Join-Path $Root 'runtime\pids.json')
}

function Read-Pids {
    param([string]$Root)
    $path = Get-PidsPath $Root
    if (Test-Path $path) {
        return Get-Content $path -Raw -Encoding UTF8 | ConvertFrom-Json
    }
    return [pscustomobject]@{}
}

function Write-Pids {
    param([string]$Root, $Object)
    $runtime = Join-Path $Root 'runtime'
    New-Item -ItemType Directory -Force -Path $runtime | Out-Null
    ($Object | ConvertTo-Json) | Set-Content -Path (Get-PidsPath $Root) -Encoding UTF8
}

function Test-PortOpen {
    param([int]$Port)
    $conn = Get-NetTCPConnection -LocalPort $Port -State Listen -ErrorAction SilentlyContinue
    return [bool]$conn
}

function Wait-HttpOk {
    param([string]$Url, [int]$TimeoutSec = 180)
    $deadline = (Get-Date).AddSeconds($TimeoutSec)
    while ((Get-Date) -lt $deadline) {
        try {
            $r = Invoke-WebRequest -Uri $Url -UseBasicParsing -TimeoutSec 3
            if ($r.StatusCode -ge 200 -and $r.StatusCode -lt 300) { return $true }
        } catch {}
        Start-Sleep -Seconds 2
    }
    return $false
}

function Get-FileSha256 {
    param([string]$Path)
    return (Get-FileHash -Algorithm SHA256 -LiteralPath $Path).Hash.ToLowerInvariant()
}

function Send-JarvisEvent {
    # Событие для окна установщика: одна строка JSON в файле из JARVIS_SETUP_EVENTS.
    param([hashtable]$Event)
    if (-not $env:JARVIS_SETUP_EVENTS) { return }
    $line = ($Event | ConvertTo-Json -Compress -Depth 5) + "`n"
    for ($i = 0; $i -lt 20; $i++) {
        try { [IO.File]::AppendAllText($env:JARVIS_SETUP_EVENTS, $line, (New-Object System.Text.UTF8Encoding($false))); return }
        catch { Start-Sleep -Milliseconds 25 }
    }
}

function Send-JarvisFile {
    param([string]$Path, [string]$State, [string]$Hash = '')
    if ($env:JARVIS_SETUP_EVENTS) { Send-JarvisEvent @{ t = 'file'; path = $Path; state = $State; hash = $Hash } }
}

function Get-JarvisCurlQuiet {
    # Окно установщика само следит за размером файла, таблица curl ему не нужна.
    if ($env:JARVIS_SETUP_EVENTS) { return @('-sS') }
    return @()
}

function Save-Download {
    param(
        [string]$Url,
        [string]$OutFile,
        [string]$Sha256 = '',
        [long]$ExpectedSize = 0
    )
    $dir = Split-Path $OutFile -Parent
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    if ((Test-Path -LiteralPath $OutFile) -and ($ExpectedSize -le 0 -or (Get-Item -LiteralPath $OutFile).Length -eq $ExpectedSize)) {
        if ($Sha256) {
            if ($ExpectedSize -gt 2GB) { Write-Host "Проверка SHA-256: $OutFile" }
            Send-JarvisFile $OutFile 'verify'
            $actual = Get-FileSha256 $OutFile
            if ($actual -eq $Sha256.ToLowerInvariant()) {
                Send-JarvisFile $OutFile 'done' $actual
                Write-Host "Уже есть: $OutFile"
                return
            }
        } elseif ($ExpectedSize -gt 0) {
            Send-JarvisFile $OutFile 'done'
            Write-Host "Уже есть: $OutFile"
            return
        }
    }
    $partial = "$OutFile.partial"
    Write-Host "Скачивание: $Url"
    Write-Host "Путь: $OutFile"
    Send-JarvisFile $OutFile 'download'
    $have = if (Test-Path -LiteralPath $partial) { (Get-Item -LiteralPath $partial).Length } else { 0 }
    if ($ExpectedSize -gt 0 -and $have -gt $ExpectedSize) { Remove-Item -LiteralPath $partial -Force; $have = 0 }
    if ($ExpectedSize -le 0 -or $have -lt $ExpectedSize) {
        $quiet = @(Get-JarvisCurlQuiet)
        & curl.exe @quiet -L --fail --retry 8 --retry-all-errors -C - -o $partial $Url
        if ($LASTEXITCODE -ne 0) { Send-JarvisFile $OutFile 'failed'; throw "Ошибка загрузки $Url (curl $LASTEXITCODE). Повторный запуск продолжит загрузку." }
    }
    if ($ExpectedSize -gt 0 -and ((Get-Item -LiteralPath $partial).Length -ne $ExpectedSize)) {
        Send-JarvisFile $OutFile 'failed'
        throw "Размер не совпал для $OutFile"
    }
    $actual = ''
    if ($Sha256) {
        Send-JarvisFile $OutFile 'verify'
        $actual = Get-FileSha256 $partial
        if ($actual -ne $Sha256.ToLowerInvariant()) {
            Send-JarvisFile $OutFile 'mismatch' $actual
            Remove-Item -LiteralPath $partial -Force
            throw "SHA256 не совпал для $OutFile : $actual"
        }
    }
    Move-Item -Force -LiteralPath $partial -Destination $OutFile
    Send-JarvisFile $OutFile 'done' $actual
}

function Read-JarvisJson {
    param([string]$Path)
    if (-not (Test-Path -LiteralPath $Path)) { return $null }
    try { return ([IO.File]::ReadAllText($Path) | ConvertFrom-Json) } catch { return $null }
}

function Write-JarvisJson {
    param([string]$Path, $Object)
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $Path) | Out-Null
    $tmp = "$Path.$PID.tmp"
    [IO.File]::WriteAllText($tmp, ($Object | ConvertTo-Json -Compress), (New-Object System.Text.UTF8Encoding($false)))
    try {
        if (Test-Path -LiteralPath $Path) { [IO.File]::Replace($tmp, $Path, [NullString]::Value) } else { [IO.File]::Move($tmp, $Path) }
    } catch {
        Copy-Item -LiteralPath $tmp -Destination $Path -Force -ErrorAction SilentlyContinue
        Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue
    }
}

function Get-JarvisPorts {
    # Другие порты нужны только второй, изолированной установке.
    param([string]$Root)
    $cfg = Read-JarvisJson (Join-Path $Root 'config\ports.json')
    $out = @{}
    foreach ($item in @(@('Llama', 'llama', 'JARVIS_LLAMA_PORT', 8080), @('Agent', 'openjarvis', 'JARVIS_AGENT_PORT', 8000), @('Bridge', 'bridge', 'JARVIS_BRIDGE_PORT', 8765))) {
        $raw = [Environment]::GetEnvironmentVariable($item[2])
        if (-not $raw -and $cfg) { $raw = $cfg.($item[1]) }
        $value = 0
        if (-not ($raw -and [int]::TryParse([string]$raw, [ref]$value) -and $value -ge 1024 -and $value -le 65535)) { $value = $item[3] }
        $out[$item[0]] = $value
    }
    return [pscustomobject]$out
}

function Get-JarvisProfile {
    # Выбранный профиль, а до первого выбора — профиль последнего запуска.
    param([string]$Root)
    foreach ($file in 'config\selected-profile.json', 'runtime\launch-plan.json') {
        $cfg = Read-JarvisJson (Join-Path $Root $file)
        if ($cfg -and @('voice', 'code', 'vision', 'fit') -contains [string]$cfg.profile) { return [string]$cfg.profile }
    }
    return 'voice'
}

function Save-JarvisProfile {
    param([string]$Root, [string]$Name)
    Write-JarvisJson (Join-Path $Root 'config\selected-profile.json') ([ordered]@{ profile = $Name })
}

function Set-JarvisStage {
    # Ход запуска для окна Элфина.
    param([string]$Root, [string]$Stage, [string]$Text = '')
    try { Write-JarvisJson (Join-Path $Root 'runtime\launch-status.json') ([ordered]@{ stage = $Stage; text = $Text }) } catch {}
}

function Get-JarvisServerProcesses {
    # Процессы серверов только этой установки: по порту, пути и записанным PID.
    param([string]$Root, [ValidateSet('llama', 'openjarvis', 'bridge')][string]$Kind)
    $ports = Get-JarvisPorts $Root
    $all = @(Get-CimInstance Win32_Process)
    $saved = [int]((Read-Pids $Root).$Kind)
    $prefix = $Root.TrimEnd('\') + '\'
    $port = @{ llama = $ports.Llama; openjarvis = $ports.Agent; bridge = $ports.Bridge }[$Kind]
    $owners = @(Get-NetTCPConnection -LocalPort $port -State Listen -ErrorAction SilentlyContinue | ForEach-Object { [int]$_.OwningProcess })
    $match = switch ($Kind) {
        'llama' { { param($p) $p.Name -eq 'llama-server.exe' -and [string]$p.CommandLine -like '*llama.cpp*' } }
        'openjarvis' { { param($p) $p.Name -match '^(jarvis|python.*)\.exe$' -and [string]$p.CommandLine -like '*OpenJarvis*serve*' } }
        'bridge' { { param($p) $p.Name -like 'python*.exe' -and [string]$p.CommandLine -like '*jarvis_local.bridge*' } }
    }
    $candidates = @($all | Where-Object { & $match $_ })
    $ids = New-Object 'System.Collections.Generic.HashSet[int]'
    foreach ($p in $candidates) {
        $cmd = [string]$p.CommandLine
        $mine = ($saved -and $p.ProcessId -eq $saved) -or ($owners -contains [int]$p.ProcessId)
        if (-not $mine) {
            if ($Kind -eq 'bridge') {
                $mine = ([string]$p.ExecutablePath).StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)
            } else {
                $mine = $cmd -match ("--port[ =]`"?" + $port + "`"?(\s|$)")
            }
        }
        if ($mine) { [void]$ids.Add([int]$p.ProcessId) }
    }
    # Лаунчер окружения Python и его дочерний интерпретатор — один сервер.
    do {
        $added = $false
        foreach ($p in $candidates) {
            $id = [int]$p.ProcessId; $parent = [int]$p.ParentProcessId
            if ($ids.Contains($parent) -and $ids.Add($id)) { $added = $true }
            if ($ids.Contains($id) -and ($candidates | Where-Object { $_.ProcessId -eq $parent }) -and $ids.Add($parent)) { $added = $true }
        }
    } while ($added)
    $found = @($candidates | Where-Object { $ids.Contains([int]$_.ProcessId) })
    if ($Kind -eq 'bridge') {
        $found += @($all | Where-Object { $_.Name -like 'python*.exe' -and [string]$_.CommandLine -like '*speaker_worker.py*' -and ([string]$_.CommandLine).IndexOf($prefix, [StringComparison]::OrdinalIgnoreCase) -ge 0 })
        $kids = @($all | Where-Object { $ids.Contains([int]$_.ParentProcessId) -and [string]$_.CommandLine -like '*speaker_worker.py*' })
        $kidIds = @($kids | ForEach-Object { $_.ProcessId })
        $found += $kids + @($all | Where-Object { $kidIds -contains $_.ParentProcessId -and [string]$_.CommandLine -like '*speaker_worker.py*' })
    }
    return @($found | Sort-Object ProcessId -Unique)
}

function Stop-JarvisServer {
    param([string]$Root, [string]$Kind)
    foreach ($p in @(Get-JarvisServerProcesses -Root $Root -Kind $Kind)) {
        Write-Host "Останавливаю $Kind PID $($p.ProcessId)"
        Stop-Process -Id $p.ProcessId -Force -ErrorAction SilentlyContinue
    }
}
