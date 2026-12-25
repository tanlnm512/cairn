export function requireText(text: string) {
  if (!text) {
    throw new Error("comment text is empty");
  }
}
