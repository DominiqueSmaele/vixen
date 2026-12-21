listeners = {}


def listen(target, name, function):
    listeners.setdefault(name, []).append(function)
