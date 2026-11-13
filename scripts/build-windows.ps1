# Gera os .exe do Handoff para Windows em <destino>\dist.
# Rode no PowerShell do Windows (precisa de Rust + Visual Studio Build Tools com o Windows SDK).
param(
  [string]$Origem = "\\wsl.localhost\Ubuntu\home\you\projetos\agent-handoff",
  [string]$Destino = "$env:USERPROFILE\dev\handoff"
)
$ErrorActionPreference = "Stop"
$env:Path = [Environment]::GetEnvironmentVariable("Path","User") + ";" + [Environment]::GetEnvironmentVariable("Path","Machine")
if (Test-Path "$Destino\.git") { git -C $Destino pull --ff-only } else { git clone $Origem $Destino }
Set-Location $Destino
cargo +stable build --release -p relay -p daemon -p cli -p mcp
New-Item -ItemType Directory -Force dist | Out-Null
"relay","handoffd","handoff","handoff-mcp" | ForEach-Object { Copy-Item "target\release\$_.exe" dist\ -Force }
Write-Host "Pronto: $Destino\dist (relay.exe é seu; handoffd.exe, handoff.exe e handoff-mcp.exe vão para o seu amigo)"
