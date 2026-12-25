import { Order } from "../orders/order";

export abstract class PriceRule {
  abstract discount(order: Order): number;

  label(): string {
    return "standard price";
  }

  apply(order: Order): number {
    return this.round(order.total - this.discount(order));
  }

  round(amount: number): number {
    return Math.round(amount * 100) / 100;
  }
}
