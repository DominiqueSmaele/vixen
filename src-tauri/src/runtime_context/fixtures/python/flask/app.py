class Rule:
    def __init__(self, rule, endpoint):
        self.rule = rule
        self.endpoint = endpoint


class _Request:
    url_rule = None


request = _Request()


class Flask:
    def __init__(self, view):
        self.view = view

    def full_dispatch_request(self):
        return self.view()

    def wsgi_app(self, environ, start_response):
        request.url_rule = Rule("/orders/<int:id>", "orders.show")
        status, body = self.full_dispatch_request()
        start_response(status, [("Content-Type", "text/plain")])
        return [body.encode()]

    def __call__(self, environ, start_response):
        return self.wsgi_app(environ, start_response)
