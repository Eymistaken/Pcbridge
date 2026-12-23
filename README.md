# pcbridge

**Let Claude, Codex and other AI agents use your Linux computer.**

pcbridge gives an agent your files, a terminal and, when you allow it, your
screen, keyboard and mouse. Ask from an app on this computer, or from your
phone. It speaks [MCP](https://modelcontextprotocol.io), so any client that
does can use it.

![pcbridge in a terminal: the connected apps, a running job and the latest actions](docs/images/tui-overview.png)

## Install

```bash
curl -fsSL https://github.com/Eymistaken/Pcbridge/releases/latest/download/install.sh | sh
```

It checks what it downloads, connects the apps you pick, and asks for your
password only when a system package is missing.
It works on Ubuntu, Zorin OS, Debian, Linux Mint, Arch Linux and NixOS, with
GNOME, KDE Plasma, Hyprland, Cinnamon or Xfce
([which versions](docs/install.md#supported-systems)).

> **An agent with pcbridge can do what you can do on this computer.** Read
> [what protects you, and what does not](docs/security.md) first.

## Use it

Restart the app you connected, then just ask:

- "What is on my screen?"
- "Run the tests in ~/src/app and fix what fails."
- "Open Text Editor and type hello."

Type `pcbridge` in a terminal to see what agents do, connect more apps, or
change a setting.

**Take the screen, keyboard and mouse back** at once with `pcbridge lock`, or
from the panel or tray icon. They also lock by themselves 90 seconds after
the agent's last action. `pcbridge stop` ends everything, running jobs too.

## For advanced users

- **Hand work to other agents.** Claude Code, Codex or any command-line agent
  runs as a job in the background, and you get the result later.
- **Reach this computer from anywhere** over HTTPS with a password, through
  Tailscale: [remote access](docs/install.md#4-remote-access-optional).
- **Choose what agents get:** all [42 tools](docs/usage.md#tool-catalog), a
  smaller set, or only the ones that change nothing
  ([profiles](docs/usage.md#profiles)).
- **Work without the UI:** `pcbridge status`, `doctor`, `clients`, `set`,
  `upgrade`; `pcbridge list` shows every command.
- **Other ways to install:** a [.deb](docs/install.md#from-the-deb),
  [Arch](docs/install.md#on-arch-linux), [NixOS](docs/install.md#on-nixos) or
  [git](docs/install.md#from-git).

More: [using it](docs/usage.md) · [every setting](docs/configuration.md) ·
[when something does not work](docs/troubleshooting.md) ·
[what changed](CHANGELOG.md)

## For developers

| | |
|---|---|
| [Contributing](docs/dev/contributing.md) | Build it, run the tests, add a tool |
| [Architecture](docs/architecture.md) | How the parts fit together |
| [Add your system](docs/dev/porting.md) | Another distribution or desktop |
| [Every document](docs/README.md) | Measurements, the native helper, the GNOME extension, the roadmap |

[LICENSE](LICENSE)
