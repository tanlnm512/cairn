import { Injectable } from "@nestjs/common";
import { Formatter } from "./csv/formatter";

@Injectable()
export class ReportsService {
  constructor(private readonly formatter: Formatter) {}

  daily(): string {
    return this.formatter.format(["day", "orders"]);
  }
}
