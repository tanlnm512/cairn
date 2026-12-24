def settle(payments):
    return sum(net_amount(payment) for payment in payments)


def net_amount(payment):
    return payment["amount"] - payment["fee"]
