# LibreCalc web browser

LibreCalc's Browser runs on the NumWorks N0120. It displays web pages rendered by Chromium on another machine, so modern HTML, CSS and JavaScript work with the calculator's limited memory. Chromium sends compressed screenshots and receives mouse and keyboard input through the Chrome DevTools Protocol (CDP).

## Choose a setup

| | Computer connected over USB | ESP32-S3 Wi-Fi adapter |
|---|---|---|
| Required hardware | A computer and USB data cable | An ESP32-S3 with native USB host support, two cables and a separate power source |
| Browser rendering | Local installed Chromium, or a compatible remote Chromium server | Browserless/Chromium on a reachable server |
| Internet access | The computer's connection | ESP32 Wi-Fi |
| Best use | Browsing next to a computer | Browsing over Wi-Fi without a computer tether |

The local USB setup has shown noticeably lower latency in practical use because the calculator communicates with Chromium directly through the laptop, avoiding the ESP32's Wi-Fi connection and an additional server round trip. Actual frame rate and latency depend on the page, image quality and USB connection.

Both adapters speak the same [LCNT protocol](../tools/esp32-net/README.md#protocol), so the calculator's Browser app can use either one.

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
sudo apt install chromium libusb-1.0-0 python3 python3-venv
python3 -m venv ~/.local/share/librecalc/lcnet-venv
~/.local/share/librecalc/lcnet-venv/bin/pip install pyusb
```

The bridge requires Python 3, PyUSB, a libusb backend and a Chromium or Google Chrome installation. Linux has been tested. Other platforms require the appropriate libusb driver for the calculator; Windows and macOS have not been tested in this setup.

### 2. Allow USB access (Linux)

If you already have a udev rule with user access to `0483:a291`, skip this step. Otherwise, add one:

```sh
printf '%s\n' 'SUBSYSTEM=="usb", ATTR{idVendor}=="0483", ATTR{idProduct}=="a291", TAG+="uaccess"' | sudo tee /etc/udev/rules.d/70-librecalc.rules
sudo udevadm control --reload-rules
```

Unplug and reconnect the calculator after adding the rule. Use a USB data cable. You should see `0483:a291` in `lsusb` while LibreCalc is running.

### 3. Start the bridge

From the OS repository:

```sh
~/.local/share/librecalc/lcnet-venv/bin/python tools/lcnet.py
```

If Chromium is installed under a different name or location, supply `--chromium /path/to/chromium`. Use `--verbose` to see additional connection diagnostics. The bridge waits for the calculator, ignores its DFU interface, and reconnects automatically if the USB device is unplugged or the active application changes.

### 4. Configure Browser

1. Connect the calculator to the computer and open **Browser**.
2. Open the **Server** menu (press Toolbox first if a page is showing).
3. Enter `ws://127.0.0.1:9222/` in **Host**.
4. Leave **User** and **Password** empty and save with OK or EXE.
5. Select **Connect** if the browser does not connect automatically.

The Wi-Fi menu may show `Laptop` as the network name. The loopback address is a reserved endpoint understood by the bridge; it automatically discovers the real Chromium DevTools socket. Chromium is launched with a temporary profile, so existing personal browser sessions and cookies are separate. The bridge never opens a public listening service.

Stop the bridge with Ctrl+C when finished. Stop it before using other LibreCalc USB tools, since the bulk interface can only have one host-side client at a time.

### Using a remote server from the USB bridge

The USB bridge also exposes generic TCP/TLS and DNS operations. If you already run Browserless elsewhere, enter its WebSocket URL in Browser's **Server** field using the same configuration described in Option B. This uses the computer's Internet connection and does not require launching local Chromium for that session.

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

Open **Server** and enter your actual Browserless WebSocket URL as the host, for example:

```text
ws://192.168.1.100:3000/chromium?token=YOUR_TOKEN
```

Replace the address and token with your own values. Leave **User** and **Password** empty for token-based Browserless authentication. These two fields are available for servers or reverse proxies that require HTTP Basic authentication. Save the settings and select **Connect**. Browser starts by opening Google.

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

Use the calculator's normal text input keys and Alpha modifier to type into web forms. In the Toolbox menu, **Address** accepts a full URL, a domain or a search query. **Forward** and **Reload** control navigation; **Wi-Fi**, **Server** and **Image quality** configure the connection and display. Links requesting a new tab are opened in the current tab.

The display shows a 320 × 216 pixel viewport beneath the status bar. Zoom changes how many CSS pixels fit into that area (320, 480, 640, 960 or 1280 pixels wide); it does not change the LCD's physical resolution.

## Image quality

Open **Toolbox → Image quality** to choose a mode. The preference is saved and changing the mode during an active browser session does not require reopening the page.

| Mode | Encoding | Recommended use |
|---|---|---|
| Fast | JPEG quality 60 | Reduced bandwidth and responsive browsing, especially over Wi-Fi |
| Balanced (default) | JPEG quality 85 | General browsing |
| Sharp | JPEG quality 100 | Higher image detail, with JPEG's colour subsampling still applicable |
| Lossless | PNG | Sharp text and graphics without JPEG compression artifacts |

Lossless mode preserves the rendered image within the LCD's RGB565 colour precision. PNG frames with detailed photographs can require considerably more memory than JPEG. If the calculator reports that an image is too large, choose a lower quality in the menu and reconnect. This limit avoids allocating beyond the calculator's available heap.

## Troubleshooting

| Symptom | Check |
|---|---|
| Plug in the Wi-Fi adapter | Verify the USB cable and adapter or laptop bridge; the message also applies to the laptop setup |
| Not connected to Wi-Fi | ESP32: scan and join a network. Laptop: start the bridge and check that it sees the calculator |
| Couldn't reach the server | Check the server URL, port, LAN address, firewall, or Chromium installation. The local bridge URL is `ws://127.0.0.1:9222/` |
| Server refused the login | Check the Browserless token in the URL or Basic authentication credentials |
| The server isn't Chromium | Confirm you entered a CDP WebSocket endpoint, including `/chromium` for a current Browserless instance |
| Image too large | Select Fast, Balanced or Sharp and reconnect |
| USB repeatedly disconnects | Check the cable/port and whether the calculator is switching applications. The kernel resets the USB device when ownership of the bulk channel changes |
| Device access denied | Verify the driver, libusb and udev rule, then reconnect. Stop other USB tools that have claimed the interface |

## Implementation and testing

The calculator implements WebSocket framing and the CDP session in `apps/browser/src`, with incremental JPEG and PNG decoding into RGB565 for the LCD. The adapter handles DNS, TCP and certificate-validated TLS, using the [LCNT request/reply protocol](../tools/esp32-net/README.md#protocol). The laptop bridge implements this protocol in Python and maps its reserved local address to a fresh Chromium DevTools endpoint.

The host-side test suite uses loopback TCP and TLS connections, verifies request framing and reply retransmission, and exercises a real Chromium screencast and keyboard-input round trip when Chromium is installed:

```sh
python3 -m unittest discover -s tools -p test_lcnet.py -v
make test
```

The calculator's browser tests cover PNG filters and WebSocket message fragmentation and size limits. The laptop setup has been tested on a real N0120 running LibreCalc under Linux. The original ESP32 implementation remains available. The ESP32 hardware setup in this guide follows the adapter source and Browserless documentation.
