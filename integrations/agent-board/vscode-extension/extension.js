const vscode = require("vscode");
const { spawn } = require("child_process");
const fs = require("fs");
const path = require("path");

function activate(context) {
  const item = vscode.window.createStatusBarItem(vscode.StatusBarAlignment.Left, 100);
  item.name = "agent-board";
  item.command = "agentBoard.refresh";
  item.show();
  context.subscriptions.push(item);

  const provider = new StatusView();
  context.subscriptions.push(
    vscode.window.registerWebviewViewProvider("agentBoard.status", provider)
  );
  context.subscriptions.push(
    vscode.commands.registerCommand("agentBoard.refresh", () => refresh(item, provider))
  );
  refresh(item, provider);
}

function refresh(item, provider) {
  const boardDb = resolveBoardDb();
  if (!boardDb) {
    item.text = "agent-board: unavailable";
    provider.show("No board database found. Set agentBoard.boardDb or HUNT_BOARD_DB, or run agent-board init.");
    return;
  }
  const child = spawn("agent-board", ["status", "--board-db", boardDb], {
    stdio: ["ignore", "pipe", "pipe"],
  });
  let stdout = "";
  child.stdout.on("data", (chunk) => {
    stdout += chunk.toString();
  });
  child.on("close", (code) => {
    if (code === 0) {
      item.text = "agent-board: ready";
      provider.show(stdout);
    } else {
      item.text = "agent-board: unavailable";
      provider.show("agent-board status failed for " + boardDb);
    }
  });
  child.on("error", () => {
    item.text = "agent-board: missing";
    provider.show("agent-board is not on PATH.");
  });
}

function resolveBoardDb() {
  const configured = vscode.workspace.getConfiguration("agentBoard").get("boardDb");
  if (typeof configured === "string" && configured.trim() !== "") {
    return configured;
  }
  const fromEnv = process.env.HUNT_BOARD_DB;
  if (typeof fromEnv === "string" && fromEnv.trim() !== "") {
    return fromEnv;
  }
  const folders = vscode.workspace.workspaceFolders || [];
  for (const folder of folders) {
    const found = nearestBoard(folder.uri.fsPath);
    if (found) {
      return found;
    }
  }
  return null;
}

function nearestBoard(start) {
  let current = path.resolve(start);
  for (;;) {
    const candidate = path.join(current, ".agent-board", "board.db");
    if (fs.existsSync(candidate)) {
      return candidate;
    }
    const parent = path.dirname(current);
    if (parent === current) {
      return null;
    }
    current = parent;
  }
}

class StatusView {
  resolveWebviewView(webviewView) {
    this.view = webviewView;
    webviewView.webview.options = { enableScripts: false };
    webviewView.webview.html = page("Waiting for agent-board status.");
  }

  show(text) {
    if (this.view) {
      this.view.webview.html = page(text);
    }
  }
}

function page(text) {
  const escaped = text
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;");
  return `<!DOCTYPE html><html><body><pre>${escaped}</pre></body></html>`;
}

function deactivate() {}

module.exports = { activate, deactivate, resolveBoardDb, nearestBoard };
