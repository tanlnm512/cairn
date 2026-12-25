import { Injectable } from "@nestjs/common";
import { Formatter } from "../shared";

@Injectable()
export class ExportService {
  constructor(private readonly formatter: Formatter) {}

  exportAll(rows: string[]): string {
    return this.formatter.format(rows);
  }
}
