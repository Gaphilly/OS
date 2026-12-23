# AGENTS.md: working on LibreCalc

## Rules

- Don't use comments for behavior that is obvious from the code.
- Don't write documentation in a `docs` folder or in comments.
  Instead, ask the user for permission and create a PR for
  [LibreCalc-org/Docs](https://github.com/LibreCalc-org/Docs).

## Debugging in the N0120 emulator

LibreCalc runs on the NumWorks N0120. To see what the firmware actually does
without a physical calculator, use the
[N0120 emulator](https://github.com/Dotmazy/N120-Emulator). It loads
`build/librecalc.dfu` directly and has headless modes that save the LCD as PNG.

Two rules for running the emulator:

- **Prefer headless.** Use `--exercise`, `--probe` or `--gdb-serve`, not the
  GUI (`make run`). Agents usually have no display, and a GUI window blocks
  until someone closes it. Open the GUI only if the user asks for it.
- **Always set a timeout.** A firmware hang, a high instruction limit or a
  forgotten GDB server can keep the emulator running indefinitely. Wrap every
  run in `timeout` and use 60 seconds unless the task needs longer, for
  example `timeout 60 $E --probe build/librecalc.dfu 200000000`. If a run
  needs more time, raise the limit on purpose and say why. Background
  processes such as `--gdb-serve` need the timeout too, or must be killed when
  you are done.

## 1. Clone and build the emulator

The Makefile expects the emulator next to this repository (`./N120-Emulator`).
To use another location, pass `EMULATOR_DIR=/path` or `EMULATOR=/path/to/binary`
to `make`.

```sh
git clone https://github.com/Dotmazy/N120-Emulator ./N120-Emulator
cd N120-Emulator
make emulator        # runs ./N120-Emulator/linux/build.sh
```

This produces `./N120-Emulator/target/dist/numworks-linux-$(uname -m)`.
Building it requires:

- a recent stable Rust toolchain (the emulator uses edition 2024). LibreCalc's
  `rust-toolchain.toml` does not apply there, because the build runs from the
  emulator's own directory.
- the usual X11/Wayland development libraries for `eframe`. The headless modes
  below still need the binary to link, but they open no window.

To check the build:
`timeout 60 ./N120-Emulator/target/dist/numworks-linux-x86_64 --probe build/librecalc.dfu 1000`
should print `paused at instruction limit | PC=0x0800...`.

## 2. Build LibreCalc

```sh
make all             # produces build/librecalc.dfu plus *.elf files with symbols
```

## 3. Emulator modes for ad-hoc debugging

`E=./N120-Emulator/target/dist/numworks-linux-x86_64`

**Screenshots after key presses** (this is what the test runner uses):

```sh
printf '\377' > /tmp/ext.bin   # --exercise requires an external image; the DFU overwrites it
N120_EXERCISE_KEYBOARD=revised N120_EXERCISE_BOOT_LCD_WRITES=1 \
N120_EXERCISE_BOOT_INSTRUCTIONS=2000000000 N120_EXERCISE_OBSERVE_SECONDS=3 \
  timeout 60 $E --exercise build/librecalc.dfu /tmp/ext.bin /tmp/shots 4 7 7 4
```

The arguments after the output folder are raw switch indices. For each frame,
the log prints PC, cycle count, LCD write count and backlight. If the firmware
faults, the run stops with an error that names the address and opcode.

**Run N instructions and dump registers:**

```sh
timeout 60 $E --probe build/librecalc.dfu 200000000
N120_PROBE_TRACE_STEPS=50 timeout 60 $E --probe build/librecalc.dfu 200000000   # + instruction trace
```

Without key presses the firmware stays in the bootloader menu. To reach the
kernel, use `--exercise` with `OK` (4).

**GDB:**

```sh
timeout 60 $E --gdb-serve build/librecalc.dfu - 127.0.0.1:3333 &
arm-none-eabi-gdb build/librecalc-kernel.elf -ex 'target remote 127.0.0.1:3333'
```

Hardware breakpoints (`hbreak`) and watchpoints work, and no image patching is
needed. Load the ELF that matches the address:

| PC range | Code | ELF |
|---|---|---|
| `0x0800_0000`–`0x0807_FFFF` | bootloader (internal flash) | `build/librecalc-bootloader.elf` |
| `0x2000_0000`… | RAM (while in the bootloader, its RAM-resident code) | `build/librecalc-bootloader.elf` |
| `0x9000_0000`–`0x9007_FFFF` | kernel | `build/librecalc-kernel.elf` |
| `0x9008_0000`–`0x900B_FFFF` | `graphite-ui` library | `build/graphite-ui.elf` |
| `0x900C_0000`–`0x900F_FFFF` | math library | `build/librecalc-math.elf` |
| `0x9010_0000`… | apps, 4 KiB-aligned in `make` order (`home` first) | `build/<app>.elf` |

To turn a faulting PC into a source line, run `addr2line -fe <elf> <pc>` with
`arm-none-eabi-addr2line` or `llvm-addr2line`. `--gdb-serve` also works for
one-off inspection with `-batch -ex ...`.

**Sending scripts to the Python app** (USB/IP, no USB driver needed): `--usbip-serve`
serves the calculator's USB device over TCP, and `tools/lcpy.py` speaks USB/IP to it. The
`N120_USBIP_*` variables press keys after boot (here: open the Python app) and save the LCD
every second. Run the server in the background and stop it by its process id when done:

```sh
N120_USBIP_KEYBOARD=revised N120_USBIP_SPEED=1 N120_USBIP_KEYS="4 7 7 2 2 3 3 4 7 7" N120_USBIP_SNAPSHOT=/tmp/lcd.png \
  timeout 300 $E --usbip-serve build/librecalc.dfu /tmp/ext.bin 3240 &
echo $! > /tmp/usbip.pid
python3 tools/lcpy.py --emulator push snake.py   # also: list, pull NAME, delete NAME, run NAME|FILE
kill "$(cat /tmp/usbip.pid)"
```

The app answers while its script list or shell is shown. The protocol is described in
`apps/python/src/transfer.rs`. Keys are pressed one a second (7 only waits).
`N120_USBIP_SPEED=1` runs in real time: at the default, unlimited speed, the calculator reaches
its power-off timeout within seconds. While Home is shown, `tools/lcnwa.py` installs external
apps the same way: `python3 tools/lcnwa.py install APP.nwa --emulator`.
`python3 tools/lcnet.py --emulator` gives the Browser app networking and Chromium.

**GUI** (only if a display is available and the user asks for it): `make run`.

## Key indices

| Key | Idx | Key | Idx | Key | Idx |
|---|---|---|---|---|---|
| Left | 0 | Up | 1 | Down | 2 |
| Right | 3 | OK | 4 | Back | 5 |
| Home | 6 | OnOff | 8 | Shift | 12 |
| Alpha | 13 | Backspace | 17 | EXE | 52 |
| 0 | 48 | 1–3 | 42–44 | 4–6 | 36–38 |
| 7–9 | 30–32 | + − × ÷ | 45 46 39 40 | (wait) | 7 |

The full list is in `kernel/abi/src/syscalls.rs`; the emulator uses the same
numbering.

## Known emulator limitations

- **Keyboard wiring:** LibreCalc's bootloader uses the revised keyboard wiring
  (PC9/PC11). Headless runs must set `N120_EXERCISE_KEYBOARD=revised`.
- **Unsupported instructions** stop the run with `unsupported instruction at
  <pc>: <encoding>`. That is an emulator gap, not a LibreCalc bug: implement the
  instruction in the emulator (`emulator/src/cpu/decode/wide.rs` and
  `emulator/src/cpu/mod.rs`, with a test in `emulator/tests/emulator.rs`)
  rather than working around it in LibreCalc.
- Timing is modelled, not cycle-exact: DMA, caches/MPU, and some timer and LCD
  features are limited (see the emulator README). If something only fails in the
  emulator, check it on hardware before changing LibreCalc.
- `--exercise` holds each key for a fixed number of cycles. If a press needs to
  be longer, set `N120_EXERCISE_PRESS_CYCLES` / `N120_EXERCISE_RELEASE_CYCLES`;
  this applies to every key.
