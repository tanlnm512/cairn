import { Injectable } from "@nestjs/common";
import { DataSource } from "typeorm";
import { Order } from "./order";
import { OrderRepo } from "./order.repo";

export function toRow(order: Order): unknown[] {
  return [order.id, order.total];
}

@Injectable()
export class SqlOrderRepo implements OrderRepo {
  constructor(private readonly db: DataSource) {}

  async save(order: Order): Promise<void> {
    await this.db.query("INSERT INTO orders VALUES ($1, $2)", toRow(order));
  }

  async findOne(id: string): Promise<Order | null> {
    const rows = await this.db.query("SELECT * FROM orders WHERE id = $1", [id]);
    return rows[0] ?? null;
  }
}
