import express from "express";
import { mountUserRoutes } from "./routes/users.routes";
import { mountArticleRoutes } from "./routes/articles.routes";
import { mountProfileRoutes } from "./routes/profiles.routes";
import { mountCommentRoutes } from "./routes/comments.routes";
import { handleErrors } from "./middleware/errors.middleware";

export function createApp(): express.Express {
  const app = express();
  app.use(express.json());
  const api = express.Router();
  mountUserRoutes(api);
  mountArticleRoutes(api);
  mountProfileRoutes(api);
  mountCommentRoutes(api);
  app.use("/api", api);
  app.use(handleErrors);
  return app;
}
