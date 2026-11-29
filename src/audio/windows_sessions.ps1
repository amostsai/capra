[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false)
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Collections.Generic;
public class CapraSessions {
 [ComImport, Guid("BCDE0395-E52F-467C-8E3D-C4579291692E")] class DeviceEnumerator {}
 [ComImport, Guid("A95664D2-9614-4F35-A746-DE8DB63617E6"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)] interface Enumerator {
  [PreserveSig] int EnumAudioEndpoints(int flow, uint mask, out Devices devices);
 }
 [ComImport, Guid("0BD7A1BE-7A1A-44DB-8397-C0A912D374F6"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)] interface Devices {
  [PreserveSig] int GetCount(out uint count); [PreserveSig] int Item(uint index, out Device device);
 }
 [ComImport, Guid("D666063F-1587-4E43-81F1-B948E807363F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)] interface Device {
  [PreserveSig] int Activate(ref Guid iid, uint context, IntPtr parameters, [MarshalAs(UnmanagedType.IUnknown)] out object result);
 }
 [ComImport, Guid("77AA99A0-1BD6-484F-8BC7-2C654C9A9B6F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)] interface Manager {
  [PreserveSig] int GetAudioSessionControl(IntPtr guid,uint flags,out IntPtr control);
  [PreserveSig] int GetSimpleAudioVolume(IntPtr guid,uint flags,out IntPtr volume);
  [PreserveSig] int GetSessionEnumerator(out Sessions sessions);
 }
 [ComImport, Guid("E2F5BB11-0570-40CA-ACDD-3AA01277DEE8"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)] interface Sessions {
  [PreserveSig] int GetCount(out int count); [PreserveSig] int GetSession(int index,out Control control);
 }
 [ComImport, Guid("BFB7FF88-7239-4FC9-8FA2-07C950BE9C6D"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)] interface Control {
  [PreserveSig] int GetState(out int state); [PreserveSig] int GetDisplayName([MarshalAs(UnmanagedType.LPWStr)] out string name);
  [PreserveSig] int SetDisplayName(string name,IntPtr context); [PreserveSig] int GetIconPath(out IntPtr path);
  [PreserveSig] int SetIconPath(string path,IntPtr context); [PreserveSig] int GetGroupingParam(out Guid guid);
  [PreserveSig] int SetGroupingParam(ref Guid guid,IntPtr context); [PreserveSig] int RegisterAudioSessionNotification(IntPtr value);
  [PreserveSig] int UnregisterAudioSessionNotification(IntPtr value);
  [PreserveSig] int GetSessionIdentifier(out IntPtr value); [PreserveSig] int GetSessionInstanceIdentifier(out IntPtr value);
  [PreserveSig] int GetProcessId(out uint pid);
 }
 public static uint[] Read() {
  var result=new HashSet<uint>(); var enumerator=(Enumerator)new DeviceEnumerator(); Devices devices;
  Marshal.ThrowExceptionForHR(enumerator.EnumAudioEndpoints(0,1,out devices)); uint n; devices.GetCount(out n);
  for(uint i=0;i<n;i++) { Device device; devices.Item(i,out device); object raw;
   Guid iid=new Guid("77AA99A0-1BD6-484F-8BC7-2C654C9A9B6F");
   Marshal.ThrowExceptionForHR(device.Activate(ref iid,23,IntPtr.Zero,out raw));
   Sessions sessions; Marshal.ThrowExceptionForHR(((Manager)raw).GetSessionEnumerator(out sessions));
   int count; sessions.GetCount(out count);
   for(int j=0;j<count;j++) { Control control; sessions.GetSession(j,out control); uint pid; int state;
    control.GetState(out state); control.GetProcessId(out pid); if(pid!=0 && state!=2) result.Add(pid);
    Marshal.ReleaseComObject(control);
   }
   Marshal.ReleaseComObject(sessions); Marshal.ReleaseComObject(raw); Marshal.ReleaseComObject(device);
  }
  Marshal.ReleaseComObject(devices); Marshal.ReleaseComObject(enumerator);
  var array=new uint[result.Count]; result.CopyTo(array); return array;
 }
}
'@
$active = @([CapraSessions]::Read())
$processes = @(Get-CimInstance Win32_Process | ForEach-Object {
 [PSCustomObject]@{ pid=[uint32]$_.ProcessId; parent=[uint32]$_.ParentProcessId; path=[string]$_.ExecutablePath; name=[string]$_.Name; active=($active -contains [uint32]$_.ProcessId) }
})
ConvertTo-Json -Compress -InputObject $processes
