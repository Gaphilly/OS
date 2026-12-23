#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Compare full JPEG/PNG frames and acknowledged gateway deltas on localized motion."""
import argparse
import io
import shutil
import tempfile
import statistics
import time
from PIL import Image, ImageDraw
from lcgateway import Stream, HEADER, WIDTH, HEIGHT
from lcnet import Network, Protocol
from test_lcnet import Client


def encode(image, mode):
    out = io.BytesIO()
    image.save(out, mode, **({'quality': 85} if mode == 'JPEG' else {}))
    return out.getvalue()


def synthetic():
    # A deterministic, detailed background with a small moving UI element.
    background = Image.new('RGB', (WIDTH, HEIGHT))
    background.putdata([((x * 7 + y * 11) % 256, (x * 13 + y * 3) % 256, (x ^ y) % 256)
                        for y in range(HEIGHT) for x in range(WIDTH)])
    sizes = {'JPEG85': [], 'PNG': [], 'Delta': []}
    durations = {name: [] for name in sizes}
    stream = Stream(); stream.reset(1, 'lossless')
    for index in range(61):
        frame = background.copy()
        x = 4 + index * 4
        ImageDraw.Draw(frame).rectangle((x, 60, x + 12, 72), fill='white')
        for name, codec in [('JPEG85', 'JPEG'), ('PNG', 'PNG')]:
            start = time.perf_counter(); encoded = encode(frame, codec)
            durations[name].append((time.perf_counter() - start) * 1000); sizes[name].append(len(encoded))
        start = time.perf_counter(); stream.update(frame); encoded = stream.frame(time.monotonic())
        durations['Delta'].append((time.perf_counter() - start) * 1000)
        sizes['Delta'].append(len(encoded)); stream.ack(HEADER.unpack_from(encoded)[2])
    for name in sizes:
        measured = sizes[name][1:]
        print(f'{name:7} median {statistics.median(measured):8.0f} B, mean {statistics.mean(measured):8.0f} B, encode median {statistics.median(durations[name][1:]):6.2f} ms')
    reduction = 1 - sum(sizes['Delta'][1:]) / sum(sizes['PNG'][1:])
    print(f'Lossless delta transfer reduction vs full PNG: {reduction:.1%}')
    print('Synthetic gateway-side encoding benchmark; excludes USB and calculator rendering latency.')
    assert reduction >= .5


def chromium_round_trip():
    executable = shutil.which('chromium')
    if not executable:
        raise RuntimeError('Chromium is required for --live')
    html = "data:text/html,<meta name=viewport content='width=device-width'><body style='margin:0;background:repeating-linear-gradient(45deg,gray,white 10px,black 20px)'><div id=p style='position:absolute;top:50px;left:5px;width:14px;height:14px;background:red'></div>"
    for enhanced in (False, True):
        with tempfile.TemporaryDirectory() as profile:
            network = Network(executable, profile)
            try:
                c = Client(Protocol(network)); c.open('127.0.0.1', 9222); c.upgrade()
                ident = 0
                def call(method, params=None, session=None):
                    nonlocal ident
                    ident += 1
                    c.command(ident, method, params, session)
                    return c.message(lambda m: m.get('id') == ident)['result']
                if enhanced:
                    call('LibreCalc.getCapabilities')
                    call('LibreCalc.openSession', {'private': True})
                target = next(t['targetId'] for t in call('Target.getTargets')['targetInfos'] if t['type'] == 'page')
                session = call('Target.attachToTarget', {'targetId': target, 'flatten': True})['sessionId']
                call('Page.enable', session=session)
                call('Emulation.setDeviceMetricsOverride', {'width': 320, 'height': 216, 'deviceScaleFactor': 1, 'mobile': True}, session)
                ident += 1
                c.command(ident, 'Page.navigate', {'url': html}, session)
                c.message(lambda m: m.get('method') == 'Page.loadEventFired')
                if enhanced:
                    call('LibreCalc.configureStream', {'epoch': 1, 'quality': 'lossless', 'supersampling': False}, session)
                else:
                    call('Page.startScreencast', {'format': 'png', 'maxWidth': 320, 'maxHeight': 216}, session)
                    ident += 1
                    c.command(ident, 'Runtime.evaluate', {'expression': "document.querySelector('#p').style.left='6px'"}, session)
                def receive():
                    nonlocal ident
                    if enhanced:
                        packet = c.image(); _, epoch, seq, _, _ = HEADER.unpack_from(packet)
                        ident += 1; c.command(ident, 'LibreCalc.ackFrame', {'epoch': epoch, 'sequence': seq}, session)
                        return len(packet)
                    event = c.message(lambda m: m.get('method') == 'Page.screencastFrame')
                    ident += 1; c.command(ident, 'Page.screencastFrameAck', {'sessionId': event['params']['sessionId']}, session)
                    return len(event['params']['data'])
                receive()
                times, sizes = [], []
                for step in range(15):
                    ident += 1
                    start = time.perf_counter()
                    c.command(ident, 'Runtime.evaluate', {'expression': f"document.querySelector('#p').style.left='{10 + step*5}px'"}, session)
                    sizes.append(receive()); times.append((time.perf_counter()-start)*1000)
                times.sort()
                print(f'{"Enhanced" if enhanced else "CDP PNG":9} median payload {statistics.median(sizes):.0f} B; median input to frame {statistics.median(times):.1f} ms; p95 {times[-1]:.1f} ms')
            finally:
                network.close()
    print('Real Chromium and LCNT loopback; excludes physical USB and LCD decoding.')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--live', action='store_true', help='also benchmark a real Chromium round trip over LCNT')
    args = parser.parse_args()
    synthetic()
    if args.live:
        chromium_round_trip()


if __name__ == '__main__':
    main()
