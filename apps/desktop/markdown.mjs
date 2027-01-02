// Bounded display-only Markdown subset, tool cards, and honest usage badges.
// Durable message text remains unchanged. Zero innerHTML, HTML parsing, image
// loading, script URLs, or network access.
const MAX_TEXT = 256 * 1024;
const MAX_LINES = 8192;
const MAX_BLOCKS = 1024;
const MAX_TABLE_COLS = 32;
const MAX_INLINE_NODES = 2048;

function splitTableRow(line) {
  let s = line.trim();
  if (s.startsWith("|")) s = s.slice(1);
  if (s.endsWith("|") && !s.endsWith("\\|")) s = s.slice(0, -1);
  const cells = [];
  let current = "";
  for (let i = 0; i < s.length; i++) {
    if (s[i] === "\\" && i + 1 < s.length && s[i + 1] === "|") {
      current += "|";
      i++;
    } else if (s[i] === "|") {
      cells.push(current.trim());
      current = "";
    } else {
      current += s[i];
    }
  }
  cells.push(current.trim());
  return cells;
}

function parseTableDelimiter(line, expectedCols) {
  const trimmed = line.trim();
  if (!trimmed.includes("|") && !/^:?-{1,}:?$/.test(trimmed)) return null;
  const cells = splitTableRow(trimmed);
  if (cells.length !== expectedCols || cells.length === 0 || cells.length > MAX_TABLE_COLS) return null;
  const alignments = [];
  for (const cell of cells) {
    if (!/^:?-{1,}:?$/.test(cell)) return null;
    if (cell.startsWith(":") && cell.endsWith(":")) alignments.push("center");
    else if (cell.endsWith(":")) alignments.push("right");
    else alignments.push("left");
  }
  return alignments;
}

function safeHttpUrl(raw) {
  if (typeof raw !== "string") return null;
  const trimmed = raw.trim();
  if (!trimmed || /[\u0000-\u0020\u007f]/.test(trimmed)) return null;
  if (!/^https?:\/\//i.test(trimmed)) return null;
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol !== "https:" && parsed.protocol !== "http:") return null;
    return parsed.href;
  } catch {
    return null;
  }
}

function findInlineClose(text, start, marker) {
  let pos = start;
  while (pos < text.length) {
    const idx = text.indexOf(marker, pos);
    if (idx === -1) return -1;
    if (idx > start && text[idx - 1] !== "\\") return idx;
    pos = idx + marker.length;
  }
  return -1;
}

function appendInline(doc, parent, text) {
  if (typeof text !== "string" || !text.length) return;
  // Fast path: skip allocation when no inline syntax characters appear.
  if (!/[`*~[\]]/.test(text)) {
    parent.textContent = text;
    return;
  }
  const nodes = [];
  let plain = "";
  const flushPlain = () => {
    if (plain) {
      nodes.push(plain);
      plain = "";
    }
  };
  let matched = false;
  let i = 0;
  while (i < text.length) {
    // Bound detached DOM work per block. Over-budget rich content stays exact
    // literal text instead of throwing or silently truncating a saved message.
    if(nodes.length>=MAX_INLINE_NODES){parent.textContent=text;return;}
    const ch = text[i];
    // Never interpret image syntax as an image or link.
    if (ch === "!" && text[i + 1] === "[") {
      plain += "![";
      i += 2;
      continue;
    }
    if (ch === "`") {
      const end = text.indexOf("`", i + 1);
      if (end > i + 1) {
        flushPlain();
        const code = doc.createElement("code");
        code.textContent = text.slice(i + 1, end);
        nodes.push(code);
        matched = true;
        i = end + 1;
        continue;
      }
    } else if (ch === "*" && text[i + 1] === "*") {
      const end = findInlineClose(text, i + 2, "**");
      if (end > i + 2) {
        const inner = text.slice(i + 2, end);
        if (inner.trim()) {
          flushPlain();
          const strong = doc.createElement("strong");
          appendInline(doc, strong, inner);
          nodes.push(strong);
          matched = true;
          i = end + 2;
          continue;
        }
      }
    } else if (ch === "~" && text[i + 1] === "~") {
      const end = findInlineClose(text, i + 2, "~~");
      if (end > i + 2) {
        const inner = text.slice(i + 2, end);
        if (inner.trim()) {
          flushPlain();
          const del = doc.createElement("del");
          appendInline(doc, del, inner);
          nodes.push(del);
          matched = true;
          i = end + 2;
          continue;
        }
      }
    } else if (ch === "*" && text[i + 1] !== "*" && text[i + 1] !== " " && text[i + 1] !== "\t") {
      const end = findInlineClose(text, i + 1, "*");
      if (end > i + 1 && text[end - 1] !== " " && text[end - 1] !== "\t" && text[end + 1] !== "*") {
        flushPlain();
        const em = doc.createElement("em");
        em.textContent = text.slice(i + 1, end);
        nodes.push(em);
        matched = true;
        i = end + 1;
        continue;
      }
    } else if (ch === "[") {
      const closeBracket = text.indexOf("]", i + 1);
      if (closeBracket > i + 1 && text[closeBracket + 1] === "(") {
        const closeParen = text.indexOf(")", closeBracket + 2);
        if (closeParen > closeBracket + 2) {
          const label = text.slice(i + 1, closeBracket);
          const rawUrl = text.slice(closeBracket + 2, closeParen);
          const safe = safeHttpUrl(rawUrl);
          if (safe && label.trim()) {
            flushPlain();
            const link = doc.createElement("a");
            link.textContent = label;
            link.setAttribute("href", safe);
            link.setAttribute("target", "_blank");
            link.setAttribute("rel", "noopener noreferrer");
            nodes.push(link);
            matched = true;
            i = closeParen + 1;
            continue;
          }
          // Unsafe/rejected link syntax stays exact literal text.
          plain += text.slice(i, closeParen + 1);
          i = closeParen + 1;
          continue;
        }
      }
    }
    plain += ch;
    i++;
  }
  if (!matched) {
    parent.textContent = text;
    return;
  }
  flushPlain();
  if(nodes.length>MAX_INLINE_NODES){parent.textContent=text;return;}
  for(const node of nodes)parent.append(node);
}

export function markdownBlocks(text) {
  if (typeof text !== "string" || text.length > MAX_TEXT) return null;
  const lines = text.split("\n");
  if (lines.length > MAX_LINES) return null;
  const blocks = [];
  let plain = [];
  let structured = false;
  function flush() {
    if (plain.length) {
      blocks.push({ kind: "text", text: plain.join("\n") });
      plain = [];
    }
  }
  // Unclosed/malformed fences are treated as literal text, not code execution.
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    const fence = /^```([A-Za-z0-9_+-]{0,24})\r?$/.exec(line);
    if (fence) {
      let end = i + 1;
      while (end < lines.length && !/^```\r?$/.test(lines[end])) end++;
      if (end === lines.length) return null;
      flush();
      blocks.push({ kind: "code", text: lines.slice(i + 1, end).join("\n"), language: fence[1] });
      i = end;
      structured = true;
      continue;
    }
    // GFM pipe table: header row followed by matching delimiter row.
    if (line.includes("|") && i + 1 < lines.length) {
      const headerCells = splitTableRow(line.replace(/\r$/, ""));
      const alignments = headerCells.length >= 1 && headerCells.length <= MAX_TABLE_COLS
        ? parseTableDelimiter(lines[i + 1].replace(/\r$/, ""), headerCells.length)
        : null;
      if (alignments) {
        flush();
        const rows = [];
        let j = i + 2;
        while (j < lines.length) {
          const rowLine = lines[j].replace(/\r$/, "");
          if (!rowLine.trim() || !rowLine.includes("|")) break;
          const cells = splitTableRow(rowLine);
          while (cells.length < headerCells.length) cells.push("");
          rows.push(cells.slice(0, headerCells.length));
          j++;
        }
        blocks.push({ kind: "table", headers: headerCells, rows, alignments });
        i = j - 1;
        structured = true;
        if (blocks.length > MAX_BLOCKS) return null;
        continue;
      }
    }
    const heading = /^(#{1,4})[ \t]+([^\r\n]+)\r?$/.exec(line);
    const quote = /^>[ \t]?([^\r\n]*)\r?$/.exec(line);
    const bullet = /^[-*+][ \t]+([^\r\n]+)\r?$/.exec(line);
    const ordered = /^(\d{1,6})\.[ \t]+([^\r\n]+)\r?$/.exec(line);
    if (heading) {
      flush();
      blocks.push({ kind: "heading", level: heading[1].length, text: heading[2] });
      structured = true;
    } else if (quote) {
      flush();
      const last = blocks.at(-1);
      if (last?.kind === "quote") last.text += "\n" + quote[1];
      else blocks.push({ kind: "quote", text: quote[1] });
      structured = true;
    } else if (bullet || ordered) {
      flush();
      const kind = bullet ? "ul" : "ol";
      const last = blocks.at(-1);
      const item = (bullet ?? ordered).at(-1);
      if (last?.kind === kind) last.items.push(item);
      else blocks.push({ kind, items: [item], ...(ordered ? { start: Number(ordered[1]) } : {}) });
      structured = true;
    } else {
      plain.push(line);
    }
    if (blocks.length > MAX_BLOCKS) return null;
  }
  flush();
  return structured && blocks.length <= MAX_BLOCKS ? blocks : null;
}

export function renderMarkdown(document, text, copy) {
  const blocks = markdownBlocks(text);
  if (!blocks) return null;
  const body = document.createElement("div");
  body.className = "markdown-body";
  const make = (tag, value, cls) => {
    const n = document.createElement(tag);
    if (value !== undefined) n.textContent = value;
    if (cls) n.className = cls;
    return n;
  };
  for (const b of blocks) {
    if (b.kind === "text") {
      const div = make("div", undefined, "markdown-plain");
      appendInline(document, div, b.text);
      body.append(div);
    } else if (b.kind === "heading") {
      const h = make("h" + (b.level + 2));
      appendInline(document, h, b.text);
      body.append(h);
    } else if (b.kind === "quote") {
      const q = make("blockquote");
      appendInline(document, q, b.text);
      body.append(q);
    } else if (b.kind === "code") {
      const panel = make("div", undefined, "markdown-code");
      const bar = make("div", undefined, "markdown-code-bar");
      const copyButton = make("button", "复制代码", "copy-btn");
      copyButton.type = "button";
      copyButton.setAttribute("aria-label", "复制代码");
      copyButton.onclick = () => copy(b.text, copyButton);
      bar.append(make("span", b.language || "代码", "markdown-code-lang"), copyButton);
      const pre = make("pre");
      const code = make("code", b.text);
      pre.append(code);
      panel.append(bar, pre);
      body.append(panel);
    } else if (b.kind === "table") {
      const wrap = make("div", undefined, "md-table-wrap");
      const table = make("table");
      const thead = make("thead");
      const headRow = make("tr");
      b.headers.forEach((cell, idx) => {
        const th = make("th", undefined, "md-align-" + (b.alignments[idx] || "left"));
        th.setAttribute("scope", "col");
        appendInline(document, th, cell);
        headRow.append(th);
      });
      thead.append(headRow);
      table.append(thead);
      const tbody = make("tbody");
      for (const row of b.rows) {
        const tr = make("tr");
        row.forEach((cell, idx) => {
          const td = make("td", undefined, "md-align-" + (b.alignments[idx] || "left"));
          appendInline(document, td, cell);
          tr.append(td);
        });
        tbody.append(tr);
      }
      table.append(tbody);
      wrap.append(table);
      body.append(wrap);
    } else {
      const list = make(b.kind);
      if (b.kind === "ol") list.start = b.start;
      let hasTasks = false;
      for (const item of b.items) {
        const taskMatch = b.kind === "ul" ? /^\[([ xX])\][ \t]+(.*)$/.exec(item) : null;
        if (taskMatch) {
          hasTasks = true;
          const checked = taskMatch[1].toLowerCase() === "x";
          const li = make("li", undefined, "md-task-item");
          const checkbox = make("input");
          checkbox.type = "checkbox";
          checkbox.disabled = true;
          checkbox.checked = checked;
          checkbox.setAttribute("disabled", "");
          if (checked) checkbox.setAttribute("checked", "");
          checkbox.setAttribute("aria-label", checked ? "已完成任务项" : "未完成任务项");
          const label = make("span", undefined, "md-task-text");
          appendInline(document, label, taskMatch[2]);
          li.append(checkbox, label);
          list.append(li);
        } else {
          const li = make("li");
          appendInline(document, li, item);
          list.append(li);
        }
      }
      if (hasTasks) list.className = "md-task-list";
      body.append(list);
    }
  }
  return body;
}

const TOOL_STATUS_LABELS = Object.freeze({
  running: "运行中",
  pending: "等待中",
  queued: "排队中",
  completed: "已完成",
  done: "已完成",
  failed: "失败",
  error: "失败",
  denied: "已拒绝",
  cancelled: "已取消",
  canceled: "已取消",
});

export function renderToolCard({ toolName, status, summary, detail } = {}, doc = globalThis.document) {
  if (!doc || typeof doc.createElement !== "function") return null;
  const make = (tag, value, cls) => {
    const n = doc.createElement(tag);
    if (value !== undefined) n.textContent = value;
    if (cls) n.className = cls;
    return n;
  };
  const details = make("details", undefined, "tool-card");
  const normalizedStatus = typeof status === "string" ? status.trim().toLowerCase() : "";
  const statusLabel = TOOL_STATUS_LABELS[normalizedStatus] || (typeof status === "string" && status.trim() ? status.trim() : "状态未知");
  details.setAttribute("data-status", normalizedStatus || "unknown");

  const header = make("summary", undefined, "tool-card-summary");
  const nameEl = make("span", typeof toolName === "string" && toolName.trim() ? toolName.trim() : "工具调用", "tool-card-name");
  const statusEl = make("span", statusLabel, "tool-card-status");
  header.append(nameEl, statusEl);
  if (typeof summary === "string" && summary.trim()) {
    header.append(make("span", summary.trim(), "tool-card-summary-text"));
  }

  const content = make("div", undefined, "tool-card-body");
  let detailText = "";
  if (typeof detail === "string") {
    detailText = detail;
  } else if (detail !== undefined && detail !== null) {
    try {
      detailText = JSON.stringify(detail, null, 2);
    } catch {
      detailText = String(detail);
    }
  }
  if (detailText) {
    const pre = make("pre", undefined, "tool-card-detail");
    pre.append(make("code", detailText));
    content.append(pre);
  } else {
    content.append(make("p", "无详情输出", "tool-card-empty"));
  }

  details.append(header, content);
  return details;
}

function validTokenCount(value) {
  return typeof value === "number" && Number.isFinite(value) && Number.isInteger(value) && value >= 0;
}

export function renderUsageBadge(
  { promptTokens, completionTokens, totalTokens, estimated } = {},
  doc = globalThis.document
) {
  if (!doc || typeof doc.createElement !== "function") return null;
  const parts = [];
  if (validTokenCount(promptTokens)) parts.push("输入 " + promptTokens.toLocaleString("en-US"));
  if (validTokenCount(completionTokens)) parts.push("输出 " + completionTokens.toLocaleString("en-US"));
  if (validTokenCount(totalTokens)) parts.push("总计 " + totalTokens.toLocaleString("en-US"));
  if (!parts.length) return null;

  const isEstimated = estimated === true;
  const badge = doc.createElement("span");
  badge.className = "usage-badge";
  badge.setAttribute("role", "status");
  badge.setAttribute("data-estimated", isEstimated ? "true" : "false");
  const text = parts.join(" · ") + (isEstimated ? "（估算）" : "");
  badge.textContent = text;
  badge.setAttribute("aria-label", (isEstimated ? "估算 Token 用量：" : "Token 用量：") + parts.join("，"));
  return badge;
}
