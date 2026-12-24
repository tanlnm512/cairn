import { Controller, Get } from "@nestjs/common";
import { ReportsService } from "./reports.service";

export const REPORTS_PATH = "reports";

@Controller(REPORTS_PATH)
export class ReportsController {
  constructor(private readonly reports: ReportsService) {}

  @Get("daily")
  daily(): string {
    return this.reports.daily();
  }
}
