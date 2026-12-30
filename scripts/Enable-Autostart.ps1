$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'common.ps1')
$Root = Get-JarvisRoot
. (Join-Path $PSScriptRoot 'language.ps1')
Use-JarvisLanguage @(Get-JarvisLangPacks $Root) (Get-JarvisSavedLanguage $Root)
$startup = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\Startup'
$lnkPath = Join-Path $startup 'Elfin.lnk'
$shell = New-Object -ComObject WScript.Shell
# Окно само поднимает серверы и мост ядра и показывает ход запуска.
$lnk = $shell.CreateShortcut($lnkPath)
$guiExe = Join-Path $Root 'gui\dist\elfin.exe'
if (Test-Path -LiteralPath $guiExe) {
    $lnk.TargetPath = $guiExe
    $lnk.Arguments = ''
    $lnk.WorkingDirectory = Join-Path $Root 'gui'
    $lnk.IconLocation = "$guiExe,0"
} else {
    $lnk.TargetPath = 'powershell.exe'
    $lnk.Arguments = "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File `"$Root\scripts\Start.ps1`""
    $lnk.WorkingDirectory = $Root
}
$lnk.Save()
Remove-Item -LiteralPath (Join-Path $startup 'JarvisLocal.lnk') -Force -ErrorAction SilentlyContinue
Write-Host "Автозапуск включён: $lnkPath"
Write-Host 'При входе в Windows запустятся серверы, мост ядра и окно Элфина.'
