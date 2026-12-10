import {
  findUserByEmail,
  findUserById,
  findUserByUsername,
  insertUser,
  UserRecord,
} from "../repositories/user.repository";
import { hashPassword, verifyPassword } from "./password.service";
import { signToken } from "./token.service";
import { notFound, unauthorized, unprocessable } from "../lib/errors";

export interface UserView {
  email: string;
  username: string;
  bio: string;
  image: string | null;
  token: string;
}

function toUserView(user: UserRecord): UserView {
  return {
    email: user.email,
    username: user.username,
    bio: user.bio,
    image: user.image,
    token: signToken(user.id),
  };
}

export function registerAccount(email: string, username: string, password: string): UserView {
  if (findUserByEmail(email)) {
    throw unprocessable("email", "has already been taken");
  }
  if (findUserByUsername(username)) {
    throw unprocessable("username", "has already been taken");
  }
  const user = insertUser(email, username, hashPassword(password));
  return toUserView(user);
}

export function authenticate(email: string, password: string): UserView {
  const user = findUserByEmail(email);
  if (!user || !verifyPassword(password, user.passwordHash)) {
    throw unauthorized("email or password is invalid");
  }
  return toUserView(user);
}

export function loadCurrentUser(userId: number): UserView {
  const user = findUserById(userId);
  if (!user) {
    throw notFound("user");
  }
  return toUserView(user);
}
