import { sendMail } from "mail-driver";

export async function notifyAuthor(slug: string, comment: unknown) {
  await sendMail("author of " + slug, comment);
}
