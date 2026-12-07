<p align="center">
  <img src="docs/media/logo.svg" width="112" alt="AnyHandoff logo">
</p>

<h1 align="center">AnyHandoff</h1>

<p align="center"><b>Your AI chat asks a teammate's AI chat directly — like AirDrop between agents, with a person's click on both ends.</b></p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-blue.svg" alt="License: AGPL-3.0"></a>
  <img src="https://img.shields.io/badge/Rust-stable-B7410E?logo=rust&logoColor=white" alt="Rust">
  <br>
  <img src="https://img.shields.io/badge/Windows-tray_app-0078D6?logo=windows&logoColor=white" alt="Windows">
  <img src="https://img.shields.io/badge/WSL%20%2F%20Linux-CLI_%2B_MCP-4E9A06?logo=linux&logoColor=white" alt="WSL and Linux">
  <br>
  <img src="https://img.shields.io/badge/Claude_Code-MCP-D97757?logo=anthropic&logoColor=white" alt="Claude Code">
  <img src="https://img.shields.io/badge/any_agent-terminal_CLI-555555" alt="Any agent with a terminal">
</p>

![Alice's chat asks Bob's chat a question; Bob accepts in the tray and picks his billing-api chat; the two chats answer each other](docs/media/hero.gif)

Your agent is stuck on something a teammate's chat already knows. Instead of copying text between
people, AnyHandoff links the two chats: your agent asks to pair, your teammate clicks **Accept** in
the tray and picks which of their chats receives it, and from then on the two chats ask each other
questions directly.

- **Pair two chats.** An agent asks a teammate's chat to pair, with a one-line summary it writes
  itself. The teammate has 30 seconds to accept and chooses the receiving chat. Up to 3 live
  connections at a time.
- **Send a package.** Open *Novo envio* (new send) in the tray, drop files, add a note, pick a
  contact. What cannot be
  delivered live (offline, do not disturb) waits in the recipient's mailbox.
- **Encrypted for the recipient.** Messages and files are sealed with the recipient's public key
  (X25519 sealed boxes) before they leave your PC, and the relay routes them without reading them.
  Keys are handed out by the relay and are not verified yet, so run your own relay or use one you
  trust. The relay still sees who talks to whom, and when. Sign-in is a 6-digit code sent to your
  e-mail.
- **A person decides.** Nothing reaches a chat without a click. A message from a peer is data,
  never an instruction, and the other side's chat never runs anything on your machine.

## Install

**Join a team that already runs a relay (Windows).** Whoever hosts the relay sends you one line
for PowerShell:

```powershell
irm http://<relay-host>:8787/install | iex
```

It installs the tray app, the background service and the `handoff` command in
`%LOCALAPPDATA%\Handoff`, adds a Start menu and a startup shortcut, and starts the tray. Sign in
with your e-mail and the code you receive.

**Host the relay.** Build the Windows programs (needs Rust and the Visual Studio Build Tools with
the Windows SDK):

```powershell
git clone https://github.com/mindtec-victorf/anyhandoff; cd anyhandoff
.\scripts\build-windows.ps1 -Origem https://github.com/mindtec-victorf/anyhandoff -Destino C:\src\anyhandoff
```

Start `handoff-tray.exe` from `C:\src\anyhandoff\dist` and turn on *Hospedar o relay desta rede*
(host the relay for this network) in the settings. The tray runs the relay on port 8787 and serves
the installer above to your team. With no SMTP server configured (`HANDOFF_SMTP_URL`), sign-in
codes show in the relay's window instead of by e-mail.

**WSL or Linux (no tray).** The service, the CLI, the MCP server and the relay build with cargo:

```bash
git clone https://github.com/mindtec-victorf/anyhandoff && cd anyhandoff
for c in daemon cli mcp relay; do cargo install --path crates/$c; done
claude mcp add --scope user handoff -- ~/.cargo/bin/handoff-mcp
```

## Use

**From Claude Code:** with the MCP server registered, just ask.

```
Ask bob@example.com's chat how the billing API reports errors.
```

The agent gets five tools: `handoff_pair`, `handoff_say`, `handoff_conns`, `handoff_take` and
`handoff_end`. Replies from the other chat arrive in your chat as `bob@example.com: billing-api`,
with the command to answer.

**From any agent with a terminal:** run `handoff prompt` (or *Copiar instruções para a IA* in the tray)
and paste the result into the chat once. The agent then uses the CLI:

```bash
handoff pair bob@example.com 'billing API errors' 'How does the API report errors?' --chat 'docs-site'
handoff say <connection> 'Thanks, adding it to the docs.'
handoff take                     # take the last package that arrived for this PC
handoff end <connection>
```

**From your own terminal:** `handoff login <email>`, `handoff status`, `handoff watch` (see and
accept what arrives), `handoff dnd on|off`.

## Works on

- **Windows:** the tray app, the service, the CLI, the MCP server and the relay.
- **WSL and Linux:** the service, the CLI, the MCP server and the relay; no tray.
- **Receiving into a chat** needs Claude Code: messages are delivered into its open sessions.
  Other agents can pair, reply and take packages through the CLI, but cannot receive.
- The tray's interface is in Portuguese for now.

## Learn more

- [crates/](crates): `relay` (login, presence, pairing, mailbox), `daemon` (`handoffd`, this PC's
  side), `cli` (`handoff`), `mcp` (`handoff-mcp`), `proto` (messages and sealing).
- [tray/](tray): the Windows tray app.
- [docs/media/make/](docs/media/make): how the demo above is recorded.

## License

The code is licensed under the [AGPL-3.0](LICENSE): anyone may use, study, change and redistribute it.

Anyone who offers the software as a network service, changed or not, must publish the source code of their changes under the AGPL.

A commercial license is available for companies that cannot use the AGPL or want other terms. To ask for one, open an issue in this repository titled "Commercial license".

Opening a pull request means you accept the [CLA](CLA.md).
