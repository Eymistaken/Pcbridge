# Documentation

Every document in the repository, what it is for, and the order to read
them in. Agents start with [CLAUDE.md](../CLAUDE.md) (other agents are sent
there by [AGENTS.md](../AGENTS.md)); it holds the rules and links here.

## Reading order for a new contributor or agent

1. [CLAUDE.md](../CLAUDE.md): the project, the commands, the rules that do
   not change, and the dangers of testing on the machine pcbridge controls.
2. [dev/contributing.md](dev/contributing.md): every test suite, the live
   test flags, the test VMs, adding a tool, releasing.
3. [architecture.md](architecture.md): the daemon, the relay, the layers,
   the native helper.
4. [dev/measured-facts.md](dev/measured-facts.md): the part that touches
   what you are about to change. Decisions depend on these numbers.
5. [dev/porting.md](dev/porting.md), when you add a system: the method,
   where system code lives, and what is known about NixOS.
6. [ROADMAP.md](../ROADMAP.md): what is open and in which order.

## For users

| Document | What it covers |
|---|---|
| [README.md](../README.md) | The product page: what pcbridge does, the supported systems |
| [install.md](install.md) | Installing, upgrading and removing it, per system |
| [usage.md](usage.md) | The 40 tools, which need the grant, the terminal UI and every command |
| [configuration.md](configuration.md) | The config file and `pcbridge set`; the reference is [config.example.toml](../config.example.toml) |
| [security.md](security.md) | What protects the machine, and what does not |
| [troubleshooting.md](troubleshooting.md) | Symptoms and fixes |

## For development

| Document | What it covers |
|---|---|
| [dev/contributing.md](dev/contributing.md) | Tests, live tests, the VMs, adding tools and agents, releasing, lessons that cost a CI run |
| [dev/measured-facts.md](dev/measured-facts.md) | What was measured, with the numbers and the reasons |
| [dev/desktop-rules.md](dev/desktop-rules.md) | How the desktop tools must behave; the code cites its sections |
| [dev/porting.md](dev/porting.md) | Adding a new system; NixOS starting points |
| [dev/windows-scope.md](dev/windows-scope.md) | What each tool does on Windows, its limits and security model |
| [dev/windows-port-plan.md](dev/windows-port-plan.md) | The Windows port stage by stage: the worked example for any port |
| [dev/tui-design.md](dev/tui-design.md) | The terminal UI's grid, palette, controls, logo and tabs |
| [dev/screen-recording-plan.md](dev/screen-recording-plan.md) | Screen recording and frames for agents, stage by stage, with the decisions behind it |
| [architecture.md](architecture.md) | Daemon, relay, layers, the native helper |

## The native helper (Rust)

| Document | What it covers |
|---|---|
| [native/protocol-v1.md](native/protocol-v1.md) | The JSON protocol between the daemon and the helper |
| [native/capture.md](native/capture.md) | Screen capture on each desktop |
| [native/packaging.md](native/packaging.md) | Building, installing and diagnosing the helper |
| [native/verification-linux.md](native/verification-linux.md) | The evidence that made native capture the default, and how to rerun the check |

## Elsewhere in the repository

| Document | What it covers |
|---|---|
| [gnome-extension/README.md](../gnome-extension/README.md) | The GNOME Shell extension, its emergency undo, nested development |
| [cinnamon-applet/README.md](../cinnamon-applet/README.md) | The Cinnamon panel applet |
| [skills/computer-use/SKILL.md](../skills/computer-use/SKILL.md) | The skill pcbridge serves to agents over MCP (it is product code) |
| [CHANGELOG.md](../CHANGELOG.md) | What changed in each release |
| [ROADMAP.md](../ROADMAP.md) | What is open |

Two Markdown files are data, not documentation: `.github/release-install.md`
is the install block every release body starts with, and
`pcbridge/data/README.md` carries the word list's license.

Do not copy status summaries between these files; link instead. A copy
drifted within two days once.
