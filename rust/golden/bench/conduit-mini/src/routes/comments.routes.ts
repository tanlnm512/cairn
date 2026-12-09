import { Router } from "express";
import { requireAuth } from "../middleware/auth.middleware";
import { addComment } from "../controllers/comments.controller";

export function mountCommentRoutes(router: Router): void {
  router.post("/articles/:slug/comments", requireAuth, addComment);
}
