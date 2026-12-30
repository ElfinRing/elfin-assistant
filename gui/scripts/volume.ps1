param(
    [ValidateSet('get', 'set', 'mute', 'unmute', 'status')]
    [string]$Action = 'status',
    [int]$Value = 0
)
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
[ComImport, Guid("BCDE0395-E52F-467C-8E3D-C4579291692E")] class MMDeviceEnumerator {}
[ComImport, Guid("A95664D2-9614-4F35-A746-DE8DB63617E6"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IMMDeviceEnumerator {
  int NotImpl1();
  [PreserveSig] int GetDefaultAudioEndpoint(int dataFlow, int role, out IMMDevice ppDevice);
}
[ComImport, Guid("D666063F-1587-4E43-81F1-B948E807363F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IMMDevice {
  [PreserveSig] int Activate(ref Guid iid, int dwClsCtx, IntPtr pActivationParams, [MarshalAs(UnmanagedType.IUnknown)] out object ppInterface);
}
[ComImport, Guid("5CDF2C82-841E-4546-9722-0CF74078229A"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IAudioEndpointVolume {
  int a(); int b(); int GetChannelCount(out uint n);
  int SetMasterVolumeLevel(float f, Guid g);
  int SetMasterVolumeLevelScalar(float f, Guid g);
  int GetMasterVolumeLevel(out float f);
  int GetMasterVolumeLevelScalar(out float f);
  int s1(uint c, float f, Guid g); int s2(uint c, float f, Guid g);
  int g1(uint c, out float f); int g2(uint c, out float f);
  int SetMute([MarshalAs(UnmanagedType.Bool)] bool m, Guid g);
  int GetMute(out bool m);
}
public static class AudioVol {
  static IAudioEndpointVolume Vol() {
    var e = (IMMDeviceEnumerator)(new MMDeviceEnumerator());
    IMMDevice d; Marshal.ThrowExceptionForHR(e.GetDefaultAudioEndpoint(0, 0, out d));
    Guid iid = typeof(IAudioEndpointVolume).GUID; object o;
    Marshal.ThrowExceptionForHR(d.Activate(ref iid, 23, IntPtr.Zero, out o));
    return (IAudioEndpointVolume)o;
  }
  public static int Get() { float f; Vol().GetMasterVolumeLevelScalar(out f); return (int)Math.Round(f * 100); }
  public static void Set(int p) { Vol().SetMasterVolumeLevelScalar(Math.Max(0, Math.Min(100, p)) / 100f, Guid.Empty); }
  public static bool Muted() { bool m; Vol().GetMute(out m); return m; }
  public static void Mute(bool m) { Vol().SetMute(m, Guid.Empty); }
}
"@
switch ($Action) {
    'get' { Write-Output ([AudioVol]::Get()) }
    'set' {
        [AudioVol]::Set($Value)
        Write-Output ([AudioVol]::Get())
    }
    'mute' {
        [AudioVol]::Mute($true)
        Write-Output '1'
    }
    'unmute' {
        [AudioVol]::Mute($false)
        Write-Output '0'
    }
    default {
        $muted = if ([AudioVol]::Muted()) { 1 } else { 0 }
        Write-Output ("{0} {1}" -f ([AudioVol]::Get()), $muted)
    }
}
