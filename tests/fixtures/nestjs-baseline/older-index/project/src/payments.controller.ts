import { Body, Controller, Post } from "@nestjs/common";
import { PaymentsService } from "src/payments.service";

@Controller("payments")
export class PaymentsController {
  constructor(private readonly payments: PaymentsService) {}

  @Post()
  async createPayment(@Body() body: { amount: number }): Promise<string> {
    return this.payments.pay(body.amount);
  }
}
