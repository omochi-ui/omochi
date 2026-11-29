"""Hold an HTTP request open while the native host exits."""

import os
import socket
import subprocess
import sys

with socket.create_server(("127.0.0.1", 0)) as server:
    server.settimeout(5)
    url = f"http://127.0.0.1:{server.getsockname()[1]}/pending"
    env = {**os.environ, "NO_PROXY": "127.0.0.1", "no_proxy": "127.0.0.1"}
    with subprocess.Popen([sys.argv[1], url], stdin=subprocess.PIPE, env=env) as child:
        try:
            connection, _ = server.accept()
            with connection:
                child.communicate(input=b"\n", timeout=3)
                if child.returncode:
                    raise SystemExit(child.returncode)
        finally:
            if child.poll() is None:
                child.kill()
