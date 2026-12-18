// Extension Platine : erreurs dans l'éditeur (via `platine check --json`), complétion, aide au survol.
'use strict';

const vscode = require('vscode');
const { spawn } = require('child_process');
const path = require('path');
const lib = require('./lib');

const KIND = {
  keyword: vscode.CompletionItemKind.Keyword,
  param: vscode.CompletionItemKind.Property,
  wave: vscode.CompletionItemKind.Class,
  drum: vscode.CompletionItemKind.Value,
  sample: vscode.CompletionItemKind.File,
  track: vscode.CompletionItemKind.Variable,
  variable: vscode.CompletionItemKind.Variable,
  scale: vscode.CompletionItemKind.EnumMember,
  chord: vscode.CompletionItemKind.EnumMember,
  function: vscode.CompletionItemKind.Function,
};

function activate(context) {
  const diags = vscode.languages.createDiagnosticCollection('platine');
  const ctxByDoc = new Map(); // pistes et samples connus, par document
  const timers = new Map();
  let warnedMissing = false;

  const check = (doc) => {
    if (doc.languageId !== 'platine' || doc.uri.scheme !== 'file') return;
    const exe = vscode.workspace.getConfiguration('platine').get('path') || 'platine';
    const file = doc.uri.fsPath;
    let out = '';
    let proc;
    try {
      proc = spawn(exe, ['check', file, '--json', '--stdin'], { cwd: path.dirname(file), windowsHide: true });
    } catch (e) {
      return;
    }
    proc.on('error', (e) => {
      if (e.code === 'ENOENT' && !warnedMissing) {
        warnedMissing = true;
        vscode.window.showWarningMessage(`Platine : commande « ${exe} » introuvable. Installe-la (cargo install --path .) ou règle « platine.path ».`);
      }
    });
    proc.stdout.on('data', (d) => (out += d));
    proc.on('close', () => {
      let json;
      try { json = JSON.parse(out); } catch (e) { return; }
      ctxByDoc.set(doc.uri.toString(), { tracks: json.tracks || [], samples: json.samples || [] });
      const lines = doc.getText().split(/\r?\n/);
      diags.set(doc.uri, lib.toDiagnostics(json, lines).map((d) => {
        const r = new vscode.Range(d.line, d.start, d.line, d.end);
        const sev = d.severity === 'error' ? vscode.DiagnosticSeverity.Error : vscode.DiagnosticSeverity.Warning;
        const diag = new vscode.Diagnostic(r, d.msg, sev);
        diag.source = 'platine';
        return diag;
      }));
    });
    proc.stdin.end(doc.getText());
  };

  // Vérifie pendant la frappe, 250 ms après la dernière touche.
  const later = (doc) => {
    const k = doc.uri.toString();
    clearTimeout(timers.get(k));
    timers.set(k, setTimeout(() => check(doc), 250));
  };

  context.subscriptions.push(
    diags,
    vscode.workspace.onDidOpenTextDocument(check),
    vscode.workspace.onDidSaveTextDocument(check),
    vscode.workspace.onDidChangeTextDocument((e) => later(e.document)),
    vscode.workspace.onDidCloseTextDocument((d) => { diags.delete(d.uri); ctxByDoc.delete(d.uri.toString()); }),
    vscode.languages.registerCompletionItemProvider('platine', {
      provideCompletionItems(doc, pos) {
        const line = doc.lineAt(pos.line).text;
        const prev = [];
        for (let i = Math.max(0, pos.line - 40); i < pos.line; i++) prev.push(doc.lineAt(i).text);
        const ctx = ctxByDoc.get(doc.uri.toString()) || {};
        return lib.completions(line, pos.character, prev, ctx).map((c) => {
          const it = new vscode.CompletionItem(c.label, KIND[c.kind] || vscode.CompletionItemKind.Text);
          if (c.doc) it.documentation = new vscode.MarkdownString(c.doc);
          return it;
        });
      },
    }, ' ', "'", '"', '$'),
    vscode.languages.registerHoverProvider('platine', {
      provideHover(doc, pos) {
        const range = doc.getWordRangeAtPosition(pos, /[A-Za-z0-9#_'-]+/);
        if (!range) return null;
        const md = lib.hover(doc.getText(range));
        return md ? new vscode.Hover(new vscode.MarkdownString(md), range) : null;
      },
    }),
  );
  vscode.workspace.textDocuments.forEach(check);
}

function deactivate() {}

module.exports = { activate, deactivate };
