import shop
import shop.stock as stock
from shop import more
from shop import Item, priced as cost
from shop.stock import Box, Special, apply, decorated, measure, round_up

TABLE = {"cost": cost}


def direct():
    return cost(1) + stock.round_up(2) + shop.priced(3)


def through_class():
    item = Item("a")
    return item.total() + len(item.label)


def through_static():
    return Item.free().taxed() + Item.of("b").taxed()


def through_annotation(item: Item):
    return item.taxed()


def through_nothing(item):
    return item.taxed()


def through_table(name):
    return TABLE[name](1)


def through_name(name):
    return getattr(stock, name)(1)


def through_operators():
    with Box([1]) as box:
        both = box + Box([2])
        for one in both:
            round_up(one)
        return both[0] + measure(both)


def inner():
    def far():
        return round_up(1)

    near = lambda value: round_up(value)
    return far() + near(2) + sum(round_up(x) for x in [1])


def values():
    return apply(round_up, 1) + decorated() + sorted([1], key=round_up)[0]


def shadowed():
    round_up = str
    return round_up(1)


def either(flag):
    call = cost if flag else round_up
    return call(1)


def main():
    direct()
    through_class()
    through_static()
    through_annotation(Special("s"))
    through_nothing(Special("s"))
    through_table("cost")
    through_name("round_up")
    through_operators()
    inner()
    values()
    shadowed()
    either(True)
    either(False)
    more.run()


if __name__ == "__main__":
    main()
