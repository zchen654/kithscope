#!/usr/bin/env python3
"""Small read-only Git Smart HTTP + deterministic Helm fixture server.

No accounts, arbitrary CGI, receive-pack, filesystem writes or public bind config.
The fixture runs only in the freshly owned lab; this is not a general Git host.
"""
import argparse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import os
from pathlib import Path
import re
import selectors
import signal
import socket
import subprocess
import threading
import time
from urllib.parse import parse_qs, urlsplit

MAX_BODY = 1024 * 1024
MAX_OUTPUT = 4 * 1024 * 1024
MAX_STDERR = 65536
CGI_TIMEOUT = 10
HTTP_TIMEOUT = 20
MAX_CONNECTIONS = 4
CHART = 'kithscope-provider-fixture-0.1.0.tgz'


def require(condition):
    if not condition:
        raise RuntimeError('fixture request refused')


def exited(child):
    require(child.returncode is None)
    try:
        return os.waitid(os.P_PID, child.pid, os.WEXITED | os.WNOHANG | os.WNOWAIT) is not None
    except ChildProcessError:
        raise RuntimeError('fixture child was reaped externally; group signal refused') from None


def zombies_only(child):
    # macOS local tests may get EPERM for a zombie-only group. Runtime is Linux.
    probe = subprocess.Popen(['/bin/ps', '-o', 'pid=,pgid=,stat=', '-g', str(child.pid)], stdin=subprocess.DEVNULL,
                             stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    try:
        try:
            output, _ = probe.communicate(timeout=1)
        except subprocess.TimeoutExpired:
            probe.kill()
            try:
                probe.communicate(timeout=1)
            except subprocess.TimeoutExpired:
                pass
            return False
        if probe.returncode or len(output) > 65536:
            return False
        rows = [line.split() for line in output.decode('ascii').splitlines()]
        if any(len(row) != 3 or not row[0].isdigit() or not row[1].isdigit() for row in rows):
            return False
        members = [(int(pid), state) for pid, pgid, state in rows if int(pgid) == child.pid]
        return any(pid == child.pid for pid, _ in members) and all(state.startswith('Z') for _, state in members)
    finally:
        probe.stdout.close()


def stop(child, *, terminate):
    exited(child)  # WNOWAIT reserves the leader PID until the final group signal.
    if terminate:
        try:
            os.killpg(child.pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
        deadline = time.monotonic() + 0.25
        while not exited(child) and time.monotonic() < deadline:
            time.sleep(0.02)
    failure = False
    try:
        os.killpg(child.pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    except PermissionError:
        failure = not exited(child) or not zombies_only(child)
    try:
        child.wait(timeout=2)
    except subprocess.TimeoutExpired:
        raise RuntimeError('fixture child could not be reaped within deadline') from None
    require(not failure)


def bounded_cgi(backend, environment, body, *, cwd=None):
    require(len(body) <= MAX_BODY)
    child = subprocess.Popen([str(backend)], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                             env=environment, cwd=cwd or environment['TMPDIR'], start_new_session=True)
    selector = selectors.DefaultSelector()
    output, diagnostics, written, cleanup_started = bytearray(), bytearray(), 0, False
    try:
        selector.register(child.stdout, selectors.EVENT_READ, 'stdout')
        selector.register(child.stderr, selectors.EVENT_READ, 'stderr')
        if body:
            os.set_blocking(child.stdin.fileno(), False)
            selector.register(child.stdin, selectors.EVENT_WRITE, 'stdin')
        else:
            child.stdin.close()
        deadline = time.monotonic() + CGI_TIMEOUT
        while selector.get_map():
            require(time.monotonic() < deadline)
            if not cleanup_started and exited(child):
                cleanup_started = True
                stop(child, terminate=False)
            for event, _ in selector.select(timeout=min(0.05, max(0, deadline - time.monotonic()))):
                if event.data == 'stdin':
                    try:
                        count = os.write(child.stdin.fileno(), body[written:written + 65536])
                    except BrokenPipeError:
                        count = 0
                    written += count
                    if not count or written == len(body):
                        selector.unregister(child.stdin)
                        child.stdin.close()
                    continue
                chunk = os.read(event.fileobj.fileno(), 65536)
                if not chunk:
                    selector.unregister(event.fileobj)
                    continue
                target = output if event.data == 'stdout' else diagnostics
                target.extend(chunk)
                require(len(target) <= (MAX_OUTPUT if event.data == 'stdout' else MAX_STDERR))
        if not cleanup_started:
            while not exited(child):
                require(time.monotonic() < deadline)
                time.sleep(0.02)
            cleanup_started = True
            stop(child, terminate=False)
        require(child.returncode == 0)
        return bytes(output)
    except BaseException:
        if not cleanup_started and child.returncode is None:
            cleanup_started = True
            stop(child, terminate=True)
        raise
    finally:
        selector.close()
        child.stdin.close()
        child.stdout.close()
        child.stderr.close()


class FixtureServer(ThreadingHTTPServer):
    daemon_threads = True
    request_queue_size = 8
    def __init__(self, address, project_root, assets, backend, temporary):
        self.project_root = Path(project_root)
        self.assets = Path(assets)
        self.backend = Path(backend)
        self.temporary = Path(temporary)
        self.slots = threading.BoundedSemaphore(MAX_CONNECTIONS)
        super().__init__(address, Handler)

    def process_request(self, request, address):
        if not self.slots.acquire(blocking=False):
            self.shutdown_request(request)
            return
        try:
            super().process_request(request, address)
        except BaseException:
            self.slots.release()
            raise

    def process_request_thread(self, request, address):
        try:
            super().process_request_thread(request, address)
        finally:
            self.slots.release()


class Handler(BaseHTTPRequestHandler):
    protocol_version = 'HTTP/1.1'
    def setup(self):
        super().setup()
        self.connection.settimeout(5)
        self.timer = threading.Timer(HTTP_TIMEOUT, self.expire)
        self.timer.daemon = True
        self.timer.start()

    def expire(self):
        try:
            self.connection.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass

    def finish(self):
        self.timer.cancel()
        try:
            super().finish()
        except OSError:
            pass

    def log_message(self, *args):
        pass  # Never log protocol bodies, arbitrary headers or credentials.

    def respond(self, status, body, content_type='text/plain'):
        self.close_connection = True
        self.send_response(status)
        self.send_header('Content-Type', content_type)
        self.send_header('Content-Length', str(len(body)))
        self.send_header('Cache-Control', 'no-store')
        self.send_header('Connection', 'close')
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        self.dispatch('GET')

    def do_POST(self):
        self.dispatch('POST')

    def dispatch(self, method):
        try:
            parsed = urlsplit(self.path)
            require(not parsed.scheme and not parsed.netloc and '%' not in parsed.path and '..' not in parsed.path)
            require(sum(len(key) + len(value) for key, value in self.headers.items()) <= 16384)
            require(not self.headers.get('Authorization') and not self.headers.get('Transfer-Encoding'))
            require(not self.headers.get('Content-Encoding') or self.headers['Content-Encoding'] == 'identity')
            if method == 'GET' and parsed.path == '/healthz' and not parsed.query:
                self.respond(200, b'ok\n')
                return
            static = {'/charts/index.yaml': ('charts/index.yaml', 'application/yaml'), '/charts/' + CHART: ('charts/' + CHART, 'application/gzip')}
            if method == 'GET' and parsed.path in static and not parsed.query:
                relative, content_type = static[parsed.path]
                path = self.server.assets / relative
                require(path.is_file() and path.stat().st_size <= MAX_OUTPUT)
                self.respond(200, path.read_bytes(), content_type)
                return
            query = parse_qs(parsed.query, strict_parsing=True)
            allowed = (method == 'GET' and parsed.path == '/repo.git/info/refs' and query == {'service': ['git-upload-pack']}) or (method == 'POST' and parsed.path == '/repo.git/git-upload-pack' and not parsed.query)
            require(allowed)
            body = b''
            if method == 'POST':
                require(self.headers.get('Content-Type', '').split(';')[0] == 'application/x-git-upload-pack-request')
                lengths = self.headers.get_all('Content-Length') or []
                require(len(lengths) == 1 and re.fullmatch(r'[0-9]{1,7}', lengths[0]) and int(lengths[0]) <= MAX_BODY)
                body = self.rfile.read(int(lengths[0]))
                require(len(body) == int(lengths[0]))
            else:
                require(self.headers.get('Content-Length', '0') == '0')
            protocol = self.headers.get('Git-Protocol')
            require(protocol in (None, 'version=1', 'version=2'))
            # A projected ConfigMap repository resolves through kubelet's
            # generation directory. Bind both trust and CGI routing to one
            # resolved generation, never to a client-selected directory.
            project = self.server.project_root.resolve(strict=True)
            repository = (project / 'repo.git').resolve(strict=True)
            require(repository.is_relative_to(project) and repository.name == 'repo.git' and repository.is_dir())
            environment = dict(PATH='/usr/bin:/bin', HOME=str(self.server.temporary), TMPDIR=str(self.server.temporary), LANG='C',
                               GIT_CONFIG_NOSYSTEM='1', GIT_CONFIG_SYSTEM='/dev/null', GIT_CONFIG_GLOBAL='/dev/null',
                               GIT_CONFIG_COUNT='2', GIT_CONFIG_KEY_0='safe.directory', GIT_CONFIG_VALUE_0=str(repository),
                               # Git2.39 upload-pack re-enters literal '.',
                               # comparing that spelling without normalization.
                               # This exception exists only in this CGI process,
                               # whose cwd is the exact owned repository above.
                               GIT_CONFIG_KEY_1='safe.directory', GIT_CONFIG_VALUE_1='.',
                               GIT_PROJECT_ROOT=str(repository.parent), GIT_HTTP_EXPORT_ALL='1', GATEWAY_INTERFACE='CGI/1.1',
                               REQUEST_METHOD=method, PATH_INFO=parsed.path, QUERY_STRING=parsed.query, SERVER_PROTOCOL='HTTP/1.1',
                               SERVER_NAME='kithscope-owned-source', SERVER_PORT=str(self.server.server_address[1]), REMOTE_ADDR=self.client_address[0],
                               CONTENT_TYPE=self.headers.get('Content-Type', ''), CONTENT_LENGTH=str(len(body)))
            if protocol:
                environment['HTTP_GIT_PROTOCOL'] = protocol
            output = bounded_cgi(self.server.backend, environment, body, cwd=repository)
            marker = b'\r\n\r\n' if b'\r\n\r\n' in output else b'\n\n'
            headers, separator, payload = output.partition(marker)
            require(separator and len(headers) <= 8192)
            status, content_type = 200, None
            for line in headers.decode('ascii').splitlines():
                name, _, value = line.partition(':')
                if name.lower() == 'status':
                    status = int(value.strip().split()[0])
                if name.lower() == 'content-type':
                    content_type = value.strip()
            require(status in (200, 400, 401, 403, 404, 405, 500) and content_type is not None)
            self.respond(status, payload, content_type)
        except (RuntimeError, OSError, ValueError, UnicodeError, subprocess.TimeoutExpired):
            try:
                self.respond(400, b'fixture request refused\n')
            except OSError:
                pass


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--project-root', default='/fixtures', type=Path)
    parser.add_argument('--assets', default='/assets', type=Path)
    parser.add_argument('--temporary', default='/tmp', type=Path)
    parser.add_argument('--port', default=8080, type=int)
    args = parser.parse_args()
    git_environment = dict(PATH='/usr/bin:/bin', HOME=str(args.temporary), GIT_CONFIG_NOSYSTEM='1', GIT_CONFIG_GLOBAL='/dev/null', GIT_CONFIG_SYSTEM='/dev/null')
    backend_root = subprocess.run(['/usr/bin/git', '--exec-path'], env=git_environment, check=True, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=5).stdout.decode().strip()
    backend = Path(backend_root) / 'git-http-backend'
    require(backend.is_file() and backend.is_absolute() and args.temporary.is_dir())
    with FixtureServer(('0.0.0.0', args.port), args.project_root, args.assets, backend, args.temporary) as server:
        print('owned Git/chart fixture ready', flush=True)
        server.serve_forever(poll_interval=0.2)


if __name__ == '__main__':
    main()
