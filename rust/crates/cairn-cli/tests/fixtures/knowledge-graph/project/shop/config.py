CURRENCY = "EUR"


def load_config(overrides):
    return {"currency": CURRENCY, **overrides}
