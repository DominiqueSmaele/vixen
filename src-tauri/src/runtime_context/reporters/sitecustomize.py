# Vixen's runtime reporter for Python apps. Vixen's dev server puts this folder first on
# PYTHONPATH while "Runtime context" is on in Vixen's settings, so Python loads it at start in
# every process of a task's app. For each request a Django, Flask or Starlette (FastAPI) app
# answers, it gathers what the app did (database queries through Django or SQLAlchemy, log
# records, print() output, Celery and RQ jobs, outgoing HTTP calls through http.client, which
# requests and urllib use, or httpx) and, once the response is ready, sends that to Vixen.
#
# It never changes what the app does: everything it does is wrapped so that a failure here, or
# Vixen not answering, leaves the request as it was. It sends at most once per request, to
# 127.0.0.1, from a thread of its own, and gives up after a second. An app's own
# sitecustomize still loads after it.

import os
import sys


def _vixen_runtime():
    address = os.environ.get("VIXEN_RUNTIME_URL")
    token = os.environ.get("VIXEN_RUNTIME_TOKEN")
    if not address or not token or getattr(sys, "_vixen_runtime_reporter", False):
        return
    sys._vixen_runtime_reporter = True

    import builtins
    import contextvars
    import functools
    import importlib.abc
    import importlib.util
    import json
    import socket
    import threading
    import time
    from urllib.parse import urlsplit

    MAX_ITEMS = 200  # At most this many entries of each kind per request; the rest are only counted.
    MAX_TEXT = 4000  # Longer text is cut to this many characters.
    SEND_TIMEOUT = 1.0  # How long sending to Vixen may take, in seconds.

    target = urlsplit(address)
    current = contextvars.ContextVar("vixen_runtime_report", default=None)

    def text(value):
        value = value if isinstance(value, str) else str(value)
        return value[:MAX_TEXT] + "…" if len(value) > MAX_TEXT else value

    def elapsed(started):
        return round((time.perf_counter() - started) * 1000, 2)

    def add(kind, entry, report=None):
        report = report if report is not None else current.get()
        if report is None or report.get("done"):
            return
        if len(report[kind]) >= MAX_ITEMS:
            report["left_out"] += 1
            return
        report[kind].append(entry)

    def send(report):
        def post():
            try:
                body = json.dumps(report, default=str).encode("utf-8", "replace")
                head = (
                    f"POST {target.path or '/'} HTTP/1.1\r\nHost: {target.hostname}:{target.port}\r\n"
                    f"Authorization: Bearer {token}\r\nContent-Type: application/json\r\n"
                    f"Content-Length: {len(body)}\r\nConnection: close\r\n\r\n"
                ).encode()
                with socket.create_connection((target.hostname, target.port), timeout=SEND_TIMEOUT) as connection:
                    connection.sendall(head + body)
                    connection.recv(64)
            except Exception:
                pass

        try:
            threading.Thread(target=post, daemon=True).start()
        except Exception:
            pass

    def begin(method, url):
        report = {"kind": "request", "method": str(method), "url": text(url), "route": "", "status": None,
                  "queries": [], "logs": [], "jobs": [], "dumps": [], "http": [], "left_out": 0,
                  "started": time.perf_counter()}
        return report, current.set(report)

    def finish(report, reset, status):
        try:
            current.reset(reset)
        except Exception:
            pass
        try:
            if report.get("done"):
                return
            report["done"] = True
            started = report.pop("started")
            report.pop("done")
            report["status"] = status
            report["duration_ms"] = elapsed(started)
            send(report)
        except Exception:
            pass

    def safely(run, *args):
        try:
            return run(*args)
        except Exception:
            return None

    # ---- Requests, per framework -------------------------------------------------------

    def watch_django(module):
        BaseHandler = module.BaseHandler
        get_response = BaseHandler.get_response

        @functools.wraps(get_response)
        def wrapped(self, request):
            if current.get() is not None:
                return get_response(self, request)
            started = safely(lambda: begin(request.method, request.get_full_path()))
            if started is None:
                return get_response(self, request)
            report, reset = started
            status = 500
            try:
                response = get_response(self, request)
                status = safely(lambda: int(response.status_code)) or 500
                return response
            finally:
                match = getattr(request, "resolver_match", None)
                route = safely(lambda: match.route)
                name = safely(lambda: match.view_name)
                shown = ("/" + route.lstrip("/")) if route else ""
                report["route"] = text(f"{shown} ({name})" if shown and name else shown or name or "")
                finish(report, reset, status)

        BaseHandler.get_response = wrapped
        safely(watch_django_queries)

    def watch_django_queries():
        from django.db.backends.signals import connection_created

        def timed(execute, sql, params, many, context):
            report = current.get()
            if report is None:
                return execute(sql, params, many, context)
            started = time.perf_counter()
            try:
                return execute(sql, params, many, context)
            finally:
                connection = context.get("connection")
                shown = safely(lambda: connection.ops.last_executed_query(context["cursor"], sql, params)) or sql
                add("queries", {"sql": text(shown), "duration_ms": elapsed(started), "connection": str(getattr(connection, "vendor", ""))}, report)

        def connected(sender, connection, **kwargs):
            if timed not in connection.execute_wrappers:
                connection.execute_wrappers.append(timed)

        connection_created.connect(connected, weak=False)

    def watch_flask(module):
        Flask = module.Flask
        wsgi_app = Flask.wsgi_app
        dispatch = Flask.full_dispatch_request

        @functools.wraps(wsgi_app)
        def wrapped(self, environ, start_response):
            if current.get() is not None:
                return wsgi_app(self, environ, start_response)
            url = environ.get("PATH_INFO", "/") + ("?" + environ["QUERY_STRING"] if environ.get("QUERY_STRING") else "")
            started = safely(lambda: begin(environ.get("REQUEST_METHOD", "GET"), url))
            if started is None:
                return wsgi_app(self, environ, start_response)
            report, reset = started
            seen = {"status": 500}

            def starting(status, headers, *rest):
                seen["status"] = safely(lambda: int(str(status).split()[0])) or 500
                return start_response(status, headers, *rest)

            try:
                return wsgi_app(self, environ, starting)
            finally:
                finish(report, reset, seen["status"])

        @functools.wraps(dispatch)
        def dispatching(self):
            try:
                from flask import request
                rule = request.url_rule
                if rule is not None and current.get() is not None:
                    current.get()["route"] = text(f"{rule.rule} ({rule.endpoint})")
            except Exception:
                pass
            return dispatch(self)

        Flask.wsgi_app = wrapped
        Flask.full_dispatch_request = dispatching

    def watch_starlette(module):
        Starlette = module.Starlette
        call = Starlette.__call__

        @functools.wraps(call)
        async def wrapped(self, scope, receive, send_message):
            if scope.get("type") != "http" or current.get() is not None:
                return await call(self, scope, receive, send_message)
            query = scope.get("query_string", b"").decode("latin-1")
            started = safely(lambda: begin(scope.get("method", "GET"), scope.get("path", "/") + ("?" + query if query else "")))
            if started is None:
                return await call(self, scope, receive, send_message)
            report, reset = started
            seen = {"status": 500}

            async def sending(message):
                if message.get("type") == "http.response.start":
                    seen["status"] = message.get("status", 500)
                return await send_message(message)

            try:
                return await call(self, scope, receive, sending)
            finally:
                route = scope.get("route")
                report["route"] = text(getattr(route, "path", "") or "")
                finish(report, reset, seen["status"])

        Starlette.__call__ = wrapped

    # ---- Libraries the app may use -----------------------------------------------------

    def watch_sqlalchemy(module):
        from sqlalchemy import event
        from sqlalchemy.engine import Engine

        def before(conn, cursor, statement, parameters, context, executemany):
            if current.get() is not None:
                conn.info.setdefault("vixen_started", []).append(time.perf_counter())

        def after(conn, cursor, statement, parameters, context, executemany):
            report = current.get()
            if report is None:
                return
            stack = conn.info.get("vixen_started") or [time.perf_counter()]
            started = stack.pop()
            shown = statement if not parameters else f"{statement}  -- {parameters!r}"
            add("queries", {"sql": text(shown), "duration_ms": elapsed(started), "connection": str(conn.engine.dialect.name)}, report)

        event.listen(Engine, "before_cursor_execute", before)
        event.listen(Engine, "after_cursor_execute", after)

    def watch_celery(module):
        from celery.signals import before_task_publish

        def published(sender=None, routing_key=None, **kwargs):
            add("jobs", {"name": text(str(sender)), "queue": text(str(routing_key or "")), "connection": "celery", "status": "queued", "error": ""})

        before_task_publish.connect(published, weak=False)

    def watch_rq(module):
        Queue = module.Queue
        enqueue_call = Queue.enqueue_call

        @functools.wraps(enqueue_call)
        def wrapped(self, func, *args, **kwargs):
            name = getattr(func, "__qualname__", None) or str(func)
            safely(lambda: add("jobs", {"name": text(name), "queue": text(str(self.name)), "connection": "rq", "status": "queued", "error": ""}))
            return enqueue_call(self, func, *args, **kwargs)

        Queue.enqueue_call = wrapped

    def watch_httpx(module):
        for Client, is_async in ((module.Client, False), (module.AsyncClient, True)):
            original = Client.send

            if is_async:
                async def sending(self, request, *args, _original=original, **kwargs):
                    call = record_call(request.method, str(request.url))
                    started = time.perf_counter()
                    try:
                        response = await _original(self, request, *args, **kwargs)
                        answered(call, response.status_code, started)
                        return response
                    except Exception as error:
                        failed(call, error)
                        raise
            else:
                def sending(self, request, *args, _original=original, **kwargs):
                    call = record_call(request.method, str(request.url))
                    started = time.perf_counter()
                    try:
                        response = _original(self, request, *args, **kwargs)
                        answered(call, response.status_code, started)
                        return response
                    except Exception as error:
                        failed(call, error)
                        raise

            Client.send = sending

    def record_call(method, url):
        if current.get() is None:
            return None
        call = {"method": str(method), "url": text(url), "status": None, "duration_ms": None, "error": ""}
        add("http", call)
        return call

    def answered(call, status, started):
        if call is not None:
            call["status"] = safely(lambda: int(status))
            call["duration_ms"] = elapsed(started)

    def failed(call, error):
        if call is not None:
            call["error"] = text(str(error) or type(error).__name__)

    def watch_http_client():
        import http.client

        Connection = http.client.HTTPConnection
        request = Connection.request
        getresponse = Connection.getresponse

        @functools.wraps(request)
        def requesting(self, method, url, *args, **kwargs):
            if current.get() is not None:
                scheme = "https" if isinstance(self, getattr(http.client, "HTTPSConnection", ())) else "http"
                shown = url if "://" in str(url) else f"{scheme}://{self.host}:{self.port}{url}"
                self._vixen_call = (safely(lambda: record_call(method, shown)), time.perf_counter())
            try:
                return request(self, method, url, *args, **kwargs)
            except Exception as error:
                call = getattr(self, "_vixen_call", (None, 0))[0]
                safely(failed, call, error)
                raise

        @functools.wraps(getresponse)
        def responding(self, *args, **kwargs):
            call, started = getattr(self, "_vixen_call", (None, 0))
            try:
                response = getresponse(self, *args, **kwargs)
                safely(answered, call, response.status, started)
                return response
            except Exception as error:
                safely(failed, call, error)
                raise
            finally:
                self._vixen_call = (None, 0)

        Connection.request = requesting
        Connection.getresponse = responding

    def watch_logging():
        import logging

        call_handlers = logging.Logger.callHandlers

        @functools.wraps(call_handlers)
        def handling(self, record):
            if current.get() is not None:
                def note():
                    message = record.getMessage()
                    if record.exc_info and record.exc_info[1] is not None:
                        error = record.exc_info[1]
                        frame = record.exc_info[2]
                        while frame is not None and frame.tb_next is not None:
                            frame = frame.tb_next
                        where = f" at {frame.tb_frame.f_code.co_filename}:{frame.tb_lineno}" if frame is not None else ""
                        message += f" ({type(error).__name__}: {error}{where})"
                    add("logs", {"level": record.levelname.lower(), "message": text(message), "context": text(record.name)})

                safely(note)
            return call_handlers(self, record)

        logging.Logger.callHandlers = handling

    def watch_print():
        original = builtins.print

        @functools.wraps(original)
        def printing(*values, **kwargs):
            if current.get() is not None and kwargs.get("file") in (None, sys.stdout, sys.stderr):
                def note():
                    frame = sys._getframe(3)  # note, safely, printing, then the caller
                    sep = kwargs.get("sep")
                    said = (" " if sep is None else sep).join(str(value) for value in values)
                    add("dumps", {"text": text(said), "source": f"{frame.f_code.co_filename}:{frame.f_lineno}"})

                safely(note)
            return original(*values, **kwargs)

        builtins.print = printing

    # ---- Patching modules as they're imported ------------------------------------------

    watchers = {
        "django.core.handlers.base": watch_django,
        "flask.app": watch_flask,
        "starlette.applications": watch_starlette,
        "sqlalchemy.engine": watch_sqlalchemy,
        "celery": watch_celery,
        "rq.queue": watch_rq,
        "httpx": watch_httpx,
    }

    class Loader(importlib.abc.Loader):
        def __init__(self, inner, watcher):
            self.inner = inner
            self.watcher = watcher

        def create_module(self, spec):
            return self.inner.create_module(spec)

        def exec_module(self, module):
            self.inner.exec_module(module)
            safely(self.watcher, module)

        def __getattr__(self, name):
            return getattr(self.inner, name)

    class Finder(importlib.abc.MetaPathFinder):
        def find_spec(self, name, path, target=None):
            watcher = watchers.pop(name, None)
            if watcher is None:
                return None
            try:
                spec = importlib.util.find_spec(name)
            except Exception:
                spec = None
            if spec is None or spec.loader is None or not hasattr(spec.loader, "exec_module"):
                return spec
            spec.loader = Loader(spec.loader, watcher)
            return spec

    for name in list(watchers):
        if name in sys.modules:
            safely(watchers.pop(name), sys.modules[name])
    sys.meta_path.insert(0, Finder())
    safely(watch_http_client)
    safely(watch_logging)
    safely(watch_print)


try:
    _vixen_runtime()
except Exception:
    pass


def _next_sitecustomize():
    """Load the sitecustomize this one stands in front of, if any, as Python would have."""
    import importlib.machinery

    here = os.path.dirname(os.path.abspath(__file__))
    rest = [entry for entry in sys.path if os.path.abspath(entry or ".") != here]
    spec = importlib.machinery.PathFinder.find_spec("sitecustomize", rest)
    if spec is not None and spec.loader is not None and os.path.abspath(spec.origin or "") != os.path.abspath(__file__):
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)


try:
    import importlib.util

    _next_sitecustomize()
except Exception:
    pass
