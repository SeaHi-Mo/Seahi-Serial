# Command line (seahi)

`seahi` is a standalone command-line tool installed with SeaHi Serial for controlling running window instances. It communicates over a local control channel dedicated to each instance. It does not read the MCP configuration or pass through the MCP server's enable switch, read-only mode, or session table, so it remains available while the MCP server is off. Commands use the same logic as the interface, and changes to serial traffic, panes, themes, and configuration appear in the window.

The CLI has no hidden-window or headless mode. `seahi start` opens a visible application window, and other commands require a running SeaHi Serial instance. The complete option list is in the [CLI command reference](/en/guide/cli-reference).

## Installation and invocation

The installer places `seahi.exe` next to the main executable. The default path is `C:\Program Files\Seahi Serial\seahi.exe`; a custom install directory changes the path. The installer does not modify PATH. The executable can be called by its full path in PowerShell, or the installation directory can be added to PATH:

```powershell
# Call it by its full path
& "C:\Program Files\Seahi Serial\seahi.exe" instance list

# Add the directory to PATH for the current PowerShell session
$env:Path += ";C:\Program Files\Seahi Serial"
seahi instance list
```

The bottom of the **MCP server** window contains **CLI integration prompt**, which shows the full path of the current `seahi.exe` and common commands. The examples below assume `seahi` is on PATH; replace the command path when the installation directory differs.

## Instances

Each running SeaHi Serial process is an instance, identified by its process ID. One instance can host several serial or WSL panes, and commands select the target by instance ID. The selection order is:

1. The command-line option `--instance <id>` or `-i <id>`.
2. The environment variable `SEAHI_INSTANCE`.
3. The default instance recorded by `seahi instance use <id>`.
4. When neither an explicit target nor a default is present, automatic selection only applies if exactly one live instance exists.

If several instances are running and no target is specified, the command exits with code 3 and lists the live IDs. Run `seahi instance list`, then pass `--instance` or set a default with `instance use`.

## Starting and stopping

```powershell
seahi start --label debug          # Start a new visible instance and print its PID
seahi instance list                # List live instances
seahi app info                     # Version, PID, OS, and architecture of the current instance
seahi instance focus 24680         # Bring the main window to the foreground
seahi instance restart 24680       # Restart with the same executable and keep the label
seahi instance stop 24680          # Close normally
```

`seahi start` waits up to 30 seconds for the new instance's control channel to become ready. The `--label` value is limited to 32 characters and is preserved by `instance list`, `instance show`, and `instance restart`. When a serial, WSL, ADB, or BLE session is active, `instance stop` and `instance restart` are refused by default. Add `--force` to confirm closing the instance and disconnecting devices. A close command returns after the process has actually exited.

## Global options and output

| Option | Description |
|---|---|
| `--instance <id>`, `-i <id>` | Target instance; `--instance=<id>` is also accepted |
| `--json` | Write structured results as JSON |
| `-h`, `--help` | Print the command overview |
| `version`, `--version` | Print the CLI version |

`--json` writes results to standard output. With `--follow` (`serial read`, `log tail`, `adb shell read`), one JSON object is written per arriving batch and can be parsed line by line. Errors always go to standard error and are not converted to structured objects by `--json`. `ui state`, `ui describe`, `ui get`, `serial history`, `log stats`, `ble cts`, and `nodered flow get` print JSON even without `--json`.

The exit code indicates the command result:

| Exit code | Meaning |
|---|---|
| `0` | Success |
| `1` | Local operation failed, for example file I/O, configuration write, or a startup timeout |
| `2` | Command-line usage error, for example an unknown option, a missing required argument, or an invalid value |
| `3` | Instance selection failed, for example no running instance or an unknown instance ID |
| `4` | Instance execution failed, for example a backend rejection, an unavailable device or pane state, or a port in use |

## A serial exchange

Replace the instance ID `24680` and port `COM3` in the following example with actual values. `serial ports` provides the port list and `serial panes` provides the pane names.

```powershell
seahi --instance 24680 serial ports
seahi --instance 24680 serial open main --port COM3 --baud 115200
seahi --instance 24680 serial send main "AT" --line-ending crlf
seahi --instance 24680 serial read main --lines 20 --wait 1000
seahi --instance 24680 serial close main
```

`serial open` operates on a pane of the current instance and does not create a new window. If the pane is already connected, a request for a different port or baud rate fails and asks for `serial close` first. `serial send` applies the send mode and line ending from `--hex` and `--line-ending` before sending through the send box; both settings remain on the pane. `serial read --wait` waits up to the given number of milliseconds when no content is present, and `--follow` reads incrementally until Ctrl+C is pressed.

Monitoring and traffic on a WSL pane use the same `serial` commands. Replace the pane name with the WSL pane returned by `serial panes`.

## Devices and automation

The same command structure covers the other panels:

- Bluetooth: `ble scan start`, `ble devices`, `ble connect <addr>`, `ble services`, `ble subscribe <uuid> on`, `ble output`. Characteristic reads are retrieved from `ble output`.
- ADB: `adb devices`, `adb shell open`, `adb shell write "<command>\n"`, `adb shell read`, `adb shell close`. The content of `write` must include its own newline; the CLI converts a literal `\n` into a newline character.
- Node-RED: `nodered status`, `nodered open`, `nodered flows export <file>`, `nodered flows import <file>`, `nodered deploy`. `import` only writes a staging file; `deploy` applies it to Node-RED.
- Logs: `log channels` lists channels, `log tail <channel>` reads one, `log search <pattern>` searches, and `log export <channel> <file>` saves a copy.

## Actions that require confirmation

The following commands include a safety confirmation. Without the confirmation option they do nothing:

- `seahi workflow run <pane> <rule-id> --yes`: the rule sends data to the device automatically when it matches.
- `seahi log cache clear --yes`: deletes session log cache files from disk.
- `seahi nodered flow delete <flowId> --yes`: deletes one flow and its nodes.

Write commands such as `qcmd run`, `qcmd loop ... start`, `serial send`, and `ble write` execute directly and have no additional confirmation option. Confirm the target pane, port, and device session before running them.

## Troubleshooting

Run `seahi doctor` first. It checks the CLI and main executable paths, instance directory, live instances, and default instance, then reads serial, WSL, USB, and ADB state when an instance can be selected. With several instances and no specified target, runtime diagnostics are skipped and the output states this.

Common cases:

| Symptom | Resolution |
|---|---|
| `没有运行中的 SeaHi Serial 实例` (no running instance) | Run `seahi start`, or confirm the application is running |
| `发现 N 个实例，必须用 --instance <id> 指定目标` (multiple instances) | Take an ID from `seahi instance list`, then pass `--instance` or run `instance use` first |
| `找不到应用可执行文件` (application executable not found) | Confirm `seahi.exe` and `seahi-serial.exe` are in the same directory; development builds can set `SEAHI_APP_EXE` to the main executable path |
| Usage errors such as `--label 最长 32 字符` (label limit) | The command exits with code 2; correct the argument and retry |

## Next

- [CLI command reference](/en/guide/cli-reference): every command and option
- [Quick commands](/en/guide/quick-cmds): file format for groups, timeouts, expectations, and retries
- [Serial debugging](/en/guide/serial): panes, logs, and workflows
- [MCP setup](/en/guide/mcp): connecting AI clients
