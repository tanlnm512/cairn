import { table, nextId } from "../lib/db";

export interface UserRecord {
  id: number;
  email: string;
  username: string;
  passwordHash: string;
  bio: string;
  image: string | null;
}

function users(): UserRecord[] {
  return table("users") as unknown as UserRecord[];
}

export function findUserByEmail(email: string): UserRecord | undefined {
  return users().find((u) => u.email === email);
}

export function findUserByUsername(username: string): UserRecord | undefined {
  return users().find((u) => u.username === username);
}

export function findUserById(id: number): UserRecord | undefined {
  return users().find((u) => u.id === id);
}

export function insertUser(email: string, username: string, passwordHash: string): UserRecord {
  const user: UserRecord = { id: nextId(), email, username, passwordHash, bio: "", image: null };
  users().push(user);
  return user;
}
