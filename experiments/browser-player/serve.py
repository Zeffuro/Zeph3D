"""Serve an exported browser player on the loopback interface."""

import argparse
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import ssl
from urllib.parse import parse_qs, urlsplit


class PackageHandler(SimpleHTTPRequestHandler):
    extensions_map = {**SimpleHTTPRequestHandler.extensions_map, ".wasm": "application/wasm"}

    def __init__(self, *args, content_id, content_names, **kwargs):
        self.content_id = content_id
        self.content_names = content_names
        super().__init__(*args, **kwargs)

    def end_headers(self):
        url = urlsplit(self.path)
        immutable = url.path.removeprefix("/") in self.content_names and parse_qs(url.query) == {
            "v": [self.content_id],
        }
        self.send_header("Cache-Control", "public, max-age=31536000, immutable" if immutable else "no-store")
        self.send_header("X-Content-Type-Options", "nosniff")
        super().end_headers()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--port", type=int, default=8765)
    parser.add_argument("--cert", type=Path)
    parser.add_argument("--key", type=Path)
    args = parser.parse_args()
    if (args.cert is None) != (args.key is None):
        parser.error("--cert and --key must be given together")
    package = args.directory.resolve(strict=True)
    report = json.loads((package / "manifest.json").read_bytes())
    handler = partial(PackageHandler, directory=package, content_id=report["id"],
                      content_names={name for name, _, _ in report["files"]})
    with ThreadingHTTPServer(("127.0.0.1", args.port), handler) as server:
        protocol = "http"
        if args.cert:
            context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            context.load_cert_chain(args.cert, args.key)
            server.socket = context.wrap_socket(server.socket, server_side=True)
            protocol = "https"
        print(f"{protocol}://127.0.0.1:{server.server_port}/", flush=True)
        server.serve_forever()


if __name__ == "__main__":
    main()
