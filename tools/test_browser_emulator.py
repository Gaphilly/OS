#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Headless Browser smoke test using real firmware, USB/IP and local Chromium.

Seeds only an isolated external-flash fixture with a start URL and optional manual server.
No physical USB device, Internet connection or existing browser profile is used.
"""
import argparse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import os
from pathlib import Path
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import zlib
from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
STORAGE_OFFSET = 0x3c0000


def fixture(path, url, host=None):
    image = bytearray(b'\xff' * (8 * 1024 * 1024))
    log = bytearray(b'LCST' + struct.pack('<I', 1))
    title = b'LibreCalc emulator test'
    encoded = url.encode()
    records = [(b'browser/quality', b'\x04'),
                       (b'browser/history_index', struct.pack('<I', 1)),
                       (b'browser/history/000', bytes([len(title)]) + struct.pack('<H', len(encoded)) + title + encoded)]
    if host is not None:
        records.append((b'browser/host', host.encode()))
    for key, value in records:
        header = struct.pack('<BBH', len(key), 0, len(value))
        log.extend(header + struct.pack('<I', zlib.crc32(header + key + value) ^ 0xffffffff) + key + value)
    image[STORAGE_OFFSET:STORAGE_OFFSET + len(log)] = log
    path.write_bytes(image)


class Page(BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.send_header('Content-Type', 'text/html')
        self.end_headers()
        if self.path.startswith('/second'):
            self.wfile.write(b"""<meta name=viewport content='width=device-width'><title>Second tab</title><body style='margin:0;height:2000px;background:#c0b020' onscroll="document.body.style.background='#c06020'"><h1>Second tab</h1>""")
        else:
            self.wfile.write(b"""<meta name=viewport content='width=device-width'><title>LibreCalc test</title><body style='margin:0;background:#20a060;color:white'><h1>LibreCalc USB/IP</h1><p>Gateway rendering test</p><form action='/second' target='_blank'><input name=q style='position:absolute;left:100px;top:85px;width:120px;height:28px' oninput="document.body.style.background='#2050b0'"></form>""")

    def log_message(self, *args): pass


def available_port():
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        return sock.getsockname()[1]


def stop(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--emulator', type=Path, default=ROOT/'N120-Emulator/target/dist/numworks-linux-x86_64')
    parser.add_argument('--firmware', type=Path, default=ROOT/'build/librecalc.dfu')
    parser.add_argument('--output', type=Path, help='optional directory for final screenshot and logs')
    parser.add_argument('--interactive', action='store_true', help='also exercise mouse input, typing, scrolling and tabs')
    parser.add_argument('--menus', action='store_true', help='capture bookmark, history and performance overlay screens')
    parser.add_argument('--direct', action='store_true', help='test standard CDP fallback against bare local Chromium')
    args = parser.parse_args()
    if not args.emulator.is_file() or not args.firmware.is_file():
        parser.error('build the N120 emulator and LibreCalc first')
    server = ThreadingHTTPServer(('127.0.0.1', 0), Page)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    chrome = None
    try:
        with tempfile.TemporaryDirectory(prefix='lcnet-emulator-') as directory:
            path = Path(directory)
            host = None
            if args.direct:
                from lcgateway import Chromium
                from lcnet import chromium_executable
                chrome = Chromium(chromium_executable())
                host = f'ws://127.0.0.1:{chrome.port}{chrome.path}'
            fixture(path/'external.bin', f'http://127.0.0.1:{server.server_port}/', host)
            port = available_port()
            snapshot = path/'lcd.png'
            keys = '4 7 7 2 2 2 3 3 4'
            if args.interactive:
                keys += ' 7' * 12 + ' 4 42 7 52' + ' 7' * 6 + ' 12 2' + ' 7' * 3 + ' 16 2 2 2 4 7 4 7 4'
            elif args.menus:
                keys += ' 7' * 12 + ' 16 2 2 2 2 4 4 7 7 5 7 16 2 2 2 2 2 4 7 7 5 7 16 2 2 2 2 2 2 2 2 4 4 7 7'

            env = dict(os.environ, N120_USBIP_KEYBOARD='revised', N120_USBIP_SPEED='1',
                       N120_USBIP_KEYS=keys, N120_USBIP_SNAPSHOT=str(snapshot))
            with (path/'emulator.log').open('wb') as emulator_log, (path/'bridge.log').open('wb') as bridge_log:
                emulator = subprocess.Popen(['timeout', '85' if args.interactive or args.menus else '60', str(args.emulator.resolve()), '--usbip-serve',
                                             str(args.firmware.resolve()), str(path/'external.bin'), str(port)],
                                            env=env, stdout=emulator_log, stderr=subprocess.STDOUT)
                bridge_args = [sys.executable, str(ROOT/'tools/lcnet.py'), '--emulator', '--port', str(port),
                               '--profile', str(path/'profile'), '--verbose']
                if args.direct:
                    # Simulate an adapter without discovery, so the saved address is used.
                    bridge_args.append('--no-discovery')
                bridge = subprocess.Popen(bridge_args, stdout=bridge_log, stderr=subprocess.STDOUT)
                success = False
                expected = ['green', 'blue', 'yellow', 'orange', 'blue'] if args.interactive else ['green']
                seen = []
                try:
                    started = time.monotonic()
                    deadline = started + (78 if args.interactive or args.menus else 48)
                    captures = {29: 'bookmarks', 40: 'history', 55: 'performance-overlay'} if args.menus else {}
                    captured = set()
                    while time.monotonic() < deadline and emulator.poll() is None and bridge.poll() is None:
                        try:
                            with Image.open(snapshot) as screen:
                                r, g, b = screen.convert('RGB').getpixel((220, 180))
                                color = None
                                if g > 120 and r < 65 and 55 < b < 135: color = 'green'
                                elif b > 135 and r < 65 and 50 < g < 115: color = 'blue'
                                elif r > 140 and g > 125 and b < 65: color = 'yellow'
                                elif r > 140 and 65 < g < 135 and b < 65: color = 'orange'
                                for second, name in captures.items():
                                    if second not in captured and time.monotonic() - started >= second:
                                        captured.add(second)
                                        if args.output:
                                            args.output.mkdir(parents=True, exist_ok=True)
                                            screen.save(args.output / f'{name}.png')
                                if len(seen) < len(expected) and color == expected[len(seen)]:
                                    seen.append(color)
                                    print(f'Observed {color} ({len(seen)}/{len(expected)})', flush=True)
                                    if args.output:
                                        args.output.mkdir(parents=True, exist_ok=True)
                                        screen.save(args.output / f'{len(seen)}-{color}.png')
                                if len(seen) == len(expected) and len(captured) == len(captures) and color == expected[-1]:
                                    success = True
                                    break
                        except (OSError, ValueError):
                            pass
                        time.sleep(.5)
                finally:
                    stop(bridge)
                    stop(emulator)
                if args.output:
                    import shutil
                    args.output.mkdir(parents=True, exist_ok=True)
                    for name in ['lcd.png', 'emulator.log', 'bridge.log']:
                        if (path/name).exists(): shutil.copy2(path/name, args.output/name)
                if not success:
                    print((path/'emulator.log').read_text(errors='replace')[-2000:])
                    print((path/'bridge.log').read_text(errors='replace')[-2000:])
                    raise SystemExit(f'browser smoke test incomplete: observed {seen}, expected {expected}')
                print('Browser rendered the local test page through emulator USB/IP and ' + ('standard CDP' if args.direct else 'Chromium gateway'))
    finally:
        if chrome:
            chrome.close()
        server.shutdown()
        server.server_close()


if __name__ == '__main__':
    main()
