#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Give LibreCalc networking and local Chromium over its vendor USB channel."""

import argparse
import errno
import logging
import select
from pathlib import Path
import shutil
import signal
import socket
import ssl
import struct
import os
import threading
import time
import zlib

import lcpy

MAGIC = b"LCNT"
MAX_DATA = 4096
PACKET = 64
VID, PID = 0x0483, 0xA291
OK, BAD_REQUEST, NO_WIFI, NOT_FOUND, FAILED, BAD_HANDLE, CLOSED, TOO_LARGE = range(8)
NETWORK = b"Laptop"
CHROME_HOST, CHROME_PORT = "127.0.0.1", 9222
DISCOVER_BROWSER = 0x06
LOG = logging.getLogger("lcnet")


class Connection:
    def __init__(self, host, port, secure, gateway=None):
        self.gateway = gateway
        self.socket = socket.create_connection((host, port), timeout=5)
        try:
            if secure:
                self.socket = ssl.create_default_context().wrap_socket(self.socket, server_hostname=host)
        except BaseException:
            self.socket.close()
            raise

    def send(self, data):
        self.socket.settimeout(5)
        self.socket.sendall(data)

    def receive(self, length):
        self.socket.setblocking(False)
        try:
            return self.socket.recv(length)
        except (BlockingIOError, ssl.SSLWantReadError, ssl.SSLWantWriteError):
            return None
        finally:
            self.socket.settimeout(5)

    def close(self):
        self.socket.close()
        if self.gateway:
            self.gateway.close()


class Network:
    def __init__(self, chromium, profile=None, advertise=True):
        self.chromium = chromium
        self.advertise = advertise
        self.profile = profile
        self.sockets = {}
        self.connected = True

    def close(self):
        for connection in self.sockets.values():
            connection.close()
        self.sockets.clear()

    def dispatch(self, command, handle, data):
        if command == 1:
            return OK, bytes([1, 2 if self.connected else 0]) + (socket.inet_aton("127.0.0.1") if self.connected else bytes(4)) + b"\0" + (NETWORK if self.connected else b"")
        if command == 2:
            return OK, bytes([0, 0, len(NETWORK)]) + NETWORK
        if command == 3:
            if data != NETWORK + b"\0":
                return BAD_REQUEST, b""
            self.connected = True
            return OK, b""
        if command == 4:
            self.connected = False
            self.close()
            return OK, b""
        if command == DISCOVER_BROWSER:
            if handle or data:
                return BAD_REQUEST, b""
            if not self.connected:
                return NO_WIFI, b""
            if not self.advertise or not self.chromium or not shutil.which(str(self.chromium)):
                return NOT_FOUND, b""
            try:
                import lcgateway  # Check that the gateway's dependencies are installed.
            except ImportError:
                return NOT_FOUND, b""
            return OK, f"ws://{CHROME_HOST}:{CHROME_PORT}/".encode()
        if command in (0x10, 0x11) and not self.connected:
            return NO_WIFI, b""
        if command == 0x10:
            try:
                return OK, socket.inet_aton(socket.gethostbyname(self.hostname(data)))
            except ValueError:
                return BAD_REQUEST, b""
            except OSError:
                return NOT_FOUND, b""
        if command == 0x11:
            return self.open(data)
        if command not in (0x12, 0x13, 0x14):
            return BAD_REQUEST, b""
        connection = self.sockets.get(handle)
        if connection is None:
            return BAD_HANDLE, b""
        try:
            if command == 0x12:
                connection.send(data)
                return OK, b""
            if command == 0x13:
                if len(data) != 2:
                    return BAD_REQUEST, b""
                length = min(struct.unpack("<H", data)[0], MAX_DATA)
                if not length:
                    return OK, b""
                received = connection.receive(length)
                return (CLOSED, b"") if received == b"" else (OK, received or b"")
            del self.sockets[handle]
            connection.close()
            return OK, b""
        except OSError as error:
            LOG.debug("socket %d: %s", handle, error)
            return CLOSED, b""

    @staticmethod
    def hostname(data):
        if not 0 < len(data) < 256 or b"\0" in data:
            raise ValueError("invalid host")
        return data.decode("utf-8")

    def open(self, data):
        if len(data) < 4 or data[0] > 1:
            return BAD_REQUEST, b""
        try:
            host = self.hostname(data[3:])
        except ValueError:
            return BAD_REQUEST, b""
        handle = next((i for i in range(8) if i not in self.sockets), None)
        if handle is None:
            return BAD_HANDLE, b""
        port = struct.unpack_from("<H", data, 1)[0]
        gateway = None
        try:
            if not data[0] and (host, port) == (CHROME_HOST, CHROME_PORT):
                if not self.chromium:
                    return NOT_FOUND, b""
                from lcgateway import Gateway, default_profile
                gateway = Gateway(self.chromium, self.profile or default_profile())
                port = gateway.port
            self.sockets[handle] = Connection(host, port, bool(data[0]), gateway)
            LOG.info("opened socket %d to %s:%d", handle, host, port)
            return OK, bytes([handle])
        except (OSError, ImportError, UnicodeError) as error:
            LOG.warning("cannot connect to %s:%d: %s", host, port, error)
            if gateway:
                gateway.close()
            return FAILED, b""


class Protocol:
    def __init__(self, network):
        self.network = network
        self.buffer = bytearray()
        self.last_reply = None
        self.last_byte = 0
        self.skip = 0

    @staticmethod
    def reply(status, payload=b""):
        body = struct.pack("<BI", status, len(payload)) + payload
        return MAGIC + body + struct.pack("<I", zlib.crc32(body))

    def feed(self, data):
        now = time.monotonic()
        if now - self.last_byte >= 2:
            self.buffer.clear()
            self.skip = 0
        self.last_byte = now
        self.buffer.extend(data)
        while self.buffer:
            if self.skip:
                count = min(self.skip, len(self.buffer))
                del self.buffer[:count]
                self.skip -= count
                continue
            start = self.buffer.find(MAGIC)
            if start < 0:
                del self.buffer[:-3]
                break
            del self.buffer[:start]
            if len(self.buffer) < 10:
                break
            command, handle, length = struct.unpack_from("<BBI", self.buffer, 4)
            if length > MAX_DATA:
                self.skip = length
                del self.buffer[:10]
                self.last_reply = self.reply(TOO_LARGE)
                yield self.last_reply
                continue
            if len(self.buffer) < 10 + length:
                break
            payload = bytes(self.buffer[10:10 + length])
            del self.buffer[:10 + length]
            if command != 5:
                status, result = self.network.dispatch(command, handle, payload)
                self.last_reply = self.reply(status, result)
            yield self.last_reply or self.reply(BAD_REQUEST)


def serve_usb(usb, device, chromium, profile, advertise=True, stop=None, on_connected=None):
    stop = stop if stop is not None else threading.Event()
    network = Network(chromium, profile, advertise)
    protocol = Protocol(network)
    try:
        if stop.is_set():
            return
        try:
            if device.is_kernel_driver_active(0):
                device.detach_kernel_driver(0)
        except (NotImplementedError, usb.core.USBError):
            pass
        try:
            device.get_active_configuration()
        except usb.core.USBError:
            device.set_configuration()
        usb.util.claim_interface(device, 0)
        if on_connected is not None:
            on_connected()
        while not stop.is_set():
            try:
                # Read one packet: a full 64-byte packet need not have a terminating short packet.
                packet = device.read(0x81, PACKET, timeout=250)
            except usb.core.USBTimeoutError:
                continue
            if stop.is_set():
                break
            for reply in protocol.feed(packet):
                if stop.is_set():
                    break
                sent = device.write(0x01, reply, timeout=5000)
                if sent != len(reply):
                    raise OSError("incomplete USB reply")
    finally:
        try:
            usb.util.dispose_resources(device)
        finally:
            network.close()


def run_usb(chromium, profile=None, advertise=True, stop=None, on_status=None):
    """Run the physical USB bridge until stopped, shared by the CLI and desktop UI."""
    import usb.core
    import usb.util

    stop = stop if stop is not None else threading.Event()
    previous = None

    def report(state, detail):
        nonlocal previous
        if (state, detail) == previous:
            return
        previous = (state, detail)
        LOG.info("%s", detail)
        if on_status is not None:
            on_status(state, detail)

    if chromium and advertise:
        LOG.info("Automatic browser server: ws://%s:%d/", CHROME_HOST, CHROME_PORT)
    else:
        LOG.info("Automatic browser discovery disabled; configure a manual server on the calculator")
    report("waiting", "Waiting for LibreCalc USB device %04x:%04x" % (VID, PID))
    while not stop.is_set():
        device = usb.core.find(idVendor=VID, idProduct=PID)
        if device is None:
            report("waiting", "Waiting for LibreCalc USB device %04x:%04x" % (VID, PID))
            stop.wait(0.5)
            continue
        try:
            # DFU shares the device ID. Claim only the vendor bulk interface.
            interface = device.get_active_configuration()[(0, 0)]
            endpoints = {endpoint.bEndpointAddress for endpoint in interface
                         if usb.util.endpoint_type(endpoint.bmAttributes) == usb.util.ENDPOINT_TYPE_BULK}
            if interface.bInterfaceClass != 0xff or not {0x01, 0x81}.issubset(endpoints):
                report("waiting", "Calculator is in DFU mode; boot LibreCalc to use the bridge")
            else:
                attached, device = device, None  # serve_usb owns the device from here.
                serve_usb(usb, attached, chromium, profile, advertise, stop,
                          lambda: report("connected", "Calculator connected; open Browser on the calculator"))
        except (usb.core.USBError, OSError) as error:
            if stop.is_set():
                break
            if getattr(error, "errno", None) == errno.EACCES or getattr(error, "backend_error_code", None) == -3:
                report("blocked", "USB access denied; check the libusb driver or USB permissions")
            elif getattr(error, "errno", None) == errno.EBUSY or getattr(error, "backend_error_code", None) == -6:
                report("blocked", "USB interface busy; close the app flasher or other USB tools")
            else:
                report("waiting", f"Calculator disconnected or USB reset: {error}")
        finally:
            if device is not None:
                usb.util.dispose_resources(device)
        stop.wait(0.5)


class EmulatorDevice(lcpy.UsbIpDevice):
    """The emulator's USB/IP server, with a read left waiting while other transfers run."""

    def __init__(self, host, port):
        self.replies = {}
        self.reader = None
        super().__init__(host, port)

    def start(self, endpoint, direction_in, data=b"", length=0, setup=bytes(8)):
        self.sequence += 1
        length = length if direction_in else len(data)
        self.replies[self.sequence] = (None, direction_in)
        self.socket.sendall(struct.pack(">IIIII", lcpy.CMD_SUBMIT, self.sequence, self.devid, int(direction_in), endpoint)
                            + struct.pack(">IiiiI", 0, length, 0, 0, 0) + setup + data)
        return self.sequence

    def wait(self, sequence, timeout=lcpy.TIMEOUT):
        """The transfer's status and data, or None if it is still waiting after `timeout`."""
        end = time.monotonic() + timeout
        while self.replies[sequence][0] is None:
            if not select.select([self.socket], [], [], max(0, end - time.monotonic()))[0]:
                return None
            command, done, _, _, _, status, actual = struct.unpack(">IIIIIii", self.receive(48)[:28])
            if command != lcpy.RET_SUBMIT or done not in self.replies:
                raise ConnectionError("unexpected USB/IP reply")
            direction_in = self.replies[done][1]
            self.replies[done] = ((status, self.receive(actual) if direction_in and actual > 0 else b""), direction_in)
        return self.replies.pop(sequence)[0]

    def submit(self, endpoint, direction_in, data=b"", length=0, setup=bytes(8)):
        reply = self.wait(self.start(endpoint, direction_in, data, length, setup))
        if reply is None or reply[0] != 0:
            raise ConnectionError("USB transfer failed")
        return reply[1]

    def configure(self):
        for attempt in range(5):  # Another reset can interrupt it.
            try:
                self.control_out(bytes([0x00, 0x05, 1, 0, 0, 0, 0, 0]))  # SET_ADDRESS 1
                self.control_out(bytes([0x00, 0x09, 1, 0, 0, 0, 0, 0]))  # SET_CONFIGURATION 1
                return
            except ConnectionError:
                if attempt == 4:
                    raise
                time.sleep(0.05)

    def read(self):
        """The next packet, empty if there is none yet, or None after the calculator reset its USB device."""
        if self.reader is None:
            self.reader = self.start(1, True, length=PACKET)
        reply = self.wait(self.reader, 1)
        if reply is None:
            try:
                configuration = self.submit(0, True, length=1, setup=bytes([0x80, 0x08, 0, 0, 0, 0, 1, 0]))
            except ConnectionError:
                return None
            return b"" if configuration == b"\1" else None
        self.reader = None
        return reply[1] if reply[0] == 0 else None

    def write(self, data):
        reply = self.wait(self.start(1, False, data))
        if reply is None:
            raise ConnectionError("USB transfer timed out")
        return reply[0] == 0


def serve_emulator(device, chromium, profile=None, advertise=True):
    while True:
        network = Network(chromium, profile, advertise)
        protocol = Protocol(network)
        try:
            while (packet := device.read()) is not None:
                if packet and not all(device.write(reply) for reply in protocol.feed(packet)):
                    break
        finally:
            network.close()
        # Switching apps resets the calculator's USB device, which then waits for its host.
        LOG.debug("calculator reset its USB device")
        device.configure()


def run_emulator(host, port, chromium, profile=None, advertise=True):
    LOG.info("waiting for the emulator's USB/IP server on %s:%d", host, port)
    problem = None
    while True:
        device = None
        try:
            device = EmulatorDevice(host, port)
            LOG.info("emulator connected; open Browser on the calculator")
            problem = None
            serve_emulator(device, chromium, profile, advertise)
        except OSError as error:
            if device is not None:
                LOG.info("emulator disconnected: %s", error)
            elif str(error) != problem:
                problem = str(error)
                LOG.info("not connected yet: %s", error)
        finally:
            if device is not None:
                device.socket.close()
        time.sleep(0.5)


def chromium_executable():
    for name in ('chromium', 'google-chrome', 'google-chrome-stable', 'chrome', 'chromium-browser'):
        if executable := shutil.which(name):
            return executable
    if os.name == 'nt':
        roots = [os.environ.get(name) for name in ('PROGRAMFILES', 'PROGRAMFILES(X86)', 'LOCALAPPDATA')]
        for root in filter(None, roots):
            for relative in ('Google/Chrome/Application/chrome.exe', 'Chromium/Application/chrome.exe'):
                candidate = Path(root) / relative
                if candidate.is_file(): return str(candidate)
    elif __import__('sys').platform == 'darwin':
        for candidate in ('/Applications/Google Chrome.app/Contents/MacOS/Google Chrome', '/Applications/Chromium.app/Contents/MacOS/Chromium'):
            if Path(candidate).is_file(): return candidate
    return None


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--chromium", default=chromium_executable(),
                        help="path to the installed Chromium executable")
    parser.add_argument("--verbose", action="store_true")
    parser.add_argument("--no-discovery", action="store_true", help="require manual browser server configuration")
    parser.add_argument("--profile", type=Path, help="dedicated persistent LibreCalc Chromium profile")
    parser.add_argument("--gateway", action="store_true", help="serve the Chromium gateway for an ESP32")
    parser.add_argument("--listen", default="127.0.0.1", help="gateway listening address")
    parser.add_argument("--port", type=int, help="gateway or emulator port")
    parser.add_argument("--emulator", action="store_true", help="use the emulator USB/IP transport")
    parser.add_argument("--host", default="127.0.0.1", help="emulator USB/IP host")
    args = parser.parse_args()
    logging.basicConfig(level=logging.DEBUG if args.verbose else logging.INFO, format="%(levelname)s: %(message)s")
    logging.getLogger("websockets").setLevel(logging.WARNING)
    logging.getLogger("PIL").setLevel(logging.WARNING)
    if args.gateway and not args.chromium:
        parser.error("install Chromium or supply --chromium PATH")
    signal.signal(signal.SIGINT, signal.default_int_handler)
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    if args.gateway:
        from lcgateway import Gateway, default_profile
        try:
            gateway = Gateway(args.chromium, args.profile or default_profile(), args.listen,
                              args.port or 9223, os.environ.get("LIBRECALC_GATEWAY_TOKEN"))
        except (OSError, ValueError) as error:
            parser.error(str(error))
        LOG.info("gateway listening on %s:%d", args.listen, gateway.port)
        try:
            while True:
                time.sleep(1)
        except KeyboardInterrupt:
            pass
        finally:
            gateway.close()
        return
    if args.emulator:
        try:
            run_emulator(args.host, args.port or 3240, args.chromium, args.profile, not args.no_discovery)
        except KeyboardInterrupt:
            LOG.info("bridge stopped")
        return
    try:
        import usb.core
        import usb.util
    except ImportError:
        parser.error("PyUSB is required (python3 -m pip install pyusb)")
    try:
        run_usb(args.chromium, args.profile, not args.no_discovery)
    except KeyboardInterrupt:
        LOG.info("bridge stopped")
    except usb.core.NoBackendError:
        parser.error("PyUSB requires a libusb backend")


if __name__ == "__main__":
    main()
