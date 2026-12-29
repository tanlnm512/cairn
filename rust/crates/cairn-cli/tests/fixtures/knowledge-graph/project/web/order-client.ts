export interface OrderView {
  id: string;
  total: number;
}

export class OrderClient {
  async cancelOrder(order: OrderView): Promise<void> {
    await fetch(`/orders/${order.id}`, { method: "DELETE" });
  }
}
