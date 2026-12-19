const assert = require("assert");
const fs = require("fs");
const os = require("os");
const path = require("path");
const { spawnSync } = require("child_process");

const extensionPath = path.join(__dirname, "extension.js");

function writeFakeBinary(dir, logPath) {
  const bin = path.join(dir, "agent-board");
  fs.writeFileSync(
    bin,
    `#!/bin/sh
printf '%s\\n' "$@" > "${logPath}"
if [ "$1" = "status" ] && [ "$2" = "--board-db" ] && [ -n "$3" ]; then
  if [ "$AGENT_BOARD_FAKE_FAIL" = "1" ]; then
    echo "status failed" >&2
    exit 1
  fi
  echo "board-ok:$3"
  exit 0
fi
echo "unexpected argv" >&2
exit 2
`,
    { mode: 0o755 }
  );
}

function runRefresh(env, workspace, setting) {
  const resultPath = path.join(
    os.tmpdir(),
    `agent-board-ext-result-${process.pid}-${Date.now()}-${Math.random().toString(16).slice(2)}.json`
  );
  const script = `
    const fs = require("fs");
    const Module = require("module");
    const original = Module._load;
    const setting = ${JSON.stringify(setting || "")};
    const workspace = ${JSON.stringify(workspace || "")};
    const resultPath = ${JSON.stringify(resultPath)};
    const state = { text: "", html: "" };
    const item = {
      name: "",
      command: "",
      show() {},
    };
    Object.defineProperty(item, "text", {
      get() { return state.text; },
      set(value) { state.text = value; },
    });
    Module._load = function (request, parent, isMain) {
      if (request === "vscode") {
        return {
          StatusBarAlignment: { Left: 1 },
          window: {
            createStatusBarItem() { return item; },
            registerWebviewViewProvider(_id, provider) {
              let html = "";
              const view = { webview: { options: {} } };
              Object.defineProperty(view.webview, "html", {
                get() { return html; },
                set(value) {
                  html = value;
                  state.html = value;
                  if (value.indexOf("Waiting for agent-board status.") === -1) {
                    fs.writeFileSync(resultPath, JSON.stringify(state));
                  }
                },
              });
              provider.resolveWebviewView(view);
              return { dispose() {} };
            },
          },
          commands: { registerCommand() { return { dispose() {} }; } },
          workspace: {
            getConfiguration() {
              return { get() { return setting; } };
            },
            workspaceFolders: workspace ? [{ uri: { fsPath: workspace } }] : [],
          },
        };
      }
      return original.apply(this, arguments);
    };
    const ext = require(${JSON.stringify(extensionPath)});
    ext.activate({ subscriptions: [] });
    setTimeout(() => {
      if (!fs.existsSync(resultPath)) {
        fs.writeFileSync(resultPath, JSON.stringify(state));
      }
      process.exit(0);
    }, 1500);
  `;
  const ran = spawnSync(process.execPath, ["-e", script], {
    env,
    encoding: "utf8",
    timeout: 5000,
  });
  const result = fs.existsSync(resultPath)
    ? JSON.parse(fs.readFileSync(resultPath, "utf8"))
    : { text: "", html: "" };
  if (fs.existsSync(resultPath)) {
    fs.unlinkSync(resultPath);
  }
  return { ran, result };
}

function main() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "agent-board-ext-"));
  const binDir = path.join(root, "bin");
  const project = path.join(root, "project");
  const nested = path.join(project, "src");
  fs.mkdirSync(binDir);
  fs.mkdirSync(path.join(project, ".agent-board"), { recursive: true });
  fs.mkdirSync(nested);
  const board = path.join(project, ".agent-board", "board.db");
  fs.writeFileSync(board, "sqlite-bytes");
  const before = fs.readFileSync(board);
  const other = path.join(root, "other.db");
  fs.writeFileSync(other, "sqlite");
  const logPath = path.join(root, "argv.log");
  writeFakeBinary(binDir, logPath);

  const baseEnv = {
    ...process.env,
    PATH: binDir + path.delimiter + process.env.PATH,
  };
  delete baseEnv.HUNT_BOARD_DB;
  delete baseEnv.AGENT_BOARD_FAKE_FAIL;

  const walked = runRefresh(baseEnv, nested, "");
  assert.strictEqual(walked.ran.status, 0, walked.ran.stderr);
  assert.deepStrictEqual(fs.readFileSync(logPath, "utf8").trim().split("\n"), [
    "status",
    "--board-db",
    board,
  ]);
  assert.strictEqual(walked.result.text, "agent-board: ready");
  assert.ok(walked.result.html.includes("board-ok:" + board), walked.result.html);
  assert.deepStrictEqual(fs.readFileSync(board), before);

  const envBoard = runRefresh({ ...baseEnv, HUNT_BOARD_DB: other }, nested, "");
  assert.strictEqual(envBoard.ran.status, 0, envBoard.ran.stderr);
  assert.strictEqual(fs.readFileSync(logPath, "utf8").trim().split("\n")[2], other);
  assert.strictEqual(envBoard.result.text, "agent-board: ready");

  const configured = path.join(root, "configured.db");
  fs.writeFileSync(configured, "sqlite");
  const settingWins = runRefresh(
    { ...baseEnv, HUNT_BOARD_DB: other },
    nested,
    configured
  );
  assert.strictEqual(settingWins.ran.status, 0, settingWins.ran.stderr);
  assert.strictEqual(
    fs.readFileSync(logPath, "utf8").trim().split("\n")[2],
    configured
  );

  fs.unlinkSync(logPath);
  const missing = runRefresh(baseEnv, path.join(root, "empty"), "");
  assert.strictEqual(missing.ran.status, 0, missing.ran.stderr);
  assert.ok(!fs.existsSync(logPath), "missing board must not spawn agent-board");
  assert.strictEqual(missing.result.text, "agent-board: unavailable");

  const failed = runRefresh(
    { ...baseEnv, AGENT_BOARD_FAKE_FAIL: "1" },
    nested,
    ""
  );
  assert.strictEqual(failed.ran.status, 0, failed.ran.stderr);
  assert.strictEqual(failed.result.text, "agent-board: unavailable");
  assert.ok(!failed.result.html.includes("board-ok:"), failed.result.html);

  fs.rmSync(root, { recursive: true, force: true });
}

main();
