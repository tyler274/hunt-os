const vscode = require("vscode");
const { spawn } = require("child_process");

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
  const child = spawn("agent-board", ["status"], { stdio: ["ignore", "pipe", "pipe"] });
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
      provider.show("Run agent-board init in this folder, then refresh.");
    }
  });
  child.on("error", () => {
    item.text = "agent-board: missing";
    provider.show("agent-board is not on PATH.");
  });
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

module.exports = { activate, deactivate };
