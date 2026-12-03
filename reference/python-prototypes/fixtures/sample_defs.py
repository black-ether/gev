"""Sample for defs_scan: Python via ast."""

MAX_RETRIES = 3
default_name, timeout = "x", 30


class Animal:
    species = "unknown"

    def __init__(self, name):
        self.name = name
        local = 1

    def speak(self):
        return "..."


class Dog(Animal):
    def bark(self):
        volume = 10
        return "woof"


async def fetch(url):
    data = await get(url)
    return data


def helper():
    def nested():
        return 1
    return nested()


# A commented-out def should not count:
# def fake():
#     pass
