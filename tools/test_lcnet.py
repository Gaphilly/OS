#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Host-side tests, including the calculator's CDP sequence against real Chromium."""
import base64
import json
import os
import shutil
import socket
import struct
import ssl
import subprocess
import tempfile
import threading
import time
import unittest
import zlib
from types import SimpleNamespace
from unittest.mock import Mock, patch

import lcnet
import lcgateway
from PIL import Image
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from websockets.sync.client import connect
from websockets.exceptions import InvalidStatus


class Client:
    def __init__(self, protocol):
        self.protocol = protocol
        self.buffer = bytearray()
        self.handle = 0
        self.images = []

    def request(self, command, data=b"", handle=0):
        packet = b"LCNT" + struct.pack("<BBI", command, handle, len(data)) + data
        replies = []
        for start in range(0, len(packet), 64):
            replies.extend(self.protocol.feed(packet[start:start + 64]))
        assert len(replies) == 1, replies
        reply = replies[0]
        status, length = struct.unpack_from("<BI", reply, 4)
        assert reply[:4] == b"LCNT" and len(reply) == 13 + length
        assert struct.unpack_from("<I", reply, 9 + length)[0] == zlib.crc32(reply[4:-4])
        return status, reply[9:-4]

    def open(self, host, port, secure=False):
        status, data = self.request(0x11, struct.pack("<BH", int(secure), port) + host.encode())
        assert status == 0, status
        self.handle = data[0]

    def send(self, data):
        for start in range(0, len(data), 4096):
            assert self.request(0x12, data[start:start + 4096], self.handle) == (0, b"")

    def fill(self, deadline):
        while time.monotonic() < deadline:
            status, data = self.request(0x13, b"\x00\x10", self.handle)
            assert status == 0, status
            if data:
                self.buffer.extend(data)
                return
            time.sleep(0.005)
        raise TimeoutError("no data from socket")

    def read(self, count, deadline):
        while len(self.buffer) < count:
            self.fill(deadline)
        data = bytes(self.buffer[:count])
        del self.buffer[:count]
        return data

    def upgrade(self, path="/?timeout=3600000&launch=ignored"):
        self.send((f"GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n").encode())
        deadline = time.monotonic() + 10
        while b"\r\n\r\n" not in self.buffer:
            self.fill(deadline)
        header = self.read(self.buffer.index(b"\r\n\r\n") + 4, deadline)
        assert header.startswith(b"HTTP/1.1 101"), header

    def frame(self, opcode, payload):
        length = len(payload)
        header = bytes([0x80 | opcode])
        header += bytes([0x80 | length]) if length < 126 else b"\xfe" + struct.pack(">H", length)
        mask = os.urandom(4)
        self.send(header + mask + bytes(value ^ mask[i % 4] for i, value in enumerate(payload)))

    def command(self, ident, method, params=None, session=None):
        command = {"id": ident, "method": method, "params": params or {}}
        if session:
            command["sessionId"] = session
        self.frame(1, json.dumps(command).encode())

    def packet(self, deadline):
        message = bytearray()
        while time.monotonic() < deadline:
            first, second = self.read(2, deadline)
            length = second & 127
            if length == 126:
                length = struct.unpack(">H", self.read(2, deadline))[0]
            elif length == 127:
                length = struct.unpack(">Q", self.read(8, deadline))[0]
            payload = self.read(length, deadline)
            if first & 15 == 9:
                self.frame(10, payload)
                continue
            message.extend(payload)
            if first & 128:
                return bytes(message)
        raise TimeoutError("expected WebSocket message not received")

    def message(self, test, seconds=15):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            packet = self.packet(deadline)
            if packet.startswith(b"LCF1"):
                self.images.append(packet)
                continue
            decoded = json.loads(packet)
            if test(decoded):
                return decoded
        raise TimeoutError("expected CDP message not received")

    def image(self, seconds=15):
        if self.images:
            return self.images.pop(0)
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            packet = self.packet(deadline)
            if packet.startswith(b"LCF1"):
                return packet
        raise TimeoutError("expected enhanced frame not received")


class BridgeTests(unittest.TestCase):
    def test_usb_stop_releases_interface(self):
        stop = threading.Event()
        usb = SimpleNamespace(core=SimpleNamespace(USBError=OSError, USBTimeoutError=TimeoutError),
                              util=Mock())
        device = Mock()
        device.is_kernel_driver_active.return_value = False

        def read(*args, **kwargs):
            stop.set()
            raise TimeoutError()

        device.read.side_effect = read
        connected = Mock()
        lcnet.serve_usb(usb, device, None, None, stop=stop, on_connected=connected)
        usb.util.claim_interface.assert_called_once_with(device, 0)
        connected.assert_called_once_with()
        usb.util.dispose_resources.assert_called_once_with(device)
        device.write.assert_not_called()

    def setUp(self):
        self.profile = tempfile.TemporaryDirectory()
        self.addCleanup(self.profile.cleanup)
        self.network = lcnet.Network(shutil.which("chromium"), self.profile.name)
        self.protocol = lcnet.Protocol(self.network)
        self.client = Client(self.protocol)
        self.addCleanup(self.network.close)

    def test_protocol_and_resend(self):
        self.assertEqual(self.client.request(1), (0, b"\x01\x02\x7f\0\0\x01\0Laptop"))
        self.assertEqual(self.client.request(5), self.client.request(1))
        self.assertEqual(self.client.request(2), (0, b"\0\0\x06Laptop"))
        self.assertEqual(self.client.request(4), (0, b""))
        self.assertEqual(self.client.request(0x10, b"localhost"), (2, b""))
        self.assertEqual(self.client.request(3, b"Laptop\0"), (0, b""))
        self.assertEqual(self.client.request(0x10, b"localhost"), (0, b"\x7f\0\0\x01"))
        self.assertEqual(self.client.request(0x13, b"\x01\x00"), (5, b""))
        self.assertEqual(self.client.request(0xff), (1, b""))
        oversized = b"LCNT" + struct.pack("<BBI", 1, 0, 4097) + bytes(4097)
        self.assertEqual(list(self.protocol.feed(oversized)), [lcnet.Protocol.reply(7)])
        self.assertEqual(self.client.request(1)[0], 0)

    @unittest.skipUnless(shutil.which("chromium"), "Chromium not installed")
    def test_browser_discovery(self):
        self.assertEqual(self.client.request(lcnet.DISCOVER_BROWSER), (0, b"ws://127.0.0.1:9222/"))
        self.assertEqual(self.client.request(lcnet.DISCOVER_BROWSER, b"bad"), (lcnet.BAD_REQUEST, b""))
        self.assertEqual(self.client.request(lcnet.DISCOVER_BROWSER, handle=1), (lcnet.BAD_REQUEST, b""))
        self.network.advertise = False
        self.assertEqual(self.client.request(lcnet.DISCOVER_BROWSER), (lcnet.NOT_FOUND, b""))
        self.network.advertise = True
        self.network.chromium = None
        self.assertEqual(self.client.request(lcnet.DISCOVER_BROWSER), (lcnet.NOT_FOUND, b""))

    def test_malformed_host(self):
        for host in (b"a..b", b"x" * 64 + b".invalid"):
            self.assertEqual(self.client.request(0x11, b"\0\x50\0" + host), (4, b""))

    def test_emulator_recovers_from_usb_reset(self):
        request = b"LCNT" + struct.pack("<BBI", 1, 0, 0)
        packets = [(0, request), (-32, b""), (0, request)]
        controls, replies = [], []

        def emulate(server):
            with server.accept()[0] as peer, peer.makefile("rb") as stream:
                stream.read(40)
                peer.sendall(struct.pack(">HHI", 0x0111, 3, 0) + bytes(312))
                while len(header := stream.read(48)) == 48:
                    sequence, _, direction, endpoint, _, length = struct.unpack(">IIIIIi", header[4:28])
                    data = stream.read(length) if not direction else b""
                    status, payload = 0, b""
                    if endpoint == 0:
                        controls.append(header[41])
                        payload = b"\1" if direction else b""
                    elif not direction:
                        replies.append(data)
                    elif packets:
                        status, payload = packets.pop(0)
                    else:
                        return
                    peer.sendall(struct.pack(">IIIIIii", 3, sequence, 0, 0, 0, status, len(payload)) + bytes(20) + payload)

        with socket.socket() as server:
            server.bind(("127.0.0.1", 0))
            server.listen()
            server.settimeout(5)
            worker = threading.Thread(target=emulate, args=(server,))
            worker.start()
            device = lcnet.EmulatorDevice("127.0.0.1", server.getsockname()[1])
            with self.assertRaises(OSError):
                lcnet.serve_emulator(device, None)
            device.socket.close()
            worker.join(timeout=5)
        self.assertEqual(controls, [9, 5, 9])
        self.assertEqual(len(replies), 2)
        self.assertEqual(replies[0], replies[1])

    def test_tcp(self):
        with socket.socket() as server:
            server.bind(("127.0.0.1", 0))
            server.listen()
            server.settimeout(5)
            self.client.open("127.0.0.1", server.getsockname()[1])
            with server.accept()[0] as peer:
                peer.settimeout(5)
                self.assertEqual(self.client.request(0x13, b"\x01\0", self.client.handle), (0, b""))
                self.client.send(b"hello")
                self.assertEqual(peer.recv(5), b"hello")
                peer.sendall(b"world")
                self.assertEqual(self.client.read(5, time.monotonic() + 5), b"world")
            self.assertEqual(self.client.request(0x14, handle=self.client.handle), (0, b""))

    @unittest.skipUnless(shutil.which("openssl"), "OpenSSL not installed")
    def test_tls(self):
        with tempfile.TemporaryDirectory() as directory, socket.socket() as server:
            cert, key = directory + "/cert.pem", directory + "/key.pem"
            subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes",
                            "-keyout", key, "-out", cert, "-days", "1", "-subj", "/CN=localhost",
                            "-addext", "subjectAltName=DNS:localhost"], check=True,
                           stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            context.load_cert_chain(cert, key)
            server.bind(("127.0.0.1", 0))
            server.listen()
            server.settimeout(5)
            errors = []

            def echo():
                try:
                    with server.accept()[0] as peer:
                        peer.settimeout(5)
                        with context.wrap_socket(peer, server_side=True) as tls:
                            tls.sendall(tls.recv(16))
                except OSError as error:
                    errors.append(error)

            worker = threading.Thread(target=echo)
            worker.start()
            try:
                with patch.dict(os.environ, {"SSL_CERT_FILE": cert}):
                    self.client.open("localhost", server.getsockname()[1], secure=True)
                self.client.send(b"secure")
                self.assertEqual(self.client.read(6, time.monotonic() + 5), b"secure")
                self.assertEqual(self.client.request(0x14, handle=self.client.handle), (0, b""))
            finally:
                worker.join(timeout=6)
            self.assertFalse(worker.is_alive())
            self.assertEqual(errors, [])

    @unittest.skipUnless(shutil.which("chromium"), "Chromium not installed")
    def test_remote_gateway_over_generic_lcnt_socket(self):
        gateway = lcgateway.Gateway(shutil.which("chromium"), self.profile.name, token="secret")
        self.addCleanup(gateway.close)
        c = self.client
        c.open("127.0.0.1", gateway.port)
        c.upgrade("/librecalc?token=secret&timeout=3600000&launch=ignored")
        c.command(1, "LibreCalc.getCapabilities")
        self.assertTrue(c.message(lambda m: m.get("id") == 1)["result"]["delta"])
        c.command(2, "LibreCalc.openSession", {"private": True})
        self.assertEqual(c.message(lambda m: m.get("id") == 2)["result"]["version"], 1)
        self.assertEqual(c.request(0x14, handle=c.handle), (0, b""))

    @unittest.skipUnless(shutil.which("chromium"), "Chromium not installed")
    def test_enhanced_chromium_delta_and_tabs(self):
        c = self.client
        c.open("127.0.0.1", 9222)
        c.upgrade()
        def call(i, method, params=None, session=None):
            c.command(i, method, params, session)
            return c.message(lambda m: m.get("id") == i)["result"]
        self.assertTrue(call(1, "LibreCalc.getCapabilities")["delta"])
        call(2, "LibreCalc.openSession", {"private": True})
        targets = call(3, "Target.getTargets")["targetInfos"]
        target = next(t["targetId"] for t in targets if t["type"] == "page")
        session = call(4, "Target.attachToTarget", {"targetId": target, "flatten": True})["sessionId"]
        call(5, "Page.enable", session=session)
        call(6, "Emulation.setDeviceMetricsOverride", {"width": 320, "height": 216, "deviceScaleFactor": 2, "mobile": True}, session)
        c.command(7, "Page.navigate", {"url": "data:text/html,<meta name=viewport content='width=device-width'><body style='margin:0'><div id=p style='width:10px;height:10px;background:red'></div>"}, session)
        c.message(lambda m: m.get("method") == "Page.loadEventFired")
        call(8, "LibreCalc.configureStream", {"epoch": 1, "quality": "lossless", "supersampling": True}, session)
        full = c.image()
        _, epoch, seq, base, count = lcgateway.HEADER.unpack_from(full)
        self.assertEqual((epoch, base, count), (1, 0, 90))
        call(9, "LibreCalc.ackFrame", {"epoch": epoch, "sequence": seq}, session)
        call(10, "Runtime.evaluate", {"expression": "document.querySelector('#p').style.background='blue'"}, session)
        delta = c.image()
        _, epoch, seq, base, count = lcgateway.HEADER.unpack_from(delta)
        self.assertGreater(base, 0)
        self.assertLess(count, 10)
        self.assertLess(len(delta), len(full) / 2)
        call(11, "LibreCalc.ackFrame", {"epoch": epoch, "sequence": seq}, session)
        call(12, "LibreCalc.pauseStream", session=session)
        other = call(13, "Target.createTarget", {"url": "about:blank"})["targetId"]
        second = call(14, "Target.attachToTarget", {"targetId": other, "flatten": True})["sessionId"]
        self.assertNotEqual(session, second)
        call(15, "Target.closeTarget", {"targetId": other})

    @unittest.skipUnless(shutil.which("chromium"), "Chromium not installed")
    def test_native_chromium(self):
        c = self.client
        c.open("127.0.0.1", 9222)
        c.upgrade()
        c.command(1, "Target.setDiscoverTargets", {"discover": True})
        target = c.message(lambda m: m.get("method") == "Target.targetCreated" and m["params"]["targetInfo"]["type"] == "page")["params"]["targetInfo"]["targetId"]
        c.command(2, "Target.attachToTarget", {"targetId": target, "flatten": True})
        session = c.message(lambda m: m.get("id") == 2)["result"]["sessionId"]
        c.command(3, "Browser.getVersion")
        self.assertIn("Chrome", c.message(lambda m: m.get("id") == 3)["result"]["userAgent"])
        c.command(4, "Emulation.setDeviceMetricsOverride", {"width": 640, "height": 432, "deviceScaleFactor": 0.5, "mobile": False}, session)
        c.command(5, "Page.enable", session=session)
        c.command(6, "Page.startScreencast", {"format": "jpeg", "quality": 60, "maxWidth": 320, "maxHeight": 216}, session)
        c.command(7, "Page.navigate", {"url": "data:text/html,<input id='test' autofocus>"}, session)
        frame = c.message(lambda m: m.get("method") == "Page.screencastFrame")
        self.assertTrue(base64.b64decode(frame["params"]["data"]).startswith(b"\xff\xd8"))
        c.command(8, "Page.screencastFrameAck", {"sessionId": frame["params"]["sessionId"]}, session)
        c.command(9, "Runtime.evaluate", {"expression": "document.querySelector('#test').focus()"}, session)
        # Wait for navigation before typing; a screencast can initially show about:blank.
        c.message(lambda m: m.get("id") == 9)
        c.command(10, "Input.insertText", {"text": "LibreCalc"}, session)
        c.message(lambda m: m.get("id") == 10)
        c.command(11, "Runtime.evaluate", {"expression": "document.querySelector('#test').value", "returnByValue": True}, session)
        result = c.message(lambda m: m.get("id") == 11)
        self.assertEqual(result["result"]["result"]["value"], "LibreCalc")
        self.assertEqual(c.request(0x14, handle=c.handle), (0, b""))


class StreamTests(unittest.TestCase):
    def test_adaptive_settle_and_delta(self):
        stream = lcgateway.Stream()
        stream.reset(9, 'auto')
        white = Image.new('RGB', (320, 216), 'white')
        stream.update(white)
        start = time.monotonic()
        frame = stream.frame(start)
        self.assertEqual(lcgateway.PATCH.unpack_from(frame, lcgateway.HEADER.size)[4], lcgateway.JPEG)
        self.assertIsNone(stream.frame(start + .5))  # one frame in flight
        stream.ack(1)
        frame = stream.frame(start + .5)
        self.assertEqual(lcgateway.HEADER.unpack_from(frame)[3:], (0, 90))
        stream.ack(2)
        changed = white.copy()
        changed.putpixel((3, 4), (0, 0, 0))
        stream.update(changed)
        delta = stream.frame(time.monotonic())
        self.assertEqual(lcgateway.HEADER.unpack_from(delta)[3:], (2, 1))
        self.assertLess(len(delta), len(frame) / 2)

    def test_lossless_tiles_reconstruct_exact_rgb565(self):
        stream = lcgateway.Stream()
        stream.reset(2, 'lossless')
        image = Image.new('RGB', (320, 216), (255, 0, 0))
        output = bytearray(320 * 216 * 2)
        def apply(message):
            _, epoch, sequence, base, count = lcgateway.HEADER.unpack_from(message)
            offset = lcgateway.HEADER.size
            self.assertEqual(epoch, 2)
            for _ in range(count):
                x, y, w, h, codec, length = lcgateway.PATCH.unpack_from(message, offset)
                offset += lcgateway.PATCH.size
                data = message[offset:offset + length]; offset += length
                if codec == lcgateway.ZLIB: data = zlib.decompress(data)
                self.assertEqual(len(data), w * h * 2)
                for row in range(h):
                    start = ((y + row) * 320 + x) * 2
                    output[start:start + w * 2] = data[row * w * 2:(row + 1) * w * 2]
            self.assertEqual(offset, len(message))
            stream.ack(sequence)
            return base, count
        stream.update(image)
        self.assertEqual(apply(stream.frame(time.monotonic())), (0, 90))
        self.assertEqual(output[:2], b'\x00\xf8')
        changed = image.copy(); changed.putpixel((35, 25), (0, 255, 0))
        stream.update(changed)
        self.assertEqual(apply(stream.frame(time.monotonic())), (1, 1))
        self.assertEqual(bytes(output), lcgateway.rgb565(changed))
        stream.keyframe()
        self.assertEqual(apply(stream.frame(time.monotonic())), (0, 90))
        self.assertEqual(bytes(output), lcgateway.rgb565(changed))

    @unittest.skipUnless(shutil.which('chromium'), 'Chromium not installed')
    def test_profiles_and_token(self):
        class Page(BaseHTTPRequestHandler):
            def do_GET(self):
                self.send_response(200); self.end_headers(); self.wfile.write(b'<title>profile test</title>')
            def log_message(self, *args): pass
        server = ThreadingHTTPServer(('127.0.0.1', 0), Page)
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        with tempfile.TemporaryDirectory() as profile:
            gateway = lcgateway.Gateway(shutil.which('chromium'), profile, token='test-token')
            self.addCleanup(gateway.close)
            url = f'ws://127.0.0.1:{gateway.port}/librecalc'
            with self.assertRaises(InvalidStatus):
                with connect(url, proxy=None): pass
            def session(private, value=None):
                with connect(url + '?token=test-token', proxy=None, close_timeout=1) as ws:
                    ident = 0
                    def call(method, params=None, sid=None):
                        nonlocal ident
                        ident += 1
                        msg = {'id': ident, 'method': method, 'params': params or {}}
                        if sid: msg['sessionId'] = sid
                        ws.send(json.dumps(msg))
                        while True:
                            response = json.loads(ws.recv(timeout=15))
                            if response.get('id') == ident: return response['result']
                    call('LibreCalc.openSession', {'private': private})
                    targets = call('Target.getTargets')['targetInfos']
                    target = next(t['targetId'] for t in targets if t['type'] == 'page')
                    sid = call('Target.attachToTarget', {'targetId': target, 'flatten': True})['sessionId']
                    call('Page.enable', sid=sid)
                    call('Page.navigate', {'url': f'http://127.0.0.1:{server.server_port}/'}, sid)
                    for _ in range(25):
                        result = call('Runtime.evaluate', {'expression': 'document.title', 'returnByValue': True}, sid)
                        if result['result'].get('value') == 'profile test': break
                        time.sleep(.1)
                    if value: call('Runtime.evaluate', {'expression': f'document.cookie="session={value}; Max-Age=3600; Path=/"'}, sid)
                    result = call('Runtime.evaluate', {'expression': 'document.cookie', 'returnByValue': True}, sid)['result']['value']
                # The gateway closes Chromium before allowing the profile to be reopened.
                self.assertTrue(gateway.lock.acquire(timeout=10)); gateway.lock.release()
                return result
            self.assertIn('session=normal', session(False, 'normal'))
            self.assertIn('session=normal', session(False))
            self.assertNotIn('session=normal', session(True))
            self.assertIn('session=private', session(True, 'private'))
            self.assertNotIn('session=private', session(True))
            with connect(url + '?token=test-token', proxy=None, close_timeout=1) as ws:
                ws.send(json.dumps({'id': 1, 'method': 'LibreCalc.clearProfile'}))
                self.assertIn('result', json.loads(ws.recv(timeout=15)))
            self.assertTrue(gateway.lock.acquire(timeout=10)); gateway.lock.release()
            self.assertNotIn('session=normal', session(False))
            gateway.close()


if __name__ == "__main__":
    unittest.main()
