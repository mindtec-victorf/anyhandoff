# Roda o cargo dentro de um Job Object do Windows com teto de memória para ele e todos os filhos
# (rustc, linker): passou do teto, a alocação falha e o build para, em vez de travar o PC.
# Uso: .\scripts\cargo-capped.ps1 -MaxMB 2048 -Jobs 2 build --release -p relay
[CmdletBinding(PositionalBinding=$false)]
param([int]$MaxMB = 2048, [int]$Jobs = 2, [string]$Log = (Join-Path $env:TEMP "handoff-cargo.log"), [Parameter(ValueFromRemainingArguments)][string[]]$CargoArgs)
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class JobCap {
  [StructLayout(LayoutKind.Sequential)] struct BASIC { public long a, b; public uint LimitFlags; public UIntPtr c, d; public uint e; public UIntPtr f; public uint g, h; }
  [StructLayout(LayoutKind.Sequential)] struct IO { public ulong a, b, c, d, e, f; }
  [StructLayout(LayoutKind.Sequential)] struct EXT { public BASIC Basic; public IO Io; public UIntPtr ProcessMemoryLimit, JobMemoryLimit, PeakProcess, PeakJob; }
  [DllImport("kernel32.dll")] static extern IntPtr CreateJobObject(IntPtr a, string n);
  [DllImport("kernel32.dll")] static extern bool SetInformationJobObject(IntPtr j, int c, ref EXT i, int l);
  [DllImport("kernel32.dll")] static extern bool AssignProcessToJobObject(IntPtr j, IntPtr p);
  public static IntPtr Make(long bytes) {
    var j = CreateJobObject(IntPtr.Zero, null); var i = new EXT();
    i.Basic.LimitFlags = 0x200 | 0x2000; // JOB_MEMORY | KILL_ON_JOB_CLOSE
    i.JobMemoryLimit = (UIntPtr)(ulong)bytes;
    if (!SetInformationJobObject(j, 9, ref i, Marshal.SizeOf(typeof(EXT)))) throw new Exception("o Windows recusou o teto de memória");
    return j;
  }
  public static bool Put(IntPtr j, IntPtr p) { return AssignProcessToJobObject(j, p); }
}
"@
$env:CARGO_BUILD_JOBS = "$Jobs"
$job = [JobCap]::Make([long]$MaxMB * 1MB)
# the real cargo.exe, not rustup's `cargo` proxy: the proxy starts it as a child that could run
# before this script puts the process in the job, and so escape the cap
$cargoExe = (& rustup which cargo --toolchain stable).Trim()
if (-not (Test-Path $cargoExe)) { throw "cargo do toolchain stable não encontrado" }
# as rustup's proxy would: the toolchain's own rustc first on PATH, so cargo sees the same
# compiler as always and reuses what it already built (Rune takes 3.5 GB to rebuild)
$env:RUSTUP_TOOLCHAIN = "stable"
$env:Path = (Split-Path $cargoExe) + ";" + $env:Path
$psi = New-Object System.Diagnostics.ProcessStartInfo $cargoExe, ($CargoArgs -join " ")
$psi.UseShellExecute = $false; $psi.RedirectStandardOutput = $true; $psi.RedirectStandardError = $true; $psi.CreateNoWindow = $true
$psi.WorkingDirectory = (Get-Location).Path
$p = [System.Diagnostics.Process]::Start($psi)
# cargo resolves the crate graph (hundreds of ms) before its first rustc: it joins the job first
if (-not [JobCap]::Put($job, $p.Handle)) { $p.Kill(); throw "não deu para pôr o cargo no teto de memória" }
$err = $p.StandardError.ReadToEndAsync(); $out = $p.StandardOutput.ReadToEnd(); $p.WaitForExit()
($out + $err.Result) | Out-File -Encoding utf8 $Log
"EXIT $($p.ExitCode)"
