from shop.payments import refund_card
from shop.stock import release_stock


class OrderBook:
    def __init__(self):
        self.orders = {}

    def cancel_order(self, order_id):
        order = self.orders.pop(order_id)
        release_stock(order)
        refund_card(order)
        return order


def save(book, store):
    store["orders"] = book.orders
