import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { markdownBlocks, renderMarkdown, renderToolCard, renderUsageBadge } from "./markdown.mjs";

function makeStubDocument() {
  const nodes = [];
  const doc = {
    createElement(tag) {
      const node = {
        tag,
        className: "",
        textContent: "",
        children: [],
        attributes: {},
        append(...items) { this.children.push(...items); },
        setAttribute(k, v) { this.attributes[k] = v; },
        getAttribute(k) { return this.attributes[k]; },
      };
      nodes.push(node);
      return node;
    },
  };
  return { doc, nodes };
}

function collectText(node) {
  if (typeof node === "string") return node;
  if (!node) return "";
  if (node.children?.length) return node.children.map(collectText).join("");
  return node.textContent || "";
}

test("rich Markdown renders GFM pipe table inside .md-table-wrap with alignments and escaped pipes", () => {
  const md = [
    "| 名称 | 数量 | 说明 |",
    "| :--- | :---: | ---: |",
    "| **Alpha** | `42` | a \\| b |",
    "| Beta | ~~old~~ | [文档](https://example.com/docs) |",
  ].join("\n");
  const blocks = markdownBlocks(md);
  assert.equal(blocks.length, 1);
  assert.equal(blocks[0].kind, "table");
  assert.deepEqual(blocks[0].alignments, ["left", "center", "right"]);
  assert.equal(blocks[0].rows[0][2], "a | b");

  const { doc, nodes } = makeStubDocument();
  const root = renderMarkdown(doc, md, () => {});
  assert.equal(root.className, "markdown-body");
  assert.equal(root.children[0].className, "md-table-wrap");
  assert.equal(root.children[0].children[0].tag, "table");
  assert.ok(nodes.some(n => n.tag === "th" && n.className === "md-align-center" && n.attributes.scope === "col"));
  assert.ok(nodes.some(n => n.tag === "td" && n.className === "md-align-right" && collectText(n) === "a | b"));
  assert.ok(nodes.some(n => n.tag === "strong" && n.textContent === "Alpha"));
  assert.ok(nodes.some(n => n.tag === "code" && n.textContent === "42"));
  assert.ok(nodes.some(n => n.tag === "del" && n.textContent === "old"));
  const link = nodes.find(n => n.tag === "a");
  assert.ok(link);
  assert.equal(link.attributes.href, "https://example.com/docs");
  assert.equal(link.attributes.rel, "noopener noreferrer");
});

test("multi-line blockquotes, headings h1-h4, and read-only disabled task lists", () => {
  const md = [
    "# H1",
    "## H2",
    "### H3",
    "#### H4",
    "> 第一行",
    "> 第二行",
    "- [ ] 待办 *斜体*",
    "- [x] 已完成",
  ].join("\n");
  const blocks = markdownBlocks(md);
  assert.deepEqual(blocks.map(b => b.kind), ["heading", "heading", "heading", "heading", "quote", "ul"]);
  assert.equal(blocks[4].text, "第一行\n第二行");

  const { doc, nodes } = makeStubDocument();
  renderMarkdown(doc, md, () => {});
  assert.deepEqual(nodes.filter(n => /^h[3-6]$/.test(n.tag)).map(n => [n.tag, n.textContent]), [
    ["h3", "H1"],
    ["h4", "H2"],
    ["h5", "H3"],
    ["h6", "H4"],
  ]);
  const checkboxes = nodes.filter(n => n.tag === "input" && n.type === "checkbox");
  assert.equal(checkboxes.length, 2);
  assert.equal(checkboxes[0].disabled, true);
  assert.equal(checkboxes[0].checked, false);
  assert.equal(checkboxes[1].disabled, true);
  assert.equal(checkboxes[1].checked, true);
  assert.ok(nodes.some(n => n.tag === "em" && n.textContent === "斜体"));
  assert.ok(nodes.some(n => n.tag === "ul" && n.className === "md-task-list"));
});

test("XSS payloads and unsafe link schemes stay neutralized as literal text", () => {
  const md = [
    "# 安全测试",
    "<script>alert(1)</script>",
    '<img src="x" onerror="alert(2)">',
    "- [js](javascript:alert(3))",
    "- [data](data:text/html,<script>alert(4)</script>)",
    "- [vbs](vbscript:msgbox(5))",
    "- ![img](https://example.invalid/tracker.png)",
    "- [ok](http://example.com/safe)",
  ].join("\n");
  const { doc, nodes } = makeStubDocument();
  renderMarkdown(doc, md, () => {});
  assert.ok(nodes.every(n => n.tag !== "script" && n.tag !== "img" && n.tag !== "iframe"));
  assert.ok(nodes.every(n => !Object.hasOwn(n.attributes, "src")));
  const links = nodes.filter(n => n.tag === "a");
  assert.equal(links.length, 1);
  assert.equal(links[0].attributes.href, "http://example.com/safe");
  assert.equal(links[0].attributes.rel, "noopener noreferrer");
  const allText = nodes.map(n => n.textContent).join("\n");
  assert.ok(allText.includes("<script>alert(1)</script>"));
  assert.ok(allText.includes("[js](javascript:alert(3))"));
  assert.ok(allText.includes("[data](data:text/html,<script>alert(4)</script>)"));
  assert.ok(allText.includes("[vbs](vbscript:msgbox(5))"));
});

test("code block header displays language badge and invokes copy callback", () => {
  const md = "```typescript\nconst x: number = 1;\n```";
  const { doc, nodes } = makeStubDocument();
  const copied = [];
  renderMarkdown(doc, md, (text, btn) => copied.push([text, btn.textContent]));
  const lang = nodes.find(n => n.className === "markdown-code-lang");
  assert.equal(lang.textContent, "typescript");
  const copyBtn = nodes.find(n => n.tag === "button" && n.textContent === "复制代码");
  assert.ok(copyBtn);
  copyBtn.onclick();
  assert.deepEqual(copied, [["const x: number = 1;", "复制代码"]]);
});

test("renderToolCard renders accessible collapsible details without innerHTML", () => {
  const { doc, nodes } = makeStubDocument();
  const card = renderToolCard({
    toolName: "read_file",
    status: "completed",
    summary: "读取 README.md",
    detail: { ok: true, raw: "<script>x</script>" },
  }, doc);
  assert.equal(card.tag, "details");
  assert.equal(card.className, "tool-card");
  assert.equal(card.attributes["data-status"], "completed");
  assert.ok(nodes.some(n => n.tag === "summary" && n.className === "tool-card-summary"));
  assert.ok(nodes.some(n => n.className === "tool-card-status" && n.textContent === "已完成"));
  assert.ok(nodes.some(n => n.className === "tool-card-name" && n.textContent === "read_file"));
  const code = nodes.find(n => n.tag === "code");
  assert.ok(code.textContent.includes("<script>x</script>"));
  assert.ok(nodes.every(n => n.tag !== "script"));
});

test("renderUsageBadge returns null when counts absent and marks estimated counts honestly", () => {
  const { doc } = makeStubDocument();
  assert.equal(renderUsageBadge({}, doc), null);
  assert.equal(renderUsageBadge({ promptTokens: -1, completionTokens: NaN, totalTokens: 1.5 }, doc), null);

  const exact = renderUsageBadge({ promptTokens: 120, completionTokens: 45, totalTokens: 165, estimated: false }, doc);
  assert.equal(exact.className, "usage-badge");
  assert.equal(exact.attributes["data-estimated"], "false");
  assert.equal(exact.textContent, "输入 120 · 输出 45 · 总计 165");
  assert.ok(!exact.textContent.includes("估算"));

  const est = renderUsageBadge({ totalTokens: 2000, estimated: true }, doc);
  assert.equal(est.attributes["data-estimated"], "true");
  assert.equal(est.textContent, "总计 2,000（估算）");
  assert.ok(est.attributes["aria-label"].includes("估算"));
});

test("inline markup within the message cap falls back to exact literal text when over node budget", () => {
  const { doc, nodes } = makeStubDocument();
  const body = "x`y`".repeat(65000);
  const root = renderMarkdown(doc, "# Header\n"+body, () => {});
  assert.equal(root.children[1].textContent, body);
  assert.equal(root.children[1].children.length, 0);
  assert.ok(nodes.length < 2055, "inline parsing must not allocate a DOM node per untrusted token");
  const rich = renderMarkdown(doc, "# Header\nx`y`z", () => {});
  assert.ok(rich.children[1].children.some(node=>node.tag === "code"));
});

test("workbench HTML/JS wiring keeps safe DOM rules and source-slicing anchors intact", () => {
  const mdSource = readFileSync(new URL("./markdown.mjs", import.meta.url), "utf8");
  const html = readFileSync(new URL("./index.html", import.meta.url), "utf8");
  const app = readFileSync(new URL("./app.mjs", import.meta.url), "utf8");

  assert.ok(!/\binnerHTML\s*=/.test(mdSource), "markdown.mjs must never assign innerHTML");
  for (const id of ["mode-strip", "settings-tabs", "security-status-card", "plugins-status-card", "capability-status-list"]) {
    assert.ok(html.includes(`id="${id}"`), `index.html missing #${id}`);
  }
  for (const group of ["providers", "purge", "security", "plugins", "data"]) {
    assert.ok(html.includes(`data-settings-group="${group}"`), `missing settings group ${group}`);
  }
  for (const marker of [
    "function commit(next) {",
    "\n}\n\nfunction el(",
    '$("composer").onsubmit = (e) => {',
    '$("export").onclick = () => {',
    "function setupModeStrip()",
    "function setupSettingsCategories()",
  ]) {
    assert.ok(app.includes(marker), `app.mjs missing anchor ${marker}`);
  }
});
