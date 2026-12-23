# LibreCalc web browser

LibreCalc's Browser runs on the NumWorks N0120. It displays web pages rendered by Chromium on another machine, so modern HTML, CSS and JavaScript work with the calculator's limited memory. Chromium receives mouse and keyboard input through the Chrome DevTools Protocol (CDP). The optional LibreCalc gateway adds supersampling, adaptive quality and acknowledged image deltas while keeping the calculator display at 320 × 216 pixels.

## Choose a setup

| | Computer connected over USB | ESP32-S3 Wi-Fi adapter |
|---|---|---|
| Required hardware | A computer and USB data cable | An ESP32-S3 with native USB host support, two cables and a separate power source |
| Browser rendering | Local installed Chromium, or a compatible remote Chromium server | LibreCalc gateway or Browserless/Chromium on a reachable server |
| Internet access | The computer's connection | ESP32 Wi-Fi |
| Best use | Browsing next to a computer | Browsing over Wi-Fi without a computer tether |

The local USB setup has shown noticeably lower latency in practical use because the calculator communicates with Chromium directly through the laptop, avoiding the ESP32's Wi-Fi connection and an additional server round trip. Actual frame rate and latency depend on the page, image quality and USB connection.

Both adapters speak the same [LCNT protocol](../tools/esp32-net/README.md#protocol), so the calculator's Browser app can use either one.

| Feature | LibreCalc gateway (USB or Wi-Fi) | Standard Browserless (USB or Wi-Fi) |
|---|---|---|
| Four tabs, mobile/desktop, zoom, bookmarks, history, performance statistics | Yes | Yes |
| JPEG and lossless images | JPEG or RGB565 tiles | Full JPEG or PNG frames |
| Adaptive image quality | Motion-aware JPEG and lossless deltas | Basic JPEG adaptation |
| Supersampling | Gateway downsampling | Standard CDP scaling |
| Persistent and private profiles | Dedicated LibreCalc profiles | Session lifecycle managed by the server |
| Automatic server configuration | USB bridge only | Manual URL |

## Install or update LibreCalc

The firmware must contain the Browser app. To build this version from source, follow the [project build instructions](../README.md#build). If the LibreCalc bootloader is already installed, enter its DFU menu and use the external firmware image:

```sh
make all
dfu-util -d 0483:a291 -a 0 -D build/librecalc-firmware.dfu
```

This image targets external flash at `0x90000000` (slot A); its size is checked against the storage boundary during the build. Once the download finishes, leave DFU mode and boot LibreCalc.

## Option A — USB connection to a computer

This setup uses a small Python bridge and a fresh local headless Chromium instance. You do not need an ESP32, Docker or a separate Browserless service.

### 1. Install the host requirements

The following example is for Debian/Ubuntu. Use your distribution's equivalent packages if needed.

```sh
sudo apt install chromium libusb-1.0-0 python3 python3-venv python3-tk
python3 -m venv ~/.local/share/librecalc/lcnet-venv
~/.local/share/librecalc/lcnet-venv/bin/pip install -r tools/requirements-browser.txt
```

The bridge requires Python 3, PyUSB, Pillow, websockets, a libusb backend and a Chromium or Google Chrome installation. Linux has been tested. Other platforms require the appropriate libusb driver for the calculator; Windows and macOS have not been tested in this setup.

On macOS and Windows, install Python, Chromium or Google Chrome, and a libusb backend usable by PyUSB. Create the environment from the repository using these commands:

```sh
python3 -m venv .venv
. .venv/bin/activate
python -m pip install -r tools/requirements-browser.txt
python tools/lcnet_gui.py
```

On Windows, run the equivalent from PowerShell:

```powershell
py -m venv .venv
.\.venv\Scripts\python.exe -m pip install -r tools/requirements-browser.txt
.\.venv\Scripts\python.exe tools/lcnet_gui.py
```

The Windows USB interface needs a driver accessible to libusb. Chromium's executable is looked up on PATH and in common platform-specific installation directories. Select its executable in the desktop UI or supply `--chromium` with its full path on the command line if detection fails. The desktop UI uses Tkinter, included with standard Python installers for Windows and macOS. If necessary, install Tk support for your Python distribution (`python -m tkinter` checks the installation). The USB setup below describes the tested Linux configuration.

### 2. Allow USB access (Linux)

If you already have a udev rule with user access to `0483:a291`, skip this step. Otherwise, add one:

```sh
printf '%s\n' 'SUBSYSTEM=="usb", ATTR{idVendor}=="0483", ATTR{idProduct}=="a291", TAG+="uaccess"' | sudo tee /etc/udev/rules.d/70-librecalc.rules
sudo udevadm control --reload-rules
```

Unplug and reconnect the calculator after adding the rule. Use a USB data cable. You should see `0483:a291` in `lsusb` while LibreCalc is running.

### 3. Start the bridge

From the OS repository, launch the desktop application:

```sh
~/.local/share/librecalc/lcnet-venv/bin/python tools/lcnet_gui.py
```

Chromium and the dedicated profile directory are detected automatically. **Start bridge** connects to the calculator when it is plugged in and displays its connection state. **Stop bridge** closes browser connections and releases the USB interface for the app flasher and other USB tools. The Activity panel shows connection diagnostics. You can select a different Chromium executable or profile folder, disable discovery to use a manual server, and copy the manual local server URL. Settings can be changed while the bridge is stopped. Closing the window stops the bridge.

To run without the desktop UI, use the original command-line entry point:

```sh
~/.local/share/librecalc/lcnet-venv/bin/python tools/lcnet.py
```

If Chromium is installed under a different name or location, supply `--chromium /path/to/chromium`. Use `--verbose` to see additional connection diagnostics. The bridge waits for the calculator, ignores its DFU interface, and reconnects automatically if the USB device is unplugged or the active application changes.

Run `python tools/lcnet.py --help` with the virtual environment activated to see all options. Use `--no-discovery` to disable server advertising and `--profile PATH` to select a dedicated Chromium profile. Without Chromium, the bridge can still relay connections to a manually configured remote server.

### 4. Open Browser

Connect the calculator to the computer and open **Browser**. The default **Automatic** server mode discovers the local Chromium gateway from the USB bridge and connects directly. No host, username or password needs to be entered.

If discovery is unavailable or the discovered gateway fails, Browser tries the saved manual server. To edit it, open **Toolbox → Server → Manual server**; for the laptop gateway the manual address is `ws://127.0.0.1:9222/` with an empty username and password. Select **Manual only** if you want to disable discovery and force a configured server. Select **Automatic** again to restore discovery. Manual settings are retained separately when using a discovered gateway.

The Wi-Fi menu may show `Laptop` as the network name. The loopback address is a reserved endpoint understood by the bridge; it automatically discovers the real Chromium DevTools socket. Chromium uses a dedicated persistent LibreCalc profile by default, so site logins survive restarts and your personal browser sessions remain separate. Use **Private browsing** for an isolated temporary profile. The bridge never opens a public listening service. The `--profile` option chooses a different empty, dedicated profile directory.

Click **Stop bridge** in the desktop app or press Ctrl+C in the command-line bridge when finished. Stop it before using the web app flasher or other LibreCalc USB tools, since the bulk interface can only have one host-side client at a time. Wait for the bridge to report that it has stopped, then reconnect the calculator in the other tool if needed. Run only one bridge instance at a time.

### Using a remote server from the USB bridge

The USB bridge also exposes generic TCP/TLS and DNS operations. If you already run Browserless elsewhere, enter its WebSocket URL under **Toolbox → Server → Manual only** using the same configuration described in Option B. This uses the computer's Internet connection and does not require launching local Chromium for that session.

## Option B — ESP32-S3 Wi-Fi adapter

Use this option if you prefer the calculator to connect to a local Wi-Fi network without a computer connected directly to its USB port.

### 1. Build and wire the adapter

The [ESP32-S3 adapter firmware](../tools/esp32-net/README.md) uses ESP-IDF. Install [PlatformIO](https://platformio.org/install), then connect the ESP32-S3's UART/COM port to your computer and run:

```sh
cd tools/esp32-net
pio run -t upload
pio device monitor
```

The repository's default board configuration is for an ESP32-S3 DevKitC-1 with 16 MB flash. Choose the correct board and flash configuration for your hardware before building if yours differs. The board must have a native USB port capable of acting as a host; a USB-to-UART adapter alone cannot communicate with the calculator.

Connect the ESP32's **COM/UART** port to a power source. Connect its **native USB** port directly to the calculator using a data cable. The calculator uses its own battery by default; some boards can provide USB power when configured for OTG. See the [adapter wiring instructions](../tools/esp32-net/README.md#wiring).

### 2. Start or select a Chromium server

For the enhanced stream over the ESP32, run the LibreCalc gateway on a machine with Chromium installed. Install the Python dependencies as in Option A. Choose the machine's LAN address and a private token (replace the example address with your own).

```sh
export LIBRECALC_GATEWAY_TOKEN=$(openssl rand -hex 16)
printf '%s\n' "$LIBRECALC_GATEWAY_TOKEN"
~/.local/share/librecalc/lcnet-venv/bin/python tools/lcnet.py --gateway --listen 192.168.1.100 --port 9223
```

On the calculator, use `ws://192.168.1.100:9223/librecalc?token=YOUR_TOKEN` as the Server host. Leave User and Password empty. The gateway requires a token for a non-loopback listening address. Use this plaintext example only on a trusted network, and use a TLS reverse proxy with `wss://` for access over an untrusted network. Each gateway uses one dedicated Chromium profile and accepts one active browser client at a time; use a separate port and profile for another user.

#### Alternative: standard Browserless

The ESP32 provides networking but does not render websites itself. It needs a reachable Browserless server that can create Chromium sessions. You can use an existing compatible service or self-host the [open-source Browserless image](https://docs.browserless.io/enterprise/open-source).

For a self-hosted instance, install Docker on a machine accessible from the ESP32's Wi-Fi network. For example, set `LAN_IP` to the server's actual LAN address (the address below is illustrative), generate a token and start a container:

```sh
LAN_IP=192.168.1.100
BROWSERLESS_TOKEN=$(openssl rand -hex 16)
printf 'Browserless token: %s\n' "$BROWSERLESS_TOKEN"
docker run --rm --name librecalc-browserless \
  -p "$LAN_IP:3000:3000" --shm-size=2g \
  -e TOKEN="$BROWSERLESS_TOKEN" -e TIMEOUT=3600000 \
  ghcr.io/browserless/chromium
```

Use a private/trusted LAN for this plaintext WebSocket example. For Internet access, use a TLS-enabled reverse proxy and a `wss://` URL. Keep the token private, restrict access to the service, and ensure the ESP32 can reach the server's address and port. A server bound only to `127.0.0.1` cannot be reached directly by the ESP32. The calculator requests a session timeout of up to one hour; the server must allow the requested duration.

### 3. Connect the calculator to Wi-Fi

1. Open **Browser** on the calculator with the ESP32 connected.
2. Select **Wi-Fi**. The app scans for nearby networks.
3. Select your network and enter its password if required, then confirm.
4. Wait for the adapter to connect. It saves credentials and can reconnect after a restart.

### 4. Configure the Chromium server

Open **Server → Manual server** and enter your actual Browserless WebSocket URL as the host, for example:

```text
ws://192.168.1.100:3000/chromium?token=YOUR_TOKEN
```

Replace the address and token with your own values. Leave **User** and **Password** empty for token-based Browserless authentication. These two fields are available for servers or reverse proxies that require HTTP Basic authentication. Save the settings and select **Connect**. Browser starts by opening Google on a fresh installation, or the last saved page in an existing normal session.

For an already-hosted Browserless service, use its provided CDP WebSocket endpoint and authentication token. See the [Browserless connection format](https://docs.browserless.io/overview/getting-started/connect-puppeteer) and [launch options](https://docs.browserless.io/baas/launch-options).

## Browser controls

| Key | Action |
|---|---|
| Arrow keys | Move the cursor; moving past an edge scrolls the page |
| Shift + arrows | Scroll horizontally or vertically |
| OK | Left-click |
| EXE | Press Enter in a web form |
| Back | Go back in browsing history |
| Backspace | Delete text |
| + / − | Zoom in or out by changing the page's CSS viewport |
| Toolbox | Open the Browser menu |
| Home | Leave the app |

Use the calculator's normal text input keys and Alpha modifier to type into web forms. In the Toolbox menu, **Address** accepts a full URL, a domain or a search query. **Forward** and **Reload** control navigation; **Wi-Fi**, **Server** and **Image quality** configure the connection and display. Links requesting a new tab open a separate tab when fewer than four tabs are open. Use **Tabs** to switch between them, create a tab or close one. Only the active tab streams images. Tabs exist for the current browser connection, and pages can be reopened from history or bookmarks after disconnecting.

The display shows a 320 × 216 pixel viewport beneath the status bar. Zoom changes how many CSS pixels fit into that area (320, 480, 640, 960 or 1280 pixels wide). Mobile pages are the default; **Mobile/Desktop** switches the layout and user agent, and **Supersampling** switches between 1× and 2× rendering (2× by default). With 2× enabled, a 640 × 432 image is reduced to the physical display size by the gateway. Standard Chromium streaming uses its own scaling.

## Image quality

Open **Toolbox → Image quality** to choose a mode. The preference is saved and changing the mode during an active browser session does not require reopening the page.

| Mode | Encoding | Recommended use |
|---|---|---|
| Fast | JPEG quality 60 | Reduced bandwidth and responsive browsing, especially over Wi-Fi |
| Balanced | JPEG quality 85 | General browsing |
| Sharp | JPEG quality 100 | Higher image detail, with JPEG's colour subsampling still applicable |
| Lossless | RGB565 tiles (gateway) or PNG (direct) | Sharp text and graphics without JPEG compression artifacts |
| Auto (default) | Adaptive JPEG and lossless tiles | Fast motion followed by a lossless refresh when the page settles |

Lossless mode preserves the rendered image within the LCD's RGB565 colour precision. PNG frames with detailed photographs can require considerably more memory than JPEG. If the calculator reports that an image is too large, choose a lower quality in the menu and reconnect. This limit avoids allocating beyond the calculator's available heap.

With the enhanced gateway, Auto uses JPEG 60 for substantial motion, sends only changed lossless tiles when changes are small, and refreshes to lossless RGB565 after 250 ms of inactivity. Lossless mode always uses acknowledged tiles. Standard Browserless supports the original JPEG/PNG modes and a basic Auto mode that settles to Sharp JPEG, avoiding excessively large PNGs. Direct Browserless sessions do not use the gateway's persistent profile or delta protocol.

Lossless can also be faster than Fast on text-heavy pages or during small updates. The gateway sends only the affected rectangles, and the calculator decodes RGB565 tiles without JPEG decoding. Compare the modes on your websites using the performance overlay. Existing image quality preferences are retained when updating firmware.

## Bookmarks, history and privacy

Use **Bookmarks → Bookmark page** to save the current page, then select a saved bookmark to open, rename or delete it. **History** holds up to 128 recent visits, and **Bookmarks** holds up to 64 entries. Both are stored on the calculator; URLs exceeding 400 UTF-8 bytes are skipped rather than truncated. Private sessions do not add history entries; explicit bookmarks are still saved. Normal sessions reopen the last saved history URL.

Use **Private browsing** to start a fresh temporary Chromium profile, deleted when the gateway session closes. Normal mode stores cookies, logins and site data in a dedicated directory on the rendering computer. The default is `$XDG_DATA_HOME/librecalc/chromium` (or `~/.local/share/librecalc/chromium`) on Linux, `~/Library/Application Support/LibreCalc/chromium` on macOS, and `%LOCALAPPDATA%/LibreCalc/chromium` on Windows. Keep this directory separate from your everyday Chromium profile.

**Clear browsing data** asks for confirmation and clears calculator history. While connected in normal mode to the gateway, it also resets the dedicated profile on the server. In private mode it closes the temporary session. Direct Browserless attempts to clear the current session's browser cookies and cache; its session persistence is controlled by the server. Bookmarks remain available.

## Performance overlay

Open **Performance** to inspect FPS, received and peak frame size, transfer rate, transfer and decode duration, the most recent input-to-next-frame estimate, changed area, encoding and USB retransmissions. Select **Overlay** to show compact statistics in the status bar. Input-to-frame is measured locally and is not a synchronized measurement of the server's processing time.

## Troubleshooting

| Symptom | Check |
|---|---|
| Plug in the Wi-Fi adapter | Verify the USB cable and adapter or laptop bridge; the message also applies to the laptop setup |
| Not connected to Wi-Fi | ESP32: scan and join a network. Laptop: start the bridge and check that it sees the calculator |
| Couldn't reach the server | Check the server URL, port, LAN address, firewall, or Chromium installation. The local bridge URL is `ws://127.0.0.1:9222/` |
| Automatic server discovery fails | Update the bridge and firmware, check Chromium and the Python dependencies, and configure a fallback using **Server → Manual server** |
| Local Chromium will not start | Stop other LibreCalc gateways sharing the dedicated profile or use a separate `--profile` directory |
| Server refused the login | Check the Browserless token in the URL or Basic authentication credentials |
| The server isn't Chromium | Confirm you entered a CDP WebSocket endpoint, including `/chromium` for a current Browserless instance |
| Image too large | Select Fast, Balanced or Sharp and reconnect |
| USB repeatedly disconnects | Check the cable/port and whether the calculator is switching applications. The kernel resets the USB device when ownership of the bulk channel changes |
| Device access denied | Verify the driver, libusb and udev rule, then reconnect. Stop other USB tools that have claimed the interface |
| App flasher cannot claim USB interface | Click **Stop bridge** in the desktop UI (or stop the command-line bridge) and retry the flasher |

## Implementation and testing

The calculator implements WebSocket framing and the CDP session in `apps/browser/src`, with incremental JPEG and PNG decoding into RGB565 for the LCD. The adapter handles DNS, TCP and certificate-validated TLS, using the [LCNT request/reply protocol](../tools/esp32-net/README.md#protocol). The laptop bridge implements this protocol in Python and maps its reserved local address to a fresh Chromium DevTools endpoint.

The host-side test suite uses loopback TCP and TLS connections, verifies request framing and reply retransmission, and exercises a real Chromium screencast and keyboard-input round trip when Chromium is installed:

```sh
python3 -m unittest discover -s tools -p test_lcnet.py -v
make test
python3 tools/test_browser_emulator.py --interactive
```

The calculator's browser tests cover PNG filters, WebSocket message fragmentation, discovery address validation, bounded tile decoding, pointer compositing and history encoding. The emulator smoke test seeds an isolated flash fixture, serves a local test page and checks the actual LCD output over USB/IP. Its interactive mode exercises mouse input, typing, a new tab, scrolling and switching back. The USB bridge and enhanced browser have been used on a real N0120 under Linux. The enhanced gateway and standard CDP fallback are tested with real Chromium and the N0120 emulator. The ESP32 adapter firmware remains available; the enhanced protocol travels over its existing LCNT TCP/TLS socket operations. Physical ESP32 verification of the new features remains pending.

### Headless USB/IP testing

Build the [N120 emulator](https://github.com/Dotmazy/N120-Emulator) alongside this checkout, then run `make all`. The automated test starts the emulator with a timeout, creates an isolated flash fixture and browser profile, and configures a local test page without touching real calculator storage. The gateway test starts with no saved server address to verify discovery; the direct test disables discovery in the bridge to verify manual fallback:

```sh
python3 tools/test_browser_emulator.py --interactive --output /tmp/lc-browser-test
python3 tools/test_browser_emulator.py --direct --interactive --output /tmp/lc-browser-direct-test
python3 tools/test_browser_emulator.py --menus --output /tmp/lc-browser-menu-test
```

Run these serially. The menu test captures the bookmarks and history screens and the live overlay for visual inspection. To use the bridge with an already running emulator USB/IP server, use `python3 tools/lcnet.py --emulator --host 127.0.0.1 --port 3240`. The real calculator remains separate.

### Enhanced frame protocol (version 1)

The USB LCNT transport and WebSocket framing are unchanged. The optional LCNT command `0x06` (zero handle, empty request) returns an advertised browser WebSocket URL as UTF-8 when supported by the adapter. Older adapters can reject the command; the calculator then uses its saved manual server. The gateway intercepts a small set of CDP-style methods under `LibreCalc`, and passes ordinary CDP methods through to Chromium. A capability request (`LibreCalc.getCapabilities`) enables the feature only when the server reports version 1; ordinary Chromium rejects the method and the firmware uses standard screencasts.

`LibreCalc.openSession` selects the persistent or private profile. `LibreCalc.configureStream` selects the active CDP session, quality, supersampling and frame epoch. `LibreCalc.pauseStream` stops the stream while opening a calculator menu. `LibreCalc.requestKeyframe` recovers when the current image is invalid, and `LibreCalc.ackFrame` acknowledges a decoded frame using its epoch and sequence. `LibreCalc.clearProfile` ends the session and clears its persistent profile when used in normal mode.

The gateway sends one binary WebSocket message per enhanced frame, with all integers little-endian:

| Field | Type |
|---|---|
| Magic | 4 bytes, `LCF1` |
| Epoch, sequence, baseline sequence | 3 × u32 (baseline 0 means a full keyframe) |
| Patch count | u16 |
| Per-patch x, y, width, height | 4 × u16 in display pixels, relative to the page area |
| Codec | u8 (0 raw RGB565, 1 zlib RGB565, 2 full JPEG) |
| Payload size | u32, followed by the payload |

Lossless keyframes cover all ninety 32 × 24 tiles. Delta frames carry at most one changed bounding rectangle per tile. The calculator validates the layout, clips the cursor into the decoded regions and paints them directly to the LCD. The gateway waits for acknowledgement before sending another frame and keeps only the latest source image during a slow transfer. If the baseline or epoch is invalid, the calculator requests a new keyframe. Messages are limited to 192 KiB; a full raw RGB565 keyframe is approximately 136 KiB including the tile headers. The tile decoder uses two 1,536-byte working buffers plus the inflater state, without allocating a complete LCD framebuffer.

### Reproduce the performance benchmarks

```sh
python3 tools/benchmark_browser.py --live
```

The deterministic localized-motion fixture (60 measured frames) averaged 6,731 bytes per full PNG image and 201 bytes per enhanced lossless delta, a 97% reduction. The local real-Chromium/LCNT loopback benchmark measured median payloads of 52,116 bytes for standard base64 PNG and 143 bytes for enhanced frames. Median input-to-frame times were 15.9 ms and 15.8 ms respectively; p95 was 26.3 ms and 37.7 ms in that run. These are local host-side measurements, excluding actual USB transport and calculator LCD decoding. Real device latency, sustained frame rate, and total peak device heap usage still need hardware measurement.
