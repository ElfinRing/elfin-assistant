# Языковые пакеты в установщике: locales\<id>.json или locales\<id>\pack.json.
# Выбор хранится в config\language.json, его же читают окно и ядро.

$script:JarvisLang = $null

function Read-JarvisLangJson([string]$Path) {
    # ConvertFrom-Json в PowerShell 5.1 не принимает ключи, различающиеся только регистром.
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) { return $null }
    if ((Get-Item -LiteralPath $Path).Length -gt 8MB) { return $null }
    try {
        Add-Type -AssemblyName System.Web.Extensions
        $ser = New-Object System.Web.Script.Serialization.JavaScriptSerializer
        $ser.MaxJsonLength = 32MB
        $data = $ser.DeserializeObject([IO.File]::ReadAllText($Path, [Text.Encoding]::UTF8))
        if ($data -is [System.Collections.Generic.IDictionary[string, object]]) { return , $data }
    } catch {}
    return $null
}

function Get-JarvisLangValue($Data, [string[]]$Keys) {
    foreach ($k in $Keys) {
        if (-not ($Data -is [System.Collections.Generic.IDictionary[string, object]]) -or -not $Data.ContainsKey($k)) { return $null }
        $Data = $Data[$k]
    }
    return , $Data
}

function Get-JarvisLangPacks([string]$Root) {
    $dir = if ($env:JARVIS_LOCALES) { $env:JARVIS_LOCALES } else { Join-Path $Root 'locales' }
    $found = @()
    $seen = @{}
    if (Test-Path -LiteralPath $dir -PathType Container) {
        foreach ($item in @(Get-ChildItem -LiteralPath $dir | Sort-Object { $_.Name.ToLowerInvariant() })) {
            if ($item.PSIsContainer) { $path = Join-Path $item.FullName 'pack.json'; $stem = $item.Name }
            elseif ($item.Extension -eq '.json') { $path = $item.FullName; $stem = $item.BaseName }
            else { continue }
            $data = Read-JarvisLangJson $path
            if ($null -eq $data) { continue }
            $id = Get-JarvisLangValue $data 'id'
            if (-not $id) { $id = $stem }
            if ($id -isnot [string] -or $id -cnotmatch '^[A-Za-z0-9][A-Za-z0-9_-]{0,31}$' -or $seen.ContainsKey($id)) { continue }
            $seen[$id] = $true
            $name = Get-JarvisLangValue $data 'name'
            if (-not $name) { $name = $id }
            $found += [pscustomobject]@{ Id = $id; Name = [string]$name; Data = $data; Path = $path }
        }
    }
    if (-not $found.Count) { return @([pscustomobject]@{ Id = 'ru'; Name = 'Русский'; Data = $null; Path = '' }) }
    return @(@($found | Where-Object { $_.Id -eq 'ru' }) + @($found | Where-Object { $_.Id -ne 'ru' } | Sort-Object Id))
}

function Get-JarvisWindowsLanguage {
    try {
        if (-not ('JarvisUiLanguage' -as [type])) {
            Add-Type -Name JarvisUiLanguage -Namespace '' -MemberDefinition '[DllImport("kernel32.dll")] public static extern ushort GetUserDefaultUILanguage();'
        }
        return ([Globalization.CultureInfo]::new([int][JarvisUiLanguage]::GetUserDefaultUILanguage())).Name
    } catch { return (Get-UICulture).Name }
}

function Get-JarvisDefaultLanguage($Packs, [string]$Culture) {
    # Точное совпадение, затем язык без региона, затем пакет, объявивший этот язык в setup.fallback_locales,
    # иначе пакет с setup.default.
    $Packs = @($Packs)
    $want = ($Culture -replace '_', '-').ToLowerInvariant()
    $base = ($want -split '-')[0]
    if ($want) {
        $names = foreach ($p in $Packs) {
            $own = @($p.Id, (Get-JarvisLangValue $p.Data 'locale', 'web'), (Get-JarvisLangValue $p.Data 'voice', 'culture')) | Where-Object { $_ -is [string] -and $_ }
            [pscustomobject]@{ Id = $p.Id; Names = @($own | ForEach-Object { ($_ -replace '_', '-').ToLowerInvariant() }) }
        }
        $hit = @($names | Where-Object { $_.Id.ToLowerInvariant().Replace('_', '-') -eq $want }) +
            @($names | Where-Object { $_.Id.ToLowerInvariant() -eq $base }) +
            @($names | Where-Object { $_.Names -contains $want }) +
            @($names | Where-Object { @($_.Names | Where-Object { ($_ -split '-')[0] -eq $base }).Count })
        if ($hit.Count) { return $hit[0].Id }
        foreach ($p in $Packs) {
            $near = @((Get-JarvisLangValue $p.Data 'setup', 'fallback_locales') | Where-Object { $_ -is [string] } | ForEach-Object { ($_ -replace '_', '-').ToLowerInvariant() })
            if ($near -contains $want -or $near -contains $base) { return $p.Id }
        }
    }
    $any = @($Packs | Where-Object { (Get-JarvisLangValue $_.Data 'setup', 'default') -eq $true })
    if ($any.Count) { return $any[0].Id }
    if (@($Packs | Where-Object { $_.Id -eq 'ru' }).Count) { return 'ru' }
    return $Packs[0].Id
}

function Get-JarvisSavedLanguage([string]$Root) {
    $cfg = Read-JarvisJson (Join-Path $Root 'config\language.json')
    if ($cfg -and $cfg.language) { return [string]$cfg.language }
    return ''
}

function Save-JarvisLanguage([string]$Root, [string]$Id) {
    $path = Join-Path $Root 'config\language.json'
    $out = [ordered]@{ language = $Id }
    $cfg = Read-JarvisJson $path
    if ($cfg) { foreach ($p in $cfg.PSObject.Properties) { if ($p.Name -ne 'language') { $out[$p.Name] = $p.Value } } }
    Write-JarvisJson $path $out
}

function Get-JarvisLangChain($Packs, [string]$Id) {
    # Сам пакет и его запасные пакеты, основной первым.
    $chain = @(); $seen = @{}
    while ($Id -and -not $seen.ContainsKey($Id)) {
        $p = @($Packs | Where-Object { $_.Id -eq $Id }) | Select-Object -First 1
        if (-not $p) { break }
        $seen[$Id] = $true; $chain += $p
        $Id = [string](Get-JarvisLangValue $p.Data 'fallback')
    }
    return $chain
}

function Get-JarvisLangSetting($Chain, [string[]]$Keys) {
    foreach ($p in @($Chain)) {
        $v = Get-JarvisLangValue $p.Data $Keys
        if ($null -ne $v) { return , $v }
    }
    return $null
}

function Use-JarvisLanguage($Packs, [string]$Id) {
    $script:JarvisLang = $null
    $chain = @(Get-JarvisLangChain $Packs $Id)
    if (-not $chain.Count -or $chain[0].Id -eq 'ru' -or (Get-JarvisLangValue $chain[0].Data 'source') -eq $true) { return }
    $table = New-Object 'System.Collections.Generic.Dictionary[string,string]'
    for ($i = $chain.Count - 1; $i -ge 0; $i--) {
        foreach ($sec in 'ui', 'notifications', 'core', 'prompts', 'setup') {
            $map = Get-JarvisLangValue $chain[$i].Data 'strings', $sec
            if ($map -isnot [System.Collections.Generic.IDictionary[string, object]]) { continue }
            foreach ($k in $map.Keys) { if ($map[$k] -is [string] -and $map[$k].Trim()) { $table[$k.Trim()] = $map[$k].Trim() } }
        }
    }
    $exact = New-Object 'System.Collections.Generic.Dictionary[string,string]' ([StringComparer]::OrdinalIgnoreCase)
    $templates = New-Object System.Collections.ArrayList
    foreach ($k in $table.Keys) {
        $v = $table[$k]
        if ($k -notmatch '\{\d+\}') { $exact[$k] = $v.Replace('{{', '{').Replace('}}', '}'); continue }
        $parts = [regex]::Split($k, '\{(\d+)\}')
        $rx = '^'; $slots = @(); $weight = 0
        for ($i = 0; $i -lt $parts.Count; $i++) {
            if ($i % 2) { $rx += '(.*?)'; $slots += [int]$parts[$i] }
            else { $rx += [regex]::Escape($parts[$i]); $weight += ([regex]::Matches($parts[$i], '\p{L}')).Count }
        }
        if ($weight -lt 2) { continue }
        [void]$templates.Add([pscustomobject]@{ Rx = $rx + '$'; Slots = $slots; Out = $v; Weight = $weight })
    }
    $yes = @(Get-JarvisLangSetting $chain 'setup', 'yes' | ForEach-Object { $_ } | Where-Object { $_ } | ForEach-Object { ([string]$_).ToLowerInvariant() })
    $script:JarvisLang = [pscustomobject]@{ Id = $Id; Exact = $exact; Templates = @($templates | Sort-Object Weight -Descending); Yes = $yes }
    # Консоль со старой кодовой страницей не покажет буквы других языков.
    try { [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false) } catch {}
}

function T([string]$Text, [int]$Depth = 0) {
    $L = $script:JarvisLang
    if (-not $L -or -not $Text -or $Depth -gt 4 -or $Text -notmatch '[А-Яа-яЁё]') { return $Text }
    $core = $Text.Trim()
    $lead = $Text.Substring(0, $Text.Length - $Text.TrimStart().Length)
    $tail = $Text.Substring($Text.TrimEnd().Length)
    $hit = $null
    if ($L.Exact.TryGetValue($core, [ref]$hit)) { return $lead + $hit + $tail }
    foreach ($t in $L.Templates) {
        $m = [regex]::Match($core, $t.Rx)
        if (-not $m.Success) { continue }
        $vals = @{}
        for ($i = 0; $i -lt $t.Slots.Count; $i++) { $vals[$t.Slots[$i]] = T $m.Groups[$i + 1].Value ($Depth + 1) }
        $out = [regex]::Replace($t.Out, '\{(\d+)(?:\|[^{}]*)?\}', { param($x) [string]$vals[[int]$x.Groups[1].Value] }.GetNewClosure())
        return $lead + $out + $tail
    }
    foreach ($sep in "`n", ' — ', '; ', ', ') {
        if ($core.Contains($sep)) {
            $out = (@($core -split [regex]::Escape($sep)) | ForEach-Object { T $_ ($Depth + 1) }) -join $sep
            if ($out -ne $core) { return $lead + $out + $tail }
        }
    }
    return $Text
}

# Название, расшифровка и девиз в начале установки.
function Write-JarvisBrand([string]$Indent = '') {
    Write-Host "${Indent}ELFIN 0.1.1 — Executive Local Framework for Intelligent Navigation" -ForegroundColor Cyan
    if (-not $script:JarvisLang) { Write-Host "${Indent}Исполнительная локальная система интеллектуальной навигации" }
    Write-Host "${Indent}Автономный интеллект рабочего стола. Локально. Приватно. Умно. Автономно."
    Write-Host "${Indent}Copyright 2026 Ilya Ring"
    Write-Host "${Indent}Лицензия Apache 2.0, текст в файле LICENSE."
    Write-Host "${Indent}Сторонние компоненты и модели распространяются на условиях своих лицензий."
}

function Test-JarvisYes([string]$Answer) {
    $a = "$Answer".Trim().ToLowerInvariant()
    if ($a -in @('д', 'да', 'y', 'yes')) { return $true }
    return [bool]($script:JarvisLang -and $script:JarvisLang.Yes -contains $a)
}

function Select-JarvisLanguage {
    # Возвращает id выбранного пакета. -Requested задаёт его без вопроса.
    param($Packs, [string]$Requested = '', [string]$Culture = '', [string]$Saved = '', [switch]$Quiet)
    $Packs = @($Packs)
    if ($Requested) {
        $p = $Packs | Where-Object { $_.Id -eq $Requested } | Select-Object -First 1
        if (-not $p) { throw "Неизвестный язык '$Requested'. Доступны: $((@($Packs | ForEach-Object Id)) -join ', ')" }
        return $p.Id
    }
    if (-not $Culture) { $Culture = Get-JarvisWindowsLanguage }
    $default = Get-JarvisDefaultLanguage $Packs $Culture
    # Повторный запуск установщика предлагает уже выбранный язык.
    $prev = $Packs | Where-Object { $Saved -and $_.Id -eq $Saved } | Select-Object -First 1
    if ($prev) { $default = $prev.Id }
    if ($Quiet -or $Packs.Count -lt 2) { return $default }
    Use-JarvisLanguage $Packs $default
    $title = T 'Язык / Language:'
    Write-Host $title
    for ($i = 0; $i -lt $Packs.Count; $i++) {
        $mark = if ($Packs[$i].Id -eq $default) { '  <-' } else { '' }
        Write-Host ('  {0}. {1} [{2}]{3}' -f ($i + 1), $Packs[$i].Name, $Packs[$i].Id, $mark)
    }
    $name = ($Packs | Where-Object { $_.Id -eq $default } | Select-Object -First 1).Name
    while ($true) {
        $pick = "$(Read-Host (T "Номер языка или Enter для «$name»"))".Trim()
        if (-not $pick) { return $default }
        $n = 0
        if ([int]::TryParse($pick, [ref]$n) -and $n -ge 1 -and $n -le $Packs.Count) { return $Packs[$n - 1].Id }
        $p = $Packs | Where-Object { $_.Id -eq $pick -or $_.Name -eq $pick } | Select-Object -First 1
        if ($p) { return $p.Id }
    }
}

function Get-JarvisLangDownloads($Packs, [string]$Id, [string]$Root) {
    # Речевые модели, которые просит скачать языковой пакет. Только https, с SHA-256 и только в папку models.
    $list = Get-JarvisLangSetting @(Get-JarvisLangChain $Packs $Id) 'setup', 'downloads'
    $models = [IO.Path]::GetFullPath((Join-Path $Root 'models')).TrimEnd('\') + '\'
    foreach ($d in @($list)) {
        if ($null -eq $d) { continue }
        $url = [string](Get-JarvisLangValue $d 'url'); $rel = [string](Get-JarvisLangValue $d 'path')
        $sha = [string](Get-JarvisLangValue $d 'sha256'); $size = [long](Get-JarvisLangValue $d 'size')
        $unzip = [bool](Get-JarvisLangValue $d 'unzip')
        if ($url -notmatch '^https://' -or $sha -notmatch '^[0-9a-fA-F]{64}$' -or $size -le 0 -or -not $rel) { continue }
        $full = [IO.Path]::GetFullPath((Join-Path $Root ($rel -replace '/', '\')))
        if (-not $full.StartsWith($models, [StringComparison]::OrdinalIgnoreCase)) { continue }
        $title = [string](Get-JarvisLangValue $d 'title'); if (-not $title) { $title = "Модели языка $Id" }
        if ($unzip) {
            [pscustomobject]@{ Title = $title; Url = $url; Path = (Join-Path $Root ('downloads\' + [IO.Path]::GetFileName($full) + '.zip')); Dir = $full; Size = $size; Sha256 = $sha; Mutable = $false }
        } else {
            [pscustomobject]@{ Title = $title; Url = $url; Path = $full; Dir = ''; Size = $size; Sha256 = $sha; Mutable = $false }
        }
    }
}

# Вывод установщика переводится в одном месте.
function Write-Host {
    param([Parameter(Position = 0, ValueFromRemainingArguments = $true)]$Object, $ForegroundColor, $BackgroundColor, [switch]$NoNewline, $Separator)
    $text = if ($null -eq $Object) { '' } elseif ($PSBoundParameters.ContainsKey('Separator')) { @($Object) -join $Separator } else { @($Object) -join ' ' }
    $rest = @{}
    foreach ($k in 'ForegroundColor', 'BackgroundColor', 'NoNewline') { if ($PSBoundParameters.ContainsKey($k)) { $rest[$k] = $PSBoundParameters[$k] } }
    if ($env:JARVIS_SETUP_EVENTS) {
        if ($text) { Send-JarvisEvent @{ t = $(if ("$ForegroundColor" -eq 'Red') { 'error' } else { 'log' }); text = (T $text) } }
        return
    }
    Microsoft.PowerShell.Utility\Write-Host (T $text) @rest
}

function Write-Warning {
    param([Parameter(Position = 0)][string]$Message)
    if ($env:JARVIS_SETUP_EVENTS) { Send-JarvisEvent @{ t = 'warn'; text = (T $Message) }; return }
    Microsoft.PowerShell.Utility\Write-Warning (T $Message)
}
