# SPDX-License-Identifier: GPL-3.0-only
"""Chromium CDP gateway and bounded, acknowledged LibreCalc image stream."""
import base64
from array import array
import hmac
import io
import json
import logging
import os
import shutil
import signal
import sys
from pathlib import Path
import struct
import subprocess
import tempfile
import threading
import time
from urllib.parse import parse_qs, urlsplit
import zlib

from PIL import Image, ImageChops
from websockets.exceptions import ConnectionClosed
from websockets.sync.client import connect
from websockets.sync.server import serve

WIDTH, HEIGHT = 320, 216
TILE_W, TILE_H = 32, 24
MAX_MESSAGE = 192 * 1024
HEADER = struct.Struct('<4sIIIH')  # magic, epoch, sequence, base, patch count
PATCH = struct.Struct('<HHHHBI')  # x, y, width, height, codec, size
RAW, ZLIB, JPEG = 0, 1, 2
LOG = logging.getLogger('lcgateway')
CAPABILITIES = {'version': 1, 'delta': True, 'supersampling': True, 'profiles': True}


def default_profile():
    if os.name == 'nt':
        return Path(os.environ.get('LOCALAPPDATA', Path.home())) / 'LibreCalc' / 'chromium'
    if sys.platform == 'darwin':
        return Path.home() / 'Library/Application Support/LibreCalc/chromium'
    return Path(os.environ.get('XDG_DATA_HOME', Path.home() / '.local/share')) / 'librecalc/chromium'


class Chromium:
    def __init__(self, executable, profile=None):
        self.temporary = tempfile.TemporaryDirectory(prefix='lcnet-chromium-') if profile is None else None
        self.profile = Path(self.temporary.name if self.temporary else profile).resolve()
        self.profile.mkdir(parents=True, exist_ok=True, mode=0o700)
        marker = self.profile / '.librecalc-profile'
        if not self.temporary and not marker.exists():
            if any(self.profile.iterdir()):
                raise OSError('choose an empty, dedicated LibreCalc profile directory')
            marker.touch(mode=0o600)
        self.process = None
        port_file = self.profile / 'DevToolsActivePort'
        # A dedicated profile is single-owner. Chromium itself enforces its profile lock.
        started = time.time_ns()
        try:
            self.process = subprocess.Popen([
                executable, '--headless', '--remote-debugging-port=0', '--remote-debugging-address=127.0.0.1',
                f'--user-data-dir={self.profile}', '--window-size=320,216',
                '--no-first-run', '--no-default-browser-check', 'about:blank',
            ], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=os.name != "nt")
            deadline = time.monotonic() + 12
            while time.monotonic() < deadline and self.process.poll() is None:
                try:
                    if port_file.stat().st_mtime_ns < started:
                        raise OSError('stale DevTools port')
                    port, path = port_file.read_text().splitlines()[:2]
                    self.port, self.path = int(port), path
                    return
                except (OSError, ValueError):
                    time.sleep(.05)
            raise OSError('Chromium startup failed; check that its dedicated profile is not in use')
        except BaseException:
            self.close()
            raise

    def close(self):
        if self.process is not None and self.process.poll() is None:
            if hasattr(self, 'port'):
                try:
                    with connect(f'ws://127.0.0.1:{self.port}{self.path}', proxy=None,
                                 open_timeout=1, close_timeout=1) as control:
                        control.send('{"id":1,"method":"Browser.close"}')
                    self.process.wait(timeout=3)
                except (OSError, ConnectionClosed, subprocess.TimeoutExpired):
                    pass
            if self.process.poll() is None:
                self.process.terminate()
                try:
                    self.process.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    self.process.kill()
                    self.process.wait()
        if self.temporary:
            # Chrome's helper processes can briefly finish writes after its main process exits.
            for attempt in range(5):
                try:
                    self.temporary.cleanup()
                    break
                except OSError:
                    if attempt == 4:
                        LOG.warning('temporary Chromium profile cleanup failed: %s', self.profile)
                    else:
                        if self.process is not None and os.name != 'nt':
                            try:
                                os.killpg(self.process.pid, signal.SIGTERM)
                            except ProcessLookupError:
                                pass
                        time.sleep(.2)


def normalized_image(data):
    with Image.open(io.BytesIO(data)) as image:
        image = image.convert('RGB')
        if image.size != (WIDTH, HEIGHT):
            image = image.resize((WIDTH, HEIGHT), Image.Resampling.LANCZOS)
        return image


def rgb565(image):
    rgb = image.tobytes()
    pixels = array('H', ((r & 0xf8) << 8 | (g & 0xfc) << 3 | b >> 3
                         for r, g, b in zip(rgb[::3], rgb[1::3], rgb[2::3])))
    if sys.byteorder != 'little':
        pixels.byteswap()
    return pixels.tobytes()


def tile(data, x, y):
    return b''.join(data[(row * WIDTH + x) * 2:(row * WIDTH + x + TILE_W) * 2]
                    for row in range(y, y + TILE_H))


def changed_bounds(current, previous):
    """Pixel bounding box within a changed tile; leave unchanged borders untouched."""
    left, top, right, bottom = TILE_W, TILE_H, 0, 0
    stride = TILE_W * 2
    for y in range(TILE_H):
        start = y * stride
        row, old = current[start:start + stride], previous[start:start + stride]
        if row == old:
            continue
        top, bottom = min(top, y), y + 1
        for x in range(TILE_W):
            at = x * 2
            if row[at:at + 2] != old[at:at + 2]:
                left, right = min(left, x), max(right, x + 1)
    return left, top, right, bottom


def lossless_patches(current, baseline):
    patches = []
    for y in range(0, HEIGHT, TILE_H):
        for x in range(0, WIDTH, TILE_W):
            raw = tile(current, x, y)
            left, top, right, bottom = 0, 0, TILE_W, TILE_H
            if baseline is not None:
                previous = tile(baseline, x, y)
                if raw == previous:
                    continue
                left, top, right, bottom = changed_bounds(raw, previous)
                raw = b''.join(raw[(row * TILE_W + left) * 2:(row * TILE_W + right) * 2]
                               for row in range(top, bottom))
            compressed = zlib.compress(raw, level=3)
            codec, payload = (ZLIB, compressed) if len(compressed) < len(raw) else (RAW, raw)
            patches.append(PATCH.pack(x + left, y + top, right - left, bottom - top, codec, len(payload)) + payload)
    return patches


class Stream:
    """Keep only the latest source frame and the last acknowledged baseline."""
    def __init__(self):
        self.reset(0, 'auto')

    def reset(self, epoch, quality):
        self.epoch, self.quality = epoch, quality
        self.sequence = 0
        self.acknowledged = 0
        self.baseline = None
        self.pending = None
        self.latest = None
        self.last_input = 0.0
        self.last_change = 0.0
        self.lossy = False
        self.last_sent = None

    def update(self, image):
        if self.latest is None:
            current = rgb565(image)
        else:
            previous, old = self.latest
            bounds = ImageChops.difference(previous, image).getbbox()
            if bounds is None:
                return
            left, top, right, bottom = bounds
            stride = (right - left) * 2
            if bounds == (0, 0, WIDTH, HEIGHT):
                current = rgb565(image)
            else:
                # Requantize only changed pixels. Pillow finds the bounds in native code.
                changed = rgb565(image.crop(bounds))
                current = bytearray(old)
                for row in range(top, bottom):
                    start = (row * WIDTH + left) * 2
                    offset = (row - top) * stride
                    current[start:start + stride] = changed[offset:offset + stride]
                current = bytes(current)
        if self.latest is None or current != self.latest[1]:
            self.last_change = time.monotonic()
            self.latest = (image, current)

    def ack(self, sequence):
        if self.pending and sequence == self.pending[0]:
            self.acknowledged, self.baseline, self.lossy = self.pending[:3]
            self.pending = None

    def keyframe(self):
        self.baseline = None
        self.last_sent = None
        self.pending = None
        self.acknowledged = 0
        self.lossy = False

    def frame(self, now):
        if self.latest is None or self.pending is not None:
            return None
        image, current = self.latest
        active = now - max(self.last_input, self.last_change) < .25
        if self.last_sent == current and (self.quality != 'auto' or not self.lossy or active):
            return None
        patches = lossless_patches(current, self.baseline if not self.lossy else None)
        manual = {'fast': 60, 'balanced': 85, 'sharp': 100}
        jpeg = self.quality in manual or (self.quality == 'auto' and active and len(patches) >= 36)
        if jpeg:
            output = io.BytesIO()
            image.save(output, format='JPEG', quality=manual.get(self.quality, 60))
            data = output.getvalue()
            patches = [PATCH.pack(0, 0, WIDTH, HEIGHT, JPEG, len(data)) + data]
            base, baseline = 0, None
        else:
            base = self.acknowledged if self.baseline is not None and not self.lossy else 0
            baseline = current
        self.sequence += 1
        payload = HEADER.pack(b'LCF1', self.epoch, self.sequence, base, len(patches)) + b''.join(patches)
        if len(payload) > MAX_MESSAGE:
            patches = lossless_patches(current, None)
            payload = HEADER.pack(b'LCF1', self.epoch, self.sequence, 0, len(patches)) + b''.join(patches)
            jpeg, baseline = False, current
        self.pending = (self.sequence, baseline, jpeg, now)
        self.last_sent = current
        return payload


class Session:
    def __init__(self, downstream, executable, profile):
        self.downstream, self.executable, self.profile = downstream, executable, profile
        self.chrome = self.upstream = self.upstream_context = None
        self.stream = Stream()
        self.active = None
        self.internal = 1_000_000_000
        self.internal_ids = {}
        self.enhanced = False
        self.private = False
        self.clear_requested = False
        self.done = False
        self.capture_due = None
        self.capture_version = 0

    def send(self, message):
        self.downstream.send(json.dumps(message, separators=(',', ':')))

    def response(self, command, result=None, error=None):
        message = {'id': command['id']}
        message['error' if error else 'result'] = {'code': -32000, 'message': error} if error else (result or {})
        self.send(message)

    def start(self, private):
        if self.upstream is not None:
            return
        self.private = private
        self.chrome = Chromium(self.executable, None if private else self.profile)
        self.upstream_context = connect(f'ws://127.0.0.1:{self.chrome.port}{self.chrome.path}', compression=None,
                                proxy=None, max_size=8 * 1024 * 1024, ping_interval=None, close_timeout=1)
        self.upstream = self.upstream_context.__enter__()

    def internal_call(self, method, params=None, session=None):
        self.internal += 1
        command = {'id': self.internal, 'method': method, 'params': params or {}}
        if session:
            command['sessionId'] = session
        self.internal_ids[self.internal] = (method, session, self.stream.epoch, self.capture_version)
        self.upstream.send(json.dumps(command))

    def command(self, message):
        command = json.loads(message)
        method = command.get('method', '')
        params = command.get('params', {})
        if method == 'LibreCalc.getCapabilities':
            self.response(command, CAPABILITIES)
            return
        if method == 'LibreCalc.openSession':
            self.start(bool(params.get('private')))
            self.response(command, CAPABILITIES)
            return
        if method == 'LibreCalc.clearProfile':
            self.clear_requested = not self.private
            self.done = True
            self.response(command)
            return
        self.start(False)
        if method == 'LibreCalc.configureStream':
            session = command.get('sessionId')
            epoch, quality = params.get('epoch'), params.get('quality')
            if not isinstance(session, str) or not session or type(epoch) is not int or not 0 < epoch <= 0xffffffff or quality not in ('auto', 'fast', 'balanced', 'sharp', 'lossless'):
                self.response(command, error='invalid stream configuration')
                return
            self.enhanced = True
            if self.active:
                self.internal_call('Page.stopScreencast', session=self.active)
            self.active = session
            self.capture_due = None
            self.capture_version += 1
            self.stream.reset(epoch, quality)
            scale = 2 if params.get('supersampling') else 1
            self.internal_call('Page.startScreencast', {'format': 'png', 'maxWidth': WIDTH * scale, 'maxHeight': HEIGHT * scale}, session)
            self.internal_call('Page.captureScreenshot', {'format': 'png'}, session)
            self.response(command)
        elif method == 'LibreCalc.pauseStream':
            if self.active:
                self.internal_call('Page.stopScreencast', session=self.active)
            self.active = None
            self.capture_due = None
            self.response(command)
        elif method == 'LibreCalc.ackFrame':
            if params.get('epoch') == self.stream.epoch:
                self.stream.ack(params.get('sequence'))
            self.response(command)
        elif method == 'LibreCalc.requestKeyframe':
            if params.get('epoch') == self.stream.epoch:
                self.stream.keyframe()
            self.response(command)
        else:
            if method.startswith('Input.') or method in ('Page.navigate', 'Page.reload', 'Emulation.setDeviceMetricsOverride', 'Runtime.evaluate'):
                now = time.monotonic()
                if method != 'Runtime.evaluate':
                    self.stream.last_input = now
                if self.active and command.get('sessionId') == self.active:
                    self.capture_due = now + .2
                    self.capture_version += 1
            self.upstream.send(message)

    def upstream_message(self, message):
        event = json.loads(message)
        if event.get('id') in self.internal_ids:
            method, session, epoch, version = self.internal_ids.pop(event['id'])
            if method == 'Page.captureScreenshot' and self.active == session and self.stream.epoch == epoch and self.capture_version == version and event.get('result', {}).get('data'):
                self.stream.update(normalized_image(base64.b64decode(event['result']['data'])))
            return
        if self.enhanced and event.get('method') == 'Page.screencastFrame':
            params = event['params']
            session = event.get('sessionId')
            self.internal_call('Page.screencastFrameAck', {'sessionId': params['sessionId']}, session)
            if self.active == session:
                previous = self.stream.latest
                self.stream.update(normalized_image(base64.b64decode(params['data'])))
                if self.stream.latest is not previous:
                    self.capture_due = None
                    self.capture_version += 1
            return
        self.downstream.send(message)

    def run(self):
        try:
            while not self.done:
                try:
                    self.command(self.downstream.recv(timeout=.01))
                except TimeoutError:
                    pass
                if self.upstream:
                    for _ in range(16):
                        try:
                            self.upstream_message(self.upstream.recv(timeout=0))
                        except TimeoutError:
                            break
                if self.active:
                    now = time.monotonic()
                    # Some compositor updates don't produce a screencast event. A single
                    # debounced snapshot after input keeps static pages responsive too.
                    if self.capture_due is not None and now >= self.capture_due:
                        self.capture_due = None
                        self.internal_call('Page.captureScreenshot', {'format': 'png'}, self.active)
                    if self.stream.pending and now - self.stream.pending[3] > 30:
                        self.downstream.close(1011, 'Frame acknowledgement timed out')
                        break
                    frame = self.stream.frame(now)
                    if frame:
                        self.downstream.send(frame)
                        LOG.debug("frame %d, %d bytes, %d patches", self.stream.sequence, len(frame), HEADER.unpack_from(frame)[4])
        except ConnectionClosed:
            pass
        finally:
            if self.upstream:
                try:
                    self.internal_call('Browser.close')
                    self.upstream_context.__exit__(None, None, None)
                except (ConnectionClosed, OSError):
                    pass
            if self.chrome:
                try:
                    self.chrome.process.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    pass
                self.chrome.close()
            if self.clear_requested:
                profile = Path(self.profile).resolve()
                if (profile / '.librecalc-profile').is_file():
                    shutil.rmtree(profile)


class Gateway:
    def __init__(self, executable, profile, host='127.0.0.1', port=0, token=None):
        if host not in ('127.0.0.1', '::1', 'localhost') and not token:
            raise ValueError('a token is required when listening beyond loopback')
        self.lock = threading.Lock()
        self.connection = None
        self.executable, self.profile = executable, profile

        def authenticate(connection, request):
            if token:
                supplied = parse_qs(urlsplit(request.path).query).get('token', [''])[0]
                if not hmac.compare_digest(token.encode(), supplied.encode()):
                    return connection.respond(401, 'Invalid gateway token')

        self.server = serve(self.handle, host, port, process_request=authenticate, compression=None,
                            ping_interval=None, close_timeout=1, max_size=192 * 1024)
        self.port = self.server.socket.getsockname()[1]
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()

    def handle(self, connection):
        if not self.lock.acquire(blocking=False):
            connection.close(1013, 'LibreCalc profile already in use')
            return
        self.connection = connection
        try:
            Session(connection, self.executable, self.profile).run()
        except (OSError, ValueError, KeyError) as error:
            LOG.warning('gateway session failed: %s', error)
            connection.close(1011, 'Gateway session failed')
        finally:
            self.connection = None
            self.lock.release()

    def close(self):
        if self.connection:
            self.connection.close()
        self.server.shutdown()
        self.thread.join(timeout=3)
        if self.lock.acquire(timeout=8):
            self.lock.release()
