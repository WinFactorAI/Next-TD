<div align="center">

# Next-TD

### Every server you manage, in one window. Dashboard, terminal, SFTP, snippets.

<img src="assets/gui.webp" alt="Next-TD GUI dashboard" width="900">

[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)

**[Install](#install)** •
**[Features](#features)** •
**[SSH keys](#ssh-key-setup)** •
**[Comparison](#comparison)** •
**[TUI version](#the-tui-version)**

</div>

---

## Install

One command on macOS and Linux:

```bash
curl -fsSL https://git.chusentech.com/chusen/next-td/raw/main/install.sh | sh
```

The script detects your OS and architecture and installs the latest desktop build — into `/Applications` on macOS, your app menu on Linux. Want the terminal app instead, or both? `curl … | sh -s -- --tui` (or `--both`). Prefer clicking? Grab the file for your platform from [**Releases**](https://git.chusentech.com/chusen/next-td/releases/latest).

| Platform | File |
|----------|------|
| macOS Apple Silicon | `Next-TD-aarch64-apple-darwin.dmg` |
| macOS Intel | `Next-TD-x86_64-apple-darwin.dmg` |
| Linux x86_64 | `Next-TD-x86_64.AppImage` / `.deb` / `.rpm` |
| Windows x86_64 | `Next-TD-x86_64-setup.exe` |

No account, no login screen, no telemetry. The app opens with an empty dashboard and reads your existing `~/.ssh/config` if you have one — hosts behind a bastion (`ProxyJump`) included.

---

## What it does

You add a server once. After that it sits on the dashboard as a card with live CPU, RAM and disk, uptime, distro, the top processes eating your CPU, and a badge for what runs on it. One click on `sh` drops you into a real PTY terminal. One click on `files` opens a two panel SFTP browser. Ten servers fit on one screen and refresh on their own.

### Live dashboard
Cards for every host with CPU, RAM and disk bars, uptime, OS version, top processes, and a Docker badge showing how many containers are up. Bars turn yellow, then red, so a sick server is obvious from across the room. Group the grid by tag, sort it, and in the desktop app drag cards into your own order.

### Real terminals
Full PTY sessions in tabs. Open as many servers as you need, switch between them from the sidebar, and keep them running while you work in the dashboard.

### Two panel SFTP
Local on the left, remote on the right. Tick the files and folders you want and move them across, or just drag them from one side to the other, or straight from your file manager onto the server. Watch the progress bar, select many at once, see when each file was last changed. And when you would rather see what actually differs, `y` compares the file under the cursor side-by-side against its counterpart — in the other pane or on another host — and lets you merge the changed blocks back in either direction, then shows the refreshed comparison in place. Nobody remembers `scp -r` syntax anyway.

### Snippets
Save the commands you paste every week. Pick a snippet, tick the hosts to send it to, and it runs on all of them at once. Snippets take parameters, so `sudo systemctl restart {{service}}` asks you for the name.

### Search everything
Hit ⌘K and start typing. Every host you have, plus every session already open. Enter drops you into a terminal on the host you picked, or back into the session you left.

### Streamer mode
Swaps every real IP on screen for a fake one. Record a demo or share your screen without leaking client infrastructure.

### Light and dark themes
Both ship in the app. Switch from the sidebar.

### English and Chinese
The desktop app follows your system language on first launch and switches on the spot from Settings → Appearance → Language.

### Small
Around 130 MB of RAM with several sessions open, on a 20 MB download. Termius on the same machine, doing nothing, sat at 649 MB across nine processes. Full numbers in the [comparison](#comparison).

---

## SSH key setup

Password auth on a fresh VPS is the thing you always mean to fix and never do. Next-TD does it in one click.

Pick a host you added yourself that has no key configured, hit **Set up SSH key**, and the app generates an Ed25519 key, appends the public half to `authorized_keys`, and switches the host over to key auth. It then opens a fresh connection with the new key to prove the key works, and only after that does it turn password login off. There is no confirmation step in between: starting the flow means going through with it.

Before touching `sshd_config` it saves a backup on the server. If any step fails, it restores the backup and leaves your access exactly as it was. Your private key never leaves your machine, and nothing gets sent anywhere except the server you chose.

The code lives in [`crates/next-td-core/src/ssh/key_setup.rs`](crates/next-td-core/src/ssh/key_setup.rs). Read it before you point this at production. That is the whole point of shipping it open source.

Keys with a passphrase work too. When a key is encrypted, Next-TD asks for its passphrase once and keeps it in memory until you quit; it is never written to disk. On macOS and Linux a key already loaded in `ssh-agent` is used without asking. The host **Password** field is the server login password, not a key passphrase.

---

## Comparison

Memory and CPU measured on an M4 Mac with both apps open and idle.

| | Next-TD | Termius | tmux + ssh |
|---|---|---|---|
| RAM at idle | ~130 MB | ~649 MB | tiny |
| Processes | 4 | 9 | 1 |
| Live metrics dashboard | ✅ | ✅ | ❌ |
| Two panel SFTP | ✅ | ✅ | ❌ |
| Snippets and broadcast | ✅ | ✅ | ❌ |
| One click key setup | ✅ | ❌ | ❌ |
| Account required | ❌ | ✅ | ❌ |
| Telemetry | ❌ | ✅ | ❌ |
| Open source | ✅ | ❌ | ✅ |
| Price | free | 💰 | free |

tmux stays in the table because it is what most of us actually use. It wins on weight and loses on everything visual.

---

## The TUI version

Next-TD started in the terminal, and the TUI is still here, still maintained, still gets releases.

![Demo](assets/demo.gif)

Same engine underneath: the repo is a cargo workspace where `crates/next-td-core` holds the logic and the frontends sit on top. Dashboard, SFTP, snippets, multi session tabs, fuzzy search, plus four themes (`default`, `dracula`, `nord`, `gruvbox`) and remappable keys in `config.toml`.

```bash
# cargo — build from source
cargo install --git https://git.chusentech.com/chusen/next-td.git next-td-tui

# nix
nix run git+https://git.chusentech.com/chusen/next-td
```

Then run `next-td-tui`. Press `a` to add a host, `/` to search, `g` to group by tag, `?` for help, `Shift+K` to set up keys on the selected host.

Prebuilt TUI binaries for Linux, macOS, Windows and Termux live on the [Releases](https://git.chusentech.com/chusen/next-td/releases) page under the `next-td-tui-*` files. Config sits in `~/.config/next-td/` on Linux, `~/Library/Application Support/next-td/` on macOS, `%APPDATA%\next-td\` on Windows. Your `~/.ssh/config` is read at startup and never written to.

Full options, keybindings and config examples: `man next-td-tui`.

---

## Troubleshooting

**macOS: hosts on your network fail with "No route to host".** macOS lets an app reach devices on the local network only once you allow it. Turn Next-TD on in System Settings → Privacy & Security → Local Network (off and on again if it already is), then reopen the app. For `next-td-tui`, the terminal app it runs in needs the same permission; Apple's Terminal has it already.

**Synology: the terminal ends with "Permission denied, please try again." right after the password.** DSM gives a shell only to members of the administrators group, and only while Control Panel → Terminal & SNMP → Enable SSH service is on. Other accounts can still use SFTP.

---

## Contributing

Pull requests welcome. [CONTRIBUTING.md](CONTRIBUTING.md) has the setup, the conventions and the checklist. Open an issue first if you plan something big, so we do not both build it.

Workspace layout:

```
crates/next-td-core   engine, frontend agnostic
crates/next-td-tui    TUI application (binary: next-td-tui)
crates/next-td-gui    Tauri desktop application
```

## License

Apache 2.0. See [LICENSE](LICENSE). Based on [omnyssh](https://github.com/timhartmann7/omnyssh) by Tim Hartmann.

<div align="center">

### ⭐ Star the repo if Next-TD saved you a terminal tab

[Report a bug](https://git.chusentech.com/chusen/next-td/issues) •
[Request a feature](https://git.chusentech.com/chusen/next-td/issues)

</div>
