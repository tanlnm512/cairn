import { Router } from "express";
import { requireAuth } from "../middleware/auth.middleware";
import { createArticle, deleteArticle, favoriteArticle } from "../controllers/articles.controller";

export function mountArticleRoutes(router: Router): void {
  router.post("/articles", requireAuth, createArticle);
  router.delete("/articles/:slug", requireAuth, deleteArticle);
  router.post("/articles/:slug/favorite", requireAuth, favoriteArticle);
}
