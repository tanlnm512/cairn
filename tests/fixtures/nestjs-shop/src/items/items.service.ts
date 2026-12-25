import { HttpService } from "@nestjs/axios";
import { Injectable } from "@nestjs/common";
import { Clock } from "../shared";
import { Item } from "./item";

@Injectable()
export class ItemsService {
  private readonly recent: Item[] = [];

  constructor(
    private readonly clock: Clock,
    private readonly http: HttpService,
  ) {}

  findAll(): Item[] {
    return this.recent;
  }

  newest(): Item[] {
    return this.recent.slice(-3);
  }

  remember(sku: string): void {
    this.recent.push({ sku, seenAt: this.clock.now() });
  }

  refresh(sku: string) {
    return this.http.get(`/catalog/${sku}`);
  }
}
