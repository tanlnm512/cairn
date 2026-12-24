# nestjs-shop

A small NestJS project for indexing tests. It is parsed, never installed or run.
It has no `.git`: a test copies it to a temporary folder and adds the marker there.

| Case | Where |
|---|---|
| `@Get()`, `@Post("bulk")` and a parameter path | `src/orders`, `src/items` |
| Object form of `@Controller`, list of paths | `src/items/items.controller.ts` |
| Constant as controller path | `src/reports/reports.controller.ts` |
| Two empty paths | `src/health/health.controller.ts` |
| Route decorators without `@Controller` | `src/stock/stock.client.ts` |
| Express-style route | `src/webhooks/webhooks.router.ts` |
| Controller and service with one method name | `create` in `src/orders`, `findAll` in `src/items` |
| Interface with two real implementations and one in a test file | `OrderRepo` in `src/orders` |
| Abstract class, inherited methods, abstract call on `this` | `PriceRule` in `src/pricing` |
| Generic interface | `Store<T>` in `src/users` |
| Renamed import | `AuditLog as Trail` in `src/orders/orders.service.ts` |
| Re-export that leads to one type, and to a name two types share | `Clock` and `Formatter` in `src/shared/index.ts` |
| `src/...` import | `src/items/items.controller.ts` |
| Library type and array field whose method names also exist here | `this.http.get`, `this.recent.push` in `src/items/items.service.ts` |
| Two classes with one name | `Formatter` in `src/reports/csv` and `src/reports/json` |
| Generated file | `src/generated/api-types.ts` |
