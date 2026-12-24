"""Drives the live CD in QEMU: keyboard, mouse, pictures, and a shell over the
serial port. Used by iso/test and for taking the screenshots."""
import json
import os
import re
import shlex
import socket
import subprocess
import tempfile
import threading
import time
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OVMF = [
    str(ROOT / "out/ovmf/OVMF.fd"),
    "/usr/share/OVMF/OVMF_CODE_4M.fd",
    "/usr/share/OVMF/OVMF_CODE.fd",
    "/usr/share/ovmf/OVMF.fd",
    "/usr/share/qemu/OVMF.fd",
]
KEYS = {" ": "spc", "\t": "tab", "\n": "ret", "-": "minus", "=": "equal", ".": "dot", ",": "comma", "/": "slash",
        ";": "semicolon", "'": "apostrophe", "[": "bracket_left", "]": "bracket_right", "\\": "backslash"}
SHIFTED = dict(zip('!@#$%^&*()_+{}|:"<>?~', "1 2 3 4 5 6 7 8 9 0 minus equal bracket_left bracket_right "
                   "backslash semicolon apostrophe comma dot slash grave_accent".split()))


def newest_iso():
    images = sorted((ROOT / "out/iso").glob("*.iso"), key=lambda p: p.stat().st_mtime)
    if not images:
        raise SystemExit("no ISO; run iso/build")
    return images[-1]


class Machine:
    def __init__(self, iso=None, memory=1024, uefi=False, size=(1024, 768), usb=False, cpus=2, extra=()):
        self.dir = tempfile.TemporaryDirectory(prefix="rde-vm-")
        base = Path(self.dir.name)
        self.size = size
        with socket.socket() as free:
            free.bind(("127.0.0.1", 0))
            # Here the SSH server of the machine can be reached.
            self.ssh_port = free.getsockname()[1]
        command = [
            "qemu-system-x86_64", "-m", str(memory), "-smp", str(cpus), "-display", "none",
            "-smbios", "type=1,product=rde-test",
            "-qmp", f"unix:{base}/qmp,server=on,wait=off",
            "-serial", f"unix:{base}/serial,server=on,wait=off",
            "-vga", "none", "-device", f"VGA,xres={size[0]},yres={size[1]},vgamem_mb=32",
            "-device", "qemu-xhci", "-device", "usb-tablet",
            "-nic", f"user,model=e1000,hostfwd=tcp:127.0.0.1:{self.ssh_port}-:22",
            "-audiodev", f"wav,id=sound,path={base}/sound.wav",
            "-device", "intel-hda", "-device", "hda-output,audiodev=sound",
        ]
        if os.access("/dev/kvm", os.W_OK):
            command += ["-enable-kvm", "-cpu", "host"]
        image = str(iso or newest_iso())
        if usb:
            command += ["-drive", f"if=none,id=stick,format=raw,readonly=on,file={image}",
                        "-device", "usb-storage,drive=stick,bootindex=0"]
        else:
            command += ["-cdrom", image, "-boot", "d"]
        if uefi:
            firmware = next((f for f in OVMF if Path(f).exists()), None)
            if not firmware:
                raise SystemExit("no UEFI firmware; install the package ovmf")
            command += ["-drive", f"if=pflash,format=raw,readonly=on,file={firmware}"]
        self.process = subprocess.Popen(command + list(extra))
        self.sound = base / "sound.wav"
        self.qmp = self._connect(base / "qmp")
        self.lines = self.qmp.makefile("r")
        self.lines.readline()
        self.command("qmp_capabilities")
        self.serial = self._connect(base / "serial")
        self.serial.settimeout(0.5)
        self.log = ""

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.process.kill()
        self.process.wait()
        self.dir.cleanup()

    def _connect(self, path):
        for _ in range(100):
            try:
                connection = socket.socket(socket.AF_UNIX)
                connection.connect(str(path))
                return connection
            except OSError:
                time.sleep(0.1)
        raise SystemExit("QEMU did not start")

    # Hardware

    def command(self, name, **arguments):
        self.qmp.sendall(json.dumps({"execute": name, "arguments": arguments}).encode() + b"\n")
        while True:
            answer = json.loads(self.lines.readline())
            if "error" in answer:
                raise RuntimeError(answer["error"])
            if "return" in answer:
                return answer["return"]

    def _events(self, *events):
        self.command("input-send-event", events=list(events))

    def key(self, combination, pause=0.15):
        """Presses keys such as "ctrl-shift-t" or "meta_l"."""
        keys = combination.split("-") if len(combination) > 1 else [combination]
        names = {"super": "meta_l", "enter": "ret", "del": "delete"}
        keys = [names.get(k, k) for k in keys]
        event = lambda key, down: {"type": "key", "data": {"down": down, "key": {"type": "qcode", "data": key}}}
        for k in keys:
            self._events(event(k, True))
            time.sleep(0.02)
        for k in reversed(keys):
            self._events(event(k, False))
            time.sleep(0.02)
        time.sleep(pause)

    def type(self, text):
        for c in text:
            if c in SHIFTED:
                self.key(f"shift-{SHIFTED[c]}", 0.02)
            elif c.isupper():
                self.key(f"shift-{c.lower()}", 0.02)
            else:
                self.key(KEYS.get(c, c), 0.02)
        time.sleep(0.2)

    def move(self, x, y):
        axis = lambda name, value, size: {"type": "abs", "data": {"axis": name, "value": int(value * 32767 / size)}}
        self._events(axis("x", x, self.size[0]), axis("y", y, self.size[1]))
        time.sleep(0.1)

    def click(self, x, y, button="left", count=1, pause=0.6):
        self.move(x, y)
        for _ in range(count):
            for down in (True, False):
                self._events({"type": "btn", "data": {"down": down, "button": button}})
                time.sleep(0.04)
        time.sleep(pause)

    def drag(self, start, end):
        self.move(*start)
        button = lambda down: self._events({"type": "btn", "data": {"down": down, "button": "left"}})
        button(True)
        for step in range(1, 6):
            self.move(*(a + (b - a) * step / 5 for a, b in zip(start, end)))
        button(False)
        time.sleep(0.6)

    def picture(self, path):
        path = Path(path).resolve()
        path.parent.mkdir(parents=True, exist_ok=True)
        self.command("screendump", filename=str(path), format="png")
        return path

    def pixels(self):
        """The screen as (width, height, RGB bytes)."""
        path = Path(self.dir.name) / "screen.ppm"
        self.command("screendump", filename=str(path))
        kind, size, _, data = path.read_bytes().split(b"\n", 3)
        assert kind == b"P6", kind
        width, height = map(int, size.split())
        return width, height, data

    def pixel(self, x, y):
        """Colour of a point, given as parts of the width and height."""
        width, height, data = self.pixels()
        at = 3 * (int(y * (height - 1)) * width + int(x * (width - 1)))
        return tuple(data[at:at + 3])

    # Serial shell

    def read(self):
        try:
            self.log += self.serial.recv(65536).decode(errors="replace")
        except TimeoutError:
            pass

    def expect(self, pattern, timeout=60):
        """Waits for a pattern and forgets everything up to its end."""
        end = time.time() + timeout
        while time.time() < end:
            found = re.search(pattern, self.log)
            if found:
                self.log = self.log[found.end():]
                return found
            if self.process.poll() is not None:
                raise SystemExit("QEMU has ended")
            self.read()
        raise TimeoutError(f"no {pattern!r} within {timeout} s; last output:\n{self.log[-1500:]}")

    def login(self, timeout=180):
        self.expect(r"login: ", timeout)
        self.serial.sendall(b"live\n")
        self.expect(r"assword: ")
        self.serial.sendall(b"live\n")
        self.expect(r"\$ ")
        # One prompt nobody else prints, and no echo of what we send.
        self.serial.sendall(b"stty -echo cols 500; PS1=; PS2=\n")
        time.sleep(0.5)
        self.read()
        self.log = ""

    def run(self, command, timeout=60):
        """Runs a command as the user `live`; returns (exit code, output)."""
        self.serial.sendall(f"{command}\necho \"@@$?@@\"\n".encode())
        end = time.time() + timeout
        while time.time() < end:
            found = re.search(r"@@(\d+)@@\r?\n", self.log)
            if found:
                output = self.log[:found.start()].replace("\r", "")
                self.log = self.log[found.end():]
                return int(found[1]), output.strip()
            self.read()
        raise TimeoutError(f"{command!r} did not end; output so far:\n{self.log[-1500:]}")

    def check(self, command, timeout=60):
        code, output = self.run(command, timeout)
        if code != 0:
            raise AssertionError(f"{command!r} ended with {code}:\n{output}")
        return output

    def wait_for(self, command, timeout=60):
        end = time.time() + timeout
        while time.time() < end:
            if self.run(command)[0] == 0:
                return
            time.sleep(1)
        raise AssertionError(f"{command!r} stayed false for {timeout} s")

    def send(self, path, target):
        """Copies a file of this computer into the machine."""
        path = Path(path).resolve()

        class Quiet(SimpleHTTPRequestHandler):
            def log_message(self, *_):
                pass

        with ThreadingHTTPServer(("127.0.0.1", 0), partial(Quiet, directory=str(path.parent))) as server:
            threading.Thread(target=server.serve_forever, daemon=True).start()
            try:
                self.check(f"wget -q -O {shlex.quote(target)} http://10.0.2.2:{server.server_port}/{path.name}", 120)
            finally:
                server.shutdown()

    def ssh(self, command, password, user="live"):
        """Logs in from this computer; returns (exit code, output). 255: did not get in."""
        ask = Path(self.dir.name) / "ask"
        ask.write_text(f"#!/bin/sh\necho {shlex.quote(password)}\n")
        ask.chmod(0o700)
        done = subprocess.run(
            ["ssh", "-F", "none", "-p", str(self.ssh_port), "-o", "StrictHostKeyChecking=no", "-o", "UserKnownHostsFile=/dev/null",
             "-o", "PreferredAuthentications=password,keyboard-interactive", "-o", "NumberOfPasswordPrompts=1",
             "-o", "ConnectTimeout=10", "-o", "LogLevel=ERROR", f"{user}@127.0.0.1", command],
            env={**os.environ, "SSH_ASKPASS": str(ask), "SSH_ASKPASS_REQUIRE": "force"},
            stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=60)
        return done.returncode, (done.stdout + done.stderr).strip()
