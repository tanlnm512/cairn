# Cancel rules

An order can be cancelled until it is packed. See [returns](returns.md#later) and
[the order code](../../repo/shop/orders.py). `cancel_order` does the work and
`refund_card()` pays the card back.

The policy is knowledge/spec/refund-policy. The [old rules](old-rules.md) are gone.
