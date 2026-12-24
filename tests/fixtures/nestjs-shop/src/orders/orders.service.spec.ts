import { AuditLog } from "../audit/audit-log";
import { FlatDiscount } from "../pricing/flat-discount";
import { PricingService } from "../pricing/pricing.service";
import { EventQueue } from "../shared/event-queue";
import { Order } from "./order";
import { OrderRepo } from "./order.repo";
import { OrdersService } from "./orders.service";

export class InMemoryOrderRepo implements OrderRepo {
  private readonly rows = new Map<string, Order>();

  async save(order: Order): Promise<void> {
    this.rows.set(order.id, order);
  }

  async findOne(id: string): Promise<Order | null> {
    return this.rows.get(id) ?? null;
  }
}

describe("OrdersService", () => {
  it("stores a created order", async () => {
    const repo = new InMemoryOrderRepo();
    const pricing = new PricingService(new FlatDiscount());
    const service = new OrdersService(repo, pricing, new AuditLog(new EventQueue()));
    await service.create({ id: "a", total: 20 });
    expect(await repo.findOne("a")).toBeTruthy();
  });
});
