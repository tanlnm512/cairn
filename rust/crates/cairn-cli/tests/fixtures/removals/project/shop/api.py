def persist(target, data):
    target.save(data)


def handle_cancel(book, order_id):
    return book.cancel_order(order_id)
