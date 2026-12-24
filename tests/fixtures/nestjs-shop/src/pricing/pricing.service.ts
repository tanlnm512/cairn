import { Injectable } from "@nestjs/common";
import { Order } from "../orders/order";
import { PriceRule } from "./price-rule";

@Injectable()
export class PricingService {
  constructor(private readonly rule: PriceRule) {}

  priceOf(order: Order): number {
    return this.rule.apply(order);
  }

  preview(order: Order): string {
    return `${this.rule.label()}: ${this.rule.discount(order)}`;
  }
}
