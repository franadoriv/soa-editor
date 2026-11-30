// The Lua tab's text editor: Monaco, the editor of Visual Studio Code, in the web view that src/monaco.rs
// places over a Lua document. The page knows no command of the game: completion, hovers, signatures,
// labels and object numbers are asked of the editor (src/script_help.rs) by message, and the editor sends
// the scripts, the lines the running scene ran and the compile errors.
//
// To the editor (window.ipc.postMessage, JSON): ready; text {stem, text}; ask {id, kind, stem, line, col};
// key {key, stem}; scene {stem, object}; focus {stem}. From it (soa.receive): open {stem, text};
// replace {stem, text}; answer {id, result}; decorate {stem, ran, current, follow}; markers {stem, errors};
// goto {stem, line}; action {id}; focus.
(function () {
  "use strict";
  const post = (m) => window.ipc.postMessage(JSON.stringify(m));
  // what goes wrong in the page shows in the editor's Output
  window.addEventListener("error", (e) => post({ t: "log", text: `${e.message} (${e.filename}:${e.lineno})` }));
  window.addEventListener("unhandledrejection", (e) => post({ t: "log", text: String(e.reason) }));
  let monaco = null;
  let editor = null;
  const scripts = new Map(); // stem -> { model, view, decorations, dirty }
  let current = null;
  const waiting = new Map(); // question id -> resolve
  let nextId = 1;
  let applying = false; // a change the editor sent, not one typed
  const early = []; // messages that came before Monaco was loaded

  const stemOf = (model) => model.uri.path.replace(/^\//, "").replace(/\.lua$/, "");

  // the text of a script to the editor now (before a question about it, a save, Play)
  function flush(stem) {
    const s = scripts.get(stem);
    if (!s || !s.dirty) return;
    s.dirty = false;
    post({ t: "text", stem, text: s.model.getValue(monaco.editor.EndOfLinePreference.LF) });
  }
  const flushAll = () => scripts.forEach((_, stem) => flush(stem));

  function ask(kind, model, position) {
    const stem = stemOf(model);
    flush(stem);
    const id = nextId++;
    return new Promise((resolve) => {
      waiting.set(id, resolve);
      setTimeout(() => { if (waiting.delete(id)) resolve(null); }, 3000);
      post({ t: "ask", id, kind, stem, line: position.lineNumber, col: position.column });
    });
  }

  function open(stem, text) {
    let s = scripts.get(stem);
    if (!s) {
      const model = monaco.editor.createModel(text, "soa-lua", monaco.Uri.parse("soa:///" + stem + ".lua"));
      model.setEOL(monaco.editor.EndOfLineSequence.LF);
      s = { model, view: null, decorations: [], dirty: false };
      model.onDidChangeContent(() => {
        if (applying) return;
        s.dirty = true;
        flush(stem);
      });
      scripts.set(stem, s);
    } else if (!s.dirty && s.model.getValue(monaco.editor.EndOfLinePreference.LF) !== text) {
      replace(stem, text);
    }
    if (current !== stem) {
      const old = scripts.get(current);
      if (old) old.view = editor.saveViewState();
      editor.setModel(s.model);
      if (s.view) editor.restoreViewState(s.view);
      current = stem;
    }
  }

  function replace(stem, text) {
    const s = scripts.get(stem);
    if (!s) return;
    applying = true;
    s.model.pushEditOperations([], [{ range: s.model.getFullModelRange(), text }], () => null);
    applying = false;
    s.dirty = false;
  }

  function decorate(stem, ran, now, follow) {
    const s = scripts.get(stem);
    if (!s) return;
    const range = (l) => new monaco.Range(l, 1, l, 1);
    const ranColor = "#8a7420";
    const nowColor = "#2f8f46";
    const list = ran
      .filter((l) => l !== now)
      .map((l) => ({
        range: range(l),
        options: {
          isWholeLine: true,
          className: "soa-ran",
          minimap: { color: ranColor, position: monaco.editor.MinimapPosition.Inline },
          overviewRuler: { color: ranColor, position: monaco.editor.OverviewRulerLane.Left },
        },
      }));
    if (now) {
      list.push({
        range: range(now),
        options: {
          isWholeLine: true,
          className: "soa-now",
          glyphMarginClassName: "soa-now-glyph",
          glyphMarginHoverMessage: { value: "the scene's main thread is on this line" },
          minimap: { color: nowColor, position: monaco.editor.MinimapPosition.Inline },
          overviewRuler: { color: nowColor, position: monaco.editor.OverviewRulerLane.Full },
        },
      });
    }
    s.decorations = s.model.deltaDecorations(s.decorations, list);
    if (follow && now && stem === current) editor.revealLineInCenterIfOutsideViewport(now);
  }

  function markers(stem, errors) {
    const s = scripts.get(stem);
    if (!s) return;
    const lines = s.model.getLineCount();
    monaco.editor.setModelMarkers(
      s.model,
      "soa",
      errors.map((e) => {
        const line = Math.min(Math.max(e.line, 1), lines);
        return {
          severity: monaco.MarkerSeverity.Error,
          message: e.message,
          startLineNumber: line,
          startColumn: 1,
          endLineNumber: line,
          endColumn: s.model.getLineMaxColumn(line),
        };
      })
    );
  }

  function receive(m) {
    if (!editor) {
      early.push(m);
      return;
    }
    switch (m.t) {
      case "open":
        open(m.stem, m.text);
        break;
      case "replace":
        replace(m.stem, m.text);
        break;
      case "answer": {
        const resolve = waiting.get(m.id);
        if (resolve) {
          waiting.delete(m.id);
          resolve(m.result);
        }
        break;
      }
      case "decorate":
        decorate(m.stem, m.ran, m.current, m.follow);
        break;
      case "markers":
        markers(m.stem, m.errors);
        break;
      case "goto":
        if (m.stem === current) {
          remember(editor.getPosition());
          editor.revealLineInCenter(m.line);
          editor.setPosition({ lineNumber: m.line, column: 1 });
          editor.focus();
        }
        break;
      case "action":
        editor.focus();
        editor.trigger("soa", m.id, null);
        break;
      case "focus":
        editor.focus();
        break;
      case "demo":
        demo(m.what);
        break;
    }
  }

  // SOA_MONACO_DEMO (the editor's captures): show a feature without anyone typing; the text is not saved
  function demo(what) {
    self.soaDebug = true;
    const model = editor.getModel();
    if (!model) return;
    const at = (line, col) => {
      editor.setPosition({ lineNumber: line, column: col });
      editor.revealLineInCenter(line);
      editor.focus();
    };
    const insert = (line, text) => editor.executeEdits("demo", [{ range: new monaco.Range(line, 1, line, 1), text }]);
    if (what === "suggest") {
      insert(7, "env_o\n");
      at(7, 6);
      setTimeout(() => editor.trigger("demo", "editor.action.triggerSuggest", {}), 300);
    } else if (what === "signature") {
      insert(7, "collision_object_key(12, \n");
      at(7, 26);
      setTimeout(() => editor.trigger("demo", "editor.action.triggerParameterHints", {}), 300);
    } else if (what.startsWith("hover:")) {
      // hover:LINE:COLUMN
      const [, line, column] = what.split(":").map(Number);
      at(line, column);
      setTimeout(() => editor.trigger("demo", "editor.action.showHover", {}), 300);
    } else if (what === "hover") {
      at(6, 6);
      setTimeout(() => editor.trigger("demo", "editor.action.showHover", {}), 300);
    }
  }
  window.soa = { receive };

  // Where jumps came from (Ctrl+click, F12, a line the editor showed), per script: Alt+← goes back to it,
  // Alt+→ forward again; so do the mouse's back and forward buttons. Standalone Monaco has no such history
  // (it is Visual Studio Code's, not its editor's).
  const back = [];
  const ahead = [];
  function remember(position) {
    if (!current || !position) return;
    const last = back[back.length - 1];
    if (last && last.stem === current && last.line === position.lineNumber) return;
    back.push({ stem: current, line: position.lineNumber, column: position.column });
    if (back.length > 200) back.shift();
    ahead.length = 0;
  }
  function travel(from, to) {
    // places in other scripts are dropped: only the script shown can be moved in
    while (from.length && from[from.length - 1].stem !== current) from.pop();
    const place = from.pop();
    if (!place) return;
    const here = editor.getPosition();
    if (here) to.push({ stem: current, line: here.lineNumber, column: here.column });
    editor.setPosition({ lineNumber: place.line, column: place.column });
    editor.revealLineInCenterIfOutsideViewport(place.line);
    editor.focus();
  }

  const escape = (s) => s.replace(/[\\`*_{}\[\]()#+\-.!|<>]/g, "\\$&");
  // lines of text as markdown, each kept on a line of its own
  const lines = (s) => s.split("\n").map(escape).join("  \n");
  // the inserted text, with the cursor `back` characters before its end
  function snippet(insert, back) {
    const quote = (s) => s.replace(/[\\$}]/g, "\\$&");
    const cut = insert.length - back;
    return quote(insert.slice(0, cut)) + "$0" + quote(insert.slice(cut));
  }

  function language() {
    monaco.languages.register({ id: "soa-lua", extensions: [".lua"], aliases: ["Lua (field script)"] });
    monaco.languages.setLanguageConfiguration("soa-lua", {
      comments: { lineComment: "--", blockComment: ["--[[", "]]"] },
      brackets: [["{", "}"], ["[", "]"], ["(", ")"]],
      autoClosingPairs: [
        { open: "{", close: "}" },
        { open: "[", close: "]" },
        { open: "(", close: ")" },
        { open: '"', close: '"', notIn: ["string"] },
      ],
      surroundingPairs: [
        { open: "{", close: "}" },
        { open: "[", close: "]" },
        { open: "(", close: ")" },
        { open: '"', close: '"' },
      ],
      indentationRules: {
        increaseIndentPattern: /^\s*((\b(else|function|then|do|repeat)\b((?!\b(end|until)\b).)*)|(\{\s*))$/,
        decreaseIndentPattern: /^\s*((\b(elseif|else|end|until)\b)|(\})|(\)))/,
      },
      wordPattern: /(-?\d*\.\d\w*)|([^\`\~\!\@\#\$\%\^\&\*\(\)\-\=\+\[\{\]\}\\\|\;\:\'\"\,\.\<\>\/\?\s]+)/g,
    });
    monaco.languages.setMonarchTokensProvider("soa-lua", {
      keywords: ["and", "break", "do", "else", "elseif", "end", "false", "for", "function", "goto", "if", "in", "local", "nil", "not", "or", "repeat", "return", "then", "true", "until", "while"],
      forms: ["version", "entry", "words", "pad", "pool_name", "tail", "text", "parallel", "defer", "gosub", "switch", "skip", "stop"],
      variables: ["byte", "flag", "f", "sys"],
      literals: ["fx", "band", "bor", "default", "default2", "default3", "min_float"],
      tokenizer: {
        root: [
          [/--\[(=*)\[/, { token: "comment", next: "@longComment.$1" }],
          [/--.*$/, "comment"],
          [/\[(=*)\[/, { token: "string.text", next: "@longString.$1" }],
          [/::[A-Za-z_]\w*::/, "tag"],
          [/[A-Za-z_]\w*(?=\s*[("])/, { cases: { "@keywords": "keyword", "@forms": "keyword", "@default": "function" } }],
          [/[A-Za-z_]\w*/, { cases: { "@keywords": "keyword", "@forms": "keyword", "@variables": "variable", "@literals": "number", "@default": "identifier" } }],
          [/0[xX][0-9a-fA-F]+/, "number"],
          [/\d+(\.\d+)?([eE][+-]?\d+)?/, "number"],
          [/"([^"\\]|\\.)*"/, "string"],
          [/'([^'\\]|\\.)*'/, "string"],
          [/[{}()\[\]]/, "@brackets"],
          [/[=<>~+\-*\/%#^.,;:]+/, "delimiter"],
          [/\s+/, "white"],
        ],
        longComment: [
          [/[^\]]+/, "comment"],
          [/\](=*)\]/, { cases: { "$1==$S2": { token: "comment", next: "@pop" }, "@default": "comment" } }],
          [/\]/, "comment"],
        ],
        longString: [
          [/[^\]]+/, "string.text"],
          [/\](=*)\]/, { cases: { "$1==$S2": { token: "string.text", next: "@pop" }, "@default": "string.text" } }],
          [/\]/, "string.text"],
        ],
      },
    });
    // the colours of the editor's own listing (src/app.rs, color)
    monaco.editor.defineTheme("soa-dark", {
      base: "vs-dark",
      inherit: true,
      rules: [
        { token: "comment", foreground: "737880", fontStyle: "italic" },
        { token: "keyword", foreground: "C678DD" },
        { token: "function", foreground: "61AFEF" },
        { token: "variable", foreground: "E06C75" },
        { token: "number", foreground: "D19A66" },
        { token: "string", foreground: "98C379" },
        { token: "string.text", foreground: "EBE8D2" },
        { token: "tag", foreground: "FFD23C" },
        { token: "identifier", foreground: "56B6C2" },
        { token: "delimiter", foreground: "C8C8C8" },
      ],
      colors: {
        "editor.background": "#222222",
        "editorGutter.background": "#222222",
        "minimap.background": "#1d1d1d",
        "editor.lineHighlightBackground": "#2a2d2e",
        "editorLineNumber.foreground": "#5f6368",
        "editorLineNumber.activeForeground": "#c4c4c4",
        "editor.selectionBackground": "#0e4f8f",
        "editorWidget.background": "#252526",
        "editorSuggestWidget.background": "#252526",
        "editorSuggestWidget.selectedBackground": "#0e4f8f",
        "scrollbarSlider.background": "#4a4a4a80",
      },
    });
  }

  function providers() {
    const KINDS = {
      Command: monaco.languages.CompletionItemKind.Function,
      Keyword: monaco.languages.CompletionItemKind.Keyword,
      Variable: monaco.languages.CompletionItemKind.Variable,
      Label: monaco.languages.CompletionItemKind.Reference,
    };
    monaco.languages.registerFoldingRangeProvider("soa-lua", {
      provideFoldingRanges: async (model) => (await ask("folds", model, { lineNumber: 1, column: 1 })) || [],
    });
    monaco.languages.registerCompletionItemProvider("soa-lua", {
      triggerCharacters: [":"],
      provideCompletionItems: async (model, position) => {
        const r = await ask("complete", model, position);
        if (!r) return { suggestions: [] };
        const range = new monaco.Range(position.lineNumber, r.start, position.lineNumber, position.column);
        return {
          suggestions: r.items.map((it, k) => ({
            label: { label: it.label, description: it.detail },
            kind: KINDS[it.kind] ?? monaco.languages.CompletionItemKind.Text,
            detail: it.detail,
            documentation: it.doc ? { value: lines(it.doc) } : undefined,
            insertText: snippet(it.insert, it.back),
            insertTextRules: monaco.languages.CompletionItemInsertTextRule.InsertAsSnippet,
            range,
            sortText: String(k).padStart(5, "0"),
          })),
        };
      },
    });
    monaco.languages.registerHoverProvider("soa-lua", {
      provideHover: async (model, position) => {
        const r = await ask("hover", model, position);
        if (!r || !r.lines.length) return null;
        const [first, ...rest] = r.lines;
        const contents = [{ value: "**" + escape(first) + "**" }];
        if (rest.length) contents.push({ value: rest.map(escape).join("  \n") });
        return { contents };
      },
    });
    monaco.languages.registerSignatureHelpProvider("soa-lua", {
      signatureHelpTriggerCharacters: ["(", ","],
      signatureHelpRetriggerCharacters: [","],
      provideSignatureHelp: async (model, position) => {
        const r = await ask("signature", model, position);
        if (self.soaDebug) post({ t: "log", text: "signature " + JSON.stringify(r) });
        if (!r) return null;
        return {
          value: {
            signatures: [{ label: r.label, documentation: { value: lines(r.doc) }, parameters: r.params.map((p) => ({ label: p })) }],
            activeSignature: 0,
            activeParameter: r.active,
          },
          dispose() {},
        };
      },
    });
    monaco.languages.registerDefinitionProvider("soa-lua", {
      provideDefinition: async (model, position) => {
        const line = await ask("define", model, position);
        if (!line) return null;
        return { uri: model.uri, range: new monaco.Range(line, 1, line, 1) };
      },
    });
  }

  function commands() {
    const { KeyMod, KeyCode } = monaco;
    const key = (k) => () => {
      flushAll();
      post({ t: "key", key: k, stem: current });
    };
    editor.addCommand(KeyMod.CtrlCmd | KeyCode.KeyS, key("save"));
    editor.addCommand(KeyMod.CtrlCmd | KeyMod.Shift | KeyCode.KeyS, key("save-all"));
    editor.addCommand(KeyCode.F5, key("play"));
    editor.addCommand(KeyMod.Shift | KeyCode.F5, key("stop"));
    editor.addCommand(KeyMod.CtrlCmd | KeyCode.KeyW, key("close"));
    editor.addCommand(KeyMod.CtrlCmd | KeyCode.Tab, key("next"));
    editor.addCommand(KeyMod.Alt | KeyCode.LeftArrow, () => travel(back, ahead));
    editor.addCommand(KeyMod.Alt | KeyCode.RightArrow, () => travel(ahead, back));
    editor.addCommand(KeyCode.F12, () => {
      remember(editor.getPosition());
      editor.trigger("soa", "editor.action.revealDefinition", null);
    });
    editor.onMouseDown((e) => {
      const button = e.event.browserEvent.button;
      if (button === 3) travel(back, ahead);
      else if (button === 4) travel(ahead, back);
      // Ctrl+click goes to the definition: come back to where it was clicked
      else if ((e.event.ctrlKey || e.event.metaKey) && e.target.position) remember(e.target.position);
    });
    editor.addAction({
      id: "soa.back",
      label: "Go Back (Alt+←)",
      contextMenuGroupId: "navigation",
      contextMenuOrder: 3,
      run: () => travel(back, ahead),
    });
    editor.addAction({
      id: "soa.showObject",
      label: "Show This Object in the Scene",
      contextMenuGroupId: "navigation",
      contextMenuOrder: 0,
      run: async (ed) => {
        const object = await ask("object", ed.getModel(), ed.getPosition());
        post({ t: "scene", stem: current, object: object ?? null });
      },
    });
    editor.addAction({
      id: "soa.showMap",
      label: "Open the Scene's Map",
      contextMenuGroupId: "navigation",
      contextMenuOrder: 1,
      run: () => post({ t: "scene", stem: current, object: null }),
    });
    editor.addAction({
      id: "soa.play",
      label: "Play This Scene in the PC Port",
      keybindings: [],
      contextMenuGroupId: "navigation",
      contextMenuOrder: 2,
      run: key("play"),
    });
  }

  self.MonacoEnvironment = { getWorkerUrl: () => "vs/base/worker/workerMain.js" };
  require.config({ paths: { vs: "vs" } });
  require(["vs/editor/editor.main"], function () {
    monaco = window.monaco;
    language();
    providers();
    editor = monaco.editor.create(document.getElementById("editor"), {
      model: null,
      theme: "soa-dark",
      automaticLayout: true,
      fontFamily: "'Cascadia Mono', Consolas, 'Courier New', monospace",
      fontSize: 13,
      fontLigatures: false,
      minimap: { enabled: true },
      glyphMargin: true,
      showFoldingControls: "always",
      lineNumbersMinChars: 5,
      scrollBeyondLastLine: false,
      smoothScrolling: true,
      cursorBlinking: "smooth",
      cursorSmoothCaretAnimation: "on",
      renderWhitespace: "selection",
      bracketPairColorization: { enabled: true },
      guides: { indentation: true, bracketPairs: "active" },
      stickyScroll: { enabled: true },
      quickSuggestions: { other: true, comments: false, strings: false },
      wordBasedSuggestions: "off",
      suggest: { showWords: false },
      tabSize: 2,
      insertSpaces: true,
      fixedOverflowWidgets: true,
      mouseWheelZoom: true,
    });
    commands();
    editor.onDidFocusEditorText(() => current && post({ t: "focus", stem: current }));
    early.splice(0).forEach(receive);
    post({ t: "ready" });
  });
})();
