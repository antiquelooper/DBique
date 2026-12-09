import assert from "node:assert/strict";
import { test } from "node:test";
import { marked } from "marked";
import {
  highlighter,
  inTabOrder,
  MAX_HITS,
  search,
  sectionsOf,
  snippet,
  tabOf,
} from "./manualSearch.ts";

test("pages go to their tab, a new page to Reference, and read tab by tab", () => {
  assert.equal(tabOf("08-redis-tools.md"), "redis");
  assert.equal(tabOf("12-new.md"), "reference");
  const ids = [
    "01-start.md",
    "04-results.md",
    "05-redis.md",
    "06-mysql-tools.md",
    "07-mongodb-tools.md",
    "08-redis-tools.md",
    "09-ai.md",
    "10-settings.md",
    "12-new.md",
  ];
  assert.deepEqual(
    inTabOrder(ids.map((id) => ({ id }))).map((p) => p.id),
    [
      "01-start.md",
      "04-results.md",
      "06-mysql-tools.md",
      "07-mongodb-tools.md",
      "05-redis.md",
      "08-redis-tools.md",
      "09-ai.md",
      "10-settings.md",
      "12-new.md",
    ],
  );
});

const PAGE = `# MySQL 도구

데이터베이스를 다루는 도구입니다.

## 덤프

데이터베이스 하나를 \`.sql\` 파일로 내보냅니다 (A & B).

### 옵션

트리거를 함께 씁니다.

## 복원

### 옵션

먼저 **덤프**로 백업하세요.
`;

test("sections carry the ids marked renders, their path, and plain text", () => {
  const html = marked.parse(PAGE);
  const sections = sectionsOf("06-mysql-tools.md", html);
  assert.deepEqual(
    sections.map((s) => [s.anchor, s.title, s.path]),
    [
      [null, "MySQL 도구", []],
      ["덤프", "덤프", ["MySQL 도구"]],
      ["옵션", "옵션", ["MySQL 도구", "덤프"]],
      ["복원", "복원", ["MySQL 도구"]],
      ["옵션-1", "옵션", ["MySQL 도구", "복원"]],
    ],
  );
  // Every anchor is an id in the very HTML the page shows.
  for (const s of sections) {
    if (s.anchor) assert.ok(html.includes(`id="${s.anchor}"`));
  }
  assert.equal(
    sections[1].text,
    "데이터베이스 하나를 .sql 파일로 내보냅니다 (A & B).",
  );
  assert.equal(sections[4].text, "먼저 덤프로 백업하세요.");
  assert.equal(sections[4].tab, "mysql");
});

const TIPS =
  "# Tips\n\n## Backups\n\nUse Dump first.\n\n## 백업\n\n복원 전에 하세요.";
// In manual order: the MySQL tab comes before Reference.
const index = [
  ...sectionsOf("06-mysql-tools.md", marked.parse(PAGE)),
  ...sectionsOf("11-tips.md", marked.parse(TIPS)),
];

test("every word must match; title matches first; hits stay together by tab", () => {
  assert.deepEqual(search(index, "   "), []);
  assert.deepEqual(search(index, "덤프 없는말"), []);
  // "dump" is in Tips' text only; MySQL's 덤프 is a title.
  assert.deepEqual(
    search(index, "DUMP").map((h) => [h.tab, h.title]),
    [["reference", "Backups"]],
  );
  assert.deepEqual(
    search(index, "덤프").map((h) => [h.tab, h.anchor]),
    [
      ["mysql", "덤프"],
      ["mysql", "옵션-1"],
    ],
  );
  // A title match outranks an earlier text match, and its tab's group comes first.
  assert.deepEqual(
    search(index, "백업").map((h) => [h.tab, h.anchor]),
    [
      ["reference", "백업"],
      ["mysql", "옵션-1"],
    ],
  );
  // Words split across title and text still match.
  assert.deepEqual(
    search(index, "옵션 트리거").map((h) => h.anchor),
    ["옵션"],
  );
});

test("results stop at the limit", () => {
  const many = Array.from({ length: 80 }, (_, i) => `## Item ${i}\n\nfoo`);
  const big = sectionsOf(
    "10-settings.md",
    marked.parse(`# P\n\n${many.join("\n\n")}`),
  );
  assert.equal(search(big, "foo").length, MAX_HITS);
});

test("the snippet starts near the first match, on a word boundary", () => {
  const text = `${"lorem ipsum ".repeat(20)}the needle is here ${"dolor ".repeat(40)}`;
  const s = snippet(text, [/needle/i]);
  assert.ok(s.startsWith("…") && s.endsWith("…"));
  assert.ok(s.includes("the needle is here"));
  assert.match(s, /^…[a-z]/);
  assert.ok(s.indexOf("needle") <= 45);
  assert.equal(snippet("short text", [/zzz/i]), "short text");
});

test("the highlighter puts every match at an odd index, longer words first", () => {
  assert.deepEqual(
    "Dump the dumpfile".split(highlighter(["dump", "dumpfile"])),
    ["", "Dump", " the ", "dumpfile", ""],
  );
  assert.deepEqual("a.(b x".split(highlighter(["a.(b"])), ["", "a.(b", " x"]);
});
