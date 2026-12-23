# esp32-net

ESP32-S3 firmware that gives a LibreCalc calculator Wi-Fi over USB. The ESP joins the network
and does TCP, TLS and DNS; the calculator only sends requests over its USB bulk channel.

For complete Browser app setup, including the Chromium server, controls and the alternative
computer USB bridge, see the [browser guide](../../docs/browser.md).

## Wiring

- The ESP's **COM** (UART) port goes to a charger or a computer. It powers the ESP and carries
  its log at 115200 baud.
- The ESP's **USB** (native) port goes straight to the calculator, with a cable that has the
  right plug at each end. The ESP is the USB host.

The ESP supplies no 5 V to the calculator, which runs on its battery: LibreCalc treats a host
that configured it as connected even without VBUS. On a board with a "USB-OTG" solder jumper,
bridging it powers the calculator from the ESP instead.

## Building

With [PlatformIO](https://platformio.org):

```sh
pio run -t upload        # through the COM port
pio device monitor
```

## Protocol

The calculator's app owns the USB channel (`usb_read` / `usb_write`) and sends one request at
a time; the ESP answers each one before reading the next. Numbers are little-endian.

A request is `LCNT`, a command byte, a handle byte (0 when unused), the data's length (four
bytes) and the data, at most 4096 bytes. The reply is `LCNT`, a status byte, the payload's
length (four bytes), the payload, at most 4096 bytes, and the CRC-32 (zlib's) of the status,
length and payload. A reply that arrives damaged can be asked for again with `0x05`.

When the calculator connects, or the app owning the channel changes (LibreCalc then makes the
host reset the device), the ESP closes every socket.

| Command | Data | Reply payload |
|---|---|---|
| `0x01` info | none | version (1), Wi-Fi state (0 idle, 1 connecting, 2 connected), IPv4 address (4 bytes), RSSI (signed byte), network name |
| `0x02` scan | none | per network: RSSI (signed byte), secured (0 or 1), name length, name |
| `0x03` join | name, a NUL byte, password (empty for an open network) | none; poll info until connected |
| `0x04` leave | none | none; the ESP also forgets the network |
| `0x05` resend | none | the last reply again, as it was |
| `0x06` discover browser (optional) | none | advertised browser WebSocket URL in UTF-8, supported by the laptop bridge; the ESP32 may reject this command |
| `0x10` resolve | host name | IPv4 address (4 bytes) |
| `0x11` open | kind (0 TCP, 1 TLS), port (2 bytes), host name | handle |
| `0x12` send | the bytes, with the handle in the header | none; all bytes were sent |
| `0x13` receive | the most bytes wanted (2 bytes), with the handle | the bytes that arrived, possibly none |
| `0x14` close | none, with the handle | none |

The ESP remembers the last network it joined and joins it again after a restart. TLS checks
the server's certificate against ESP-IDF's bundle of common root certificates. Up to 8 sockets
are open at a time.

| Status | Meaning |
|---|---|
| 0 | ok |
| 1 | bad request |
| 2 | no Wi-Fi connection |
| 3 | host not found |
| 4 | failed (connection refused, timed out, TLS error…) |
| 5 | no such handle, or no handle free |
| 6 | the connection is closed, and nothing is left to receive |
| 7 | request too large |
