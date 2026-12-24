import { PercentDiscount } from "./percent-discount";

export class MemberDiscount extends PercentDiscount {
  label(): string {
    return "member discount";
  }
}
