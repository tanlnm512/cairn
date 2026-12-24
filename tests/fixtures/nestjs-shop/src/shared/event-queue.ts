export class EventQueue {
  private size = 0;

  push(event: string): number {
    this.size += event.length > 0 ? 1 : 0;
    return this.size;
  }
}
