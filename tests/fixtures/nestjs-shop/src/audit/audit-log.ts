import { Injectable } from "@nestjs/common";
import { EventQueue } from "../shared/event-queue";

@Injectable()
export class AuditLog {
  constructor(private readonly queue: EventQueue) {}

  record(message: string): void {
    this.queue.push(message);
  }
}
