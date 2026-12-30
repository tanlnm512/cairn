import test from "node:test";
import assert from "node:assert/strict";
import Module from "node:module";
import * as older from "./baselinePanel";
import { panelView, parseFilePayload, renderPanelHtml } from "../src/panel/compassModel";
import type { ServerManager } from "../src/server";

const MEMORY = { id: "memory/tribal/m1", type: "pattern", title: "src/demo retry rule", body: "Retry twice." };
const ANSWER = { path: "src/demo/core.py", module: "src/demo", memories: [MEMORY] };
const EMPTY_ANSWER = { ...ANSWER, memories: [] };

function render(answer: unknown): string {
  return renderPanelHtml(panelView(parseFilePayload(answer), null));
}

/** Titles of the panels the real registration opens in a stand-in editor. */
function openedPanelTitles(): string[] {
  const titles: string[] = [];
  const editor = {
    ViewColumn: { Beside: -2 },
    window: {
      activeTextEditor: { document: { uri: { scheme: "file", fsPath: "/ws/src/demo/core.py" } } },
      onDidChangeActiveTextEditor: () => ({ dispose() {} }),
      createWebviewPanel: (_viewType: string, title: string) => {
        titles.push(title);
        return { webview: { html: "" }, onDidDispose: () => ({ dispose() {} }) };
      },
    },
    workspace: { getWorkspaceFolder: () => ({}), asRelativePath: () => ANSWER.path },
  };
  const loader = Module as unknown as { _load(request: string, ...rest: unknown[]): unknown };
  const load = loader._load;
  loader._load = (request, ...rest) => (request === "vscode" ? editor : load.call(loader, request, ...rest));
  try {
    const { registerMemoryPanel } = require("../src/panel/compass") as typeof import("../src/panel/compass");
    // A server that is not served yet keeps the panel from sending a request.
    const manager = { states: () => [{ root: "/ws", phase: "connecting", index: "unknown" }] };
    registerMemoryPanel({ subscriptions: [] } as never, manager as unknown as ServerManager);
  } finally {
    loader._load = load;
  }
  return titles;
}

test("panel shows memories only as cairn memory", () => {
  assert.deepEqual(openedPanelTitles(), ["cairn memory"]);

  const listed = render({ ...ANSWER, compass: { found: true, title: "demo core", body: "entry points" } });
  assert.match(listed, /src\/demo retry rule/);
  assert.match(listed, /Retry twice\./);
  assert.doesNotMatch(listed, /compass|demo core|entry points/i);

  assert.match(render(EMPTY_ANSWER), /No memory content for <code>src\/demo\/core\.py<\/code>\./);
});

test("older panel reads the new answer", () => {
  for (const answer of [ANSWER, EMPTY_ANSWER]) {
    const payload = older.parseFilePayload(answer);
    assert.equal(payload.compass.found, false);
    const view = older.panelView(payload, null);
    assert.equal(view.kind, answer.memories.length ? "content" : "empty");
    const html = older.renderPanelHtml(view);
    assert.doesNotMatch(html, /<h2>Compass/);
    assert.equal(html.includes(MEMORY.title), answer.memories.length > 0);
  }
});
