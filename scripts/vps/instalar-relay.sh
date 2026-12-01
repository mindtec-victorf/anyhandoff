#!/usr/bin/env bash
set -euo pipefail

if [ "$(id -u)" -ne 0 ] || [ $# -lt 1 ]; then
  echo "uso: sudo ./instalar-relay.sh <dominio> [smtp-url]"
  echo "  ex.: sudo ./instalar-relay.sh handoff.exemplo.com 'smtps://usuario:senha@smtp.exemplo.com:465?from=Handoff <no-reply@exemplo.com>'"
  echo "  sem smtp-url, os códigos de login ficam em /var/lib/handoff/codigos.txt"
  exit 2
fi

dominio="$1"
smtp="${2:-}"
aqui="$(cd "$(dirname "$0")" && pwd)"

[ -x "$aqui/relay" ] || { echo "ERRO falta o binário relay (Linux) ao lado deste script"; exit 1; }

id handoff >/dev/null 2>&1 || useradd --system --home /var/lib/handoff --shell /usr/sbin/nologin handoff
install -d -o handoff -g handoff -m 700 /var/lib/handoff /var/lib/handoff/dist
install -d -m 755 /etc/handoff
install -m 755 "$aqui/relay" /usr/local/bin/handoff-relay
if compgen -G "$aqui/dist/*.exe" >/dev/null; then install -o handoff -g handoff -m 644 "$aqui"/dist/*.exe /var/lib/handoff/dist/; fi

{
  echo "HANDOFF_BIND=127.0.0.1:8787"
  echo "HANDOFF_DB=/var/lib/handoff/relay.redb"
  echo "HANDOFF_DIST=/var/lib/handoff/dist"
  echo "HANDOFF_PUBLIC_URL=https://$dominio"
  if [ -n "$smtp" ]; then echo "HANDOFF_SMTP_URL=$smtp"; else echo "HANDOFF_CODES_FILE=/var/lib/handoff/codigos.txt"; fi
} > /etc/handoff/relay.env
chmod 600 /etc/handoff/relay.env

install -m 644 "$aqui/handoff-relay.service" /etc/systemd/system/handoff-relay.service
systemctl daemon-reload
systemctl enable --now handoff-relay
systemctl restart handoff-relay

if ! command -v caddy >/dev/null; then
  apt-get update -q
  apt-get install -y -q debian-keyring debian-archive-keyring apt-transport-https curl gpg
  curl -1sLf https://dl.cloudsmith.io/public/caddy/stable/gpg.key | gpg --dearmor --yes -o /usr/share/keyrings/caddy-stable-archive-keyring.gpg
  curl -1sLf https://dl.cloudsmith.io/public/caddy/stable/debian.deb.txt > /etc/apt/sources.list.d/caddy-stable.list
  apt-get update -q
  apt-get install -y -q caddy
fi
sed "s/{{DOMINIO}}/$dominio/" "$aqui/Caddyfile.tmpl" > /etc/caddy/Caddyfile
systemctl reload caddy || systemctl restart caddy

sleep 2
if curl -fsS "https://$dominio/install" >/dev/null; then
  echo "OK relay: https://$dominio responde"
  echo "Convite para os amigos (PowerShell): irm https://$dominio/install | iex"
else
  echo "ERRO relay: https://$dominio não responde. Confira o DNS do domínio apontando para esta VPS e as portas 80 e 443 abertas."
  exit 1
fi
