import { Inject, Injectable } from "@nestjs/common";
import { AuditLog as Trail } from "../audit/audit-log";
import { PricingService } from "../pricing/pricing.service";
import { Order } from "./order";
import { ORDER_REPO, OrderRepo } from "./order.repo";

@Injectable()
export class OrdersService {
  constructor(
    @Inject(ORDER_REPO) private readonly repo: OrderRepo,
    private readonly pricing: PricingService,
    private readonly trail: Trail,
  ) {}

  async create(order: Order): Promise<Order> {
    const priced = { ...order, total: this.pricing.priceOf(order) };
    await this.repo.save(priced);
    this.trail.record("order created");
    return priced;
  }

  async findOne(id: string): Promise<Order | null> {
    return this.repo.findOne(id);
  }
}
