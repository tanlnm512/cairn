import { Controller, Get } from "@nestjs/common";
import { ItemsService } from "src/items/items.service";
import { Item } from "./item";

@Controller({ path: "items", version: "1" })
export class ItemsController {
  constructor(private readonly items: ItemsService) {}

  @Get()
  findAll(): Item[] {
    return this.items.findAll();
  }

  @Get(["featured", "popular"])
  highlights(): Item[] {
    return this.items.newest();
  }
}
