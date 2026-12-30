# Сборка клиента и установщика для установочного пакета: без путей этого компьютера внутри exe и со встроенной средой C.
param(
    [string]$TargetDir = '',
    [string]$OutFile = ''
)
$ErrorActionPreference = 'Stop'
$env:JARVIS_ROOT = ''
. (Join-Path $PSScriptRoot 'common.ps1')
$Root = Get-JarvisRoot
if (-not $TargetDir) { $TargetDir = Join-Path $Root 'gui\target-dist' }
if (-not $OutFile) { $OutFile = Join-Path $Root 'dist-package\elfin.exe' }

$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$env:PATH = "$cargoHome\bin;" + $env:PATH
if (-not (Get-Command link.exe -ErrorAction SilentlyContinue) -or -not $env:VCINSTALLDIR) {
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    $vs = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    if (-not $vs) { throw 'Не найдены MSVC Build Tools.' }
    & (Join-Path $vs 'Common7\Tools\Launch-VsDevShell.ps1') -Arch amd64 -SkipAutomaticLocation | Out-Null
}

# Позднее правило важнее раннего.
$flags = @(
    '-C', 'target-feature=+crt-static',
    "--remap-path-prefix=$env:USERPROFILE=/home",
    "--remap-path-prefix=$cargoHome=/cargo",
    "--remap-path-prefix=$Root=/elfin",
    "--remap-path-prefix=$TargetDir=/build"
)
$env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]0x1f
$env:CARGO_TARGET_DIR = $TargetDir
Push-Location -LiteralPath (Join-Path $Root 'gui')
$ErrorActionPreference = 'Continue'
try {
    & cargo build --release --locked 2>&1 | ForEach-Object { "$_" } | Where-Object { $_ -match 'error|Finished|Compiling elfin' }
    $code = $LASTEXITCODE
} finally { Pop-Location }
$ErrorActionPreference = 'Stop'
if ($code -ne 0) { throw "Сборка не удалась (код $code)." }
New-Item -ItemType Directory -Force -Path (Split-Path -Parent $OutFile) | Out-Null
Copy-Item -LiteralPath (Join-Path $TargetDir 'release\elfin.exe') -Destination $OutFile -Force
$setupOut = Join-Path (Split-Path -Parent $OutFile) 'elfin-setup.exe'
Copy-Item -LiteralPath (Join-Path $TargetDir 'release\elfin-setup.exe') -Destination $setupOut -Force
Write-Host "Клиент собран: $OutFile"
Write-Host "Установщик собран: $setupOut"
