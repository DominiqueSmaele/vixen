from . import event


class _Dialect:
    name = "postgresql"


class Engine:
    dialect = _Dialect()

    def execute(self, statement, parameters):
        connection = _Connection(self)
        for function in event.listeners.get("before_cursor_execute", []):
            function(connection, None, statement, parameters, None, False)
        for function in event.listeners.get("after_cursor_execute", []):
            function(connection, None, statement, parameters, None, False)


class _Connection:
    def __init__(self, engine):
        self.engine = engine
        self.info = {}
