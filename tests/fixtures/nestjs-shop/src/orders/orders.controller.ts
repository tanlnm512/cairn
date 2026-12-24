import { Body, Controller, Get, Param, Post } from "@nestjs/common";
import { Order } from "./order";
import { OrdersService } from "./orders.service";

@Controller("orders")
export class OrdersController {
  constructor(private readonly orders: OrdersService) {}

  @Post("bulk")
  async create(@Body() order: Order): Promise<Order> {
    return this.orders.create(order);
  }

  @Get(":id")
  async findOne(@Param("id") id: string): Promise<Order | null> {
    return this.orders.findOne(id);
  }
}
