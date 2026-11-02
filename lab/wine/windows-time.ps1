# Hito N10 on the Windows 10 of this machine (docs/nucleo.md, N10.1 and N10.5): the cases of
# kernel/windows-cases.rs, with the same programs Hélix runs (kernel/out/wine, made by
# kernel/run.sh), their outputs (WORK\out\N.txt, N.err, N.code, from the first run) and their
# time (the median of 20 more runs, in ms, to WORK\times.txt). Then
#   python -I lab/wine/windows-lines.py WORK\out WORK\lines.txt
# writes the lines of kernel/windows10.txt.
#   powershell -File lab/wine/windows-time.ps1 WORK
param([Parameter(Mandatory = $true)][string]$Work)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent (Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path))
$run = Join-Path $Work 'run'
$out = Join-Path $Work 'out'
New-Item -ItemType Directory -Force $run, $out | Out-Null
foreach ($exe in 'busybox.exe', 'windows-check.exe') {
  Copy-Item (Join-Path $repo "kernel\out\wine\$exe") $Work
}
# The case folder (/w/run on Hélix) and the input of case 1, as kernel/windows-cases.rs has them.
[IO.File]::WriteAllBytes((Join-Path $run 'f.txt'), [Text.Encoding]::UTF8.GetBytes("hola H$([char]0xe9)lix`n"))
$stdin1 = "uno dos tres`ncuatro`n"
$cases = @(
  @('..\windows-check.exe', 'uno "dos tres"'),
  @('..\busybox.exe', 'sha256sum f.txt'),
  @('..\busybox.exe', 'sh -c "echo hola | tr a-z A-Z"'),
  @('..\busybox.exe', 'sh -c "seq 1 5 | wc -l"'),
  @('..\busybox.exe', 'ls'),
  @('..\busybox.exe', 'printf "%s %d %x\n" texto 42 255'),
  @('..\busybox.exe', 'sh -c "mkdir d; echo uno > d/a; cat d/a; rm -r d; echo $?"'),
  @('..\busybox.exe', 'expr 6 + 36'),
  @('..\busybox.exe', 'sh -c "x=$(echo dentro); echo fuera: $x"'),
  @('..\busybox.exe', 'wc -c f.txt'),
  @('..\busybox.exe', 'sh -c "for i in 1 2 3; do echo $i; done | sort -r"'),
  @('..\busybox.exe', 'cat nada')
)
function Run-Case($n, $exe, $arguments) {
  $si = New-Object Diagnostics.ProcessStartInfo
  $si.FileName = Join-Path $run $exe
  $si.Arguments = $arguments
  $si.WorkingDirectory = $run
  $si.UseShellExecute = $false
  $si.RedirectStandardInput = $true
  $si.RedirectStandardOutput = $true
  $si.RedirectStandardError = $true
  $si.EnvironmentVariables['HELIX_CASO'] = 'nueve'
  $watch = [Diagnostics.Stopwatch]::StartNew()
  $p = [Diagnostics.Process]::Start($si)
  if ($n -eq 1) { $p.StandardInput.Write($stdin1) }
  $p.StandardInput.Close()
  $msOut = New-Object IO.MemoryStream
  $msErr = New-Object IO.MemoryStream
  $taskErr = $p.StandardError.BaseStream.CopyToAsync($msErr)
  $p.StandardOutput.BaseStream.CopyTo($msOut)
  $taskErr.Wait()
  $p.WaitForExit()
  $watch.Stop()
  return @($watch.Elapsed.TotalMilliseconds, $p.ExitCode, $msOut.ToArray(), $msErr.ToArray())
}
$report = @()
for ($n = 1; $n -le 12; $n++) {
  $exe = $cases[$n - 1][0]; $arguments = $cases[$n - 1][1]
  $first = Run-Case $n $exe $arguments
  [IO.File]::WriteAllBytes((Join-Path $out "$n.txt"), [byte[]]$first[2])
  [IO.File]::WriteAllBytes((Join-Path $out "$n.err"), [byte[]]$first[3])
  [IO.File]::WriteAllText((Join-Path $out "$n.code"), "$($first[1])")
  $times = @()
  for ($i = 0; $i -lt 20; $i++) { $times += (Run-Case $n $exe $arguments)[0] }
  $sorted = $times | Sort-Object
  $median = ($sorted[9] + $sorted[10]) / 2
  $report += ('case {0}: exit {1}, median {2:F1} ms (min {3:F1}, max {4:F1}, 20 runs)' -f $n, $first[1], $median, $sorted[0], $sorted[19])
}
[IO.File]::WriteAllText((Join-Path $Work 'times.txt'), (($report -join "`n") + "`n"))
$report
