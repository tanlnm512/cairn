from shop.config import CURRENCY


def refund_card(order):
    return {"card": order["card"], "amount": order["total"], "currency": CURRENCY}


def save(payment, store):
    store.setdefault("payments", []).append(payment)
