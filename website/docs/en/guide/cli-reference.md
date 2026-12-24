# CLI command reference

This page lists every `seahi` command and its options. Installation, instance selection, global options, and exit codes are covered in [Command line (seahi)](/en/guide/cli).

For most commands `<pane>` defaults to `main`. Pane names and the default pane are available from `serial panes` or `pane list`. Boolean options accept `--hex` or `--hex on|off`, as well as `true`/`false` and `1`/`0`. Unknown options are rejected with exit code 2.

## Instances and application

| Command | Description |
|---|---|
| `seahi start [--label <name>]` | Start a new visible instance and wait until ready; prints the instance ID. Labels are limited to 32 characters and survive a restart |
| `seahi instance list` | List live instances with ID, label, version, profile, start time, and executable |
| `seahi instance show [<id>]` | Show details for one instance |
| `seahi instance focus [<id>]` | Bring the instance's main window to the foreground |
| `seahi instance use <id>` | Make a live instance the CLI default |
| `seahi instance stop [<id>] [--force]` | Close normally; an active device session requires `--force`. Waits for the process to exit |
| `seahi instance restart [<id>] [--force]` | Restart with the same executable after the old process exits; keeps the label |
| `seahi app info` | Query the current instance's version, profile, PID, OS, and architecture |
| `seahi version` | Print the CLI version |
| `seahi doctor [--instance <id>]` | Check the local installation and the selected instance's serial, WSL, USB, and ADB state |

`seahi start` looks for `seahi-serial.exe` in the same directory as the CLI by default. Development builds can set `SEAHI_APP_EXE` to the main executable path.

## Serial

| Command | Description |
|---|---|
| `seahi serial ports` | List local COM ports and friendly names through the current instance |
| `seahi serial panes` | List the current instance's panes and default pane |
| `seahi serial state [<pane>]` | Show port, baud rate, frame format, send mode, line ending, DTR/RTS, connection state, and output line count |
| `seahi serial open [<pane>] [--port <COM>] [--baud <n>]` | Apply port and baud rate, click **Start monitoring**, and poll for the connection result |
| `seahi serial close [<pane>]` | Click **Stop monitoring** and confirm disconnection |
| `seahi serial set <pane> ...` | Change pane settings; at least one option is required, see the table below |
| `seahi serial send <pane> <data> [--hex] [--line-ending <le>]` | Send through the send box; `--hex` parses `data` as hexadecimal bytes, and `--line-ending` accepts `none`/`cr`/`lf`/`crlf` |
| `seahi serial read [<pane>] [--direction rx\|tx\|both] [--lines <n>] [--since <seq>] [--wait <ms>] [--interval <ms>] [--follow]` | Read traffic. `--lines` ranges from 1 to 2000 and defaults to 50; `--wait` waits up to the given milliseconds when no content is present; `--follow` follows per-channel seq incrementally, with `--interval` at least 50 and defaulting to 250 |
| `seahi serial history [<pane>] [--limit <n>]` | Show send history; default 20 entries, maximum 200 |
| `seahi serial clear [<pane>]` | Clear the output area and the pane's session log cache |

`serial set` accepts the following options:

| Option | Description |
|---|---|
| `--port <COM>`, `--baud <n>` | Port and baud rate; baud rate ranges from 110 to 4000000 |
| `--data-bits <n>`, `--stop-bits <n>`, `--parity none\|odd\|even` | Data bits, stop bits, and parity |
| `--view-mode text\|hex`, `--line-ending <le>` | Display mode and line ending |
| `--dtr on\|off`, `--rts on\|off` | DTR and RTS levels |
| `--auto-scroll`, `--auto-reconnect`, `--line-num`, `--timestamp`, `--echo`, `--terminal-mode`, `--line-buf`, `--adv-open` | Interface switches accepting `on`/`off`; options currently disabled in the interface are skipped and reported |

The `--hex` and `--line-ending` options of `serial send` change the pane's send settings before sending and leave them in place, equivalent to switching the send mode and line ending in the sidebar. When a pane is already connected, `serial open` requests for a different port or baud rate are refused; run `serial close` first.

## Quick commands

| Command | Description |
|---|---|
| `seahi qcmd list [<pane>]` | List groups and commands with index, sequence number, timeout, and HEX flag |
| `seahi qcmd add <pane> [--group <n\|name>] [--value <text>] [--seq <n>] [--timeout-ms <n>] [--hex on\|off]` | Add a command; omitting `--group` adds to group 0 |
| `seahi qcmd update <pane> <index> [--value <text>] [--seq <n>] [--timeout-ms <n>] [--hex on\|off]` | Update a command; at least one option is required |
| `seahi qcmd remove <pane> <index>` | Remove a command |
| `seahi qcmd run <pane> <index>` | Run one command |
| `seahi qcmd loop <pane> start\|stop` | Start or stop the whole loop chain |
| `seahi qcmd export <pane> <file>` | Export a copy in the same format as the interface without changing the current mount |
| `seahi qcmd file mount <pane> <file>` | Mount an external quick-command file |
| `seahi qcmd file reload <pane>` | Reload the mounted file |
| `seahi qcmd file unmount <pane>` | Remove the mount and keep the current list |

`index` is the flattened index across groups returned by `qcmd list`, starting at 0. With an expected string configured, `--timeout-ms` is the timeout for waiting for a response; without one, it is the interval before the next command. Expected strings, retries, and jumps are configured through the interface or a mounted file. `qcmd run` and `qcmd loop ... start` send data to the device and have no confirmation option. Columns and write-back rules for command files are described in [Quick commands](/en/guide/quick-cmds).

## Workflows

| Command | Description |
|---|---|
| `seahi workflow list [<pane>]` | List rules with enabled and running state |
| `seahi workflow add <pane> [--name <name>] --conditions <JSON array> --actions <JSON array> [--enabled on\|off]` | Add a rule; enabled by default but not running (`running=false`) |
| `seahi workflow update <pane> <rule-id> [--name <name>] [--enabled on\|off] [--conditions <JSON array>] [--actions <JSON array>]` | Update a rule; at least one option is required |
| `seahi workflow remove <pane> <rule-id>` | Remove a rule |
| `seahi workflow run <pane> <rule-id> --yes` | Start a rule; refused without `--yes` (or `--confirm`) |
| `seahi workflow stop <pane> <rule-id>` | Stop a rule |
| `seahi workflow events [<pane>]` | Read the pane's workflow event history |

Each condition is an object such as `{"type":"string_contains|regex|exact_bytes","value":"..."}`; all conditions must match. Actions run in order, and each is an object such as `{"type":"send_data|toggle_dtr_rts|save_log", ...}`, with the same fields as the rule editor in the interface. Conditions and actions are passed as JSON arrays; the CLI only parses the syntax and leaves rule validation to the application. Rule semantics are described under [Workflows](/en/guide/serial#workflows).

```powershell
seahi workflow add main --name "Reply after OK" --conditions '[{"type":"string_contains","value":"OK"}]' --actions '[{"type":"send_data","data":"AT+RST","encoding":"text"}]'
seahi workflow run main <rule-id> --yes
```

## Logs

| Command | Description |
|---|---|
| `seahi log channels` | List all log channels with line counts, byte counts, and dropped counts |
| `seahi log tail <channel> [--lines <n>] [--since <seq>] [--follow] [--interval <ms>]` | Read the channel tail. `--lines` ranges from 1 to 2000 and defaults to 50; `--follow` reads incrementally from the `since` cursor |
| `seahi log search <pattern> [--channel <name>] [--mode lines\|matches\|count] [--regex] [--case-sensitive] [--limit <n>] [--context <n>]` | Search by substring or regular expression; `count` returns only the number of matches |
| `seahi log stats` | Channel overview |
| `seahi log clear [channel]` | Clear one or all in-memory channels |
| `seahi log export <channel> <file> [--lines <n>]` | Export the channel tail, up to 2000 lines |
| `seahi log cache list` | List session log cache files on disk |
| `seahi log cache clear --yes` | Delete disk session caches matching `session-*.log`; refused without `--yes` |

`log clear` clears channel content in the log center, while `log cache clear` deletes session caches on disk. Serial channel names have the form `serial:<pane>:rx` and `serial:<pane>:tx`; ADB output is on `adb:rx`, and application logs are on `app`.

## Interface controls

| Command | Description |
|---|---|
| `seahi ui state [--section <name>]` | Read an interface state snapshot; sections include `serial`, `wsl`, `ble`, `theme`, `window`, and `monitors` |
| `seahi ui list [--panel <panel>] [--kind <kind>] [--query <text>] [--limit <n>] [--cursor <c>]` | Enumerate controls with path, kind, panel, and label |
| `seahi ui describe <path>` | Show control information and input format |
| `seahi ui get <path>` | Read the current control value |
| `seahi ui set <path> <value>` | Set a control value; values are parsed as JSON, falling back to strings |
| `seahi ui click <path>` | Click a control, equivalent to `ui set <path> true`; it does not toggle. Use `ui set <path> false` to switch off |
| `seahi ui page <serial\|wsl\|adb\|ble>` | Switch the window page |

Control paths come from the output of `ui list`. Writes go through the same path as interface clicks, so the interface updates in sync.

## Themes and configuration

| Command | Description |
|---|---|
| `seahi theme get` | Read the current theme and theme style |
| `seahi theme set <default\|japanese\|poetic\|ink\|peach\|autumn> [--mode dark\|light]` | Set the theme style and optionally the dark or light mode |
| `seahi config get [key]` | Read a configuration snapshot; `key` is a dot path, and `--json` returns a structure wrapped with `exists` |
| `seahi config export <file>` | Export the current configuration as formatted JSON |
| `seahi config import <file>` | Import a JSON object, then write it and reload the interface after validation |
| `seahi config backup` | Back up to `config.json.bak` |
| `seahi config set <key> <value>` | Change an existing dot-path key; the value is parsed as JSON, falling back to a string |

`config set` does not create new keys; a missing path exits with code 4. `config set` and `config import` first ask the interface to flush its pending save, serialize writers with a cross-process lock, replace the file atomically, and reload the interface without restarting the process. The original configuration is restored if writing or reloading fails. `config import` validates structure before writing: `extraCount` and `wslExtraCount` must not exceed 64, `monitors` must not exceed 64 entries, and baud rates must be between 110 and 4000000.

## Panes

| Command | Description |
|---|---|
| `seahi pane list` | List serial and WSL panes with name, default marker, connection state, port, and baud rate |
| `seahi pane add` | Add an extra serial pane and switch back to the serial page |
| `seahi pane remove <pane>` | Remove an extra serial or WSL pane; the main pane and connected panes are refused |
| `seahi pane rename <pane> <name>` | Rename a pane; the name is written to configuration and survives a restart |

## WSL and USB

| Command | Description |
|---|---|
| `seahi wsl distros` | List distributions and their running state |
| `seahi wsl serial-devices` | List `/dev/tty*` devices inside WSL |
| `seahi wsl start <distro>`, `seahi wsl stop <distro>` | Start or stop a WSL distribution |
| `seahi wsl terminal <distro>` | Open Windows Terminal or conhost for a distribution |
| `seahi wsl usb list` | List USB devices, busid, share state, attach state, and WSL serial ports |
| `seahi wsl usb bind <busid>`, `seahi wsl usb unbind <busid>` | Share or unshare through usbipd; administrator privileges are required |
| `seahi wsl usb attach <busid> [--distro <name>]` | Attach a USB device to WSL |
| `seahi wsl usb detach <busid>` | Detach a USB device from WSL |
| `seahi wsl usb auto <busid> on\|off` | Enable or disable automatic attach for the device's vidpid |

`bind` and `unbind` call `usbipd` directly and require an administrator PowerShell. `attach` and `detach` operate on the current instance's mappings. WSL serial monitoring and traffic use the `serial` commands with a WSL pane name from `serial panes`. The USB mapping workflow is described in [WSL port mapping](/en/guide/wsl).

`<busid>` values for `usb` subcommands come from `seahi wsl usb list`. The first column of the interface device table, **WIN port**, shows the pre-mapping Windows port (COM name), which is distinct from the busid used by the CLI.

## ADB

| Command | Description |
|---|---|
| `seahi adb devices` | List device serial numbers, states, models, and products |
| `seahi adb tool status` | Show whether adb is available, its version, and its path |
| `seahi adb exec [--serial <id>] <command> [args...]` | Run a non-interactive adb command and write its output to standard output |
| `seahi adb shell open [--serial <id>]` | Open an interactive ADB shell with an xterm terminal and PTY in the interface |
| `seahi adb shell write <command>` | Write to the open shell; `\n`, `\r`, `\t`, and `\\` escapes are expanded, and the command must include its own newline |
| `seahi adb shell read [--follow] [--lines <n>] [--since <seq>] [--interval <ms>]` | Read the `adb:rx` channel; `--lines` is at most 2000 and defaults to 200; `--follow` reads incrementally |
| `seahi adb shell resize <cols> <rows>` | Resize the PTY; both values must be at least 2 |
| `seahi adb shell close` | Close the shell session; closing an already closed session reports that no session exists |

`adb shell write` does not append a newline. For example, `seahi adb shell write "echo hello\n"` executes the command and presses Enter; content without a newline remains on the command line. `--serial` is an option of `exec` and `shell open`.

## Bluetooth

| Command | Description |
|---|---|
| `seahi ble state` | Show scanning, device count, connected address, service and subscription counts, and log count |
| `seahi ble adapters` | List Bluetooth adapters with index and address |
| `seahi ble scan start\|stop` | Start or stop scanning; scan duration comes from the interface settings, and connecting stops scanning automatically |
| `seahi ble devices [--limit <n>] [--offset <n>]` | List scan results with MAC, name, RSSI, paired, and selected state |
| `seahi ble connect <addr> [--direct]` | Connect to a device. By default the CLI scans and waits up to 25 seconds for the target; `--direct` tries a direct connection first and falls back to scanning |
| `seahi ble disconnect` | Disconnect the current device |
| `seahi ble pair <addr> [--yes]` | Start Windows pairing; `--yes` automatically confirms ConfirmOnly pairing requests |
| `seahi ble services` | Show the connected device's GATT service tree |
| `seahi ble read <uuid>` | Trigger a characteristic read; the result is retrieved from `ble output` |
| `seahi ble write <uuid> <data> [--format text\|hex] [--line-ending none\|cr\|lf\|crlf] [--write-type write\|write_without_response]` | Write a characteristic; `--write-type` also accepts `with_response` and `without_response` |
| `seahi ble subscribe <uuid> on\|off` | Subscribe to or unsubscribe from notifications; the subscription count is checked afterwards, and no change is reported as a failure |
| `seahi ble rssi` | Refresh and read the RSSI of the connected device |
| `seahi ble mtu` | Read the MTU of the connected device |
| `seahi ble output [--limit <n>] [--since <seq>]` | Read the data log for the current BLE session |
| `seahi ble descriptor read <charUuid> <descUuid>` | Read a descriptor and display the bytes in hexadecimal |
| `seahi ble descriptor write <charUuid> <descUuid> <hex>` | Write hexadecimal bytes to a descriptor |
| `seahi ble cts '<hex>'` | Decode a raw CTS time characteristic value for `0x2A2B`, `0x2A0F`, or `0x2A14` into a structured result |

Four-digit short UUIDs are normalized to 128-bit form, for example `fff1` becomes `0000fff1-0000-1000-8000-00805f9b34fb`. BLE commands operate on the currently selected and connected device; confirm the target address before connecting.

## Node-RED

| Command | Description |
|---|---|
| `seahi nodered status` | Show editor state, dock state, sidecar process, and address |
| `seahi nodered open`, `seahi nodered hide` | Open or hide the editor canvas |
| `seahi nodered dock`, `seahi nodered attach` | Dock the canvas back into the main window |
| `seahi nodered undock`, `seahi nodered detach` | Detach the canvas into a floating window |
| `seahi nodered flows export <file>` | Export all flows as a JSON array |
| `seahi nodered flows import <file>` | Validate the flow file and write it to the current instance's staging file; `deploy` applies it |
| `seahi nodered deploy` | Deploy staged flows, or redeploy the current flows when no staging file exists |
| `seahi nodered flow get <id>` | Read one flow (tab) and its nodes |
| `seahi nodered flow create <file>` | Create one flow from a JSON object file; the server assigns the new id |
| `seahi nodered flow update <id> <file>` | Replace one flow; the file must contain a `nodes` array |
| `seahi nodered flow delete <id> --yes` | Delete one flow and its nodes; refused without `--yes`, and `global` cannot be deleted |

`flows import` accepts an array of node objects or an object with a `flows` array; each element requires a non-empty `id` and `type`. Flow files use the Node-RED node JSON structure.

## Updates and diagnostics

| Command | Description |
|---|---|
| `seahi update check` | Check the latest GitHub version and show the current version, latest version, update availability, and download URL |
| `seahi update download [--force]` | Download the update installer and record its path; `--force` downloads the latest installer again even when already current |
| `seahi update install [file]` | Start the installer and exit the application; without a file, use the path recorded by the most recent `update download` |
| `seahi diag export <file>` | Export a JSON diagnostic bundle with 10 sections covering application, configuration, serial, logs, WSL, USB, ADB, and BLE state |

`update install` exits the current instance and runs the installer, interrupting active device sessions. `diag export` includes a configuration snapshot and log tails; check for device names, paths, and other local information before sharing it.
