#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Give LibreCalc networking and local Chromium over its vendor USB channel."""

import argparse
import errno
import logging
import os
from pathlib import Path
import select
import shutil
import signal
import socket
import ssl
import struct
import subprocess
import tempfile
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
LOG = logging.getLogger("lcnet")


class Chromium:
    """A fresh headless browser for a local CDP connection."""

    def __init__(self, executable):
        self.profile = tempfile.TemporaryDirectory(prefix="lcnet-chromium-")
        self.process = None
        try:
            self.process = subprocess.Popen([
                executable, "--headless", "--remote-debugging-port=0",
                "--remote-debugging-address=127.0.0.1",
                f"--user-data-dir={self.profile.name}", "--window-size=320,216",
                "--no-first-run", "--no-default-browser-check", "about:blank",
            ], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
            port_file = Path(self.profile.name) / "DevToolsActivePort"
            end = time.monotonic() + 8
            while time.monotonic() < end and self.process.poll() is None:
                try:
                    port, path = port_file.read_text().splitlines()[:2]
                    self.port, self.path = int(port), path
                    return
                except (OSError, ValueError):
                    time.sleep(0.05)
            raise OSError("Chromium did not start its DevTools endpoint")
        except BaseException:
            self.close()
            raise

    def close(self):
        if self.process is not None and self.process.poll() is None:
            self.process.terminate()
            try:
                self.process.wait(timeout=3)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait()
        if self.process is not None and hasattr(os, "killpg"):
            try:
                os.killpg(self.process.pid, signal.SIGKILL)
            except (ProcessLookupError, PermissionError):
                pass
        for _ in range(40):
            try:
                self.profile.cleanup()
                return
            except OSError:  # Chromium's child processes can still be writing to the profile.
                time.sleep(0.05)
        LOG.warning("cannot remove %s", self.profile.name)


class Connection:
    def __init__(self, host, port, secure, chromium=None):
        self.chromium = chromium
        self.handshake = bytearray() if chromium else None
        self.socket = socket.create_connection((host, port), timeout=5)
        try:
            if secure:
                self.socket = ssl.create_default_context().wrap_socket(self.socket, server_hostname=host)
        except BaseException:
            self.socket.close()
            raise

    def send(self, data):
        if self.handshake is not None:
            self.handshake.extend(data)
            end = self.handshake.find(b"\r\n\r\n")
            if end < 0:
                if len(self.handshake) > 16384:
                    raise OSError("oversized Chromium WebSocket handshake")
                return
            headers = self.handshake[:end].split(b"\r\n")
            if not headers[0].startswith(b"GET "):
                raise OSError("expected a Chromium WebSocket upgrade")
            headers[0] = f"GET {self.chromium.path} HTTP/1.1".encode()
            headers = [header for header in headers if not header.lower().startswith(b"host:")]
            headers.insert(1, f"Host: 127.0.0.1:{self.chromium.port}".encode())
            data = b"\r\n".join(headers) + b"\r\n\r\n" + self.handshake[end + 4:]
            self.handshake = None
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
        if self.chromium:
            self.chromium.close()


class Network:
    def __init__(self, chromium):
        self.chromium = chromium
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
        chrome = None
        try:
            if not data[0] and (host, port) == (CHROME_HOST, CHROME_PORT):
                chrome = Chromium(self.chromium)
                port = chrome.port
            self.sockets[handle] = Connection(host, port, bool(data[0]), chrome)
            LOG.info("opened socket %d to %s:%d", handle, host, port)
            return OK, bytes([handle])
        except (OSError, UnicodeError) as error:
            LOG.warning("cannot connect to %s:%d: %s", host, port, error)
            if chrome:
                chrome.close()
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


def serve_usb(usb, device, chromium):
    network = Network(chromium)
    protocol = Protocol(network)
    try:
        try:
            if device.is_kernel_driver_active(0):
                device.detach_kernel_driver(0)
        except NotImplementedError:
            pass
        try:
            device.get_active_configuration()
        except usb.core.USBError:
            device.set_configuration()
        usb.util.claim_interface(device, 0)
        LOG.info("calculator connected; open Browser on the calculator")
        while True:
            try:
                # Read one packet: a full 64-byte packet need not have a terminating short packet.
                packet = device.read(0x81, PACKET, timeout=250)
            except usb.core.USBTimeoutError:
                continue
            for reply in protocol.feed(packet):
                sent = device.write(0x01, reply, timeout=5000)
                if sent != len(reply):
                    raise OSError("incomplete USB reply")
    finally:
        network.close()
        usb.util.dispose_resources(device)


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


def serve_emulator(device, chromium):
    while True:
        network = Network(chromium)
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


def run_emulator(arguments):
    LOG.info("waiting for the emulator's USB/IP server on %s:%d", arguments.host, arguments.port)
    problem = None
    while True:
        device = None
        try:
            device = EmulatorDevice(arguments.host, arguments.port)
            LOG.info("emulator connected; open Browser on the calculator")
            problem = None
            serve_emulator(device, arguments.chromium)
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


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--chromium", default=shutil.which("chromium") or shutil.which("google-chrome") or shutil.which("google-chrome-stable"),
                        help="path to the installed Chromium executable")
    parser.add_argument("--emulator", action="store_true", help="use the N0120 emulator's USB/IP server instead of USB")
    parser.add_argument("--host", default="127.0.0.1", help="USB/IP server (default 127.0.0.1)")
    parser.add_argument("--port", type=int, default=3240, help="USB/IP port (default 3240)")
    parser.add_argument("--verbose", action="store_true")
    args = parser.parse_args()
    logging.basicConfig(level=logging.DEBUG if args.verbose else logging.INFO, format="%(levelname)s: %(message)s")
    if not args.chromium:
        parser.error("install Chromium or supply --chromium PATH")
    signal.signal(signal.SIGINT, signal.default_int_handler)
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    server = f"Browser server: ws://{CHROME_HOST}:{CHROME_PORT}/ (leave username and password empty)"
    if args.emulator:
        LOG.info(server)
        try:
            run_emulator(args)
        except KeyboardInterrupt:
            LOG.info("bridge stopped")
        return
    try:
        import usb.core
        import usb.util
    except ImportError:
        parser.error("PyUSB is required (python3 -m pip install pyusb)")
    LOG.info(server)
    LOG.info("waiting for LibreCalc USB device %04x:%04x", VID, PID)
    try:
        while True:
            device = usb.core.find(idVendor=VID, idProduct=PID)
            if device is None:
                time.sleep(0.5)
                continue
            try:
                # The bootloader advertises the same VID/PID. Only claim the
                # application interface when both vendor bulk endpoints exist.
                interface = device.get_active_configuration()[(0, 0)]
                endpoints = {endpoint.bEndpointAddress for endpoint in interface
                             if usb.util.endpoint_type(endpoint.bmAttributes) == usb.util.ENDPOINT_TYPE_BULK}
                if interface.bInterfaceClass != 0xff or not {0x01, 0x81}.issubset(endpoints):
                    usb.util.dispose_resources(device)
                    time.sleep(0.5)
                    continue
                serve_usb(usb, device, args.chromium)
            except (usb.core.USBError, OSError) as error:
                if getattr(error, "errno", None) == errno.EACCES:
                    LOG.error("USB access denied; check the 0483:a291 udev rule and reconnect the calculator")
                else:
                    LOG.info("calculator disconnected or USB reset: %s", error)
                time.sleep(0.5)
    except KeyboardInterrupt:
        LOG.info("bridge stopped")
    except usb.core.NoBackendError:
        parser.error("PyUSB requires a libusb backend")


if __name__ == "__main__":
    main()
