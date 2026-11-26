Add-Type @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public class WP2 {
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern int GetWindowLong(IntPtr h, int i);
}
'@

$found = $false
$cb = {
  param($h, $l)
  $sb = New-Object System.Text.StringBuilder 256
  [WP2]::GetWindowText($h, $sb, 256) | Out-Null
  $t = $sb.ToString()
  if ($t -like "*FXXT Pro*") {
    $r = New-Object WP2+RECT
    [WP2]::GetWindowRect($h, [ref]$r) | Out-Null
    $ex = [WP2]::GetWindowLong($h, -20)
    Write-Host ("title=" + $t + " rect=(" + $r.L + "," + $r.T + ") exStyle=0x" + $ex.ToString("X") + " toolwindow=" + (($ex -band 0x80) -ne 0))
    $script:found = $true
  }
  return $true
}
[WP2]::EnumWindows($cb, [IntPtr]::Zero) | Out-Null
if (-not $script:found) { Write-Host "no window matched" }
