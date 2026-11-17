# Gera os .exe do Handoff para Windows em <destino>\dist.
# Rode no PowerShell do Windows (precisa de Rust + Visual Studio Build Tools com o Windows SDK).
# Cada cargo roda com teto de memória (scripts\cargo-capped.ps1): o PC nunca trava. O Rune só
# recompila quando o patch dele muda, e aí precisa de 3,5 GB com 1 job.
param(
  [string]$Origem = "\\wsl.localhost\Ubuntu\home\you\projetos\agent-handoff",
  [string]$Destino = "$env:USERPROFILE\dev\agent-handoff\handoff",
  [string]$Branch = "main"
)
$ErrorActionPreference = "Stop"
$env:Path = [Environment]::GetEnvironmentVariable("Path","User") + ";" + [Environment]::GetEnvironmentVariable("Path","Machine")
# the WSL folder belongs to another (Linux) owner; tell git it is fine
if (-not (Test-Path "$Destino\.git")) { git -c safe.directory=* clone $Origem $Destino }
git -c safe.directory=* -C $Destino fetch origin $Branch
git -c safe.directory=* -C $Destino checkout -q -f -B $Branch FETCH_HEAD
Set-Location $Destino
# cargo's own flags (-p, --release) go as one list, so PowerShell never takes them for its own
function Capped([int]$MaxMB, [int]$Jobs, [string[]]$CargoArgs) {
  $r = & .\scripts\cargo-capped.ps1 -MaxMB $MaxMB -Jobs $Jobs -CargoArgs $CargoArgs
  if ($r -ne "EXIT 0") { Get-Content (Join-Path $env:TEMP "handoff-cargo.log") -Tail 30; throw "build falhou ($r)" }
}
Capped 2048 2 @('build', '--release', '-p', 'relay', '-p', 'daemon', '-p', 'cli', '-p', 'mcp')
New-Item -ItemType Directory -Force dist | Out-Null
& .\scripts\rune-fork.ps1 -Source $(if (Test-Path "$env:USERPROFILE\dev\agent-handoff\rune\.git") { "$env:USERPROFILE\dev\agent-handoff\rune" } else { "https://github.com/anomalyco/rune" })
Capped 3584 1 @('build', '--release', '--manifest-path', 'tray\Cargo.toml')
# a program still running (the relay, the tray) can't be replaced: say so and keep going
function Put([string]$From) {
  try { Copy-Item $From dist\ -Force -ErrorAction Stop }
  catch { Write-Warning "$(Split-Path $From -Leaf) está em uso: ficou a versão anterior em dist (feche o programa e rode de novo)" }
}
"relay","handoffd","handoff","handoff-mcp" | ForEach-Object { Put "target\release\$_.exe" }
Put tray\target\release\handoff-tray.exe
Write-Host "Pronto: $Destino\dist. Para os amigos: ligue Configurações > Hospedar o relay desta rede na bandeja e mande o convite (irm <relay>/install | iex)."
