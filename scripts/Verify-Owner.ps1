param(
    [string]$Reason = 'Подтверди, что это владелец Элфина'
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$null = [Windows.Security.Credentials.UI.UserConsentVerifier,Windows.Security.Credentials.UI,ContentType=WindowsRuntime]
$asTaskGeneric = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
    $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1'
})[0]
function Await($WinRtTask, $ResultType) {
    $asTask = $asTaskGeneric.MakeGenericMethod($ResultType)
    $netTask = $asTask.Invoke($null, @($WinRtTask))
    $netTask.Wait(-1) | Out-Null
    $netTask.Result
}
$avail = Await ([Windows.Security.Credentials.UI.UserConsentVerifier]::CheckAvailabilityAsync()) ([Windows.Security.Credentials.UI.UserConsentVerifierAvailability])
if ($avail -eq [Windows.Security.Credentials.UI.UserConsentVerifierAvailability]::Available) {
    $result = Await ([Windows.Security.Credentials.UI.UserConsentVerifier]::RequestVerificationAsync($Reason)) ([Windows.Security.Credentials.UI.UserConsentVerificationResult])
    if ($result -eq [Windows.Security.Credentials.UI.UserConsentVerificationResult]::Verified) {
        Write-Output 'VERIFIED'
        exit 0
    }
    Write-Output "DENIED:$result"
    exit 2
}
Write-Output "HELLO_UNAVAILABLE:$avail"
# Hello недоступен: не запрашиваем пароль и PIN. Возвращаем код для ограниченной проверки SID в приложении.
exit 3
