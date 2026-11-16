# Gera os .exe do Handoff para Windows em <destino>\dist.
# Rode no PowerShell do Windows (precisa de Rust + Visual Studio Build Tools com o Windows SDK).
param(
  [string]$Origem = "\\wsl.localhost\Ubuntu\home\you\projetos\agent-handoff",
  [string]$Destino = "$env:USERPROFILE\dev\agent-handoff\handoff"
)
$ErrorActionPreference = "Stop"
$env:Path = [Environment]::GetEnvironmentVariable("Path","User") + ";" + [Environment]::GetEnvironmentVariable("Path","Machine")
# the WSL folder belongs to another (Linux) owner; tell git it is fine
if (Test-Path "$Destino\.git") { git -c safe.directory=* -C $Destino pull --ff-only } else { git -c safe.directory=* clone $Origem $Destino }
Set-Location $Destino
cargo +stable build --release -p relay -p daemon -p cli -p mcp
New-Item -ItemType Directory -Force dist | Out-Null
& .\scripts\rune-fork.ps1 -Source $(if (Test-Path "$env:USERPROFILE\dev\agent-handoff\rune\.git") { "$env:USERPROFILE\dev\agent-handoff\rune" } else { "https://github.com/anomalyco/rune" })
cargo +stable build --release --manifest-path tray\Cargo.toml
"relay","handoffd","handoff","handoff-mcp" | ForEach-Object { Copy-Item "target\release\$_.exe" dist\ -Force }
Copy-Item tray\target\release\handoff-tray.exe dist\ -Force
Write-Host "Pronto: $Destino\dist (relay.exe e handoff-tray.exe são seus; handoffd.exe, handoff.exe, handoff-mcp.exe e handoff-tray.exe vão para o seu amigo)"
