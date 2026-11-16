# Prepara o Rune com o patch do Handoff em tray\vendor\rune (pasta ignorada pelo git).
# Idempotente: sempre volta ao commit fixo e reaplica o patch.
param(
  [string]$Tray = (Join-Path $PSScriptRoot "..\tray"),
  # um clone local do Rune poupa o download (ex.: $env:USERPROFILE\dev\agent-handoff\rune)
  [string]$Source = $(if ($env:RUNE_SRC) { $env:RUNE_SRC } else { "https://github.com/anomalyco/rune" })
)
$ErrorActionPreference = "Stop"
$Rev = "09ab92a5c83b906adb6fbf92637323b49e86d7ac"
$Dest = Join-Path $Tray "vendor\rune"
$Patch = (Resolve-Path (Join-Path $Tray "patches\rune-tray.patch")).Path
# already at the pinned commit with the patch applied: touch nothing, so Rune is not rebuilt
if ((Test-Path "$Dest\.git") -and ((git -c safe.directory=* -C $Dest rev-parse HEAD) -eq $Rev)) {
  # git writes to stderr when the patch changed; under "Stop" Windows PowerShell 5.1 would abort on it
  $prev = $ErrorActionPreference; $ErrorActionPreference = "Continue"
  git -c safe.directory=* -C $Dest apply --reverse --check --whitespace=nowarn $Patch 2>$null | Out-Null
  $applied = $LASTEXITCODE -eq 0
  $ErrorActionPreference = $prev
  if ($applied) { Write-Host "Rune com o patch do Handoff já está pronto em $Dest"; exit 0 }
}
if (-not (Test-Path "$Dest\.git")) { git -c safe.directory=* -c core.autocrlf=false clone --quiet --no-checkout $Source $Dest }
# the patch is LF: keep the checkout LF too
git -c safe.directory=* -C $Dest config core.autocrlf false
git -c safe.directory=* -C $Dest fetch --quiet origin $Rev 2>$null
git -c safe.directory=* -C $Dest checkout --quiet --force $Rev
git -c safe.directory=* -C $Dest reset --quiet --hard $Rev
git -c safe.directory=* -C $Dest clean --quiet -fd
git -c safe.directory=* -C $Dest apply --whitespace=nowarn $Patch
Write-Host "Rune com o patch do Handoff em $Dest"
