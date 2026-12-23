# LibreCalc

LibreCalc is an experimental, independent operating system project for the
NumWorks N0120 calculator.

## Documentation
Tutorials, how-to guides and reference material are available at [librecalc.nl](https://librecalc.nl/).
The docs are [open-source](https://github.com/LibreCalc-org/Docs) too, so contributions are welcome!

## Installation
You need an exploit like [Slothax](https://slothax.librecalc.nl) or [Librehax](https://librehax.librecalc.nl/) to unlock the stock bootloader and overwrite it with LibreCalc.

If you want to install LibreCalc using SWD, check https://blog.ayabusa.dev/2025/11/07/lets-create-an-os-for-the-numworks-a-different-approach-part-2/

## Workspace
- `bootloader/` is the bootloader that lives in the internal flash. Its goal is to boot the kernel from external flash, and to provide a DFU interface for flashing.
- `kernel/` is the kernel that lives in the external flash. It is responsible for providing safe access to the hardware for the userspace.
- `hardware/` is the shared hardware library.

## Requirements

- Rustup
- GNU Make
- Python 3
- GNU ARM Embedded Toolchain (arm-none-eabi)

## Build

```sh
make all
```

This creates:

- `build/librecalc-bootloader.dfu`, containing the bootloader and its matching Epsilon call table.
- `build/librecalc-firmware.dfu`, with the kernel, shared Graphite UI and translations, and bundled apps packed in order.
- `build/librecalc.dfu`, containing the bootloader, call table, and packed firmware, and `build/librecalc-firmware.dfu`, containing only the packed firmware.

Build only the bootloader with `make bootloader`, or builtin apps + the kernel with `make kernel`.

Run the unit tests on your computer with `make test`. `make clean` removes `build/` and Cargo's
`target/`.

Use `build/librecalc-bootloader.dfu` to update the bootloader and call table together
while keeping the external firmware.

The bootloader's DFU menu entry writes only external flash (`0x90000000`), so use it for
`build/librecalc-firmware.dfu`. To write internal flash, hold 6 while resetting the calculator:
the LED turns blue and the STM32 ROM DFU bootloader starts. Flash
`build/librecalc-bootloader.dfu` from there.

## Web browser

LibreCalc's Browser displays Chromium-rendered web pages. Connect a laptop directly over USB
or use an ESP32-S3 Wi-Fi adapter with a reachable Chromium server. The USB bridge can render
pages locally with installed Chromium and has shown noticeably lower latency in practical use.
A cross-platform desktop UI provides start/stop controls and connection diagnostics.

See the [browser guide](docs/browser.md) for both installation methods, server setup, controls,
image quality settings and troubleshooting.

## External apps (NWA)

LibreCalc runs NumWorks external apps (`.nwa`). `tools/lcnwa.py` links them with LibreCalc's EADK
runtime (`build/eadk.a`, from `kernel/eadk` via `make all` or `make eadk`). Apps go either into
the space between the firmware and storage (slot A, about 2 MiB) or into slot B, which holds up
to 4 MiB of apps but no second firmware. The bootloader then shows slot B as `(LC Apps)`.

To install over USB, open Home on the calculator and run:

```sh
python3 tools/lcnwa.py install game.nwa              # or game.nwa=data.bin, for external data
python3 tools/lcnwa.py list
python3 tools/lcnwa.py delete Game
```

The calculator asks where to put the app, offering slot A first unless `--slot-b` is given,
and warns before an install erases a firmware in slot B. It also asks before deleting an app.
To delete an app on the calculator itself, select its tile in Home and press Backspace.
`lcnwa.py` talks to the calculator like `tools/lcpy.py`: it needs pyusb and libusb, or the
emulator's USB/IP server with `--emulator`.

`lcnwa.py build game.nwa -o game.lca` links an app once into an `.lca` file, which installs at
any address with `lcnwa.py install game.lca`, without a linker or the firmware it runs on.

The bootloader's DFU mode works too, but it replaces every app in the slot:

```sh
python3 tools/lcnwa.py dfu game.nwa other.nwa -o apps.dfu [--slot-b]
dfu-util -a 0 -D apps.dfu
```

A running app gets 192 KiB of RAM and a 32 KiB stack, and HOME leaves it. Apps that save
files through the community storage helper (numworks-extapp-storage), which reads Epsilon's
memory, find a 42 KiB Epsilon file system with their files. LibreCalc keeps those files as
`nwa/<name>` in its storage and saves them when the app exits. Apps can read the
brightness but not change it, and text is drawn in ASCII fonts.

`kernel/eadk/include/eadk/eadk.h` is LibreCalc's own declaration of EADK. Apps built with it
run on both LibreCalc and Epsilon. It is not NumWorks' `eadk.h` and may lag behind it: if your
app needs something it lacks, use NumWorks' `eadk.h` (shipped with nwlink and Epsilon) instead.

LibreCalc adds its own `lc_*` functions for external apps, such as `lc_led_set`, declared in
`kernel/eadk/include/librecalc.h`. They are weak symbols, so an app that uses them still links
with nwlink and runs on Epsilon, where `lc_available()` is false:

```c
#include <eadk/eadk.h>
#include <librecalc.h>

if (lc_available()) lc_led_set(eadk_color_red);
```

[NWA-demo](https://github.com/LibreCalc-org/NWA-demo) is a complete app that does this, and builds
without this repository: each release ships `librecalc-sdk.tar.gz` (from `make sdk`), with the
headers, `lib/eadk.a`, `lcnwa.py` and the firmware image, which its Makefile downloads. Its icon
comes from `lcnwa.py icon icon.png -o icon.o`, which does what nwlink's `png-icon-o` does.
nwlink 1.0.0's runtime lacks `eadk_battery_*` and `eadk_usb_is_plugged`, so apps meant for
Epsilon too should not call them.

## License

LibreCalc is licensed under the GNU General Public License version 3 only.
See [LICENSE](LICENSE). The exceptions are `kernel/eadk/include/librecalc.h` and
`kernel/eadk/include/eadk/eadk.h`, which external apps include: they are under the
Zero-Clause BSD license (0BSD), so apps under any license can use them without keeping a notice.

The LibreCalc Project is not affiliated with, or endorsed by NumWorks SAS.
