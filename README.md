# PingX

[🇬🇧 English](#pingx) ⇌ [🇨🇳 中文](#pingx-中文)

PingX is a practical network diagnostic CLI for **ICMP**, **half-open TCP SYN**, **UDP**, and **HTTP** probing. It supports IPv4 and IPv6 Ping, GeoIP, JSON output, interface binding on Unix, and ICMP/UDP/TCP traceroute on Linux, macOS, and x86_64 Windows.

## Features

1. **Multi-Protocol**: ICMP, TCP, UDP, and HTTP probing.
2. **Dual Stack**: Full support for IPv4, IPv6, and domain resolution.
3. **Concurrency**: Probe multiple targets simultaneously.
4. **GeoIP**: Retrieve geographical location (country, region, city, coordinates) for IP addresses.
5. **JSON Output**: Export results to JSON for machine readability.
6. **Interface Binding**: Bind DNS, probes, HTTP, and GeoIP downloads to a specific interface on Unix (e.g., `en0`, `eth0`, `utun1`).
7. **Traceroute**: Trace ICMP, UDP, or half-open TCP paths with per-hop RTTs and multiple responding nodes.
8. **macOS Helper**: Run privileged probes through a root-owned launchd helper without starting PingX as root.

## Installation

### Install with Cargo

```shell
cargo install pingx
```

### Linux Permissions

On Linux:

- ICMP Ping first tries unprivileged **DGRAM sockets**, which work without root privileges if `net.ipv4.ping_group_range` covers the user's group. If that fails, it falls back to RAW sockets.
- TCP SYN Ping, ICMP traceroute, and TCP traceroute use RAW sockets and require `CAP_NET_RAW`.
- UDP Ping and UDP traceroute use UDP error queues and do not require `CAP_NET_RAW`.
- HTTP Ping and GeoIP lookup do not require `CAP_NET_RAW`.

To grant the required capability:

```shell
sudo setcap cap_net_raw+ep $(which pingx)
```

**Note**: The permissions will be lost if you reinstall or recompile pingx. You'll need to run the command again.

### macOS Privileged Helper

`cargo install pingx` does not elevate the program. On the first interactive privileged probe, PingX offers to install or update a root-owned helper. You can also manage it directly:

```shell
pingx helper install
pingx helper status
pingx helper uninstall
```

The helper runs on demand through launchd and is authorized for the UID that installed it. Other processes with the same UID can use its network-probe interface. Only installation, update, and removal ask for administrator approval. Running PingX as root uses the local probe implementation directly. HTTP requests, GeoIP downloads, and helper installation remain in the normal user process. A protocol mismatch or a helper installed for another UID prompts you to reinstall it.

On macOS, TCP/UDP Ping and every traceroute mode use the helper for a normal user. ICMP Ping uses unprivileged DGRAM sockets when available and otherwise uses the helper.

On macOS, HTTP targets and targets that require the privileged helper must be run in separate commands because HTTP requests never run inside the helper.

### Windows Requirements

The Windows release ZIP already includes the required WinDivert 2.2.2 x64 runtime. For a `cargo install` build, follow [docs/WINDIVERT.md](docs/WINDIVERT.md): download the pinned official archive, verify its SHA-256, and place `WinDivert.dll` and `WinDivert64.sys` beside `pingx.exe`.

Windows UDP/TCP Ping and all traceroute modes require an Administrator terminal. ICMP Ping uses the Windows IP Helper API and does not load WinDivert. Interface binding with `-I` is not supported on Windows.

## Usage

### Basic Usage (ICMP)

```shell
# IPv4
pingx 1.1.1.1

# IPv6
pingx 2400:3200::1

# Domain (all resolved addresses)
pingx example.com
```

### Protocol Modes

#### Auto-Detection Mode

PingX automatically selects the protocol based on the target format:
- Starts with `http://` or `https://`: Uses HTTP protocol.
- Format `<host>:<port>`: Uses TCP by default.
- Others: Uses ICMP by default.

For host targets, an explicit `-T` or `-U` overrides auto-detection. With `-U`, `<host>:<port>` uses UDP and the port is interpreted as a UDP port. When the port is omitted, `-T` uses 80 and `-U` uses 33434.

```shell
# Auto-detected as HTTP
pingx https://www.google.com

# Auto-detected as TCP (port 80)
pingx 1.1.1.1:80
```

#### Forced Mode

Use these flags to override automatic protocol selection:

- `-T` / `--tcp`: Force TCP. `HOST` uses port 80; `HOST:PORT` uses the specified port.
- `-U` / `--udp`: Force UDP. `HOST` uses port 33434; `HOST:PORT` uses the specified UDP port.
- `-H` / `--http`: Force HTTP. A bare host is treated as `http://HOST`.
- `-4`: Restrict address resolution to IPv4.
- `-6`: Restrict address resolution to IPv6.

`-4` and `-6` can be combined with a protocol flag.

ICMP, TCP, and UDP Ping probe every unique address returned by name resolution. Without `-4` or `-6`, IPv6 addresses are placed first, but both families are probed. `-4` or `-6` keeps all addresses from the requested family. `-c` applies to each address, so a domain with two addresses sends twice the requested number of probes. HTTP Ping still selects one usable address, and traceroute still targets one address.

```shell
# Force IPv4
pingx -4 example.com

# Force TCP
pingx -T example.com:443

# Force IPv6 UDP on port 53
pingx -6 -U example.com:53
```

### Interface Binding

Specify which network interface to send probes through (e.g., `en0`, `eth0`, `utun1`):

```shell
# ICMP via en0
pingx -I en0 223.5.5.5

# TCP via utun1
pingx --interface utun1 223.5.5.5:443
```

**Note**: Interface binding is implemented on Unix. With `-I`, DNS uses the system nameservers through a matching interface source address; ICMP/TCP/UDP Ping, all traceroute sockets, HTTP, and GeoIP downloads bind to the selected interface, and HTTP/GeoIP requests disable proxies. On macOS, privileged probes pass the selected interface to the helper. Windows does not support `-I` in this release.

### Concurrent Probing

Supports probing multiple targets simultaneously. Results are displayed interleaved unless quiet mode (`-q`) is enabled.

```shell
pingx 1.1.1.1 www.github.com
```

### Traceroute Mode

Use `traceroute` to trace the route to one IPv4, IPv6, or domain target. The `-r` short command flag is equivalent to the `traceroute` subcommand. `-s` sets the total IP packet size:

Traceroute requires exactly one target. Its options are isolated from Ping options, and the `traceroute` command does not accept Ping-only flags such as `-c`, `-q`, or `--header`.

```shell
pingx traceroute 1.1.1.1
pingx traceroute 2400:3200::1
pingx traceroute example.com
pingx traceroute -4 --max-hops 24 example.com
pingx traceroute example.com -s 64
pingx traceroute -I en0 example.com
pingx traceroute -U 1.1.1.1
pingx traceroute 1.1.1.1:443
pingx traceroute -T 1.1.1.1:443
pingx traceroute -6 -T '[2001:db8::1]:443'
pingx traceroute -U 1.1.1.1:33434
```

Minimum total packet lengths: ICMP 28/48 bytes (IPv4/IPv6), UDP 32/52 bytes, TCP 40/60 bytes. TCP traceroute packet length is fixed at those values; passing a different `-s` value is an error.

`pingx traceroute HOST` uses ICMP by default; `pingx traceroute HOST:PORT` uses TCP when no protocol flag is given. `-T` forces TCP and defaults to port 80; `-U` forces UDP and defaults to base port 33434. `-s` defaults to 40 bytes for IPv4 and 60 bytes for IPv6. `-4` and `-6` only restrict the resolved address family. Use `[IPv6]:PORT` for IPv6 ports. UDP probes use successive destination ports; TCP probes reserve a distinct local source port for each active probe. There is no separate port option.

Unlike some system `traceroute` builds that default to UDP, PingX defaults `traceroute HOST` to ICMP. An explicit `-U` changes both `HOST` and `HOST:PORT` to UDP; with `-U HOST:PORT`, the port is the UDP destination port.

In text and JSON modes, each hop is probed three times. The probe stream runs concurrently across hops and stops sending higher TTLs after the target replies. Each displayed RTT is the average of matching replies, and a fully unanswered hop shows `*` in both the IP and RTT columns. Traceroute tables are ordered `Hop | IP | RTT | City | Region | Country`. A hop answered by multiple nodes gets one row per node, each with its own location. Private, loopback, link-local, and IPv6 unique-local addresses show `Internal node` in the City column and `-` in the Region and Country columns. Long values are truncated to keep the table aligned. The default probe packet is 40 bytes for IPv4 and 60 bytes for IPv6; `-s` overrides the total IP packet size for ICMP and UDP.

In text mode, if the target is not reached within `--max-hops`, PingX concurrently sends three direct target probes with the active traceroute protocol after the hop limit is exhausted. When the target answers, the table ends with one additional row whose Hop value is `?`; its RTT is the average of the successful direct responses. The command still exits with status `1` and keeps the `target was not reached within N hops` error.

On Linux, ICMP and TCP traceroute require `CAP_NET_RAW`; UDP traceroute reads ICMP errors from the socket error queue and does not require RAW privileges. On macOS, traceroute modes use a privileged RAW socket; a normal user reaches it through the installed helper. On Windows, all traceroute modes require an Administrator terminal and the WinDivert runtime beside `pingx.exe`. During traceroute, GeoIP annotations use the existing IP2Location database and show `-` when no location is available; the database is never downloaded automatically by traceroute.

### Response Semantics

TCP Ping and TCP traceroute send a SYN without completing the TCP handshake. A SYN-ACK is reported as `status=open`; an RST is reported as `status=closed` and still counts as a received response with its RTT. UDP application replies are `status=reply`; target Port Unreachable errors are `status=port_unreachable`; both count as received. Any HTTP status code counts as a received response; 4xx and 5xx remain visible in the status and response counts. Other outcomes use `status=timeout`, `status=network_error`, or `status=local_error` as appropriate. A timeout means no usable response was observed and does not prove that the host is offline. Other ICMP errors identify the responding node and reason but do not contribute a target RTT.

Each TCP probe sends one SYN and never retransmits it, so a single dropped packet shows up as `status=timeout` even when a normal `connect()` would retry and succeed. `status=open` means a SYN-ACK arrived; it does not show that the service behind the port accepted the connection or that the application is healthy. HTTPS probes skip certificate verification, so an expired, self-signed, or name-mismatched certificate produces the same result as a trusted one and cannot be told apart from the output.

Ping JSON has one target record containing an `addresses` array. Each address entry includes `ip`, `response_counts`, `local_failures`, `network_errors`, and the other per-address statistics. `response_counts` keeps open, closed, UDP reply, UDP Port Unreachable, ICMP, and HTTP outcomes separate instead of collapsing them into one final state. `mdev` is the population standard deviation of RTTs, matching common ping tools.

`-S` or `--sort` selects the final statistics order with `default`, `loss`, `avg`, or `mdev`, for example `-S loss` or `--sort=avg`; the mode is required when the option is present, and omitting the option uses `default`. `default` keeps target input order. `loss` compares `loss`, then `avg`, then `mdev`. `avg` compares `avg`, then `loss`, then `mdev`. `mdev` compares `mdev`, then `avg`, then `loss`. All metrics sort ascending, and results that tie on all three metrics keep target input order. Addresses with no successful RTT are compared last for `avg` and `mdev`. JSON keeps one record per target and sorts its `addresses` array; multiple target records follow the rank of their best address. The option is available on the default Ping command.

### GeoIP Lookup

Retrieve geographical information using the local IP2Location databases. Run the explicit download command before the first lookup. A lookup with missing databases reports how to download them.

```shell
# Lookup physical location
pingx -g 1.1.1.1 8.8.8.8

# Manually fetch/update database
pingx geo fetch
```

In an interactive terminal, GeoIP opens a map with the located targets on the right. Each successfully located IP is one target. Multiple targets start in the all view with yellow markers, showing the whole world unless every located target is in the same country, in which case that country is shown. Use the arrow keys or click a target or map marker to select one, which switches to its country or regional view with a blinking red triangle and ripple. Other targets in the same country or region stay on the map as yellow markers. Press `a` to toggle between the all and selected-target views when there is more than one target. With one target selected, press `r` to trace its resolved IP. Missing coordinates remain in the target list and use the world map when selected. The selected target's city, region, and country appear in the map's top-right corner.

### JSON Output

Export results in structured JSON format. Ping serializes one input target as an object and multiple input targets as an array, while resolved addresses are nested in each target record's `addresses` array. GeoIP serializes one result as an object and multiple results as an array. Traceroute emits one object only after the target is reached.

```shell
# Write Ping JSON to the current directory
pingx 1.1.1.1 -o json

# Multi-target Ping JSON
pingx 1.1.1.1 8.8.8.8 -c 5 -o json

# JSON for GeoIP
pingx -g 8.8.8.8 -o json

# JSON for a successful traceroute
pingx traceroute example.com -o json
```

`-o json` writes `PingX-P-{target}.json` for Ping, `PingX-R-{target}.json` for traceroute, and `PingX-G-{target}.json` for GeoIP in the current directory. For an HTTP(S) URL target, `{target}` is only the URL host, without port, path, query, fragment, or IPv6 brackets. Ping and GeoIP add `+N` after the first target when there are additional unique targets. Characters outside ASCII letters, digits, `.`, `-`, and `_` are replaced with `_`. Existing files with the same name are replaced. JSON mode does not print normal startup, probe, or summary output to stdout; errors still go to stderr.

Traceroute JSON contains `target_name`, the resolved IP in `target`, `max_hops`, total IP packet `size`, and `rows`. Each row contains `ttl` and `nodes`; each node contains `ip`, the average `rtt_ns`, and an optional ICMP error code. If the target is not reached, PingX prints the error and does not create or replace the output file.

### Subcommands and configuration

PingX uses the root command for Ping. Traceroute and GeoIP are explicit subcommands and also accept their short command flags.

```shell
pingx example.com
pingx traceroute example.com
pingx -r example.com
pingx geo 1.1.1.1
pingx -g 1.1.1.1
pingx geo fetch
```

Use each command's `-h` for its own options. Subcommand options belong after the subcommand. Use `pingx -- geo` to Ping a host named `geo`.

Configuration is stored in `~/.config/pingx/config.toml`. Values are resolved in the order program defaults, configuration file, and explicitly supplied command-line options. The file uses top-level theme, output, and background values with [ping], [traceroute], and [geo] sections. Use the configuration subcommand to edit it without starting a probe.

Run `pingx config` to open the settings TUI when the configured output is `tui` (the default). Use `pingx -o tui config` or `pingx config -o tui` to override the output setting. With text or JSON output, or without an interactive terminal, `pingx config` lists the configuration like `config ls`. The bare `config` command and settings interface defer legacy migration writes until edited values are saved.

Press F2 from Ping, Traceroute, or GeoIP to open settings while the current session runs. Use Up/Down or click a key to select it. Tab and Shift+Tab cycle values, and you can click any displayed option. Enter or a click opens a text field or header row, and Delete restores the selected key's default. F10 saves and Esc discards. Both return to the previous view, or exit PingX when launched with `config`. Theme and background changes preview in settings. Saving a change to an active probe parameter restarts that probe and resets its statistics. If F10 commits an edit that requires a restart before the warning has appeared, it first displays the warning. Press F10 again to save. Output mode takes effect on the next invocation.

    pingx config set output text
    pingx config set ping.interval 0.5
    pingx config set ping.chart_style braille
    pingx config set ping.header '["User-Agent: pingx"]'
    pingx config set traceroute.max_hops 48
    pingx config set geo.token TOKEN
    pingx config ls
    pingx config get ping.interval
    pingx config del ping.interval

`config ls` displays the complete path, effective values, and whether each value comes from the file or a program default. `config get KEY` displays one value. GeoIP tokens and sensitive HTTP header values are redacted. Unknown configuration keys are warned about and ignored; PingX preserves them when it updates the file. Generated configuration files include comments describing every supported option.

The first `config set` creates the file with a documented template. Queries and `config ls/get` do not create a missing file. When an older file contains top-level `token`, `ipv4_db`, or `ipv6_db`, the first read moves recognized values into `[geo]`, drops the obsolete `tui` field, and atomically rewrites the documented template. Values already in `[geo]` take precedence. Unrecognized, conflicting, or invalid legacy fields are ignored so they do not block PingX. Each edit regenerates the template and replaces custom comments. Unset optional values remain commented examples. Quiet, address-family, and protocol flags are supplied on the CLI. GeoIP tokens and database paths belong under `[geo]` in 3.0.

```toml
# TUI color theme.
# theme = "default"

# Output mode: "tui", "text", or "json".
# output = "tui"

# Enable the selected TUI theme's background colors.
# background = true

[ping]
# Probes sent to each resolved address.
# count = 4
# Seconds between probes.
# interval = 1.0
# Stop after this many seconds.
# deadline = 30.0
# IP Time to Live.
# ttl = 64
# Prefix each probe result with its print time.
# timestamp = false
# Timestamp format: "unix" or "iso".
# timestamp_format = "unix"
# Final result sort order: "default", "loss", "avg", or "mdev".
# sort = "default"
# Single-target Ping chart style: "line", "braille", or "bar".
# chart_style = "braille"
# HTTP headers. Add one string per header.
# header = []
# ICMP and UDP payload size in bytes.
# size = 56
# Seconds to wait for each response.
# timeout = 1.0

[traceroute]
# Maximum number of hops.
# max_hops = 32
# Total IP packet size in bytes. The default depends on address family and protocol.
# TCP traceroute has fixed packet-size requirements.
# size = 40
# Seconds to wait for each response.
# timeout = 1.0

[geo]
# IP2Location download token.
# token = ""
# IPv4 database filename.
# ipv4_db = ""
# IPv6 database filename.
# ipv6_db = ""
```

### Common options


- `-o` / `--output` selects `tui`, `text`, or `json`, in that order of documented behavior. The default is `tui`. Set `output = "text"` or another mode in `~/.config/pingx/config.toml` to change the default. A command-line `-o` overrides the configuration file. `text` is the original non-TUI output.
- `--theme <NAME>` selects the TUI palette and overrides `theme = "NAME"` in `~/.config/pingx/config.toml`. Both default to `default`. Supported themes are `default`, `ayu-dark`, `ayu-light`, `ayu-mirage`, `bluloco-dark`, `bluloco-light`, `catppuccin-latte`, `catppuccin-frappe`, `catppuccin-macchiato`, `catppuccin-mocha`, `cobalt2`, `dayfox`, `gruvbox-dark`, `gruvbox-light`, `kanagawa-lotus`, `kanagawa-wave`, `nightfox`, `nord`, `oxocarbon-dark`, `oxocarbon-light`, `poimandres`, `solarized-dark`, `solarized-light`, `sonokai`, `synthwave-84`, `tango`, `tokyo-night-light`, and `tokyo-night-dark`. Presets use colors from their official palettes. Panels and the full terminal share the preset background. Themes do not affect text or JSON output.
- In the TUI, press `t` to open the theme picker. Use the up and down arrow keys, mouse wheel, or a mouse click to preview themes immediately. Press `b` to toggle theme backgrounds; when disabled, panels and maps use the terminal's own background. Press Enter to save the selected theme and background setting (`background = true` or `false` in the configuration), or press Esc to restore both original settings and close the picker.
- The Ping view shows a rolling history window with sequence-number ticks. The standard 120×30 layout shows 30 packets for the line chart, and wider plots show proportionally more history, up to 1,024 retained samples. The plot uses the available height and its linear latency axis automatically scales to include every visible reply. It ignores `-c` and `-w`, so probing continues until you exit. With multiple probe addresses it starts with every smooth curve visible and shows the `Packets` (`send/recv`) and `Rtt` (`max/min`) panels; use the arrow keys to inspect one address, where the `Stat` (`avg/loss`) and `Wave` (`jitter/mdev`) panels are added, and press `a` to toggle all curves. A single selected address can use a gradient line chart, braille columns, or eight-level block columns via `ping.chart_style`; the setting does not change the all-addresses view. Press `s` to cycle Targets through `default`, `loss`, `avg`, and `mdev` order, starting from the `--sort` mode. Each metric mode uses the same precedence as the CLI and refreshes the displayed order once per second. The Targets title shows the active order. With one address selected, press `r` to trace it. A single probe address uses its target view directly and does not respond to `a`, and its footer omits `s`. The four panels use two columns in vertical layouts or when the available width is insufficient, and a single row otherwise. Labels and values align to the left and right edges inside each panel. The interval appears in the title, with elapsed time on the right. Late replies outside the chart window still contribute to statistics. Domains show each resolved IP in parentheses, including domains with only one address.
- When one Ping address is selected, the chart's top-right corner shows its city, region, and country from the local GeoIP database. Missing fields appear as `-`, and no usable database record appears as `unknown location`.
- Traceroute continuously probes each hop once per second until you exit. The four panels below the map show `Packets`, `Rtt`, `Stat`, and `Wave` for the selected hop, using the same layout and metrics as the selected Ping view. Statistics are accumulated by TTL, so multiple responding nodes on the same hop share them.
- The traceroute map uses embedded Natural Earth 1:50m boundaries and redraws the route when a missing hop responds or its most recent geolocated responder changes. The map follows settled hops in TTL order across the date line and shows the whole country for domestic routes. As locations arrive, the line extends from the last connected hop after earlier probes have replied or timed out. Each new stretch takes 0.5 to 1 second depending on its geographic length. Internal addresses stay in the hop table. All located IPs are marked, with the most recently responding geolocated IP at each hop forming the path and the confirmed target preferred in the final hop. Green `●` marks the start, yellow `●` intermediate nodes, and red `▲` the confirmed destination. A new moving dash starts every 0.6 seconds and travels from the start to the destination. The selected hop blinks twice per second and emits same-colored ripple rings on the map. A reachable direct-probe destination after the hop limit appears as `?` in the table. When a hop has multiple responding nodes, each node gets its own row; only the first row shows the hop number, while subsequent rows leave the Hop column blank and keep IP addresses left-aligned.
- All views use the selected theme, rounded borders, bold panel titles, and a full-terminal layout. Headers remain three rows tall; footers show shortcuts on one line by default and wrap onto additional lines when the available width is insufficient. Right-side Targets and Hops panels occupy 27% of the width. Layout and map scaling use the terminal’s pixel dimensions when available and assume a 1:2 cell aspect ratio otherwise. When the Latency or Map panel in the side-by-side layout would be taller than it is wide, the layout switches to vertical and Targets and Hops appear below the header and above the plot or map in two lists split by total count, with the first half on the left and the second half on the right. Traceroute splits its hop groups into two lists before rendering IP rows, so all nodes of a hop stay on the same side. When the count is odd, the left list receives the extra item. Each list keeps its own scroll position. Moving selection past the bottom of the left list selects the top of the right list while leaving the left list at the bottom. The lists show one to six visible rows. Statistics appear beneath the plot or map in two columns. Map views keep all target and route markers visible while fitting the available area. Use the up/down arrow keys, Tab/Shift+Tab, a click, or the mouse wheel over the Targets or Hops panel to select and navigate rows; selection wraps from the last row to the first and from the first row to the last, while the left and right arrow keys do not change the selection. In traceroute, clicking a map node selects the earliest matching Hops row when several nodes share a location. Selected target and hop rows use reverse video. Press `q` or `Ctrl+C` to close. Esc only closes an open dialog. The macOS helper protocol is version 18; reinstall the helper with `pingx helper install` when upgrading from an older protocol.
- The Ping, GeoIP, and traceroute views require at least 60 columns and 24 rows. The vertical layout also activates when the side-by-side Targets or Hops panel would be narrower than 20 columns.
- TUI errors appear in a top-right notification bar that dismisses automatically after five seconds.
- The GeoIP map starts with all targets in the all view when there are several results, showing the world unless every located target shares one country. Arrow-key or mouse selection switches to the chosen target's country or regional map with a red triangle, and targets in the same country or region stay visible as yellow markers. Press `a` to toggle the all and selected-target views. A single target starts in its local view and does not show `a`. Missing coordinates stay in the target list and fall back to the world map.
- Switch modes with `p` (Ping), `r` (Traceroute), and `g` (GeoIP). `r` is available only when Ping or GeoIP has one target selected. Switching aborts the current session, discards its statistics, and starts a fresh session in the destination mode. Each destination receives the original target list in command-line order; HTTP URLs contribute their host name. The `all`/selected view is restored by target and resolved IP rather than by row, and a changed IP falls back to the first result for the same target. Returning to Ping from Traceroute resets sorting to `default`. When GeoIP is the starting mode, switching to Ping uses ICMP; after Ping-to-GeoIP-to-Ping, the original Ping protocol is kept. Each destination mode uses its own configuration section when Ping, Traceroute, or GeoIP is selected. Traceroute packet size, timeout, and hop limit explicitly supplied at launch are kept when returning to Traceroute from another mode. Switching to GeoIP requires the local database (`pingx geo fetch`) and reports an error without leaving the current mode when it is unavailable.
- TUI automatically falls back to text for non-interactive terminals and quiet Ping.

- `-c <COUNT>`: Stop after sending count packets to each resolved ICMP/TCP/UDP address.
- `-i <INTERVAL>`: Wait interval seconds between sending each packet (default 1.0s).
- `-w <DEADLINE>`: Stop running after deadline seconds.
- `-W <TIMEOUT>`: Time to wait for a response, in seconds (default 1.0s).
- `-t <TTL>`: Set the IP Time to Live (default 64).
- `-s <SIZE>`: ICMP/UDP Ping payload size (default 56; ignored by TCP/HTTP Ping).
- `-T` / `--tcp`: Use half-open TCP SYN probing (default port 80).
- `-U` / `--udp`: Use UDP (default port 33434).
- `HOST:PORT`: TCP target port, or UDP port when `-U` is set; use `[IPv6]:PORT` for IPv6.
- `-I <IFACE>`: Bind DNS, probes, HTTP, and GeoIP downloads to a Unix network interface (e.g., `en0`, `eth0`, `utun1`); unavailable on Windows.
- `-q`: Suppress per-probe output but keep the startup header and final statistics.
- `-S` / `--sort <MODE>`: Sort final Ping results with `default`, `loss`, `avg`, or `mdev` precedence. The mode is required when the option is present, omitting the option uses `default`, and `s` cycles the TUI order.
- `-D` / `--timestamp`: Prefix each Ping probe result with its print time, like Linux `ping -D`.
- `--no-timestamp`: Disable timestamps for this invocation.
- `--timestamp-format <FORMAT>` (`--ts-fmt` is an alias): Use `unix` (default) or `iso`.
- `-o <MODE>` / `--output <MODE>`: Select `tui`, `text`, or `json`; JSON writes the automatically named result file described above.

`-D` prints `[seconds.microseconds]` by default. `-D --ts-fmt iso` prints UTC RFC 3339 `YYYY-MM-DDTHH:MM:SS.ffffffZ` with six fractional digits. The timestamp is captured when the result line or JSON summary record is prepared for output. Each Ping JSON target record includes a microsecond-precision numeric `timestamp` with `unix` or a UTC RFC 3339 string with `iso`; the field is absent when timestamps are disabled. Set `ping.timestamp = true` to enable them by default and use `--no-timestamp` to disable them for one invocation. RTT and interval timing are unchanged.

### Exit Status

- `0`: PingX ran to completion, including leaving the TUI with `q`. Timeouts, full packet loss, closed ports, and HTTP 4xx/5xx responses all end with `0`, so use the statistics or JSON fields to judge the target. GeoIP lookup prints resolve errors and still exits `0`.
- `1`: the run could not start or finish, such as missing privileges, a helper or WinDivert failure, an unusable `-I` interface, a lone target whose name cannot be resolved, a probe session error, a JSON file that cannot be written, GeoIP database setup failure, or a traceroute that did not reach the target. When several targets are given, an unusable one prints an error and is skipped.
- `2`: the command line is invalid. Unknown, conflicting, or unparsable options are rejected by the parser, and `traceroute` requires exactly one target.

---

# PingX (中文)

[🇨🇳 中文](#pingx-中文) ⇌ [🇬🇧 English](#pingx)

PingX 是一款实用的网络诊断命令行工具，支持 **ICMP**、**半开 TCP SYN**、**UDP** 和 **HTTP** 探测，覆盖 IPv4/IPv6 Ping、GeoIP、JSON 输出，以及 Linux、macOS 和 x86_64 Windows 上的 ICMP/UDP/TCP 路由追踪。

## 特性

1. **多协议支持**: 支持 ICMP、TCP、UDP 和 HTTP 协议探测。
2. **双栈支持**: 完美支持 IPv4、IPv6 地址及域名解析。
3. **并发探测**: 支持同时对多个目标发起探测。
4. **GeoIP 信息**: 获取 IP 地址的物理地理位置（国家、地区、城市、经纬度）。
5. **JSON 输出**: 支持将探测或定位结果以 JSON 格式输出，方便集成。
6. **网卡绑定**: 在 Unix 上将 DNS、探测、HTTP 和 GeoIP 下载绑定到指定网络接口（如 `en0`、`eth0`、`utun1`）。
7. **路由追踪**: 追踪 ICMP、UDP 或半开 TCP 路径，并按跳显示 RTT 和多个响应节点。
8. **macOS Helper**：通过 root 所有的 launchd helper 执行特权探测，无需以 root 启动 PingX。

## 安装

### 使用 Cargo 安装

```shell
cargo install pingx
```

### Linux 权限设置

在 Linux 上：

- ICMP Ping 会优先尝试非特权 **DGRAM socket**；如果 `net.ipv4.ping_group_range` 允许当前用户，则无需 root 权限。DGRAM 不可用时回退到 RAW socket。
- TCP SYN Ping、ICMP 路由追踪和 TCP 路由追踪使用 RAW socket，需要 `CAP_NET_RAW`。
- UDP Ping 和 UDP 路由追踪使用 UDP 错误队列，不需要 `CAP_NET_RAW`。
- HTTP Ping 和 GeoIP 查询不需要 `CAP_NET_RAW`。

如需授予该权限：

```shell
sudo setcap cap_net_raw+ep $(which pingx)
```

**注意**：如果重新安装或重新编译 pingx，权限将会丢失，需要重新运行上述命令。

### macOS 特权 Helper

`cargo install pingx` 不会提权。首次在交互终端执行需要特权的探测时，PingX 会提示安装或更新 root 所有的 helper。也可以直接管理：

```shell
pingx helper install
pingx helper status
pingx helper uninstall
```

helper 由 launchd 按需启动，仅授权安装它的 UID 使用；同一 UID 的其他进程也可以调用其网络探测接口。只有安装、更新和卸载会请求管理员授权。以 root 运行 PingX 时直接使用本地探测实现。HTTP 请求、GeoIP 下载和 helper 安装仍由普通用户进程处理。协议版本不兼容或 helper 属于其他 UID 时，会提示重新安装。

在 macOS 上，普通用户执行 TCP/UDP Ping 和所有路由追踪模式时都通过 helper。ICMP Ping 在 DGRAM socket 可用时直接执行，否则才使用 helper。

在 macOS 上，HTTP 目标与需要特权 helper 的目标必须分开执行，因为 HTTP 请求不会在 helper 中运行。

### Windows 运行依赖

Windows 发布 ZIP 已包含所需的 WinDivert 2.2.2 x64 运行文件。使用 `cargo install` 安装时，请按 [docs/WINDIVERT.md](docs/WINDIVERT.md) 下载固定版本的官方压缩包、校验 SHA-256，并将 `WinDivert.dll` 与 `WinDivert64.sys` 放到 `pingx.exe` 同目录。

Windows 的 UDP/TCP Ping 和所有路由追踪模式需要管理员终端。ICMP Ping 使用 Windows IP Helper API，不加载 WinDivert。Windows 暂不支持 `-I` 网卡绑定。

## 用法

### 基础用法 (ICMP)

```shell
# IPv4
pingx 1.1.1.1

# IPv6
pingx 2400:3200::1

# 域名 (探测所有解析地址)
pingx example.com
```

### 指定协议模式

#### 自动识别模式

PingX 会根据目标格式自动选择协议：

- `http://` 或 `https://` 开头：使用 HTTP 协议。
- `<host>:<port>` 格式：默认使用 TCP。
- 其他：默认使用 ICMP。

对于主机目标，显式指定 `-T` 或 `-U` 会覆盖自动识别。配合 `-U` 时，`<host>:<port>` 使用 UDP，端口按 UDP 目标端口解释；省略端口时，`-T` 默认使用 80，`-U` 默认使用 33434。

```shell
# 自动识别为 HTTP
pingx https://www.google.com

# 自动识别为 TCP (端口 80)
pingx 1.1.1.1:80
```

#### 强制模式

使用以下参数覆盖自动识别的协议：

- `-T` / `--tcp`: 强制使用 TCP。`HOST` 使用端口 80，`HOST:PORT` 使用指定端口。
- `-U` / `--udp`: 强制使用 UDP。`HOST` 使用端口 33434，`HOST:PORT` 使用指定 UDP 端口。
- `-H` / `--http`: 强制使用 HTTP。仅提供主机名时按 `http://HOST` 处理。
- `-4`: 仅解析 IPv4 地址。
- `-6`: 仅解析 IPv6 地址。

`-4` 和 `-6` 可以与协议参数组合使用。

ICMP、TCP 和 UDP Ping 会探测域名解析得到的全部去重地址。未指定 `-4` 或 `-6` 时，IPv6 地址排在前面，但两个地址族都会探测；指定后则保留对应地址族的全部地址。`-c` 按每个地址计数，因此解析到两个地址的域名会发送两倍于指定次数的探测。HTTP Ping 仍只选择一个可用地址，路由追踪仍只针对一个地址。

```shell
# 检测 IPv4
pingx -4 example.com

# 强制使用 TCP 协议
pingx -T example.com:443

# 强制通过 IPv6 探测 UDP 53 端口
pingx -6 -U example.com:53
```

### 网卡绑定

指定探测流量从哪个网络接口发送（如 `en0`、`eth0`、`utun1`）：

```shell
# ICMP 通过 en0
pingx -I en0 223.5.5.5

# TCP 通过 utun1
pingx --interface utun1 223.5.5.5:443
```

**注意**：网卡绑定目前实现于 Unix。使用 `-I` 时，DNS 通过匹配网卡源地址访问系统 DNS；ICMP/TCP/UDP Ping、所有路由追踪 socket、HTTP 和 GeoIP 下载都会绑定到指定网卡，HTTP/GeoIP 请求会禁用代理。macOS 的特权探测会把指定网卡传给 helper。Windows 当前版本不支持 `-I`。

### 并发探测

pingx 可以并发对多个目标以不同协议进行检测。结果将交替显示，除非开启安静模式 (`-q`)。

```shell
pingx 1.1.1.1 www.github.com
```

### 路由追踪模式

使用 `traceroute` 追踪一个 IPv4、IPv6 或域名目标；`-r` 是 `traceroute` 子命令的短命令形式；通过 `-s` 设置 IP 报文总长度：

路由追踪只接受一个目标。路由追踪参数与 Ping 参数分开，`traceroute` 不接受 `-c`、`-q`、`--header` 等 Ping 专用参数。

```shell
pingx traceroute 1.1.1.1
pingx traceroute 2400:3200::1
pingx traceroute example.com
pingx traceroute -4 --max-hops 24 example.com
pingx traceroute example.com -s 64
pingx traceroute -I en0 example.com
pingx traceroute -U 1.1.1.1
pingx traceroute 1.1.1.1:443
pingx traceroute -T 1.1.1.1:443
pingx traceroute -6 -T '[2001:db8::1]:443'
pingx traceroute -U 1.1.1.1:33434
```

`pingx traceroute HOST` 默认使用 ICMP；未指定协议参数时，`pingx traceroute HOST:PORT` 使用 TCP。`-T` 强制 TCP 且省略端口时默认 80，`-U` 强制 UDP 且省略端口时默认基础端口 33434。`-s` 设置路由追踪的 IP 报文总长度，IPv4/IPv6 默认分别为 40/60 字节。`-4` 和 `-6` 只限制地址族。IPv6 带端口使用 `[IPv6]:PORT`。UDP 使用递增的目的端口，TCP 会为每个活动探测预留一个独立的本地源端口。不提供独立端口参数。

部分系统的 `traceroute` 默认使用 UDP，而 PingX 的 `traceroute HOST` 默认使用 ICMP。显式指定 `-U` 后，`HOST` 和 `HOST:PORT` 都改用 UDP；`-U HOST:PORT` 中的端口即 UDP 目标端口。

文本和 JSON 模式下，每一跳发送三次探测。不同 TTL 使用流水线并发发送，收到目标回复后不再发送更高 TTL。每个显示值是对应响应的平均 RTT；整跳无响应时在 IP 和 RTT 列显示 `*`。路由追踪表格按 `Hop | IP | RTT | City | Region | Country` 排列。同一跳若收到多个节点的回复，每个节点单独一行，并分别显示位置。私有地址、回环地址、链路本地地址和 IPv6 唯一本地地址在 City 列显示 `Internal node`，Region 和 Country 列显示 `-`。过长内容会截断以保持表格对齐。默认探测包为 40 字节 IPv4 或 60 字节 IPv6；`-s`可覆盖 ICMP/UDP 的 IP 报文总长度。最小总长度：ICMP 为 28/48 字节（IPv4/IPv6），UDP 为 32/52 字节，TCP 为 40/60 字节。TCP 路由追踪包长固定，显式传入其他值会报错。

文本模式下，如果未在 `--max-hops` 内到达目标，PingX 会在跳数耗尽后使用当前路由追踪协议并发发送三次目标直连探测。目标有响应时，表格末尾会追加一行 Hop 为 `?` 的目标行，RTT 为这些成功直连响应的平均值；命令仍然以状态码 `1` 结束，并保留 `target was not reached within N hops` 错误信息。

Linux 的 ICMP/TCP 路由追踪需要 `CAP_NET_RAW`；UDP 路径从 socket 错误队列读取 ICMP 错误，不需要 RAW 权限。macOS 的路由追踪使用特权 RAW socket，普通用户通过已安装的 helper 使用。Windows 的所有路由追踪模式需要管理员终端，并将 WinDivert 运行文件放在 `pingx.exe` 同目录。路由追踪中的位置信息复用现有 IP2Location 数据库，查询不到时显示 `-`；路由追踪不会自动下载数据库。

### 响应语义

TCP Ping 和 TCP 路由追踪只发送 SYN，不完成 TCP 握手。收到 SYN-ACK 显示 `status=open`；收到 RST 显示 `status=closed`，仍计为成功响应并记录 RTT。UDP 应用响应为 `status=reply`，目标返回的 Port Unreachable 为 `status=port_unreachable`，两者都计入成功响应。任意 HTTP 状态码都计为收到响应；4xx 和 5xx 仍会体现在状态和响应计数中。其他结果使用 `status=timeout`、`status=network_error` 或 `status=local_error`。超时表示没有观察到可用响应，不能据此判定主机离线；其他 ICMP 错误会显示响应节点和原因，但不计入目标 RTT。

每次 TCP 探测只发送一个 SYN，后台不会重传，因此一个包丢失就会显示 `status=timeout`，而普通的 `connect()` 可能重传后成功。`status=open` 只表示收到 SYN-ACK，不能证明端口后面的服务已接受连接或应用层健康。HTTPS 探测跳过证书校验，过期、自签名或域名不匹配的证书与可信证书得到相同结果，无法从输出区分。

Ping 的 JSON 为每个输入目标生成一条记录，解析地址统计放在 `addresses` 数组中。每个地址项包含 `ip`、`response_counts`、`local_failures`、`network_errors` 以及其余逐地址统计。`response_counts` 会分别保留开放端口、关闭端口、UDP 应用响应、UDP Port Unreachable、ICMP 和 HTTP 等响应类型，不用一个最终状态掩盖运行期间的差异。`mdev` 是 RTT 的总体标准差，与常见 ping 工具一致。

### GeoIP 位置查询

使用本地 IP2Location 数据库查询地理位置信息。首次查询前执行下载命令，数据库缺失时查询会提示如何下载。

```shell
# 查询物理位置
pingx -g 1.1.1.1 8.8.8.8

# 手动更新/下载数据库
pingx geo fetch
```

在交互式终端中，GeoIP 会打开地图和右侧目标列表。每个成功定位的 IP 都是一个目标。多个目标默认在 all 视图中用黄色圆点标记，显示全球；若所有可定位目标同属一个国家，则直接显示该国家。使用方向键，或直接点击目标、地图标记，可选中一个目标，并切换到其国家或地区视图，同时显示闪烁的红色三角和波纹，同一国家或地区的其他目标仍以黄色圆点显示。存在多个目标时，按 `a` 可在 all 视图与当前目标视图之间切换。选中单个目标时，按 `r` 可追踪其解析后的 IP。缺少坐标的结果会保留在目标列表中，选中时使用全球地图。选中目标的地图右上角显示 `城市, 地区, 国家`。

### JSON 格式输出

将结果以结构化的 JSON 格式输出。Ping 只有一个输入目标时输出对象 `{...}`，有多个输入目标时输出列表 `[{...}, ...]`，解析地址统计嵌套在每条目标的 `addresses` 数组中。GeoIP 只有一个结果时输出对象，有多个结果时输出列表。路由追踪只在到达目标后输出一个对象。

```shell
# 在当前目录写入 Ping JSON
pingx 1.1.1.1 -o json

# 多目标 Ping JSON
pingx 1.1.1.1 8.8.8.8 -c 5 -o json

# GeoIP 模式输出 JSON
pingx -g 8.8.8.8 -o json

# 成功完成路由追踪后输出 JSON
pingx traceroute example.com -o json
```

`-o json` 会在当前目录写入 `PingX-P-{target}.json`（Ping）、`PingX-R-{target}.json`（路由追踪）或 `PingX-G-{target}.json`（GeoIP）。目标是 HTTP(S) URL 时，`{target}` 只取 URL 的 host，不含端口、路径、查询、片段和 IPv6 方括号。Ping 和 GeoIP 有多个去重目标时，会在首个目标后追加 `+N`。除 ASCII 字母、数字、`.`、`-` 和 `_` 以外的字符会替换为 `_`。同名文件会被覆盖。JSON 模式不向标准输出打印普通启动、探测或统计信息，错误仍写入标准错误。

路由追踪 JSON 包含 `target_name`、解析后的目标 IP `target`、`max_hops`、IP 报文总长度 `size` 和 `rows`。每个 `row` 包含 `ttl` 和 `nodes`；每个 `node` 包含 `ip`、平均 `rtt_ns` 和可选的 ICMP 错误码。未到达目标时仅输出错误，不会创建或覆盖结果文件。

### 子命令与配置

`pingx TARGET...` 默认执行 Ping。其他功能通过正式子命令进入，`traceroute` 和 `geo` 分别支持 `-r`、`-g` 调用形式。

```shell
pingx traceroute example.com
pingx -r example.com
pingx geo 1.1.1.1
pingx -g 1.1.1.1
pingx geo fetch
pingx config set output text
pingx config set ping.interval 0.5
pingx config set ping.chart_style braille
pingx config set ping.header '["User-Agent: pingx"]'
pingx config set traceroute.max_hops 48
pingx config set geo.token TOKEN
pingx config ls
pingx config get ping.timeout
pingx config del ping.timeout
```

配置文件为 `~/.config/pingx/config.toml`。显式命令行参数覆盖配置文件，未配置的字段使用程序默认值。顶层配置影响所有模式，`[ping]`、`[traceroute]`、`[geo]` 分别管理对应功能。`quiet`、地址族和协议通过命令行指定。3.0 的 GeoIP token 和数据库路径放入 `[geo]`。

当 `output` 为 `tui`（默认）时，运行 `pingx config` 打开设置界面。也可用 `pingx -o tui config` 或 `pingx config -o tui` 覆盖输出设置。文本、JSON 或非交互终端下，`pingx config` 与 `config ls` 一样列出配置。裸 `config` 命令及设置界面会将旧配置迁移暂存在内存，待保存修改时再写入文件。

在 Ping、Traceroute 或 GeoIP 界面按 F2 打开设置，当前会话在后台继续运行。用上下方向键或鼠标点击选择配置项，用 Tab、Shift+Tab 或鼠标点击选择候选值。按 Enter 或点击输入区可编辑文本或 HTTP Header，按 Delete 恢复当前配置项的默认值。F10 保存，Esc 丢弃，两者均返回原界面。从命令行直接进入时，退出设置即退出 PingX。主题和背景会在设置页预览。保存当前探测实际使用的参数后会重启探测并重置统计。如果直接按 F10 提交的输入会触发重启，且此前尚未显示影响提示，则先显示提示，再次按 F10 保存。输出模式在下次启动时生效。

`config ls` 显示完整配置路径、所有字段的有效值和来源，`config get KEY` 显示一个字段的有效值和来源。token 与敏感 HTTP header 值脱敏显示。未知配置项会给出提示并忽略；PingX 写回配置时会保留它们。`config del` 删除显式值，使该项恢复默认值。

首次 `config set` 创建带完整注释的文件。普通查询和 `config ls/get` 不会在文件缺失时创建配置。如果旧文件在顶层包含 `token`、`ipv4_db` 或 `ipv6_db`，首次读取会把能识别的值迁移到 `[geo]`，丢弃已无作用的 `tui` 字段，并原子写回带完整注释的新模板。`[geo]` 中已有的值优先。无法识别、冲突或无效的旧字段会直接忽略，不会阻塞 PingX。每次修改都重新生成模板，自定义注释会被替换。可选值未设置时保留为注释示例。下面是生成的默认模板。

```toml
# TUI color theme.
# theme = "default"

# Output mode: "tui", "text", or "json".
# output = "tui"

# Enable the selected TUI theme's background colors.
# background = true

[ping]
# Probes sent to each resolved address.
# count = 4
# Seconds between probes.
# interval = 1.0
# Stop after this many seconds.
# deadline = 30.0
# IP Time to Live.
# ttl = 64
# Prefix each probe result with its print time.
# timestamp = false
# Timestamp format: "unix" or "iso".
# timestamp_format = "unix"
# Final result sort order: "default", "loss", "avg", or "mdev".
# sort = "default"
# Single-target Ping chart style: "line", "braille", or "bar".
# chart_style = "braille"
# HTTP headers. Add one string per header.
# header = []
# ICMP and UDP payload size in bytes.
# size = 56
# Seconds to wait for each response.
# timeout = 1.0

[traceroute]
# Maximum number of hops.
# max_hops = 32
# Total IP packet size in bytes. The default depends on address family and protocol.
# TCP traceroute has fixed packet-size requirements.
# size = 40
# Seconds to wait for each response.
# timeout = 1.0

[geo]
# IP2Location download token.
# token = ""
# IPv4 database filename.
# ipv4_db = ""
# IPv6 database filename.
# ipv6_db = ""
```

各命令的参数写在对应命令之后，例如 `pingx traceroute -o text example.com`。通过 `pingx traceroute -h`、`pingx geo -h`、`pingx config -h` 查看各自帮助。Ping 名为 `geo` 或 `traceroute` 的主机时，使用 `pingx -- geo` 或 `pingx -- traceroute`。

### 常用参数

下面列出根命令的 Ping 参数。

- `-o` / `--output` 选择 `tui`、`text` 或 `json`，默认 `tui`。可在 `~/.config/pingx/config.toml` 设置 `output = "text"` 或其他模式来修改默认值。命令行 `-o` 优先于配置文件。`text` 对应原来的非 TUI 输出。
- Ping 界面按地址显示随绘图区宽度调整的历史窗口。折线图在标准 120×30 布局下显示 30 个包，绘图区越宽，显示的历史越多，最多保留 1,024 个样本。横轴使用探测序号，绘图区用满可用高度，线性延迟轴自动调整范围以容纳窗口内的所有回包。TUI 会忽略 `-c` 和 `-w`，探测持续到主动退出。参与探测的地址多于一个时，默认显示全部平滑曲线，并展示 `Packets`（`send/recv`）和 `Rtt`（`max/min`）面板；方向键可查看单个地址，此时增加 `Stat`（`avg/loss`）和 `Wave`（`jitter/mdev`）面板，按 `a` 切换全部曲线。选中单个地址时，可通过 `ping.chart_style` 使用渐变折线图、盲文字符柱或八级方块柱；该设置不影响全部目标视图。按 `s` 会在 `default`、`loss`、`avg`、`mdev` 之间循环，初始顺序来自 `--sort`。各指标模式的优先级与 CLI 一致，显示顺序每秒刷新一次。Targets 标题会显示当前排序方式。选中单个地址时，按 `r` 可追踪该地址。只有一个探测地址时直接显示该目标视图，不响应 `a`，底部也不显示 `s`。四个面板通常显示在一行，在垂直布局或可用宽度不足时采用两列、两行布局。每个面板内的名称和数值分别按左右边界对齐。间隔参数显示在标题中，持续时间靠右显示。窗口外迟到的回包仍计入统计，域名会始终在括号中显示解析后的 IP，即使只有一个地址。
- Ping 选中单个地址时，波形图右上角显示本地 GeoIP 数据库中的 `城市, 地区, 国家`。缺失字段显示为 `-`，没有可用数据库记录时显示 `unknown location`。
- 路由追踪界面持续探测，默认每秒轮询一次。探测范围以已确认的目标跳数为上限，连续三次未确认到达时重新探到 `--max-hops`。地图下方的 `Packets`、`Rtt`、`Stat` 和 `Wave` 面板显示所选跳的统计，布局和指标与 Ping 选中单个地址时一致。统计按 TTL 累计，同一跳的多个响应节点共享这些统计。
- traceroute 地图使用内置 Natural Earth 1:50m 国界数据。缺失跳收到回复，或某跳最近回复的可定位节点发生变化时，地图会重画路径。同国路线展示该国全貌，跨国路线按已结算 TTL 顺序连续取景。前序探测收到回复或超时后，连线再从上一段末尾延伸。每批新增路径按累计地理距离用 0.5 至 1 秒画完。内部地址保留在节点表中。全部可定位 IP 都标点，每跳用最近回复的可定位 IP 连线，最后一跳优先使用已确认的目标 IP。绿色 `●` 表示起点、黄色 `●` 表示中间节点、红色 `▲` 表示确认终点，每 0.6 秒会从起点产生一条新的移动短划线，并沿路线流向终点，选中的节点会以每秒两次的频率闪烁，并显示同色扩散波纹。超出跳数上限后的直连探测若收到目标响应，节点表以 `?` 展示终点。同一跳有多个响应节点时，每个节点单独占一行，跳数只在首行显示，后续行的 Hop 列留空，IP 地址列保持左对齐。
- 三种界面均使用英文、所选主题配色、圆角框线、加粗面板标题和铺满终端的布局。Header 保持 3 行，Footer 默认单行显示快捷键，宽度不足时自动换行，右侧 Targets 和 Hops 面板占 27% 宽度。布局和地图缩放优先使用终端的像素尺寸，无法获取时按字符宽高比 1:2 估算。当横向布局中的 Latency 或 Map 面板实际高度大于宽度时，界面切换为垂直布局，Targets 和 Hops 列表位于标题栏下方、绘图区或地图上方，分为左右两份，第一份在左、第二份在右。Targets 按目标总数均分；Traceroute 按跳分组后再显示各跳的 IP，同一跳的所有节点保持在同侧。数量为奇数时，左列多一项。左右列表各自保留滚动位置。选中左列最后一项后继续向下会跳到右列第一项，左列保持在底部位置。列表内部显示 1 至 6 行。统计面板在绘图区或地图下方分两列显示。主题可通过 `--theme` 参数或配置文件中的 `theme = "NAME"` 设置，CLI 参数优先，默认值为 `default`。支持 `default`、`ayu-dark`、`ayu-light`、`ayu-mirage`、`bluloco-dark`、`bluloco-light`、`catppuccin-latte`、`catppuccin-frappe`、`catppuccin-macchiato`、`catppuccin-mocha`、`cobalt2`、`dayfox`、`gruvbox-dark`、`gruvbox-light`、`kanagawa-lotus`、`kanagawa-wave`、`nightfox`、`nord`、`oxocarbon-dark`、`oxocarbon-light`、`poimandres`、`solarized-dark`、`solarized-light`、`sonokai`、`synthwave-84`、`tango`、`tokyo-night-light` 和 `tokyo-night-dark`，仅影响 TUI。TUI 中按 `t` 打开主题菜单，可用上下方向键、鼠标滚轮或鼠标点击实时预览；按 `b` 开关背景色，关闭后采用终端自身背景；按 Enter 保存主题与背景设置，按 Esc 恢复原设置并关闭。地图保持地理比例，并优先确保目标标记和路由节点可见。可使用上下方向键、Tab/Shift+Tab、单击或鼠标悬停在 Targets/Hops 面板上滚动来选择节点；选中最后一项后继续向下会回到第一项，选中第一项后继续向上会回到最后一项，左右方向键不切换目标。traceroute 地图中若多个节点共享同一位置，点击该位置会选中 Hops 列表中最靠前的节点。选中的 target、hop 和主题菜单项使用反色显示。按 `q` 或 `Ctrl+C` 关闭，Esc 仅用于关闭当前对话框。macOS helper 协议版本为 18，从旧协议升级后需执行 `pingx helper install` 重新安装。
- Ping、GeoIP 和 Traceroute 界面最小为 60 列、24 行。若横向布局的 Targets 或 Hops 面板不足 20 列，也会切换到垂直布局。
- TUI 错误会在右上角通知条中显示，并在五秒后自动消失。
- GeoIP 有多个结果时默认显示 all 视图，全球范围显示；若所有可定位目标同属一个国家，则直接显示该国家。方向键或鼠标可切换到所选目标的国家或地区地图，并显示红色三角，同一国家或地区的其他目标以黄色圆点显示。按 `a` 切换 all 视图和所选目标视图；只有一个目标时直接显示局部视图，不显示 `a`。缺少坐标的结果仍保留在列表中，选中时回退到全球地图。
- 使用 `p`（Ping）、`r`（路由追踪）、`g`（GeoIP）切换模式。Ping 和 GeoIP 只有在选中单个目标时才提供 `r`。切换会中止当前会话、丢弃其统计结果，并在目标模式中启动全新会话。目标模式接收按命令行原始顺序排列的完整 targets；HTTP URL 只传入域名。`all`/选中状态按目标和解析 IP 恢复，而不是按行号恢复；IP 变化时回退到同一 target 的首个结果。从路由追踪返回 Ping 时排序恢复 `default`。以 GeoIP 为起始模式时，切到 Ping 使用 ICMP；Ping 经 GeoIP 再回 Ping 保留原 Ping 协议。切换到 Ping、路由追踪或 GeoIP 时，目标模式使用各自的配置分区；启动时显式指定的路由追踪包长、超时和最大跳数会在再次回到路由追踪时保留。切换到 GeoIP 需要本地数据库（`pingx geo fetch`），缺失时只提示错误并留在当前模式。
- TUI 在非交互终端和 Ping 静默模式下自动回退到文本输出。

- `-c <COUNT>`: 向每个解析到的 ICMP/TCP/UDP 地址发送指定数量的数据包。
- `-i <INTERVAL>`: 发包间隔（秒），默认 1.0 秒。
- `-w <DEADLINE>`: 持续运行的时间限制（秒）。
- `-W <TIMEOUT>`: 等待响应的超时时间（秒），默认 1.0 秒。
- `-t <TTL>`: 设置 IP 生存时间 (TTL)，默认 64。
- `-s <SIZE>`: ICMP/UDP Ping 的载荷大小（默认 56 字节；TCP/HTTP Ping 忽略此参数）。
- `-T` / `--tcp`: 使用半开 TCP SYN 探测（默认端口 80）。
- `-U` / `--udp`: 使用 UDP（默认端口 33434）。
- `HOST:PORT`：TCP 目标端口，或配合 `-U` 设置 UDP 端口；IPv6 使用 `[IPv6]:PORT`。
- `-I <IFACE>`: 将 DNS、探测、HTTP 和 GeoIP 下载绑定到指定 Unix 网卡接口（如 `en0`、`eth0`、`utun1`）；Windows 不可用。
- `-q`: 安静模式，不显示逐个包的结果，但仍显示启动标题和最终统计。
- `-S` / `--sort <MODE>`: 按 `default`、`loss`、`avg`、`mdev` 选择 Ping 最终结果的排序优先级，写了该参数就必须给出模式，不写时使用 `default`。TUI 按 `s` 循环排序方式。
- `-D` / `--timestamp`: 在每条 Ping 探测结果前显示输出时间，行为对应 Linux `ping -D`。
- `--no-timestamp`: 在本次调用中关闭时间戳。
- `--timestamp-format <FORMAT>`（别名 `--ts-fmt`）：选择 `unix`（默认）或 `iso` 时间格式。
- `-o <MODE>` / `--output <MODE>`: 选择 `tui`、`text` 或 `json`；JSON 会写入上文所述自动命名的结果文件。

`-D` 默认输出 `[秒.微秒]`；`-D --ts-fmt iso` 输出 UTC 的 RFC 3339 时间 `YYYY-MM-DDTHH:MM:SS.ffffffZ`，固定六位小数。时间在准备输出结果行或 JSON 汇总记录时取得。每条 Ping JSON 目标记录在 `unix` 下包含微秒精度的数值型 `timestamp`，在 `iso` 下包含 UTC 的 RFC 3339 时间字符串；关闭时间戳时没有该字段，可通过 `--no-timestamp` 覆盖配置文件中的启用设置。RTT 和发包间隔不受影响。

`-S` 或 `--sort` 通过 `default`、`loss`、`avg` 或 `mdev` 选择最终统计的排序方式，例如 `-S loss` 或 `--sort=avg`；写了该参数就必须给出模式，不写时使用 `default`。`default` 保持 target 参数传入顺序。`loss` 依次比较 `loss`、`avg`、`mdev`，`avg` 依次比较 `avg`、`loss`、`mdev`，`mdev` 依次比较 `mdev`、`avg`、`loss`。所有指标均为升序，三个指标都相同时保持 target 参数传入顺序。没有成功 RTT 的地址在 `avg` 和 `mdev` 比较时排在最后。JSON 保留每个目标的一条记录，并排序其 `addresses` 数组；多个目标按各自最佳地址的排名排序。该参数用于默认的 Ping 命令。

### 退出码

- `0`：正常跑完，包括在 TUI 中按 `q` 退出。超时、全部丢包、端口关闭和 HTTP 4xx/5xx 都返回 `0`，目标好坏请看统计或 JSON 字段。GeoIP 查询遇到解析失败时打印错误后仍返回 `0`。
- `1`：无法开始或无法正常结束，例如缺少权限、helper 或 WinDivert 失败、`-I` 网卡不可用、唯一目标解析失败、探测会话出错、JSON 文件写入失败、GeoIP 数据库准备失败，或路由追踪未到达目标。多目标时，不可用的目标打印错误后跳过。
- `2`：命令行不合法。未知、冲突或无法解析的选项会被解析器拒绝，`traceroute` 要求恰好一个目标。
