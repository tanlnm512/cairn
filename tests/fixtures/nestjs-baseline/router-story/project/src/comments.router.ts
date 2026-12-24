import { Router } from "express";
import { addComment, listComments } from "./comments.service";

export const router = Router();

export async function createComment(req, res) {
  const comment = await addComment(req.params.slug, req.body.text);
  res.status(201).json(comment);
}

export async function readComments(req, res) {
  res.json(await listComments(req.params.slug));
}

router.post("/articles/:slug/comments", createComment);
router.get("/articles/:slug/comments", readComments);
