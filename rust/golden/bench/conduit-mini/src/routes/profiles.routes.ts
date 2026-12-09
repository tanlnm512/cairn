import { Router } from "express";
import { requireAuth } from "../middleware/auth.middleware";
import { followUser } from "../controllers/profiles.controller";

export function mountProfileRoutes(router: Router): void {
  router.post("/profiles/:username/follow", requireAuth, followUser);
}
