"""A stand-in for `tailscaled` in the agent VM test: the local API routes the agent asks at start.

systemd passes the listening socket as file descriptor 3 (socket activation), so it accepts
connections before the agent starts.
"""

import http.server
import socket
import socketserver
import sys
from pathlib import Path

NAME = "machine.tail1.ts.net"
STATUS = b'{"Self":{"DNSName":"machine.tail1.ts.net.","TailscaleIPs":["100.64.0.7"]}}'


class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        route = self.path.partition("?")[0]
        if route == "/localapi/v0/status":
            self.answer(200, STATUS)
        elif route == f"/localapi/v0/cert/{NAME}":
            self.answer(200, self.server.pair)
        else:
            # Every peer is unknown to `whois`.
            self.answer(404, b"not found")

    def answer(self, status, body):
        self.send_response(status)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def address_string(self):
        return "local"


class Server(socketserver.ThreadingMixIn, socketserver.UnixStreamServer):
    def __init__(self, pair):
        super().__init__(None, Handler, bind_and_activate=False)
        self.socket.close()
        self.socket = socket.socket(fileno=3)
        self.pair = pair


if __name__ == "__main__":
    pair = b"".join(Path(each).read_bytes() for each in sys.argv[1:])
    Server(pair).serve_forever()
