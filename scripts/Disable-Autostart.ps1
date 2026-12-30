foreach ($name in 'Elfin.lnk', 'JarvisLocal.lnk') {
    $lnkPath = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\Startup\$name"
    if (Test-Path $lnkPath) { Remove-Item $lnkPath -Force }
}
Write-Host 'Автозапуск отключён.'
