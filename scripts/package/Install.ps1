# Установщик из готового пакета. Его вызывает elfin-setup.exe, в том числе без окна (--quiet).
param(
    [string]$Model = '',
    # Без вопросов в консоли.
    [switch]$Quiet,
    # Создать ярлык только в этом каталоге.
    [string]$ShortcutFolder = '',
    # Язык программы: id пакета из папки locales. Без него установщик предложит выбор.
    [string]$Language = '',
    # Только выбрать и сохранить язык.
    [switch]$LanguageOnly,
    # Работа под управлением elfin-setup.exe: события пишутся в этот файл, ответы переданы заранее.
    [string]$Gui = '',
    [ValidateSet('', 'yes', 'no')][string]$Redist = '',
    [ValidateSet('', 'yes', 'no')][string]$DesktopShortcut = '',
    [ValidateSet('', 'yes', 'no')][string]$StartMenuShortcut = '',
    [ValidateSet('', 'yes', 'no')][string]$Autostart = '',
    # Не скачивать языковую модель: её можно установить позже в разделе «Сервис».
    [switch]$SkipModels
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
# Пакет ставится в свою папку, даже если в системе задан корень другой установки.
$env:JARVIS_ROOT = Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'common.ps1')
. (Join-Path $PSScriptRoot 'hardware.ps1')
. (Join-Path $PSScriptRoot 'language.ps1')
. (Join-Path $PSScriptRoot 'registration.ps1')
$Root = Get-JarvisRoot
if ($Gui) { $env:JARVIS_SETUP_EVENTS = $Gui }

function Ask([string]$Question, [bool]$Default, [string]$Given = '') {
    if ($Given) { return $Given -eq 'yes' }
    if ($Quiet -or $Gui) { return $Default }
    $hint = if ($Default) { 'Enter — да, н — нет' } else { 'д — да, Enter — нет' }
    $answer = "$(Read-Host "$(T $Question) ($(T $hint))")".Trim().ToLowerInvariant()
    if (-not $answer) { return $Default }
    return Test-JarvisYes $answer
}

try {
    $packs = @(Get-JarvisLangPacks $Root)
    $savedLang = Get-JarvisSavedLanguage $Root
    Use-JarvisLanguage $packs (Select-JarvisLanguage -Packs $packs -Saved $savedLang -Quiet)
    if ($Language) { Use-JarvisLanguage $packs (Select-JarvisLanguage -Packs $packs -Requested $Language) }
    Write-Host ''
    Write-Host '  Установка Элфина' -ForegroundColor Cyan
    Write-JarvisBrand '  '
    Write-Host "  Папка: $Root"
    Write-Host ''
    $temp = [IO.Path]::GetFullPath($env:TEMP).TrimEnd('\')
    if ($Root.StartsWith($temp, [StringComparison]::OrdinalIgnoreCase) -or $Root -match '\\Temp\d*_.*\.zip') {
        throw 'Во временную папку устанавливать нельзя. Выберите постоянную, например C:\Elfin.'
    }
    try {
        $probe = Join-Path $Root ".write-$PID"
        [IO.File]::WriteAllText($probe, '')
        Remove-Item -LiteralPath $probe -Force
    } catch { throw "В папку $Root нельзя записывать. Перенесите её, например в C:\Elfin." }

    Send-JarvisEvent @{ t = 'stage'; id = 'prepare' }
    $Language = Select-JarvisLanguage -Packs $packs -Requested $Language -Saved $savedLang -Quiet:($Quiet -or [bool]$Gui)
    Use-JarvisLanguage $packs $Language
    Save-JarvisLanguage $Root $Language
    Write-Host "Язык: $((@($packs | Where-Object { $_.Id -eq $Language }))[0].Name)"
    if ($LanguageOnly) { exit 0 }
    Write-Host ''

    # Снимаем отметку «скачано из интернета» с файлов пакета.
    Get-ChildItem -LiteralPath $Root -Recurse -File -Include *.ps1, *.exe, *.cmd -ErrorAction SilentlyContinue |
        Where-Object { $_.FullName -notmatch '\\(\.venv[^\\]*|vendor|models|downloads)\\' } | Unblock-File -ErrorAction SilentlyContinue

    $sys = Join-Path $env:SystemRoot 'System32'
    $missing = @('vcruntime140.dll', 'vcruntime140_1.dll', 'msvcp140.dll' | Where-Object { -not (Test-Path -LiteralPath (Join-Path $sys $_)) })
    if ($missing.Count) {
        Write-Warning 'Не установлен Microsoft Visual C++ Redistributable (x64). Он нужен для распознавания и синтеза речи.'
        if ($Redist -eq 'yes' -or (-not $Quiet -and (Ask 'Скачать его с сайта Microsoft и установить?' $true $Redist))) {
            $redist = Join-Path $Root 'downloads\vc_redist.x64.exe'
            New-Item -ItemType Directory -Force -Path (Split-Path -Parent $redist) | Out-Null
            $curlQuiet = @(Get-JarvisCurlQuiet)
            & curl.exe @curlQuiet -L --fail --proto '=https' --retry 3 -o $redist 'https://aka.ms/vs/17/release/vc_redist.x64.exe'
            if ($LASTEXITCODE -ne 0) { throw 'Не удалось скачать Visual C++ Redistributable.' }
            $sig = Get-AuthenticodeSignature -LiteralPath $redist
            if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Subject -notmatch 'O=Microsoft Corporation') {
                Remove-Item -LiteralPath $redist -Force
                throw 'Подпись Visual C++ Redistributable не прошла проверку.'
            }
            Start-Process -FilePath $redist -ArgumentList '/install', '/passive', '/norestart' -Wait
        } else {
            Write-Host 'Установите его вручную: https://aka.ms/vs/17/release/vc_redist.x64.exe'
        }
    }

    $manifest = Get-JarvisManifest $Root
    $hw = Get-JarvisHardware -Root $Root
    Write-Host "Компьютер: $(Format-JarvisHardware $hw)"
    $saved = Get-JarvisSavedModel $Root
    # Прежний выбор «Будут установлены позднее» сохраняется, пока модель не задана явно.
    if (-not $Model -and (Test-JarvisModelLater $Root)) { $SkipModels = [switch]$true }
    if (-not $Model) {
        $Model = 'auto'
        if (-not $Quiet -and -not $Gui -and -not $SkipModels -and -not ($saved -and (Test-JarvisChatModel -Root $Root -Path $saved))) {
            $best = Select-JarvisCatalogModel -Manifest $manifest -Hw $hw -Id 'auto'
            $list = @($manifest.llm_catalog)
            Write-Host ''
            Write-Host 'Языковая модель:'
            for ($i = 0; $i -lt $list.Count; $i++) {
                $e = $list[$i]
                $gb = ([double]$e.model.size + [double]$e.mmproj.size) / 1GB
                $mark = if ($e.id -eq $best.id) { '  <- рекомендуется' } elseif (-not (Test-JarvisCatalogFit $e $hw)) { '  (слишком тяжёлая)' } else { '' }
                Write-Host ('  {0}. {1}, {2}{3}' -f ($i + 1), $e.title, (T ('{0:N1} ГБ' -f $gb)), (T $mark))
            }
            Write-Host ('  {0}. {1}' -f ($list.Count + 1), (T 'Будут установлены позднее'))
            $pick = (Read-Host (T 'Номер модели или Enter для рекомендуемой')).Trim()
            $n = 0
            if ([int]::TryParse($pick, [ref]$n) -and $n -ge 1 -and $n -le $list.Count) { $Model = [string]$list[$n - 1].id }
            elseif ($n -eq $list.Count + 1) { $SkipModels = [switch]$true }
        }
    }
    Write-Host ''
    Write-Host 'Скачиваю и устанавливаю компоненты. Это может занять время. Если связь прервётся, запустите установку ещё раз.'
    $setupArgs = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', (Join-Path $Root 'scripts\Setup.ps1'), '-Model', $Model, '-Language', $Language)
    if (-not $Quiet -or $Gui) { $setupArgs += '-Interactive' }
    if ($SkipModels) { $setupArgs += '-SkipModels' }
    & powershell.exe @setupArgs
    if ($LASTEXITCODE -ne 0) { throw 'Установка не завершена. Причина указана выше. После исправления запустите установку ещё раз.' }

    Write-Host ''
    if ($ShortcutFolder) {
        & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $Root 'gui\scripts\Install-Shortcut.ps1') -Folder $ShortcutFolder
    } elseif ($DesktopShortcut -or $StartMenuShortcut) {
        $linkArgs = @()
        if ($DesktopShortcut -eq 'no') { $linkArgs += '-NoDesktop' }
        if ($StartMenuShortcut -eq 'no') { $linkArgs += '-NoStartMenu' }
        if ($linkArgs.Count -lt 2) {
            & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $Root 'gui\scripts\Install-Shortcut.ps1') @linkArgs
        }
    } elseif (Ask 'Создать ярлыки на рабочем столе и в меню «Пуск»?' $true) {
        & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $Root 'gui\scripts\Install-Shortcut.ps1')
    }
    if ($Autostart -eq 'yes' -or (-not $Quiet -and (Ask 'Запускать Элфина при входе в Windows?' $false $Autostart))) {
        & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $Root 'scripts\Enable-Autostart.ps1')
    }
    $extra = @(if ($ShortcutFolder) { Join-Path $ShortcutFolder 'ELFIN.lnk' })
    try { Register-ElfinApp $Root $extra } catch { Write-Warning "Не удалось добавить Элфина в список приложений: $($_.Exception.Message)" }
    Write-Host 'Готово.' -ForegroundColor Green
    if (-not $Quiet -and -not $Gui -and (Ask 'Запустить Элфина сейчас?' $true)) {
        Start-Process -FilePath (Join-Path $Root 'gui\dist\elfin.exe') -WorkingDirectory (Join-Path $Root 'gui')
    }
    exit 0
} catch {
    Write-Host ''
    Write-Host $_.Exception.Message -ForegroundColor Red
    exit 1
}
