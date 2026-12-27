import functools
from dataclasses import dataclass
from typing import Callable, Protocol


def round_up(value):
    return int(value) + 1


def priced(item):
    return round_up(item)


@dataclass
class Item:
    name: str
    price: int = 0

    def total(self):
        return self.taxed() + round_up(self.price)

    def taxed(self):
        return self.price * 2

    @property
    def label(self):
        return self.name.upper()

    @staticmethod
    def free():
        return Item("free")

    @classmethod
    def of(cls, name):
        return cls(name)


class Special(Item):
    def taxed(self):
        return super().taxed() - 1


class Sized(Protocol):
    def size(self) -> int: ...


class Box:
    def __init__(self, items):
        self.items = items

    def size(self) -> int:
        return len(self)

    def __len__(self):
        return round_up(1)

    def __enter__(self):
        return self

    def __exit__(self, *why):
        return None

    def __iter__(self):
        return iter(self.items)

    def __getitem__(self, at):
        return self.items[at]

    def __add__(self, other):
        return Box(self.items + other.items)


def logged(function):
    @functools.wraps(function)
    def around(*args):
        return function(*args)
    return around


@logged
def decorated():
    return round_up(2)


def measure(thing: Sized) -> int:
    return thing.size()


def apply(function: Callable[[int], int], value: int) -> int:
    return function(value)
