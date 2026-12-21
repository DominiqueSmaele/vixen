# Just enough of Flask for the reporter's tests: an app object with wsgi_app and
# full_dispatch_request, and the request it dispatches.
from .app import Flask, request  # noqa: F401
