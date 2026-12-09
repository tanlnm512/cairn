import { Router } from "express";
import { requireAuth } from "../middleware/auth.middleware";
import { currentUser, login, register } from "../controllers/users.controller";

export function mountUserRoutes(router: Router): void {
  router.post("/users", register);
  router.post("/users/login", login);
  router.get("/user", requireAuth, currentUser);
}
