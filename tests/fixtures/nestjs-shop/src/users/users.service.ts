import { Inject, Injectable } from "@nestjs/common";
import { Store } from "./store";
import { User } from "./user.store";

export const USER_STORE = Symbol("UserStore");

@Injectable()
export class UsersService {
  constructor(@Inject(USER_STORE) private readonly users: Store<User>) {}

  nameOf(id: string): string {
    return this.users.get(id)?.name ?? "unknown";
  }
}
