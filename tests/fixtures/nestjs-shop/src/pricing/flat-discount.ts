import { PriceRule } from "./price-rule";

export class FlatDiscount extends PriceRule {
  discount(): number {
    return 5;
  }

  label(): string {
    return "flat discount";
  }
}
