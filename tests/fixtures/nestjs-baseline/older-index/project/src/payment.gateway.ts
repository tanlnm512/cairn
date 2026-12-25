export interface PaymentGateway {
  charge(amount: number): Promise<string>;
}
