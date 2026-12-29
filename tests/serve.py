"""Test site. /echo answers without CORS headers, so only a privileged reader gets it."""
import http.server, os
ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "site")
class H(http.server.SimpleHTTPRequestHandler):
    def __init__(self, *a): super().__init__(*a, directory=ROOT)
    def do_GET(self):
        path = self.path.split("?")[0]
        if path in ("/", "/csp.html", "/frame.html"):
            body = open(os.path.join(ROOT, "frame.html" if path == "/frame.html" else "index.html"), "rb").read(); kind = "text/html"
        else: body = path.encode(); kind = "text/plain"
        self.send_response(200); self.send_header("Content-Type", kind)
        if path == "/csp.html": self.send_header("Content-Security-Policy", "default-src 'self'; script-src 'unsafe-inline'; style-src 'none'")
        self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)
    def log_message(self, *a): pass
http.server.ThreadingHTTPServer(("127.0.0.1", 8123), H).serve_forever()
