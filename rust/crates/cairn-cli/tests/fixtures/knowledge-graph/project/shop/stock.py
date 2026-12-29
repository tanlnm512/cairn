def release_stock(order):
    for line in order["lines"]:
        restock(line["sku"], line["count"])


def restock(sku, count):
    return (sku, count)


def save(levels, store):
    store["stock"] = levels
