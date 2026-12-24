import { PaymentGateway } from "src/payment.gateway";

export class CardGateway implements PaymentGateway {
  async charge(amount: number): Promise<string> {
    return "card-" + amount;
  }
}
