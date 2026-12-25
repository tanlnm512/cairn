import { appendFile, readFile } from "node:fs/promises";
import { Injectable } from "@nestjs/common";
import { Order } from "./order";
import { OrderRepo } from "./order.repo";

@Injectable()
export class FileOrderRepo implements OrderRepo {
  private readonly path = "orders.jsonl";

  async save(order: Order): Promise<void> {
    await appendFile(this.path, JSON.stringify(order) + "\n");
  }

  async findOne(id: string): Promise<Order | null> {
    const text = await readFile(this.path, "utf8");
    const line = text.split("\n").find((row) => row.includes(id));
    return line ? JSON.parse(line) : null;
  }
}
