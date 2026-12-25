const { shorten } = require("./strings");

class Panel {
  open() {
    return this.log(shorten("opened"));
  }

  log(message) {
    return message;
  }
}

function makePanel() {
  return new Panel();
}

function openPanel() {
  const panel = makePanel();
  return panel.open();
}

module.exports = { makePanel, openPanel };
