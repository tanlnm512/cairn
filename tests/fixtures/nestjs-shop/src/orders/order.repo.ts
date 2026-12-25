import { Order } from "./order";

export const ORDER_REPO = Symbol("OrderRepo");

export interface OrderRepo {
  save(order: Order): Promise<void>;
  findOne(id: string): Promise<Order | null>;
}
