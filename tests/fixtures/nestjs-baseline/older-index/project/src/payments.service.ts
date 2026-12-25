import { PaymentGateway } from "src/payment.gateway";

export class PaymentsService {
  constructor(private readonly gateway: PaymentGateway) {}

  async pay(amount: number): Promise<string> {
    return this.gateway.charge(amount);
  }
}
