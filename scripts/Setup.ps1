param(
    # Только отчёт о компонентах: ничего не скачивается и не меняется.
    [switch]$Check,
    # В режиме проверки дополнительно сверить SHA-256 всех файлов.
    [switch]$VerifyHashes,
    # Не скачивать языковую модель и проектор.
    [switch]$SkipModels,
    # auto — под железо; main — основная модель Qwen4; либо id из manifest.json.
    [string]$Model = 'auto',
    # JSON с описанием другого железа для -Check.
    [string]$SimulateHardware = '',
    # Принять обновлённую модель Silero с этим SHA-256.
    [string]$AcceptSilero = '',
    # Задавать вопросы в консоли (используется установщиком).
    [switch]$Interactive,
    # Язык программы: id пакета из папки locales. По умолчанию — сохранённый.
    [string]$Language = '',
    # Только составить план загрузок в этот JSON-файл (используется окном установщика).
    [string]$Plan = '',
    # Папка будущей установки для -Plan; её может ещё не быть.
    [string]$PlanRoot = '',
    # Только скачать и выбрать языковую модель (используется разделом «Сервис»).
    [switch]$ModelOnly,
    # Записать в этот JSON-файл каталог моделей с оценкой под этот компьютер.
    [string]$ModelCatalog = ''
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
. (Join-Path $PSScriptRoot 'common.ps1')
. (Join-Path $PSScriptRoot 'hardware.ps1')
. (Join-Path $PSScriptRoot 'language.ps1')
$Root = Get-JarvisRoot
$Source = $Root
if ($Plan -or $ModelCatalog) {
    $Check = [switch]$true
    if ($PlanRoot) { $Root = [IO.Path]::GetFullPath($PlanRoot).TrimEnd('\') }
}
$langPacks = @(Get-JarvisLangPacks $Source)
$savedLang = Get-JarvisSavedLanguage $Root
if ($Language) { $langId = Select-JarvisLanguage -Packs $langPacks -Requested $Language }
elseif (@($langPacks | Where-Object { $_.Id -eq $savedLang }).Count) { $langId = $savedLang }
elseif ($Check) { $langId = 'ru' }
# Уже установленная программа без сохранённого выбора работала на русском.
elseif (Test-Path -LiteralPath (Join-Path $Root '.venv-voice\Scripts\python.exe')) { $langId = 'ru' }
else { $langId = Select-JarvisLanguage -Packs $langPacks -Quiet:(-not $Interactive) }
Use-JarvisLanguage $langPacks $langId
if (-not $Check -and $langId -ne $savedLang) { Save-JarvisLanguage $Root $langId }
trap {
    if ($ModelCatalog) { exit 2 }
    if ($Plan) { [IO.File]::WriteAllText($Plan, (@{ error = (T ([string]$_.Exception.Message)) } | ConvertTo-Json -Compress), (New-Object System.Text.UTF8Encoding($false))); exit 2 }
    if (-not $script:JarvisLang -and -not $env:JARVIS_SETUP_EVENTS) { break }
    Write-Host (T $_.Exception.Message) -ForegroundColor Red
    exit 1
}
if ($SimulateHardware -and -not $Check) { throw '-SimulateHardware работает только вместе с -Check.' }
Set-Location -LiteralPath $Source
if (-not $Interactive) { Write-JarvisBrand }
Write-Host "Корень проекта: $Root"
if ($Root.Length -gt 120) { Write-Warning 'Путь к папке длиннее 120 символов. Если установка не удастся, перенесите папку ближе к корню диска.' }
$env:PYTHONUTF8 = '1'
$env:PYTHONIOENCODING = 'utf-8'

$manifest = Get-JarvisManifest $Source
$downloads = Join-Path $Root 'downloads'
$uv = Join-Path $Root 'vendor\uv\uv.exe'
$llamaDir = Join-Path $Root 'vendor\llama.cpp'
$llamaExe = Join-Path $llamaDir 'llama-server.exe'
$oj = Join-Path $Root 'vendor\OpenJarvis'
$ojExe = Join-Path $oj '.venv\Scripts\jarvis.exe'
$voskDir = Join-Path $Root ($manifest.models.vosk_small_ru.dir -replace '/', '\')

function Invoke-Step {
    param([string]$What, [string]$Exe, [string[]]$Arguments)
    $ErrorActionPreference = 'Continue'
    Send-JarvisEvent @{ t = 'step'; text = (T $What) }
    & $Exe @Arguments 2>&1 | ForEach-Object { Write-Host "$_" }
    if ($LASTEXITCODE -ne 0) { throw "$What завершилось с ошибкой (код $LASTEXITCODE)." }
}

function Expand-Component {
    param([string]$Title, $Component)
    foreach ($f in @($Component.files)) {
        $url = if ($f.url) { [string]$f.url } else { "https://huggingface.co/$($Component.repo)/resolve/$($Component.revision)/$($f.file)" }
        if (-not $f.sha256) { throw "В manifest.json нет SHA-256 для $($f.path)" }
        [pscustomobject]@{ Title = $Title; Url = $url; Path = (Join-Path $Root ($f.path -replace '/', '\')); Size = [long]$f.size; Sha256 = [string]$f.sha256; Mutable = [bool]$Component.mutable }
    }
}

function Get-ModelFiles {
    param($Entry)
    Expand-Component "Модель $($Entry.title)" ([pscustomobject]@{ repo = $Entry.repo; revision = $Entry.revision; files = @($Entry.model) })
    Expand-Component "Проектор $($Entry.title)" ([pscustomobject]@{ repo = $Entry.repo; revision = $Entry.revision; files = @($Entry.mmproj) })
}

$sileroAccepted = Join-Path $Root 'config\silero-accepted.json'

function Get-AcceptedSilero {
    $cfg = Read-JarvisJson $sileroAccepted
    if ($cfg -and $cfg.sha256) { return $cfg }
    return $null
}

function Test-TorchPackage {
    param([string]$Path)
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    try {
        $zip = [IO.Compression.ZipFile]::OpenRead($Path)
        try { return [bool]($zip.Entries | Where-Object { $_.FullName -like '*tts_models*' } | Select-Object -First 1) } finally { $zip.Dispose() }
    } catch { return $false }
}

function Install-MutableFile {
    # Файл по постоянному адресу. Изменённую версию ставим только с явного согласия пользователя.
    param($File)
    $accepted = Get-AcceptedSilero
    $known = @($File.Sha256)
    if ($accepted) { $known += [string]$accepted.sha256 }
    if (Test-Path -LiteralPath $File.Path) {
        Send-JarvisFile $File.Path 'verify'
        $have = Get-FileSha256 $File.Path
        if ($known -contains $have) { Send-JarvisFile $File.Path 'done' $have; Write-Host "Уже есть: $($File.Path)"; return }
        Write-Warning "Файл $($File.Path) не совпадает с известной контрольной суммой."
    }
    $dir = Split-Path -Parent $File.Path
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    $held = "$($File.Path).unverified"
    $heldHash = if (Test-Path -LiteralPath $held) { Get-FileSha256 $held } else { '' }
    if (-not ($AcceptSilero -and $heldHash -eq $AcceptSilero.ToLowerInvariant())) {
        $part = "$($File.Path).partial"
        Remove-Item -LiteralPath $part -Force -ErrorAction SilentlyContinue
        Write-Host "Скачивание: $($File.Url)"
        Send-JarvisFile $File.Path 'download'
        $quiet = @(Get-JarvisCurlQuiet)
        $ErrorActionPreference = 'Continue'
        & curl.exe @quiet -L --fail --proto '=https' --retry 5 -o $part $File.Url
        $code = $LASTEXITCODE
        $ErrorActionPreference = 'Stop'
        if ($code -ne 0) {
            Remove-Item -LiteralPath $part -Force -ErrorAction SilentlyContinue
            Send-JarvisFile $File.Path 'skipped'
            Write-Warning "Модель Silero не скачалась (curl $code). Пока будет звучать голос Windows; повторный запуск установки скачает модель."
            return
        }
        Move-Item -LiteralPath $part -Destination $held -Force
        Send-JarvisFile $File.Path 'verify'
        $heldHash = Get-FileSha256 $held
    }
    $size = (Get-Item -LiteralPath $held).Length
    if ($known -contains $heldHash) {
        Move-Item -LiteralPath $held -Destination $File.Path -Force
        Send-JarvisFile $File.Path 'done' $heldHash
        return
    }
    if (-not (Test-TorchPackage $held)) {
        Remove-Item -LiteralPath $held -Force
        Send-JarvisFile $File.Path 'skipped'
        Write-Warning 'С сервера Silero пришёл файл неизвестного формата. Он удалён, будет звучать голос Windows.'
        return
    }
    Write-Warning 'Файл модели Silero на сервере отличается от проверенного.'
    Write-Host "  Адрес:      $($File.Url)"
    Write-Host "  Ожидался:   $($File.Sha256) ($($File.Size) байт)"
    Write-Host "  Получен:    $heldHash ($size байт)"
    $ok = $AcceptSilero -and $AcceptSilero.ToLowerInvariant() -eq $heldHash
    if (-not $ok -and $env:JARVIS_SETUP_EVENTS) {
        # Тот же вопрос задаёт окно установщика и кладёт ответ в файл.
        $reply = "$env:JARVIS_SETUP_EVENTS.reply"
        Remove-Item -LiteralPath $reply -Force -ErrorAction SilentlyContinue
        Send-JarvisFile $File.Path 'mismatch' $heldHash
        Send-JarvisEvent @{ t = 'ask'; id = 'silero'; url = $File.Url; expected = $File.Sha256; expected_size = $File.Size; actual = $heldHash; actual_size = $size }
        while (-not (Test-Path -LiteralPath $reply)) { Start-Sleep -Milliseconds 300 }
        Start-Sleep -Milliseconds 100
        $ok = ([IO.File]::ReadAllText($reply).Trim() -eq 'yes')
        Remove-Item -LiteralPath $reply -Force -ErrorAction SilentlyContinue
    }
    elseif (-not $ok -and $Interactive) {
        Write-Host '  Обычно так бывает, когда авторы Silero обновляют модель. Модель содержит исполняемый код.'
        $answer = Read-Host (T '  Доверять этому файлу и установить его? (да/нет)')
        $ok = Test-JarvisYes $answer
    }
    if ($ok) {
        Write-JarvisJson $sileroAccepted ([ordered]@{ sha256 = $heldHash; size = $size; url = $File.Url; accepted_at = (Get-Date).ToString('s') })
        Move-Item -LiteralPath $held -Destination $File.Path -Force
        Send-JarvisFile $File.Path 'done' $heldHash
        Write-Host 'Новая версия Silero принята.'
    } else {
        Send-JarvisFile $File.Path 'skipped'
        Write-Warning "Новая модель Silero не установлена, будет звучать голос Windows. Чтобы принять её: powershell -NoProfile -ExecutionPolicy Bypass -File scripts\Setup.ps1 -AcceptSilero $heldHash"
    }
}

function Install-Files {
    param($Files)
    foreach ($f in @($Files)) {
        if ($f.Mutable) { Install-MutableFile $f }
        else { Save-Download -Url $f.Url -OutFile $f.Path -Sha256 $f.Sha256 -ExpectedSize $f.Size }
    }
}

function Get-FileState {
    param($File)
    if (-not (Test-Path -LiteralPath $File.Path)) { return 'нет' }
    if ($File.Mutable) {
        $accepted = Get-AcceptedSilero
        if ($accepted -and (Get-Item -LiteralPath $File.Path).Length -eq [long]$accepted.size) {
            if ($VerifyHashes -and (Get-FileSha256 $File.Path) -ne [string]$accepted.sha256) { return 'SHA-256 не совпадает' }
            return 'есть'
        }
    }
    if ((Get-Item -LiteralPath $File.Path).Length -ne $File.Size) { return 'размер не совпадает' }
    if ($VerifyHashes -and (Get-FileSha256 $File.Path) -ne $File.Sha256) { return 'SHA-256 не совпадает' }
    return 'есть'
}

function Read-Lock {
    param([string]$Path)
    $map = @{}
    foreach ($line in Get-Content -LiteralPath $Path) {
        if ($line -match '^\s*([A-Za-z0-9_.\-]+)==([^\s;]+)') { $map[($Matches[1].ToLowerInvariant() -replace '[_.]', '-')] = $Matches[2] }
    }
    return $map
}

function Get-VenvMissing {
    param([string]$Venv, [string]$Lock)
    $want = Read-Lock $Lock
    $py = Join-Path $Venv 'Scripts\python.exe'
    if (-not (Test-Path -LiteralPath $py)) { return @($want.Keys | Sort-Object) }
    $code = "import importlib.metadata as m; print('\n'.join((d.metadata['Name'] or '')+'=='+d.version for d in m.distributions()))"
    $res = Invoke-JarvisNative $py @('-c', $code)
    if ($res.Code -ne 0) { return @($want.Keys | Sort-Object) }
    $have = @{}
    foreach ($line in ($res.Text -split "`n")) {
        if ($line -match '^(.+)==(.+)$') { $have[($Matches[1].ToLowerInvariant() -replace '[_.]', '-')] = $Matches[2].Trim() }
    }
    return @($want.Keys | Where-Object { $have[$_] -ne $want[$_] } | Sort-Object)
}

function Install-Venv {
    param([string]$Venv, [string]$Lock, [string[]]$Extra = @())
    $py = Join-Path $Venv 'Scripts\python.exe'
    if (Test-Path -LiteralPath $py) {
        if (@(Get-VenvMissing $Venv $Lock).Count -eq 0) { Write-Host "Уже есть: $Venv"; return }
        if ((Invoke-JarvisNative $py @('-c', 'print(1)')).Code -ne 0) {
            # Окружение перенесено с другого компьютера или из другого профиля.
            Invoke-Step "Восстановление $Venv" $uv @('venv', $Venv, '--python', '3.11', '--allow-existing')
        }
    } else {
        Invoke-Step "Создание $Venv" $uv @('venv', $Venv, '--python', '3.11', '--allow-existing')
    }
    Invoke-Step "Установка пакетов в $Venv" $uv (@('pip', 'install', '--python', $py, '-r', $Lock, '--link-mode=copy') + $Extra)
    $left = @(Get-VenvMissing $Venv $Lock)
    if ($left.Count -gt 0) { throw "В $Venv не установились: $($left -join ', ')" }
}

function Find-Browser {
    $bases = @(${env:ProgramFiles(x86)}, $env:ProgramFiles, $env:LOCALAPPDATA) | Where-Object { $_ }
    foreach ($b in $bases) {
        if (Test-Path -LiteralPath (Join-Path $b 'Microsoft\Edge\Application\msedge.exe')) { return 'Microsoft Edge' }
        if (Test-Path -LiteralPath (Join-Path $b 'Google\Chrome\Application\chrome.exe')) { return 'Google Chrome' }
    }
    $pw = if ($env:PLAYWRIGHT_BROWSERS_PATH) { $env:PLAYWRIGHT_BROWSERS_PATH } else { Join-Path $env:LOCALAPPDATA 'ms-playwright' }
    if (Get-ChildItem -LiteralPath $pw -Filter 'chromium*' -Directory -ErrorAction SilentlyContinue) { return 'Chromium (Playwright)' }
    return ''
}

function Get-FreeBytes {
    $dir = Join-Path $Root 'models'
    if (-not (Test-Path -LiteralPath $dir)) { $dir = $Root }
    $item = if (Test-Path -LiteralPath $dir) { Get-Item -LiteralPath $dir -Force } else { $null }
    if ($item -and $item.Target) { $dir = [string]@($item.Target)[0] }
    try { return (New-Object IO.DriveInfo ([IO.Path]::GetPathRoot($dir))).AvailableFreeSpace } catch { return [long]::MaxValue }
}

function Resolve-SetupModel {
    param($Hw)
    if ($Model -eq 'auto') {
        # Уже выбранная модель из каталога сохраняется при повторном запуске.
        $saved = Get-JarvisSavedModel $Root
        if ($saved -and (Test-JarvisChatModel -Root $Root -Path $saved)) {
            $entry = Get-JarvisCatalogEntry $manifest $saved
            if ($entry) { return $entry }
        }
    }
    return Select-JarvisCatalogModel -Manifest $manifest -Hw $Hw -Id $Model
}

$speech = @(
    Expand-Component 'Whisper (распознавание речи)' $manifest.models.faster_whisper_small
    Expand-Component 'ECAPA (проверка голоса)' $manifest.models.ecapa
    Expand-Component 'Silero (озвучка)' $manifest.models.silero
    Expand-Component 'Эмбеддинги (память диалога)' $manifest.models.embeddings
    Expand-Component 'Piper (запасной голос)' $manifest.models.piper_denis
)
# Речевые модели языковых пакетов необязательны: без них звучит голос Windows.
$langFiles = @(foreach ($lp in $langPacks) { Get-JarvisLangDownloads $langPacks $lp.Id $Root }) | Sort-Object Path -Unique
$langFiles = @($langFiles | Where-Object { $_ })
$venvs = @(
    [pscustomobject]@{ Title = 'Окружение ядра и речи .venv-voice'; Dir = (Join-Path $Root '.venv-voice'); Lock = (Join-Path $Source 'requirements-voice.lock.txt'); Extra = @() }
    [pscustomobject]@{ Title = 'Окружение ECAPA и Silero .venv-spk'; Dir = (Join-Path $Root '.venv-spk'); Lock = (Join-Path $Source 'requirements-spk.lock.txt')
        Extra = @('--extra-index-url', 'https://download.pytorch.org/whl/cpu', '--index-strategy', 'unsafe-best-match') }
)
foreach ($v in $venvs) { if (-not (Test-Path -LiteralPath $v.Lock)) { throw "Нет файла зависимостей $($v.Lock)" } }

function Get-MissingBytes {
    param($Files)
    $sum = [long]0
    foreach ($f in @($Files)) {
        if ((Test-Path -LiteralPath $f.Path) -and (Get-Item -LiteralPath $f.Path).Length -eq $f.Size) { continue }
        $sum += $f.Size
        $part = "$($f.Path).partial"
        if (Test-Path -LiteralPath $part) { $sum -= (Get-Item -LiteralPath $part).Length }
    }
    return [Math]::Max([long]0, $sum)
}

function New-PlanFile {
    param($File, [string]$Group, [bool]$Optional = $false, [string]$State = '')
    if (-not $State) { $State = Get-FileState $File }
    $part = "$($File.Path).partial"
    $have = if ($State -ne 'есть' -and (Test-Path -LiteralPath $part)) { (Get-Item -LiteralPath $part).Length } else { 0 }
    $code = switch ($State) { 'есть' { 'ok' } 'нет' { 'missing' } 'размер не совпадает' { 'size' } default { 'hash' } }
    [ordered]@{
        group = $Group; title = (T $File.Title); path = $File.Path; name = [IO.Path]::GetFileName($File.Path); url = $File.Url
        size = [long]$File.Size; sha256 = ([string]$File.Sha256).ToLowerInvariant(); state = $code; partial = [long]$have
        optional = $Optional; mutable = [bool]$File.Mutable
    }
}

function New-PlanArchive {
    param([string]$Group, [string]$Title, [string]$Name, $Url, $Size, $Sha, [bool]$Installed, [bool]$Optional = $false)
    $f = [pscustomobject]@{ Title = $Title; Url = [string]$Url; Path = (Join-Path $downloads $Name); Size = [long]$Size; Sha256 = [string]$Sha; Mutable = $false }
    New-PlanFile $f $Group $Optional $(if ($Installed) { 'есть' } else { Get-FileState $f })
}

if ($ModelCatalog) {
    $hw = Get-JarvisHardware -Root $Root
    $best = Select-JarvisCatalogModel -Manifest $manifest -Hw $hw -Id 'auto'
    $list = @(foreach ($e in @($manifest.llm_catalog)) {
        [ordered]@{
            id = [string]$e.id; title = [string]$e.title; recommended = ($e.id -eq $best.id); fits = [bool](Test-JarvisCatalogFit $e $hw)
            files = @(foreach ($f in @(Get-ModelFiles $e)) { [ordered]@{ path = $f.Path; size = $f.Size } })
        }
    })
    [IO.File]::WriteAllText($ModelCatalog, (ConvertTo-Json -InputObject @{ models = $list } -Depth 6 -Compress), (New-Object System.Text.UTF8Encoding($false)))
    exit 0
}
if ($ModelOnly) {
    $entry = Select-JarvisCatalogModel -Manifest $manifest -Hw (Get-JarvisHardware -Root $Root) -Id $Model
    $modelFiles = @(Get-ModelFiles $entry)
    $need = Get-MissingBytes $modelFiles
    if ($need -gt 0 -and $need + 2GB -gt (Get-FreeBytes)) { throw 'Недостаточно места на диске. Освободите место или выберите модель поменьше.' }
    # Проектор первым: прерванная загрузка не оставляет модель, которая выглядит установленной.
    [array]::Reverse($modelFiles)
    Install-Files $modelFiles
    Save-JarvisModelChoice -Root $Root -ModelPath ($entry.model.path -replace '/', '\')
    exit 0
}

if ($Plan) {
    $hwRoot = if (Test-Path -LiteralPath $llamaExe) { $Root } else { $Source }
    $hw = Get-JarvisHardware -Root $hwRoot -Simulate $SimulateHardware
    $entry = if ($SimulateHardware) { Select-JarvisCatalogModel -Manifest $manifest -Hw $hw -Id $Model } else { Resolve-SetupModel $hw }
    $best = Select-JarvisCatalogModel -Manifest $manifest -Hw $hw -Id 'auto'
    $saved = Get-JarvisSavedModel $Root
    $files = New-Object System.Collections.ArrayList
    [void]$files.Add((New-PlanArchive 'tools' "uv $($manifest.uv.version)" 'uv-x86_64-pc-windows-msvc.zip' $manifest.uv.url $manifest.uv.size $manifest.uv.sha256 (Test-Path -LiteralPath $uv)))
    [void]$files.Add((New-PlanArchive 'tools' "llama.cpp $($manifest.llama_cpp.tag) (Vulkan)" $manifest.llama_cpp.asset $manifest.llama_cpp.url $manifest.llama_cpp.size $manifest.llama_cpp.sha256 (Test-Path -LiteralPath $llamaExe)))
    $ojm = $manifest.openjarvis
    [void]$files.Add((New-PlanArchive 'agent' 'OpenJarvis' "OpenJarvis-$($ojm.commit).zip" $ojm.archive $ojm.archive_size $ojm.archive_sha256 (Test-Path -LiteralPath (Join-Path $oj 'pyproject.toml'))))
    $vosk = $manifest.models.vosk_small_ru
    [void]$files.Add((New-PlanArchive 'speech' 'Vosk (обращение «Элфин»)' 'vosk-model-small-ru-0.22.zip' $vosk.url $vosk.size $vosk.sha256 (Test-Path -LiteralPath (Join-Path $voskDir 'am\final.mdl'))))
    foreach ($f in $speech) { [void]$files.Add((New-PlanFile $f 'speech' ([bool]$f.Mutable))) }
    foreach ($lf in $langFiles) {
        $state = if ($lf.Dir -and (Test-Path -LiteralPath $lf.Dir)) { 'есть' } else { '' }
        [void]$files.Add((New-PlanFile $lf 'speech' $true $state))
    }
    $catalog = @(foreach ($e in @($manifest.llm_catalog)) {
        $mf = @(Get-ModelFiles $e)
        [ordered]@{
            id = [string]$e.id; title = [string]$e.title; recommended = ($e.id -eq $best.id); fits = [bool](Test-JarvisCatalogFit $e $hw)
            need = [long](Get-MissingBytes $mf)
            files = @(foreach ($f in $mf) { New-PlanFile $f 'model' })
        }
    })
    $steps = @(foreach ($v in $venvs) {
        $total = (Read-Lock $v.Lock).Count
        [ordered]@{ title = (T $v.Title); total = $total; missing = @(Get-VenvMissing $v.Dir $v.Lock).Count }
    })
    $need = Get-MissingBytes (@($speech) + @($langFiles | Where-Object { -not ($_.Dir -and (Test-Path -LiteralPath $_.Dir)) }))
    $free = Get-FreeBytes
    $sys = Join-Path $env:SystemRoot 'System32'
    $redist = @('vcruntime140.dll', 'vcruntime140_1.dll', 'msvcp140.dll' | Where-Object { -not (Test-Path -LiteralPath (Join-Path $sys $_)) }).Count -gt 0
    $out = [ordered]@{
        root = $Root; language = $langId; hardware = (T (Format-JarvisHardware $hw)); model = [string]$entry.id
        saved_model = [bool]($saved -and (Test-JarvisChatModel -Root $Root -Path $saved))
        later = [bool](Test-JarvisModelLater $Root); no_model = [bool](Test-JarvisNoModel $Root)
        need = [long]$need; free = $(if ($free -eq [long]::MaxValue) { -1 } else { [long]$free }); reserve = [long]2GB
        redist = $redist; browser = (Find-Browser); python = [string]$manifest.python
        verified = [bool]$VerifyHashes; venvs = $steps; files = @($files); catalog = $catalog
    }
    [IO.File]::WriteAllText($Plan, ($out | ConvertTo-Json -Depth 8 -Compress), (New-Object System.Text.UTF8Encoding($false)))
    exit 0
}

if ($Check) {
    $hw = Get-JarvisHardware -Root $Root -Simulate $SimulateHardware
    $entry = if ($SimulateHardware) { Select-JarvisCatalogModel -Manifest $manifest -Hw $hw -Id $Model } else { Resolve-SetupModel $hw }
    Write-Host "Железо: $(Format-JarvisHardware $hw)"
    Write-Host "Язык: $langId"
    Write-Host "Языковая модель для установки: $($entry.title) [$($entry.id)]"
    Write-Host ''
    $rows = New-Object System.Collections.ArrayList
    function Add-Row([string]$Title, [bool]$Ok, [string]$Detail, [bool]$Required = $true) {
        $mark = if ($Ok) { '[есть]' } elseif ($Required) { '[нет] ' } else { '[ -- ]' }
        [void]$rows.Add([pscustomobject]@{ Ok = $Ok; Required = $Required })
        Write-Host ("{0} {1}{2}" -f (T $mark), (T $Title), $(if ($Detail) { " — $(T $Detail)" } else { '' }))
    }
    function Add-FileRows($Files, [bool]$Required = $true) {
        foreach ($g in (@($Files) | Group-Object Title)) {
            $bad = @($g.Group | ForEach-Object { $s = Get-FileState $_; if ($s -ne 'есть') { "$([IO.Path]::GetFileName($_.Path)): $(T $s)" } })
            $mb = ($g.Group | Measure-Object Size -Sum).Sum / 1MB
            $size = if ($mb -ge 1024) { '{0:N1} ГБ' -f ($mb / 1024) } else { '{0:N0} МБ' -f $mb }
            $size = T $size
            $detail = if ($bad.Count) { "$size; $($bad -join '; ')" } else { "$size, $(T "файлов: $($g.Count)")$(if ($VerifyHashes) { ', ' + (T 'SHA-256 сверен') })" }
            Add-Row $g.Name ($bad.Count -eq 0) $detail $Required
        }
    }
    Add-Row "uv $($manifest.uv.version)" (Test-Path -LiteralPath $uv) ''
    Add-Row "llama.cpp $($manifest.llama_cpp.tag) (Vulkan)" (Test-Path -LiteralPath $llamaExe) ''
    Add-Row 'OpenJarvis' (Test-Path -LiteralPath $ojExe) ''
    Add-Row 'Конфигурация OpenJarvis' (Test-Path -LiteralPath (Join-Path $Root 'openjarvis-home\config.toml')) ''
    foreach ($v in $venvs) {
        $total = (Read-Lock $v.Lock).Count
        $missing = @(Get-VenvMissing $v.Dir $v.Lock)
        $detail = if ($missing.Count -eq 0) { "пакетов: $total, по $([IO.Path]::GetFileName($v.Lock))" }
        elseif ($missing.Count -eq $total) { "будет установлено пакетов: $total, по $([IO.Path]::GetFileName($v.Lock))" }
        else { "не хватает: $($missing -join ', ')" }
        Add-Row $v.Title ($missing.Count -eq 0) $detail
    }
    $voiceLock = Read-Lock $venvs[0].Lock
    $voiceMissing = @(Get-VenvMissing $venvs[0].Dir $venvs[0].Lock)
    foreach ($pkg in 'openpyxl', 'quickjs', 'playwright') {
        Add-Row "Пакет $pkg" ($voiceLock.ContainsKey($pkg) -and $voiceMissing -notcontains $pkg) $(if ($voiceLock[$pkg]) { "версия $($voiceLock[$pkg])" } else { 'нет в lock-файле' })
    }
    $browser = Find-Browser
    Add-Row 'Браузер для Playwright' ([bool]$browser) $(if ($browser) { $browser } else { 'будет установлен Chromium' })
    Add-Row 'Vosk (обращение «Элфин»)' (Test-Path -LiteralPath (Join-Path $voskDir 'am\final.mdl')) ''
    Add-FileRows @($speech | Where-Object { -not $_.Mutable })
    Add-FileRows @($speech | Where-Object { $_.Mutable }) $false
    foreach ($lf in @($langFiles | Where-Object { $_.Dir })) { Add-Row $lf.Title (Test-Path -LiteralPath $lf.Dir) '' $false }
    $plainLang = @($langFiles | Where-Object { -not $_.Dir })
    if ($plainLang.Count) { Add-FileRows $plainLang $false }
    $modelFiles = @(Get-ModelFiles $entry)
    if (Test-JarvisModelLater $Root) { $SkipModels = [switch]$true }
    Add-FileRows $modelFiles (-not $SkipModels)
    $main = @($manifest.llm_catalog) | Where-Object { $_.main } | Select-Object -First 1
    if ($main -and $main.id -ne $entry.id) {
        Write-Host "Основная модель не выбрана для этого железа; принудительно: -Model main"
        Add-FileRows @(Get-ModelFiles $main) $false
    }
    $guiExe = Join-Path $Root 'gui\dist\elfin.exe'
    Add-Row 'Клиент gui\dist\elfin.exe' (Test-Path -LiteralPath $guiExe) $(if (Test-Path -LiteralPath $guiExe) { '' } else { 'нужен готовый exe из установочного пакета' }) $false

    $need = Get-MissingBytes $speech
    if (-not $SkipModels) { $need += Get-MissingBytes $modelFiles }
    $absent = @($rows | Where-Object { $_.Required -and -not $_.Ok }).Count
    Write-Host ''
    Write-Host ("Осталось скачать моделей: {0:N1} ГБ. Свободно на диске: {1:N1} ГБ." -f ($need / 1GB), ((Get-FreeBytes) / 1GB))
    if ($absent -eq 0) { Write-Host 'Все компоненты установлены.'; exit 0 }
    Write-Host "Не установлено компонентов: $absent."
    exit 1
}

New-Item -ItemType Directory -Force -Path $downloads, (Join-Path $Root 'logs'), (Join-Path $Root 'runtime'), (Join-Path $Root 'models'), (Join-Path $Root 'documents'), (Join-Path $Root 'reports'), (Join-Path $Root 'skills') | Out-Null

Send-JarvisEvent @{ t = 'stage'; id = 'tools' }
# uv
if (-not (Test-Path -LiteralPath $uv)) {
    $uvZip = Join-Path $downloads 'uv-x86_64-pc-windows-msvc.zip'
    Save-Download -Url $manifest.uv.url -OutFile $uvZip -Sha256 $manifest.uv.sha256 -ExpectedSize $manifest.uv.size
    $uvDir = Join-Path $Root 'vendor\uv'
    New-Item -ItemType Directory -Force -Path $uvDir | Out-Null
    Expand-Archive -LiteralPath $uvZip -DestinationPath $uvDir -Force
} else { Write-Host "Уже есть: $uv" }

# llama.cpp
if (-not (Test-Path -LiteralPath $llamaExe)) {
    $llamaZip = Join-Path $downloads $manifest.llama_cpp.asset
    Save-Download -Url $manifest.llama_cpp.url -OutFile $llamaZip -Sha256 $manifest.llama_cpp.sha256 -ExpectedSize $manifest.llama_cpp.size
    New-Item -ItemType Directory -Force -Path $llamaDir | Out-Null
    Expand-Archive -LiteralPath $llamaZip -DestinationPath $llamaDir -Force
} else { Write-Host "Уже есть: $llamaExe" }

# План загрузок
$hw = Get-JarvisHardware -Root $Root
Write-Host "Железо: $(Format-JarvisHardware $hw)"
$modelFiles = @()
$entry = $null
if (-not $SkipModels) {
    $entry = Resolve-SetupModel $hw
    $modelFiles = @(Get-ModelFiles $entry)
    Write-Host "Языковая модель: $($entry.title) [$($entry.id)]"
    Send-JarvisEvent @{ t = 'model'; id = [string]$entry.id }
    if (-not (Test-JarvisCatalogFit $entry $hw)) { Write-Warning 'Выбранная модель тяжелее рекомендуемой для этого компьютера.' }
}
$need = Get-MissingBytes (@($speech) + @($modelFiles) + @($langFiles | Where-Object { -not ($_.Dir -and (Test-Path -LiteralPath $_.Dir)) }))
$free = Get-FreeBytes
Write-Host ("Нужно скачать моделей: {0:N1} ГБ, свободно {1:N1} ГБ." -f ($need / 1GB), ($free / 1GB))
if ($need -gt 0 -and $need + 2GB -gt $free) { throw 'Недостаточно места на диске. Освободите место или выберите модель меньше через -Model.' }

Send-JarvisEvent @{ t = 'stage'; id = 'python' }
# Python и окружения
Invoke-Step 'Установка Python 3.11' $uv @('python', 'install', '3.11')
foreach ($v in $venvs) { Install-Venv -Venv $v.Dir -Lock $v.Lock -Extra $v.Extra }
if (-not (Find-Browser)) {
    Invoke-Step 'Установка Chromium для Playwright' (Join-Path $venvs[0].Dir 'Scripts\python.exe') @('-m', 'playwright', 'install', 'chromium')
}

Send-JarvisEvent @{ t = 'stage'; id = 'agent' }
# OpenJarvis ставится из архива закреплённого коммита, git не нужен.
$commit = [string]$manifest.openjarvis.commit
$marker = Join-Path $oj '.jarvis-commit'
if (-not (Test-Path -LiteralPath (Join-Path $oj 'pyproject.toml'))) {
    $zip = Join-Path $downloads "OpenJarvis-$commit.zip"
    Save-Download -Url $manifest.openjarvis.archive -OutFile $zip -Sha256 $manifest.openjarvis.archive_sha256 -ExpectedSize $manifest.openjarvis.archive_size
    $tmp = Join-Path $Root 'vendor\oj.tmp'
    if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Recurse -Force }
    Write-Host 'Распаковка OpenJarvis'
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [IO.Compression.ZipFile]::ExtractToDirectory($zip, $tmp)
    $inner = Get-ChildItem -LiteralPath $tmp -Directory | Select-Object -First 1
    if (Test-Path -LiteralPath $oj) { Remove-Item -LiteralPath $oj -Force }
    [IO.Directory]::Move($inner.FullName, $oj)
    Remove-Item -LiteralPath $tmp -Recurse -Force
    Set-Content -LiteralPath $marker -Value $commit -Encoding ascii
}
$ojPy = Join-Path $oj '.venv\Scripts\python.exe'
$ojReady = (Test-Path -LiteralPath $ojExe) -and (Test-Path -LiteralPath $ojPy) -and ((Invoke-JarvisNative $ojPy @('-c', 'import openjarvis.core.config')).Code -eq 0)
if (Test-Path -LiteralPath (Join-Path $oj '.git')) {
    if (Get-Command git -ErrorAction SilentlyContinue) {
        $head = (Invoke-JarvisNative 'git' @('-C', $oj, 'rev-parse', 'HEAD')).Text.Trim()
        if ($head -ne $commit) {
            Invoke-Step 'Обновление OpenJarvis' 'git' @('-C', $oj, 'fetch', '--all', '--tags')
            Invoke-Step 'Переключение версии OpenJarvis' 'git' @('-C', $oj, 'checkout', $commit)
            $ojReady = $false
        }
    }
} elseif (-not (Test-Path -LiteralPath (Join-Path $oj 'uv.lock'))) {
    Copy-Item -LiteralPath (Join-Path $Root 'uv.lock.openjarvis') -Destination (Join-Path $oj 'uv.lock')
}
if (-not $ojReady) {
    $fromArchive = -not (Test-Path -LiteralPath (Join-Path $oj '.git'))
    if ($fromArchive -and $manifest.openjarvis.version) {
        # В архиве нет истории git, из которой сборка берёт номер версии.
        $env:SETUPTOOLS_SCM_PRETEND_VERSION_FOR_OPENJARVIS = [string]$manifest.openjarvis.version
    }
    Push-Location -LiteralPath $oj
    try { Invoke-Step 'Установка OpenJarvis' $uv @('sync', '--frozen', '--no-dev', '--extra', 'server', '--python', '3.11', '--link-mode=copy') }
    finally {
        Pop-Location
        Remove-Item Env:SETUPTOOLS_SCM_PRETEND_VERSION_FOR_OPENJARVIS -ErrorAction SilentlyContinue
    }
} else { Write-Host "Уже есть: $ojExe" }
$pth = Join-Path $oj '.venv\Lib\site-packages\_editable_impl_openjarvis.pth'
if ((Test-Path -LiteralPath $pth) -and -not $ojReady) {
    # Путь относительно site-packages не зависит от расположения проекта и кодировки.
    [IO.File]::WriteAllText($pth, "../../../src`n", (New-Object System.Text.UTF8Encoding($false)))
}
Write-JarvisOpenJarvisConfig -Root $Root | Out-Null

Send-JarvisEvent @{ t = 'stage'; id = 'speech' }
# Речевые модели
if (-not (Test-Path -LiteralPath (Join-Path $voskDir 'am\final.mdl'))) {
    $voskZip = Join-Path $downloads 'vosk-model-small-ru-0.22.zip'
    $vosk = $manifest.models.vosk_small_ru
    Save-Download -Url $vosk.url -OutFile $voskZip -Sha256 $vosk.sha256 -ExpectedSize $vosk.size
    Expand-Archive -LiteralPath $voskZip -DestinationPath (Join-Path $Root 'models\vosk') -Force
} else { Write-Host "Уже есть: $voskDir" }
Install-Files $speech
foreach ($lf in $langFiles) {
    try {
        if ($lf.Dir) {
            if (Test-Path -LiteralPath $lf.Dir) { Write-Host "Уже есть: $($lf.Dir)"; continue }
            Save-Download -Url $lf.Url -OutFile $lf.Path -Sha256 $lf.Sha256 -ExpectedSize $lf.Size
            Expand-Archive -LiteralPath $lf.Path -DestinationPath (Split-Path -Parent $lf.Dir) -Force
        } else { Save-Download -Url $lf.Url -OutFile $lf.Path -Sha256 $lf.Sha256 -ExpectedSize $lf.Size }
    } catch {
        Send-JarvisFile $lf.Path 'skipped'
        Write-Warning "Не скачалось: $($lf.Title). Повторный запуск установки продолжит загрузку."
    }
}

# Языковая модель
if (-not $entry -and (Test-JarvisNoModel $Root)) {
    Save-JarvisModelLater $Root
    Write-Host 'Языковая модель не скачивается. Её можно установить позже в разделе «Сервис».'
}
if ($entry) {
    Send-JarvisEvent @{ t = 'stage'; id = 'model' }
    Install-Files $modelFiles
    $saved = Get-JarvisSavedModel $Root
    if ($Model -ne 'auto' -or -not ($saved -and (Test-JarvisChatModel -Root $Root -Path $saved))) {
        Save-JarvisModelChoice -Root $Root -ModelPath ($entry.model.path -replace '/', '\')
    }
}

Send-JarvisEvent @{ t = 'stage'; id = 'finish' }
# Владелец закрепляется за текущей учётной записью Windows.
$env:JARVIS_ROOT = $Root
$env:PYTHONPATH = Join-Path $Root 'src'
$env:PYTHONIOENCODING = 'utf-8'
Invoke-Step 'Настройка владельца' (Join-Path $venvs[0].Dir 'Scripts\python.exe') @('-c', "from jarvis_local.access import AccessControl, current_user; a = AccessControl(); print('owner:', current_user() if a.owner_sid_ok() else 'another account')")

if (-not (Test-Path -LiteralPath (Join-Path $Root 'gui\dist\elfin.exe'))) {
    Write-Warning 'Нет клиента gui\dist\elfin.exe. Запустите установщик заново.'
}
Write-Host 'Setup завершён.'
Write-Host "Запуск: $Root\gui\dist\elfin.exe"
