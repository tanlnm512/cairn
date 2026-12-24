import { requireText } from "./validation";
import { insertComment, selectComments } from "./comments.store";
import { notifyAuthor } from "./notifications";

export async function addComment(slug: string, text: string) {
  requireText(text);
  const comment = await insertComment(slug, text);
  await notifyAuthor(slug, comment);
  return comment;
}

export async function listComments(slug: string) {
  return selectComments(slug);
}
