#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Desktop controls for the LibreCalc USB browser bridge."""

import logging
from pathlib import Path
import queue
import shutil
import threading

try:
    import tkinter as tk
    from tkinter import filedialog, messagebox, ttk
except ImportError:
    raise SystemExit("Tkinter is required. Install your platform's Python Tk support (python3-tk on Debian/Ubuntu).")

import lcnet

SERVER = f"ws://{lcnet.CHROME_HOST}:{lcnet.CHROME_PORT}/"
BACKGROUND = "#F3F6F7"
SURFACE = "#FFFFFF"
TEXT = "#172B35"
SECONDARY = "#526872"
ACCENT = "#007D72"


class QueueLog(logging.Handler):
    def __init__(self, events):
        super().__init__()
        self.events = events

    def emit(self, record):
        self.events.put(("log", self.format(record)))


class BridgeApp:
    def __init__(self, root):
        self.root = root
        self.events = queue.SimpleQueue()
        self.worker = None
        self.stop_event = None
        self.closing = False
        self.chromium = tk.StringVar(value=lcnet.chromium_executable() or "")
        try:
            from lcgateway import default_profile
            profile = str(default_profile())
        except ImportError:
            profile = ""
        self.profile = tk.StringVar(value=profile)
        self.advertise = tk.BooleanVar(value=True)
        self.status = tk.StringVar()
        self.detail = tk.StringVar()
        self.settings = []

        root.title("LibreCalc Browser Bridge")
        root.minsize(560, 570)
        root.geometry("720x650")
        root.configure(background=BACKGROUND)
        root.protocol("WM_DELETE_WINDOW", self.close)
        self.style()
        self.layout()
        self.set_status("stopped", "USB is available for the app flasher and other tools.")

        self.log_handler = QueueLog(self.events)
        self.log_handler.setFormatter(logging.Formatter("%(asctime)s  %(levelname)s  %(message)s", datefmt="%H:%M:%S"))
        logging.getLogger().addHandler(self.log_handler)
        logging.getLogger().setLevel(logging.INFO)
        logging.getLogger("websockets").setLevel(logging.WARNING)
        self.root.after(80, self.poll)

    def style(self):
        style = ttk.Style(self.root)
        style.theme_use("clam")
        style.configure("TFrame", background=BACKGROUND)
        style.configure("Card.TFrame", background=SURFACE)
        style.configure("TLabel", background=BACKGROUND, foreground=TEXT)
        style.configure("Card.TLabel", background=SURFACE, foreground=TEXT)
        style.configure("Title.TLabel", font=("TkDefaultFont", 17, "bold"))
        style.configure("Section.TLabel", font=("TkDefaultFont", 12, "bold"))
        style.configure("Detail.TLabel", background=SURFACE, foreground=SECONDARY)
        style.configure("Status.TLabel", background=SURFACE, font=("TkDefaultFont", 13, "bold"))
        style.configure("TButton", padding=(12, 7), background="#E6EDEF", foreground=TEXT,
                        bordercolor="#C8D5D8", lightcolor="#E6EDEF", darkcolor="#E6EDEF")
        style.map("TButton", background=[("disabled", "#E6EDEF"), ("active", "#D8E4E6")],
                  foreground=[("disabled", "#84969A")])
        style.configure("Accent.TButton", background=ACCENT, foreground="white", borderwidth=0)
        style.map("Accent.TButton", background=[("disabled", "#C7D4D6"), ("active", "#00675E")],
                  foreground=[("disabled", SECONDARY)])
        style.configure("TEntry", padding=5, fieldbackground=SURFACE, bordercolor="#C8D5D8")
        style.configure("Vertical.TScrollbar", background="#D8E4E6", troughcolor=BACKGROUND)
        style.configure("TCheckbutton", background=SURFACE)

    def layout(self):
        container = ttk.Frame(self.root, padding=(24, 18))
        container.pack(fill="both", expand=True)
        container.columnconfigure(0, weight=1)
        container.rowconfigure(3, weight=1)

        header = ttk.Frame(container)
        header.grid(row=0, column=0, sticky="ew", pady=(0, 14))
        ttk.Label(header, text="LibreCalc Browser Bridge", style="Title.TLabel").pack(anchor="w")
        ttk.Label(header, text="Connect your calculator to Chromium over USB.", foreground=SECONDARY).pack(anchor="w", pady=(3, 0))

        connection = ttk.Frame(container, style="Card.TFrame", padding=14)
        connection.grid(row=1, column=0, sticky="ew", pady=(0, 12))
        connection.columnconfigure(0, weight=1)
        self.status_label = ttk.Label(connection, textvariable=self.status, style="Status.TLabel")
        self.status_label.grid(row=0, column=0, sticky="w")
        self.start_button = ttk.Button(connection, text="Start bridge", style="Accent.TButton", command=self.start)
        self.start_button.grid(row=0, column=1, padx=(10, 6))
        self.stop_button = ttk.Button(connection, text="Stop bridge", command=self.stop, state="disabled")
        self.stop_button.grid(row=0, column=2)
        self.detail_label = ttk.Label(connection, textvariable=self.detail, style="Detail.TLabel", wraplength=590)
        self.detail_label.grid(row=1, column=0, columnspan=3, sticky="ew", pady=(7, 0))
        connection.bind("<Configure>", lambda event: self.detail_label.configure(wraplength=max(300, event.width - 30)))

        settings = ttk.Frame(container, style="Card.TFrame", padding=14)
        settings.grid(row=2, column=0, sticky="ew", pady=(0, 12))
        settings.columnconfigure(1, weight=1)
        ttk.Label(settings, text="Browser settings", style="Section.TLabel", background=SURFACE).grid(row=0, column=0, columnspan=3, sticky="w", pady=(0, 7))
        self.path_field(settings, 1, "Chromium", self.chromium, self.select_chromium)
        self.path_field(settings, 2, "Profile folder", self.profile, self.select_profile)
        checkbox = ttk.Checkbutton(settings, text="Automatic server discovery", variable=self.advertise)
        checkbox.grid(row=3, column=0, columnspan=3, sticky="w", pady=(6, 6))
        self.settings.append(checkbox)
        ttk.Label(settings, text=SERVER, style="Detail.TLabel", font="TkFixedFont").grid(row=4, column=0, columnspan=2, sticky="w")
        ttk.Button(settings, text="Copy server URL", command=self.copy_server).grid(row=4, column=2, sticky="e")

        activity = ttk.Frame(container)
        activity.grid(row=3, column=0, sticky="nsew")
        activity.columnconfigure(0, weight=1)
        activity.rowconfigure(1, weight=1)
        ttk.Label(activity, text="Activity", style="Section.TLabel").grid(row=0, column=0, sticky="w", pady=(0, 6))
        ttk.Button(activity, text="Clear", command=self.clear_log).grid(row=0, column=1, sticky="e", pady=(0, 6))
        log_frame = ttk.Frame(activity)
        log_frame.grid(row=1, column=0, columnspan=2, sticky="nsew")
        log_frame.columnconfigure(0, weight=1)
        log_frame.rowconfigure(0, weight=1)
        self.log = tk.Text(log_frame, height=6, wrap="word", state="disabled", font="TkFixedFont",
                           background="#182A34", foreground="#D9E8EA", relief="flat", padx=10, pady=8,
                           highlightthickness=0)
        self.log.grid(row=0, column=0, sticky="nsew")
        scrollbar = ttk.Scrollbar(log_frame, orient="vertical", command=self.log.yview)
        scrollbar.grid(row=0, column=1, sticky="ns")
        self.log.configure(yscrollcommand=scrollbar.set)

    def path_field(self, parent, row, label, variable, command):
        ttk.Label(parent, text=label, style="Card.TLabel").grid(row=row, column=0, sticky="w", padx=(0, 12), pady=4)
        entry = ttk.Entry(parent, textvariable=variable)
        entry.grid(row=row, column=1, sticky="ew", pady=4)
        browse = ttk.Button(parent, text="Browse…", command=command)
        browse.grid(row=row, column=2, sticky="ew", padx=(8, 0), pady=4)
        self.settings.extend((entry, browse))

    def select_chromium(self):
        path = filedialog.askopenfilename(title="Select the Chromium or Chrome executable", parent=self.root)
        if path:
            self.chromium.set(path)

    def select_profile(self):
        path = filedialog.askdirectory(title="Select a dedicated LibreCalc profile directory", parent=self.root)
        if path:
            self.profile.set(path)

    def copy_server(self):
        self.root.clipboard_clear()
        self.root.clipboard_append(SERVER)

    def set_status(self, state, detail):
        title, color = {
            "stopped": ("Stopped", SECONDARY),
            "waiting": ("Waiting for calculator", "#93651A"),
            "connected": ("Connected", ACCENT),
            "blocked": ("USB unavailable", "#A53E30"),
            "stopping": ("Stopping…", SECONDARY),
            "error": ("Bridge error", "#A53E30"),
        }[state]
        self.status.set(title)
        self.detail.set(detail)
        self.status_label.configure(foreground=color)

    def set_running(self, running):
        self.start_button.configure(state="disabled" if running else "normal")
        self.stop_button.configure(state="normal" if running else "disabled")
        for widget in self.settings:
            widget.configure(state="disabled" if running else "normal")

    def start(self):
        if self.worker is not None:
            return
        chromium = self.chromium.get().strip()
        if chromium and not shutil.which(chromium) and not Path(chromium).is_file():
            messagebox.showerror("Chromium executable", "Select an installed Chromium or Chrome executable, or leave the field empty for remote servers.", parent=self.root)
            return
        profile = self.profile.get().strip()
        profile = Path(profile).expanduser() if profile else None
        if profile is not None and profile.exists() and not profile.is_dir():
            messagebox.showerror("Profile folder", "Choose a directory for the dedicated LibreCalc profile.", parent=self.root)
            return
        self.stop_event = threading.Event()
        self.set_running(True)
        self.set_status("waiting", "Starting the USB bridge…")
        self.worker = threading.Thread(target=self.run_bridge,
                                       args=(chromium or None, profile, self.advertise.get(), self.stop_event))
        self.worker.start()

    def run_bridge(self, chromium, profile, advertise, stop):
        error = None
        try:
            lcnet.run_usb(chromium, profile, advertise, stop,
                          lambda state, detail: self.events.put(("status", state, detail)))
        except ImportError:
            error = "Install the dependencies from tools/requirements-browser.txt."
        except Exception as exc:
            error = str(exc) or type(exc).__name__
        finally:
            if error:
                logging.error("%s", error)
            else:
                logging.info("Bridge stopped; USB released")
            self.events.put(("finished", error))

    def stop(self):
        if self.stop_event is not None:
            self.stop_event.set()
            self.stop_button.configure(state="disabled")
            self.set_status("stopping", "Closing browser connections and releasing the USB interface…")

    def clear_log(self):
        self.log.configure(state="normal")
        self.log.delete("1.0", "end")
        self.log.configure(state="disabled")

    def append_log(self, lines):
        if not lines:
            return
        at_end = self.log.yview()[1] >= 0.99
        self.log.configure(state="normal")
        self.log.insert("end", "\n".join(lines) + "\n")
        count = int(self.log.index("end-1c").split(".")[0])
        if count > 600:
            self.log.delete("1.0", f"{count - 600 + 1}.0")
        self.log.configure(state="disabled")
        if at_end:
            self.log.see("end")

    def poll(self):
        lines = []
        for _ in range(200):
            try:
                event = self.events.get_nowait()
            except queue.Empty:
                break
            if event[0] == "log":
                lines.append(event[1])
            elif event[0] == "status" and self.stop_event is not None and not self.stop_event.is_set():
                self.set_status(event[1], event[2])
            elif event[0] == "finished":
                self.worker.join()
                self.worker = self.stop_event = None
                self.set_running(False)
                if event[1]:
                    self.set_status("error", event[1])
                else:
                    self.set_status("stopped", "USB is available for the app flasher and other tools.")
        self.append_log(lines)
        if self.closing and self.worker is None:
            self.destroy()
        else:
            self.root.after(80, self.poll)

    def close(self):
        self.closing = True
        if self.worker is not None:
            self.stop()
        else:
            self.destroy()

    def destroy(self):
        logging.getLogger().removeHandler(self.log_handler)
        self.root.destroy()


def main():
    root = tk.Tk()
    BridgeApp(root)
    root.mainloop()


if __name__ == "__main__":
    main()
