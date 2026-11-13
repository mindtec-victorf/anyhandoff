#!/usr/bin/env bash
# Instala o Handoff no WSL (ou Linux): handoffd, handoff, handoff-mcp e relay em ~/.cargo/bin,
# e registra as ferramentas no Claude Code.
set -euo pipefail
cd "$(dirname "$0")/.."
. "$HOME/.cargo/env"
for c in daemon cli mcp relay; do cargo install --quiet --path "crates/$c"; done
claude mcp add --scope user handoff -- "$HOME/.cargo/bin/handoff-mcp" || echo "(o MCP 'handoff' já estava registrado)"
echo "Pronto. Próximo passo: docs/kit-de-teste.md, seção 'Você (WSL)'."
