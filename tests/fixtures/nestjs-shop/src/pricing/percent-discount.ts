import { Order } from "../orders/order";
import { PriceRule } from "./price-rule";

export class PercentDiscount extends PriceRule {
  discount(order: Order): number {
    return order.total * 0.1;
  }
}
