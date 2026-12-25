import { query } from "./database";

export async function insertComment(slug: string, text: string) {
  return query("INSERT INTO comments VALUES ($1, $2)", [slug, text]);
}

export async function selectComments(slug: string) {
  return query("SELECT * FROM comments WHERE slug = $1", [slug]);
}
