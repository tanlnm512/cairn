import { Store } from "./store";

export interface User {
  id: string;
  name: string;
}

export class UserStore implements Store<User> {
  private readonly users: Record<string, User> = {};

  get(id: string): User | undefined {
    return this.users[id];
  }
}
