import { HttpModule } from "@nestjs/axios";
import { Module } from "@nestjs/common";
import { AuditLog } from "./audit/audit-log";
import { HealthController } from "./health/health.controller";
import { ItemsController } from "./items/items.controller";
import { ItemsService } from "./items/items.service";
import { ORDER_REPO } from "./orders/order.repo";
import { OrdersController } from "./orders/orders.controller";
import { OrdersService } from "./orders/orders.service";
import { SqlOrderRepo } from "./orders/sql-order.repo";
import { MemberDiscount } from "./pricing/member-discount";
import { PriceRule } from "./pricing/price-rule";
import { PricingService } from "./pricing/pricing.service";
import { ReportsController } from "./reports/reports.controller";
import { ReportsService } from "./reports/reports.service";
import { Clock } from "./shared";
import { EventQueue } from "./shared/event-queue";
import { UserStore } from "./users/user.store";
import { USER_STORE, UsersService } from "./users/users.service";

@Module({
  imports: [HttpModule],
  controllers: [HealthController, ItemsController, OrdersController, ReportsController],
  providers: [
    AuditLog,
    Clock,
    EventQueue,
    ItemsService,
    OrdersService,
    PricingService,
    ReportsService,
    UsersService,
    { provide: ORDER_REPO, useClass: SqlOrderRepo },
    { provide: PriceRule, useClass: MemberDiscount },
    { provide: USER_STORE, useClass: UserStore },
  ],
})
export class AppModule {}
