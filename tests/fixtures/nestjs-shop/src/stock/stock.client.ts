import { Get, Post } from "declarative-http-client";

export class StockClient {
  @Get("stock")
  async levels(): Promise<number[]> {
    return [];
  }

  @Post("stock/reserve")
  async reserve(sku: string): Promise<boolean> {
    return sku.length > 0;
  }
}
