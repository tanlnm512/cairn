function shorten(text) {
  return trimEnd(text).slice(0, 10);
}

function trimEnd(text) {
  return text.replace(/\s+$/, "");
}

module.exports = { shorten };
