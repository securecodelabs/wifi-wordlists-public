"""Optional Windows console-signal integration check; synthetic loopback data only."""
import ctypes
from contextlib import ExitStack
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time


def send_signal(pid):
    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel.FreeConsole()
    if not kernel.AttachConsole(pid):
        raise ctypes.WinError(ctypes.get_last_error())
    try:
        if not kernel.SetConsoleCtrlHandler(None, True):
            raise ctypes.WinError(ctypes.get_last_error())
        if not kernel.GenerateConsoleCtrlEvent(0, 0):
            raise ctypes.WinError(ctypes.get_last_error())
        time.sleep(0.2)
    finally:
        kernel.FreeConsole()


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Length", str(8 * 1024 * 1024))
        self.send_header("ETag", '"cancel-fixture"')
        self.end_headers()
        try:
            for _ in range(2048):
                self.wfile.write(b"x" * 4096)
                self.wfile.flush()
                time.sleep(0.02)
        except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError):
            pass

    def log_message(self, *args):
        pass


def stop_process(process):
    if process.poll() is None:
        process.kill()
        process.wait(timeout=5)
    for stream in (process.stdout, process.stderr):
        if stream is not None:
            stream.close()


def check(exe):
    server = HTTPServer(("127.0.0.1", 0), Handler)
    server_thread = threading.Thread(target=server.serve_forever, daemon=True)
    server_thread.start()
    process = None
    try:
        with ExitStack() as cleanup:
            temporary = cleanup.enter_context(tempfile.TemporaryDirectory(prefix="wifi-wordlists-cancel-"))
            folder = Path(temporary)
            config = folder / "catalog.toml"
            config.write_text(f'''schema_version = 2
storage_dir = "library"
[[wordlists]]
id = "cancel"
name = "Synthetic cancellation check"
category = "Test"
description = "Synthetic bytes served only over loopback"
source_page = "https://example.com/test"
url = "http://127.0.0.1:{server.server_port}/words"
filename = "words.txt"
format = "plain"
max_download_bytes = 10000000
max_unpacked_bytes = 10000000
license = "Synthetic fixture"
''', encoding="utf-8")
            startup = subprocess.STARTUPINFO()
            startup.dwFlags |= subprocess.STARTF_USESHOWWINDOW
            startup.wShowWindow = 0
            process = subprocess.Popen(
                [str(exe), "--config", str(config), "download", "--id", "cancel", "--json"],
                startupinfo=startup, creationflags=subprocess.CREATE_NEW_CONSOLE,
                stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
            )
            # Stop the child before its temporary files are removed, even on failure.
            cleanup.callback(stop_process, process)
            partial = folder / "library" / "cancel" / "download.partial"
            deadline = time.monotonic() + 20
            while time.monotonic() < deadline:
                if partial.exists() and partial.stat().st_size > 0:
                    break
                if process.poll() is not None:
                    raise AssertionError(f"Download ended before cancellation: {process.communicate()}")
                time.sleep(0.02)
            else:
                raise AssertionError("Download did not begin before timeout")
            subprocess.run(
                [sys.executable, str(Path(__file__).resolve()), "--signal", str(process.pid)],
                creationflags=subprocess.CREATE_NO_WINDOW, capture_output=True, timeout=5, check=True,
            )
            stdout, stderr = process.communicate(timeout=20)
            report = json.loads(stdout)
            assert process.returncode == 130, (process.returncode, stdout, stderr)
            assert report["cancelled"] and not report["ok"], report
            assert report["results"][0]["status"] == "cancelled", report
            assert 0 < partial.stat().st_size < 8 * 1024 * 1024
            assert partial.with_name("resume.json").exists()
            assert not partial.with_name("words.txt").exists()
            # A second process must be able to take the same library lock.
            result = subprocess.run(
                [str(exe), "--config", str(config), "list", "--json"],
                capture_output=True, timeout=5, check=True,
            )
            assert json.loads(result.stdout)["entries"][0]["state"] == "partial"
            print(f"PASS: Ctrl+C exit 130, {partial.stat().st_size} partial bytes retained, library lock released")
    finally:
        if process is not None:
            stop_process(process)
        server.shutdown()
        server.server_close()
        server_thread.join(timeout=5)


if __name__ == "__main__":
    if os.name != "nt":
        raise SystemExit("This optional console-control check runs on Windows only")
    if len(sys.argv) == 3 and sys.argv[1] == "--signal":
        send_signal(int(sys.argv[2]))
    else:
        binary = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).resolve().parents[1] / "wifi-wordlists.exe"
        check(binary.resolve(strict=True))
