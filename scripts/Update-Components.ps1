# Доустанавливает компоненты, изменившиеся в новой версии. Вызывается из Launch.ps1 после обновления.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
. (Join-Path $PSScriptRoot 'common.ps1')
$Root = Get-JarvisRoot
$marker = Join-Path $Root 'config\update-components.json'
if (-not (Test-Path -LiteralPath $marker)) { exit 0 }
$plan = Read-JarvisJson $marker
$names = @('uv', 'llama.cpp', 'OpenJarvis' | Where-Object { @($plan.replace) -contains $_ })

function Remove-Vendor([string]$Path) {
    if (Test-Path -LiteralPath $Path) { & cmd.exe /c rmdir /s /q "`"$Path`"" | Out-Null }
}

$moved = @()
$code = 1
try {
    foreach ($n in $names) {
        $dir = Join-Path $Root "vendor\$n"
        $prev = "$dir.prev"
        # Прошлая попытка прервалась: прежняя версия уже отложена.
        if (-not (Test-Path -LiteralPath $prev) -and (Test-Path -LiteralPath $dir)) { [IO.Directory]::Move($dir, $prev) }
        if (Test-Path -LiteralPath $prev) { $moved += $dir }
    }
    $ErrorActionPreference = 'Continue'
    & powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File (Join-Path $Root 'scripts\Setup.ps1') -SkipModels 2>&1 | ForEach-Object { Write-Host "$_" }
    $code = $LASTEXITCODE
    $ErrorActionPreference = 'Stop'
} catch { Write-Host $_.Exception.Message }

if ($code -eq 0) {
    foreach ($dir in $moved) { Remove-Vendor "$dir.prev" }
    Remove-Item -LiteralPath $marker -Force
    exit 0
}
# Прежние компоненты возвращаются, попытка повторится при следующем запуске.
foreach ($dir in $moved) {
    Remove-Vendor $dir
    [IO.Directory]::Move("$dir.prev", $dir)
}
exit 1
