param(
    [switch]$DryRun,
    # Создать ярлык только в этом каталоге.
    [string]$Folder = '',
    [switch]$NoDesktop,
    [switch]$NoStartMenu
)
$ErrorActionPreference = "Stop"
. (Join-Path (Split-Path -Parent (Split-Path -Parent $PSScriptRoot)) 'scripts\common.ps1')
$project = Get-JarvisRoot
$root = $project
. (Join-Path $project 'scripts\language.ps1')
Use-JarvisLanguage @(Get-JarvisLangPacks $project) (Get-JarvisSavedLanguage $project)
$exe = Join-Path $root "gui\dist\elfin.exe"
if (-not (Test-Path $exe)) {
    throw "Не найден $exe"
}

function New-JarvisShortcut([string]$path) {
    $dir = Split-Path $path -Parent
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    $shell = New-Object -ComObject WScript.Shell
    $lnk = $shell.CreateShortcut($path)
    $lnk.TargetPath = $exe
    $lnk.WorkingDirectory = Join-Path $root "gui"
    $lnk.WindowStyle = 1
    $lnk.Description = "Elfin AI"
    $lnk.IconLocation = "$exe,0"
    $lnk.Save()
    # Прежний ярлык этой же установки больше не нужен.
    $old = Join-Path $dir "JARVIS.lnk"
    if (Test-Path -LiteralPath $old) {
        $target = $shell.CreateShortcut($old).TargetPath
        if ($target -and $target.StartsWith("$root\", [StringComparison]::OrdinalIgnoreCase)) { Remove-Item -LiteralPath $old -Force }
    }
}

$desktop = [Environment]::GetFolderPath("Desktop")
$startMenu = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs"
if ($DryRun) {
    Write-Host "ROOT=$root"
    Write-Host "TARGET=$exe"
    exit 0
}
if ($Folder) {
    New-JarvisShortcut (Join-Path $Folder "ELFIN.lnk")
    Write-Host "Ярлык ELFIN создан в $Folder"
    exit 0
}
if (-not $NoDesktop) { New-JarvisShortcut (Join-Path $desktop "ELFIN.lnk") }
if (-not $NoStartMenu) { New-JarvisShortcut (Join-Path $startMenu "ELFIN.lnk") }
if ($NoDesktop -and -not $NoStartMenu) { Write-Host 'Ярлык ELFIN создан в меню «Пуск»' }
elseif ($NoStartMenu -and -not $NoDesktop) { Write-Host 'Ярлык ELFIN создан на рабочем столе' }
elseif (-not $NoDesktop) { Write-Host "Ярлыки ELFIN созданы" }
