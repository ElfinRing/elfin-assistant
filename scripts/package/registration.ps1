# Запись Элфина в списке установленных программ Windows и учёт созданных ярлыков.

$script:ElfinVersion = '0.1.0'
$script:ElfinPublisher = 'Ilya Ring'

function Get-ElfinPlaces {
    $uninstall = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall'
    $menu = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs'
    [pscustomobject]@{
        Desktop = [Environment]::GetFolderPath('Desktop'); StartMenu = $menu; Startup = Join-Path $menu 'Startup'
        Registry = "$uninstall\ELFIN"
    }
}

function Test-ElfinShortcut {
    param([string]$Root, [string]$Path)
    if (-not $Path -or -not (Test-Path -LiteralPath $Path -PathType Leaf) -or $Path -notlike '*.lnk') { return $false }
    $lnk = (New-Object -ComObject WScript.Shell).CreateShortcut($Path)
    $prefix = $Root.TrimEnd('\') + '\'
    return ([string]$lnk.TargetPath).StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase) -or
        ([string]$lnk.Arguments).IndexOf($prefix, [StringComparison]::OrdinalIgnoreCase) -ge 0
}

function Get-ElfinShortcuts {
    param([string]$Root, [string[]]$Extra = @())
    $places = Get-ElfinPlaces
    $record = Read-JarvisJson (Join-Path $Root 'config\install.json')
    $all = @($Extra)
    if ($record -and $record.shortcuts) { $all += @($record.shortcuts) }
    foreach ($dir in $places.Desktop, $places.StartMenu) { $all += (Join-Path $dir 'ELFIN.lnk'), (Join-Path $dir 'JARVIS.lnk') }
    $all += (Join-Path $places.Startup 'Elfin.lnk'), (Join-Path $places.Startup 'JarvisLocal.lnk')
    return @($all | Where-Object { $_ } | Sort-Object -Unique | Where-Object { Test-ElfinShortcut $Root $_ })
}

function Get-ElfinRegistryKey {
    # У второй установки на том же компьютере своя запись.
    param([string]$Root)
    $base = (Get-ElfinPlaces).Registry
    $have = Get-ItemProperty -LiteralPath $base -ErrorAction SilentlyContinue
    if (-not $have -or -not $have.InstallLocation -or $have.InstallLocation -eq $Root -or -not (Test-Path -LiteralPath (Join-Path $have.InstallLocation 'elfin-uninstall.exe'))) { return $base }
    $sha = [Security.Cryptography.SHA256]::Create()
    $id = ([BitConverter]::ToString($sha.ComputeHash([Text.Encoding]::UTF8.GetBytes($Root.ToLowerInvariant()))) -replace '-', '').Substring(0, 8)
    return "$base-$id"
}

function Register-ElfinApp {
    param([string]$Root, [string[]]$Extra = @())
    $links = @(Get-ElfinShortcuts $Root $Extra)
    $record = [ordered]@{ version = $script:ElfinVersion; shortcuts = $links }
    $path = Join-Path $Root 'config\install.json'
    [IO.File]::WriteAllText($path, (ConvertTo-Json -InputObject $record -Compress), (New-Object System.Text.UTF8Encoding($false)))
    $remover = Join-Path $Root 'elfin-uninstall.exe'
    $setup = Join-Path $Root 'elfin-setup.exe'
    if (Test-Path -LiteralPath $setup) { Copy-Item -LiteralPath $setup -Destination $remover -Force }
    if (-not (Test-Path -LiteralPath $remover)) { return }
    $key = Get-ElfinRegistryKey $Root
    New-Item -Path $key -Force | Out-Null
    $size = [long]0
    foreach ($dir in 'vendor', '.venv-voice', '.venv-spk', 'gui', 'src') {
        $stack = New-Object System.Collections.Stack
        $top = New-Object IO.DirectoryInfo (Join-Path $Root $dir)
        if ($top.Exists) { $stack.Push($top) }
        while ($stack.Count) {
            $d = $stack.Pop()
            try {
                foreach ($f in $d.GetFiles()) { $size += $f.Length }
                foreach ($s in $d.GetDirectories()) { if (-not ($s.Attributes -band [IO.FileAttributes]::ReparsePoint)) { $stack.Push($s) } }
            } catch { }
        }
    }
    $text = [ordered]@{
        DisplayName = 'ELFIN'
        DisplayVersion = $script:ElfinVersion
        Publisher = $script:ElfinPublisher
        InstallLocation = $Root
        InstallDate = (Get-Date -Format 'yyyyMMdd')
        DisplayIcon = "`"$(Join-Path $Root 'gui\dist\elfin.exe')`",0"
        UninstallString = "`"$remover`" --uninstall"
        QuietUninstallString = "`"$remover`" --uninstall --quiet"
    }
    foreach ($name in $text.Keys) { New-ItemProperty -LiteralPath $key -Name $name -Value $text[$name] -PropertyType String -Force | Out-Null }
    $numbers = [ordered]@{ NoModify = 1; NoRepair = 1; EstimatedSize = [int][Math]::Min([int]::MaxValue, [long]($size / 1KB)) }
    foreach ($name in $numbers.Keys) { New-ItemProperty -LiteralPath $key -Name $name -Value $numbers[$name] -PropertyType DWord -Force | Out-Null }
    Write-Host 'Элфин добавлен в список установленных приложений Windows.'
}
