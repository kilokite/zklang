"use strict";

const vscode = require("vscode");
const cp = require("child_process");
const fs = require("fs");
const path = require("path");

class ZkLspClient {
  constructor(binPath, outputChannel, statusBar) {
    this.binPath = binPath;
    this.output = outputChannel;
    this.statusBar = statusBar;
    this.proc = null;
    this.nextId = 1;
    this.pending = new Map();
    this.debounceTimers = new Map();
    this.buffer = Buffer.alloc(0);
    this.diagnostics = vscode.languages.createDiagnosticCollection("zk");
    this.ready = false;
    this.disposed = false;
  }

  start() {
    this.disposed = false;
    this.ready = false;
    this.buffer = Buffer.alloc(0);
    this.output.appendLine(`[zk-lsp] 启动语言服务器: ${this.binPath} lsp`);

    try {
      this.proc = cp.spawn(this.binPath, ["lsp"], { stdio: ["pipe", "pipe", "pipe"] });
    } catch (err) {
      this._reportSpawnError(err.message);
      return false;
    }

    this.proc.on("error", (err) => {
      this.ready = false;
      this._reportSpawnError(err.message);
    });

    this.proc.stdout.on("data", (chunk) => this._onData(chunk));
    this.proc.stderr.on("data", (chunk) => {
      this.output.appendLine(`[zk-lsp stderr] ${chunk.toString("utf8").trimEnd()}`);
    });
    this.proc.on("exit", (code) => {
      this.ready = false;
      this.output.appendLine(`[zk-lsp] 进程已退出 (code=${code})`);
      for (const [, cb] of this.pending) cb(new Error("zk-lsp exited"), null);
      this.pending.clear();
      this._updateStatusBar();
    });

    const checkMode = getCheckMode();
    this.request("initialize", {
      processId: process.pid,
      rootUri: vscode.workspace.workspaceFolders?.[0]?.uri.toString() || null,
      initializationOptions: { checkMode },
      capabilities: {
        textDocument: {
          hover: { contentFormat: ["markdown", "plaintext"] },
          completion: { completionItem: { documentationFormat: ["markdown", "plaintext"] } },
          definition: { linkSupport: false },
        },
      },
    })
      .then((res) => {
        if (!res) return;
        this.ready = true;
        const ver = res.serverInfo?.version || "0.4.0";
        this.output.appendLine(`[zk-lsp] 初始化成功 (zk-lsp ${ver}, mode=${checkMode})`);
        this.notify("initialized", {});
        for (const doc of vscode.workspace.textDocuments) {
          if (doc.languageId === "zk") this.didOpen(doc);
        }
        this._updateStatusBar();
      })
      .catch((e) => {
        this.output.appendLine(`[zk-lsp] 初始化失败: ${e.message}`);
        this._updateStatusBar();
      });

    return true;
  }

  _reportSpawnError(msg) {
    this.output.appendLine(`[zk-lsp] 无法启动 (${this.binPath}): ${msg}`);
    this._updateStatusBar();
    vscode.window
      .showWarningMessage(
        `zk 语言服务器启动失败（找不到 ${this.binPath}）。请先运行 cargo build --release 或在设置中指定 zk.executablePath。`,
        "打开设置"
      )
      .then((sel) => {
        if (sel === "打开设置") {
          vscode.commands.executeCommand("workbench.action.openSettings", "zk.executablePath");
        }
      });
  }

  _send(obj) {
    if (!this.proc || !this.proc.stdin || !this.proc.stdin.writable) return;
    const body = JSON.stringify(obj);
    const len = Buffer.byteLength(body, "utf8");
    try {
      this.proc.stdin.write(`Content-Length: ${len}\r\n\r\n${body}`, "utf8");
    } catch (err) {
      this.output.appendLine(`[zk-lsp] 写入失败: ${err.message}`);
    }
  }

  notify(method, params) {
    this._send({ jsonrpc: "2.0", method, params });
  }

  request(method, params) {
    return new Promise((resolve) => {
      if (!this.proc || !this.proc.stdin || !this.proc.stdin.writable) {
        return resolve(null);
      }
      const id = this.nextId++;
      const timer = setTimeout(() => {
        if (this.pending.has(id)) {
          this.pending.delete(id);
          resolve(null);
        }
      }, 10000);
      this.pending.set(id, (err, res) => {
        clearTimeout(timer);
        resolve(err ? null : res);
      });
      this._send({ jsonrpc: "2.0", id, method, params });
    });
  }

  _onData(chunk) {
    this.buffer = Buffer.concat([this.buffer, chunk]);
    while (true) {
      const sepIdx = this.buffer.indexOf("\r\n\r\n");
      if (sepIdx === -1) break;
      const header = this.buffer.slice(0, sepIdx).toString("ascii");
      const m = /Content-Length:\s*(\d+)/i.exec(header);
      if (!m) {
        this.buffer = this.buffer.slice(sepIdx + 4);
        continue;
      }
      const contentLen = parseInt(m[1], 10);
      const totalLen = sepIdx + 4 + contentLen;
      if (this.buffer.length < totalLen) break;
      const bodyStr = this.buffer.slice(sepIdx + 4, totalLen).toString("utf8");
      this.buffer = this.buffer.slice(totalLen);
      try {
        this._handleMessage(JSON.parse(bodyStr));
      } catch (e) {
        this.output.appendLine(`[zk-lsp] JSON 解析异常: ${e.message}`);
      }
    }
  }

  _handleMessage(msg) {
    if (msg.id !== undefined && this.pending.has(msg.id)) {
      const cb = this.pending.get(msg.id);
      this.pending.delete(msg.id);
      if (msg.error) cb(new Error(msg.error.message || "LSP error"), null);
      else cb(null, msg.result);
      return;
    }
    if (msg.method === "textDocument/publishDiagnostics" && msg.params) {
      const uri = vscode.Uri.parse(msg.params.uri);
      const list = (msg.params.diagnostics || []).map((d) => {
        const range = toVsRange(d.range);
        const sev =
          d.severity === 1
            ? vscode.DiagnosticSeverity.Error
            : d.severity === 2
              ? vscode.DiagnosticSeverity.Warning
              : vscode.DiagnosticSeverity.Information;
        const diag = new vscode.Diagnostic(range, d.message || "", sev);
        diag.code = d.code;
        diag.source = d.source || "zk";
        return diag;
      });
      this.diagnostics.set(uri, list);
      this._updateStatusBar();
    }
  }

  _updateStatusBar() {
    if (!this.statusBar) return;
    const mode = getCheckMode();
    if (!this.ready) {
      this.statusBar.text = "$(warning) zk LSP 离线";
      this.statusBar.tooltip = "点击重启 zk 语言服务器或检查 zk.executablePath";
      return;
    }
    const active = vscode.window.activeTextEditor?.document;
    let errCnt = 0;
    let warnCnt = 0;
    if (active && active.languageId === "zk") {
      const list = this.diagnostics.get(active.uri) || [];
      for (const d of list) {
        if (d.severity === vscode.DiagnosticSeverity.Error) errCnt++;
        else if (d.severity === vscode.DiagnosticSeverity.Warning) warnCnt++;
      }
    }
    const summary = errCnt > 0 ? ` $(error) ${errCnt}` : warnCnt > 0 ? ` $(warning) ${warnCnt}` : " $(check)";
    this.statusBar.text = `$(zap) zk (${mode})${summary}`;
    this.statusBar.tooltip = `zk 语言服务器运行中 (${this.binPath})\n检查模式: ${mode}\n点击打开快捷操作菜单`;
  }

  didOpen(doc) {
    if (!this.ready) return;
    this.notify("textDocument/didOpen", {
      textDocument: {
        uri: doc.uri.toString(),
        languageId: "zk",
        version: doc.version,
        text: doc.getText(),
      },
    });
  }

  didChangeDebounced(doc) {
    if (!this.ready) return;
    const key = doc.uri.toString();
    const prev = this.debounceTimers.get(key);
    if (prev) clearTimeout(prev);
    const timer = setTimeout(() => {
      this.debounceTimers.delete(key);
      if (!this.ready || doc.isClosed) return;
      this.notify("textDocument/didChange", {
        textDocument: { uri: key, version: doc.version },
        contentChanges: [{ text: doc.getText() }],
      });
    }, 150);
    this.debounceTimers.set(key, timer);
  }

  didSave(doc) {
    if (!this.ready) return;
    const key = doc.uri.toString();
    const prev = this.debounceTimers.get(key);
    if (prev) {
      clearTimeout(prev);
      this.debounceTimers.delete(key);
    }
    this.notify("textDocument/didSave", {
      textDocument: { uri: key },
      text: doc.getText(),
    });
  }

  didClose(doc) {
    const key = doc.uri.toString();
    const prev = this.debounceTimers.get(key);
    if (prev) {
      clearTimeout(prev);
      this.debounceTimers.delete(key);
    }
    this.diagnostics.delete(doc.uri);
    if (this.ready) {
      this.notify("textDocument/didClose", {
        textDocument: { uri: key },
      });
    }
    this._updateStatusBar();
  }

  notifyConfigChange() {
    if (!this.ready) return;
    const checkMode = getCheckMode();
    this.notify("workspace/didChangeConfiguration", {
      settings: { zk: { checkMode } },
    });
    this._updateStatusBar();
  }

  dispose() {
    this.disposed = true;
    for (const timer of this.debounceTimers.values()) clearTimeout(timer);
    this.debounceTimers.clear();
    this.diagnostics.clear();
    this.diagnostics.dispose();
    if (this.proc) {
      try {
        this.notify("shutdown", null);
        this.notify("exit", null);
        this.proc.kill();
      } catch (_) {}
      this.proc = null;
    }
  }
}

function getCheckMode() {
  return vscode.workspace.getConfiguration("zk").get("checkMode") || "release";
}

function toVsRange(r) {
  if (!r || !r.start || !r.end) return new vscode.Range(0, 0, 0, 0);
  return new vscode.Range(
    new vscode.Position(r.start.line || 0, r.start.character || 0),
    new vscode.Position(r.end.line || 0, r.end.character || 0)
  );
}

function findZkBinary() {
  const cfg = vscode.workspace.getConfiguration("zk");
  const custom = (cfg.get("executablePath") || "").trim();
  if (custom && fs.existsSync(custom)) return custom;

  const exe = process.platform === "win32" ? "zk.exe" : "zk";
  const candidates = [];

  // Walk upward from workspace folders and active file (supports opening subfolders like examples/zk_blog!)
  const roots = new Set();
  for (const wf of vscode.workspace.workspaceFolders || []) {
    roots.add(wf.uri.fsPath);
  }
  const activeFs = vscode.window.activeTextEditor?.document?.uri?.fsPath;
  if (activeFs) roots.add(path.dirname(activeFs));

  for (const startDir of roots) {
    let cur = startDir;
    for (let depth = 0; depth < 6; depth++) {
      candidates.push(path.join(cur, "target", "release", exe));
      candidates.push(path.join(cur, "target", "debug", exe));
      const parent = path.dirname(cur);
      if (parent === cur) break;
      cur = parent;
    }
  }

  // Extension's own repo root fallback (`editors/vscode-zk/../../target/release/zk.exe`)
  const extRepoRoot = path.resolve(__dirname, "..", "..");
  candidates.push(path.join(extRepoRoot, "target", "release", exe));
  candidates.push(path.join(extRepoRoot, "target", "debug", exe));

  for (const c of candidates) {
    if (fs.existsSync(c)) return c;
  }
  return exe; // fallback to system PATH
}

/** Find nearest project directory containing `zk.toml`, or fall back to the file itself. */
function resolveZkTarget(doc) {
  if (!doc) return null;
  const fsPath = doc.uri.fsPath;
  let dir = path.dirname(fsPath);
  for (let i = 0; i < 4; i++) {
    if (fs.existsSync(path.join(dir, "zk.toml"))) {
      return dir;
    }
    const parent = path.dirname(dir);
    if (parent === dir) break;
    dir = parent;
  }
  return fsPath;
}

function runInTerminal(binPath, args) {
  let term = vscode.window.terminals.find((t) => t.name === "zk");
  if (!term) term = vscode.window.createTerminal("zk");
  term.show(true);
  const quoted = [binPath, ...args].map((a) => (a.includes(" ") ? `"${a}"` : a)).join(" ");
  const cmd = process.platform === "win32" ? `& ${quoted}` : quoted;
  term.sendText(cmd);
}

let client = null;

function activate(context) {
  const output = vscode.window.createOutputChannel("zk Language");
  const statusBar = vscode.window.createStatusBarItem(vscode.StatusBarAlignment.Right, 100);
  statusBar.command = "zk.quickMenu";
  statusBar.show();
  context.subscriptions.push(output, statusBar);

  function startClient() {
    if (client) {
      client.dispose();
      client = null;
    }
    const binPath = findZkBinary();
    client = new ZkLspClient(binPath, output, statusBar);
    client.start();
  }

  startClient();

  context.subscriptions.push(
    { dispose: () => { if (client) { client.dispose(); client = null; } } },
    vscode.window.onDidChangeActiveTextEditor(() => client?._updateStatusBar()),
    vscode.workspace.onDidOpenTextDocument((doc) => {
      if (doc.languageId === "zk") client?.didOpen(doc);
    }),
    vscode.workspace.onDidChangeTextDocument((ev) => {
      if (ev.document.languageId === "zk") client?.didChangeDebounced(ev.document);
    }),
    vscode.workspace.onDidSaveTextDocument((doc) => {
      if (doc.languageId === "zk") client?.didSave(doc);
    }),
    vscode.workspace.onDidCloseTextDocument((doc) => {
      if (doc.languageId === "zk") client?.didClose(doc);
    }),
    vscode.workspace.onDidChangeConfiguration((ev) => {
      if (ev.affectsConfiguration("zk.executablePath")) {
        startClient();
      } else if (ev.affectsConfiguration("zk.checkMode")) {
        client?.notifyConfigChange();
      }
    }),

    // LSP Providers
    vscode.languages.registerHoverProvider("zk", {
      async provideHover(doc, pos) {
        const res = await client?.request("textDocument/hover", {
          textDocument: { uri: doc.uri.toString() },
          position: { line: pos.line, character: pos.character },
        });
        if (!res || !res.contents) return null;
        const val = typeof res.contents === "string" ? res.contents : res.contents.value;
        return new vscode.Hover(new vscode.MarkdownString(val));
      },
    }),
    vscode.languages.registerDefinitionProvider("zk", {
      async provideDefinition(doc, pos) {
        const res = await client?.request("textDocument/definition", {
          textDocument: { uri: doc.uri.toString() },
          position: { line: pos.line, character: pos.character },
        });
        if (!res || !res.uri) return null;
        return new vscode.Location(vscode.Uri.parse(res.uri), toVsRange(res.range));
      },
    }),
    vscode.languages.registerCompletionItemProvider(
      "zk",
      {
        async provideCompletionItems(doc, pos) {
          const res = await client?.request("textDocument/completion", {
            textDocument: { uri: doc.uri.toString() },
            position: { line: pos.line, character: pos.character },
          });
          if (!Array.isArray(res)) return [];
          return res.map((it) => {
            const ci = new vscode.CompletionItem(it.label);
            ci.detail = it.detail || "";
            if (it.documentation) ci.documentation = new vscode.MarkdownString(it.documentation);
            if (it.kind === 14) ci.kind = vscode.CompletionItemKind.Keyword;
            else if (it.kind === 2) ci.kind = vscode.CompletionItemKind.Method;
            else if (it.kind === 3) ci.kind = vscode.CompletionItemKind.Function;
            else if (it.kind === 22) ci.kind = vscode.CompletionItemKind.Struct;
            else if (it.kind === 13) ci.kind = vscode.CompletionItemKind.Enum;
            else if (it.kind === 21) ci.kind = vscode.CompletionItemKind.Constant;
            else if (it.kind === 7) ci.kind = vscode.CompletionItemKind.Interface;
            return ci;
          });
        },
      },
      ".",
      ":"
    ),
    vscode.languages.registerCodeActionsProvider("zk", {
      async provideCodeActions(doc, range) {
        const res = await client?.request("textDocument/codeAction", {
          textDocument: { uri: doc.uri.toString() },
          range: {
            start: { line: range.start.line, character: range.start.character },
            end: { line: range.end.line, character: range.end.character },
          },
          context: { diagnostics: [] },
        });
        if (!Array.isArray(res)) return [];
        return res.map((act) => {
          const ca = new vscode.CodeAction(act.title, vscode.CodeActionKind.QuickFix);
          if (act.edit && act.edit.changes) {
            const we = new vscode.WorkspaceEdit();
            for (const [u, edits] of Object.entries(act.edit.changes)) {
              const targetUri = vscode.Uri.parse(u);
              for (const ed of edits) {
                we.replace(targetUri, toVsRange(ed.range), ed.newText);
              }
            }
            ca.edit = we;
          }
          return ca;
        });
      },
    }),
    vscode.languages.registerDocumentFormattingEditProvider("zk", {
      async provideDocumentFormattingEdits(doc) {
        const res = await client?.request("textDocument/formatting", {
          textDocument: { uri: doc.uri.toString() },
          options: { tabSize: 2, insertSpaces: true },
        });
        if (!Array.isArray(res)) return [];
        return res.map((ed) => vscode.TextEdit.replace(toVsRange(ed.range), ed.newText));
      },
    }),
    vscode.languages.registerDocumentSymbolProvider("zk", {
      async provideDocumentSymbols(doc) {
        const res = await client?.request("textDocument/documentSymbol", {
          textDocument: { uri: doc.uri.toString() },
        });
        if (!Array.isArray(res)) return [];
        return res.map((s) => {
          const kind =
            s.kind === 12
              ? vscode.SymbolKind.Function
              : s.kind === 23
                ? vscode.SymbolKind.Struct
                : s.kind === 10
                  ? vscode.SymbolKind.Enum
                  : s.kind === 14
                    ? vscode.SymbolKind.Constant
                    : vscode.SymbolKind.Interface;
          return new vscode.DocumentSymbol(s.name, "", kind, toVsRange(s.range), toVsRange(s.selectionRange));
        });
      },
    }),

    // Built-in Commands
    vscode.commands.registerCommand("zk.runFile", () => {
      const target = resolveZkTarget(vscode.window.activeTextEditor?.document);
      if (!target) return vscode.window.showInformationMessage("请先打开一个 .zk 文件");
      runInTerminal(findZkBinary(), ["run", `--${getCheckMode()}`, target]);
    }),
    vscode.commands.registerCommand("zk.testFile", () => {
      const target = resolveZkTarget(vscode.window.activeTextEditor?.document);
      if (!target) return vscode.window.showInformationMessage("请先打开一个 .zk 文件");
      runInTerminal(findZkBinary(), ["test", target]);
    }),
    vscode.commands.registerCommand("zk.buildRelease", () => {
      const target = resolveZkTarget(vscode.window.activeTextEditor?.document);
      if (!target) return vscode.window.showInformationMessage("请先打开一个 .zk 文件");
      runInTerminal(findZkBinary(), ["build", "--release", target]);
    }),
    vscode.commands.registerCommand("zk.fixFile", () => {
      const doc = vscode.window.activeTextEditor?.document;
      if (!doc || doc.languageId !== "zk") return;
      doc.save().then(() => {
        runInTerminal(findZkBinary(), ["fix", doc.uri.fsPath]);
      });
    }),
    vscode.commands.registerCommand("zk.auditWorkspace", () => {
      const target =
        resolveZkTarget(vscode.window.activeTextEditor?.document) ||
        vscode.workspace.workspaceFolders?.[0]?.uri.fsPath;
      if (!target) return;
      output.show(true);
      output.appendLine(`\n=== 运行 zk audit ${target} ===`);
      cp.execFile(findZkBinary(), ["audit", target], (err, stdout, stderr) => {
        if (stdout) output.appendLine(stdout.trimEnd());
        if (stderr) output.appendLine(stderr.trimEnd());
        if (err && !stdout && !stderr) output.appendLine(`错误: ${err.message}`);
      });
    }),
    vscode.commands.registerCommand("zk.restartServer", () => {
      startClient();
      vscode.window.showInformationMessage("zk 语言服务器已重启");
    }),
    vscode.commands.registerCommand("zk.toggleCheckMode", async () => {
      const cur = getCheckMode();
      const next = cur === "release" ? "dev" : "release";
      await vscode.workspace.getConfiguration("zk").update("checkMode", next, vscode.ConfigurationTarget.Workspace);
      vscode.window.showInformationMessage(`zk 检查模式已切换为 --${next}`);
    }),
    vscode.commands.registerCommand("zk.quickMenu", async () => {
      const pick = await vscode.window.showQuickPick(
        [
          { label: "$(play) 运行当前项目 / 文件 (zk run)", cmd: "zk.runFile" },
          { label: "$(beaker) 运行单元测试 (zk test)", cmd: "zk.testFile" },
          { label: "$(package) Release 单文件打包 (zk build --release)", cmd: "zk.buildRelease" },
          { label: "$(wrench) 一键自动修复 (zk fix)", cmd: "zk.fixFile" },
          { label: "$(shield) AI 工程健康度审计 (zk audit)", cmd: "zk.auditWorkspace" },
          { label: `$(sync) 切换检查模式 (当前: --${getCheckMode()})`, cmd: "zk.toggleCheckMode" },
          { label: "$(debug-restart) 重启 zk 语言服务器", cmd: "zk.restartServer" },
        ],
        { placeHolder: "选择 zk 工具链操作" }
      );
      if (pick) vscode.commands.executeCommand(pick.cmd);
    })
  );
}

function deactivate() {
  if (client) {
    client.dispose();
    client = null;
  }
}

module.exports = { activate, deactivate };
