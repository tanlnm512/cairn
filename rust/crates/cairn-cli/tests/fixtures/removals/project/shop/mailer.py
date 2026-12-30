def send_receipt(address, total):
    return (address, format_amount(total))


def format_amount(total):
    return f"{total:.2f}"


def notify_customer(customer):
    return send_receipt(customer["email"], customer["total"])
