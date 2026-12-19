"""Exercise the opt-in Rust MCP test against an isolated local OAuth provider."""
import base64
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlencode, urlsplit
from urllib.request import urlopen


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def reply(self, data, status=200):
        body = json.dumps(data).encode() if data is not None else b''
        self.send_response(status)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        url = urlsplit(self.path)
        assert url.path == '/authorize'
        fields = parse_qs(url.query, strict_parsing=True)
        assert fields['code_challenge_method'] == ['S256']
        assert fields['client_id'] == ['local-test']
        assert fields['resource'] == [base + '/mcp']
        redirect = fields['redirect_uri'][0]
        target = urlsplit(redirect)
        assert target.hostname == '127.0.0.1' and target.path == '/callback'
        self.server.fields = fields
        result = {'error': 'access_denied'} if self.server.deny else {'code': 'example-code'}
        query = urlencode({'state': fields['state'][0], **result})
        self.send_response(302)
        self.send_header('Location', redirect + '?' + query)
        self.end_headers()

    def do_POST(self):
        body = self.rfile.read(int(self.headers['Content-Length']))
        self.server.posts.append(self.path)
        if self.path == '/token':
            form = parse_qs(body.decode(), strict_parsing=True)
            for key in ('client_id', 'redirect_uri', 'resource'):
                assert form[key] == self.server.fields[key]
            assert form['code'] == ['example-code']
            digest = hashlib.sha256(form['code_verifier'][0].encode()).digest()
            assert base64.urlsafe_b64encode(digest).decode().rstrip('=') == self.server.fields['code_challenge'][0]
            self.reply(dict(token_type='Bearer', access_token='local-test-only'))
            return
        assert self.path == '/mcp'
        assert self.headers['Authorization'] == 'Bearer local-test-only'
        message = json.loads(body)
        method = message['method']
        self.server.methods.append(method)
        if method == 'notifications/initialized':
            self.reply(None, 202)
            return
        if method == 'initialize':
            result = dict(protocolVersion=message['params']['protocolVersion'], capabilities={'tools': {}}, serverInfo=dict(name='fixture', version='1'))
        else:
            assert method == 'tools/list'
            result = dict(tools=[dict(name='example', inputSchema={'type': 'object'})])
        self.reply(dict(jsonrpc='2.0', id=message['id'], result=result))


if __name__ == '__main__':
    if Path(sys.argv[0]).name == 'xdg-open':
        assert sys.argv[1].startswith(os.environ['FIXTURE_ORIGIN'] + '/authorize?')
        with urlopen(sys.argv[1], timeout=10) as response:
            assert response.status == 200
        sys.exit(0)
    with tempfile.TemporaryDirectory() as tmp, ThreadingHTTPServer(('127.0.0.1', 0), Provider) as server:
        home = Path(tmp)
        base = f'http://127.0.0.1:{server.server_port}'
        server.methods = []
        threading.Thread(target=server.serve_forever, daemon=True).start()
        opener = home / 'xdg-open'
        opener.write_text('#!/usr/bin/python3 -I\n' + Path(__file__).read_text())
        opener.chmod(0o700)
        oauth = dict(clientId='local-test', authorizationEndpoint=base + '/authorize', tokenEndpoint=base + '/token')
        config = dict(mcpServers={'fixture': dict(url=base + '/mcp', oauth=oauth)})
        (home / '.cursor').mkdir()
        (home / '.cursor/mcp.json').write_text(json.dumps(config))
        env = dict(HOME=tmp, PATH=tmp, FIXTURE_ORIGIN=base, RSCODE_MCP_OAUTH_SERVER='fixture')
        command = [Path(sys.argv[1]).resolve(), '--ignored', '--exact', 'mcp::tests::live_oauth_discovery']
        server.posts = []
        server.deny = True
        denied = subprocess.run(command, env=env, cwd=tmp, timeout=20, capture_output=True)
        assert denied.returncode and b'OAuth authorization denied' in denied.stdout + denied.stderr
        assert not server.posts, 'Denial must stop before token exchange'
        print('Consent denial passed: no token or MCP requests')
        server.deny = False
        subprocess.run(command, env=env, cwd=tmp, timeout=20, check=True)
        assert server.methods == ['initialize', 'notifications/initialized', 'tools/list']
        server.shutdown()
