# A Python app for the reporter's tests: an orders page that queries, logs, prints, calls
# another server with http.client and answers 422.
import http.client
import logging
import os
from urllib.parse import urlsplit
from wsgiref.simple_server import WSGIRequestHandler, make_server

from flask import Flask
from sqlalchemy.engine import Engine

external = urlsplit(os.environ["EXTERNAL_URL"])


def view():
    Engine().execute("select * from orders where id = %(id)s", {"id": 7})
    logging.getLogger("shop").error("Payment failed")
    print("total", 1999)
    connection = http.client.HTTPConnection(external.hostname, external.port)
    connection.request("POST", "/charges")
    connection.getresponse().read()
    return "422 Unprocessable Entity", "checked\n"


class Quiet(WSGIRequestHandler):
    def log_message(self, *args):
        pass


make_server("127.0.0.1", int(os.environ["PORT"]), Flask(view), handler_class=Quiet).serve_forever()
