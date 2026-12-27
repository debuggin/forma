"""Kinds of call beside those in use.py: ä name with two bytes stands before a call here."""
import asyncio
import functools

try:
    import nowhere_to_be_found as lost
except ImportError:
    lost = None

from . import stock
from .stock import *
from .tools import helper


class Base:
    def __init__(self, size):
        self.size = size
        self.start()

    def start(self):
        return round_up(self.size)

    @classmethod
    def make(cls):
        return cls(1)

    @property
    def width(self):
        return self.size

    @width.setter
    def width(self, value):
        self.size = helper(value)

    def __contains__(self, one):
        return True

    def __delitem__(self, one):
        return None

    def __str__(self):
        return "base"

    def __call__(self, value):
        return helper(value)

    class Inner:
        def deep(self):
            return stock.priced(1)


class Derived(Base):
    def __init__(self, size):
        super().__init__(size)
        self.other = 1

    def start(self):
        return super().start()


async def later():
    return helper(1)


async def ticks():
    yield helper(2)


class Door:
    async def __aenter__(self):
        return self

    async def __aexit__(self, *why):
        return None


async def waits():
    async with Door():
        await later()
    async for one in ticks():
        helper(one)


def given(value=helper(3)):
    return value


def missing():
    return lost.priced(1) if lost else helper(0)


def many():
    missing()
    ä = "ää"; one = helper(4)
    both = Derived.make()
    both.width = 3
    del both[0]
    text = f"{both} {both.width!r}"
    found = 1 in both and 0 < helper(5) < 9
    return Base.Inner().deep() + both(1) + functools.partial(helper, 1)() + given() + len(ä + text) + one + found


def run():
    many()
    asyncio.run(waits())
