// @vitest-environment jsdom
/**
 * **会話の画面で、返答に印を付け外しする**（作業単位 A-29b / ADR-0071 §決定6）。
 *
 * # ここで見るもの（**配線** —— 画面 → 部品 → 印の口）
 *
 * | 見るもの | どこ |
 * |---|---|
 * | 印の種類と言葉・付け外しの状態・引き当ての規則 | `reply-marks.test.ts`（純粋関数） |
 * | 部品が何を描くか・何を送るか・失敗の戻し方 | `reply-marks-view.test.ts`（部品だけ） |
 * | **どの返答に操作が出て、どの返答には出ないか／送る番号がその返答のものか／画面の他を壊さないか** | **ここ** |
 *
 * # 代役のサーバ
 *
 * `fetch` を差し替え、**本物と同じく `[DONE]` の前に往復を続き番号で保存し**、印を返答ごとに覚える。
 * **ほかの画面が同じ会話へ書いた状態**は、保存の直後に組を足して作る（`alsoWrites`）。
 *
 * **ブラウザは起動しない**（jsdom だけ / CLAUDE.md 4節）。
 */

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import ChatView from "../src/lib/ChatView.svelte";
import type { MessageView, ReplyMarkKind, SessionSummaryView } from "../src/lib/api";
import { noProposalsFor } from "./support/no-proposals";
import { externalUpstreamFor } from "./support/upstream-external";
import { readerInZone } from "./support/zone";

readerInZone("Pacific/Marquesas");

const AOI = "aoi";
const RIN = "rin";
const ORDER: ReplyMarkKind[] = [
  "refused",
  "too_long",
  "too_short",
  "out_of_voice",
  "unnatural_wording",
  "confused_identity",
  "good",
  "empty_reply",
];

let target: HTMLElement;
let calls: { method: string; url: string; body: unknown }[];
/** セッション → 中身（古い順。印は `marks` が持つ）。 */
let conversations: Map<number, { id: number; role: "user" | "assistant"; raw: string }[]>;
let lists: Map<string, SessionSummaryView[]>;
/** 返答の番号 → 印。 */
let stored: Map<number, ReplyMarkKind[]>;
let replies: string[];
let nextId: number;
/** **保存の直後に、ほかの画面が同じ会話へ書く組**（[発言, 返答]）。 */
let alsoWrites: [string, string][];
/** 本文を流した後、`[DONE]` を返さずに止める。 */
let streamHangs: boolean;
/** 本文を 500 で断る（保存しない）。 */
let chatRejects: boolean;
/** 付け外しの応答を、門が開くまで止める。 */
let markGate: Promise<void> | null;
/** 読む口の応答を、門が開くまで止める（URL の部分一致）。 */
let readGate: { match: string; gate: Promise<void> } | null;

function json(body: unknown, status = 200): Response {
  return {
    ok: status >= 200 && status < 300,
    status,
    text: () => Promise.resolve(JSON.stringify(body)),
  } as unknown as Response;
}

function view(row: { id: number; role: "user" | "assistant"; raw: string }): MessageView {
  return {
    id: row.id,
    role: row.role,
    dialogue: null,
    narration: null,
    raw_content: row.raw,
    created_at: "2026-12-25T00:00:00Z",
    origin: null,
    marks: row.role === "assistant" ? (stored.get(row.id) ?? []) : [],
  };
}

function summary(id: number, count: number): SessionSummaryView {
  return {
    id,
    label: null,
    created_at: "2026-12-20T00:00:00Z",
    updated_at: "2026-12-25T00:00:00Z",
    message_count: count,
    first_user_message: "最初",
    first_user_message_truncated: false,
  };
}

/** 止まった流れの読みは、本物と同じく、要求が中止されたら `AbortError` で落ちる。 */
function hangUntilAborted(signal: AbortSignal | null | undefined): Promise<never> {
  return new Promise<never>((_, reject) => {
    signal?.addEventListener("abort", () => {
      reject(new DOMException("中止しました", "AbortError"));
    });
  });
}

function stream(
  model: string,
  text: string,
  hang: boolean,
  signal?: AbortSignal | null,
): Response {
  const encoder = new TextEncoder();
  const events = [`data: ${JSON.stringify({ model, choices: [{ delta: { content: text } }] })}\n\n`];
  if (!hang) {
    events.push("data: [DONE]\n\n");
  }
  let index = 0;
  return {
    ok: true,
    status: 200,
    body: {
      getReader: () => ({
        read: () => {
          const next = events[index];
          index += 1;
          if (next === undefined) {
            return hang
              ? hangUntilAborted(signal)
              : Promise.resolve({ done: true, value: undefined });
          }
          return Promise.resolve({ done: false, value: encoder.encode(next) });
        },
        cancel: () => Promise.resolve(undefined),
      }),
    },
  } as unknown as Response;
}

function save(sessionId: number, user: string, reply: string): void {
  const rows = conversations.get(sessionId) ?? [];
  rows.push({ id: nextId, role: "user", raw: user });
  rows.push({ id: nextId + 1, role: "assistant", raw: reply });
  nextId += 2;
  conversations.set(sessionId, rows);
}

function stubFetch(): void {
  vi.stubGlobal("fetch", async (input: unknown, init?: RequestInit) => {
    const url = String(input);
    const method = init?.method ?? "GET";
    const body = init?.body === undefined ? null : (JSON.parse(String(init.body)) as unknown);
    calls.push({ method, url, body });

    const upstream = externalUpstreamFor(url);
    if (upstream !== null) {
      return upstream;
    }
    const proposals = noProposalsFor(url, init);
    if (proposals !== null) {
      return proposals;
    }
    if (url === "/admin/characters") {
      return json({
        characters: [AOI, RIN].map((handle, index) => ({
          id: index + 1,
          handle,
          display_name: handle === AOI ? "藍生" : "凛",
          base_persona: "静かな声で話す。",
          output_format_instruction: null,
          stat_scale: 5,
          stat_drift_mode: null,
          created_at: "2026-09-01T00:00:00Z",
        })),
        unreadable: [],
      });
    }
    if (url === "/v1/chat/completions") {
      if (chatRejects) {
        return json({ error: { message: "休んでいます", type: "server_error" } }, 500);
      }
      const request = body as { model: string; messages: { content: string }[] };
      const [handle, suffix] = request.model.split("@");
      const sessionId =
        suffix !== undefined && suffix !== "new"
          ? Number(suffix)
          : (lists.get(handle ?? "")?.[0]?.id ?? 77);
      const reply = replies.shift() ?? "「うん」";
      if (!streamHangs) {
        save(sessionId, request.messages.at(-1)?.content ?? "", reply);
        for (const [user, other] of alsoWrites) {
          save(sessionId, user, other);
        }
      }
      return stream(`${handle ?? ""}@${sessionId}`, reply, streamHangs, init?.signal);
    }
    const path = new URL(url, "http://127.0.0.1");
    const listed = /^\/admin\/characters\/([^/]+)\/sessions$/u.exec(path.pathname);
    if (listed?.[1] !== undefined) {
      const sessions = lists.get(listed[1]) ?? [];
      return json({
        character: listed[1],
        sessions,
        total_sessions: sessions.length,
        sessions_limit: 100,
      });
    }
    const marked = /^\/admin\/characters\/([^/]+)\/sessions\/(\d+)\/marks$/u.exec(path.pathname);
    if (method === "POST" && marked?.[1] !== undefined && marked[2] !== undefined) {
      if (markGate !== null) {
        await markGate;
      }
      const request = body as { message_id: number; kind: ReplyMarkKind; marked: boolean };
      const rows = conversations.get(Number(marked[2])) ?? [];
      if (!rows.some((row) => row.id === request.message_id && row.role === "assistant")) {
        return json({ error: { message: "見つかりません", type: "invalid_request_error" } }, 404);
      }
      const now = new Set(stored.get(request.message_id) ?? []);
      if (request.marked) {
        now.add(request.kind);
      } else {
        now.delete(request.kind);
      }
      stored.set(
        request.message_id,
        ORDER.filter((kind) => now.has(kind)),
      );
      return json({
        character: marked[1],
        session_id: Number(marked[2]),
        message_id: request.message_id,
        marks: stored.get(request.message_id),
      });
    }
    const paged = /^\/admin\/characters\/([^/]+)\/sessions\/(\d+)\/messages$/u.exec(path.pathname);
    if (paged?.[1] !== undefined && paged[2] !== undefined) {
      if (readGate !== null && url.includes(readGate.match)) {
        await readGate.gate;
      }
      const all = (conversations.get(Number(paged[2])) ?? []).map(view);
      const before = path.searchParams.get("before");
      const older = before === null ? all : all.filter((m) => m.id < Number(before));
      return json({
        character: paged[1],
        session_id: Number(paged[2]),
        messages: older.slice(-50),
        has_older: older.length > 50,
        total_messages: all.length,
        limit: 50,
      });
    }
    return json({ error: { message: "?", type: "invalid_request_error" } }, 404);
  });
}

function gate(): [Promise<void>, () => void] {
  let open: () => void = () => undefined;
  const promise = new Promise<void>((resolve) => {
    open = resolve;
  });
  return [promise, () => open()];
}

function historyItem(id: number): HTMLElement {
  const found = target.querySelector<HTMLElement>(`ol.history > li[data-message-id="${String(id)}"]`);
  expect(found, `履歴の ${String(id)} が出ていること`).not.toBeNull();
  return found as HTMLElement;
}

function turnItems(): HTMLElement[] {
  return [...target.querySelectorAll<HTMLElement>("ol.turns > li")];
}

function nameOf(button: HTMLButtonElement): string {
  return (button.getAttribute("aria-label") ?? button.textContent ?? "").trim();
}

function buttonIn(scope: HTMLElement, name: string): HTMLButtonElement {
  const found = [...scope.querySelectorAll<HTMLButtonElement>("button")].find(
    (button) => nameOf(button) === name,
  );
  expect(found, `「${name}」の釦があること`).toBeDefined();
  return found as HTMLButtonElement;
}

function hasButtonIn(scope: HTMLElement, name: string): boolean {
  return [...scope.querySelectorAll<HTMLButtonElement>("button")].some(
    (button) => nameOf(button) === name,
  );
}

function pressedIn(scope: HTMLElement): string[] {
  return [...scope.querySelectorAll<HTMLButtonElement>('[role="group"] button')]
    .filter((button) => button.getAttribute("aria-pressed") === "true")
    .map(nameOf);
}

function marksPosts(): unknown[] {
  return calls.filter((call) => call.method === "POST" && call.url.endsWith("/marks")).map(
    (call) => [call.url, call.body],
  );
}

async function settle(): Promise<void> {
  for (let i = 0; i < 6; i += 1) {
    await new Promise((resolve) => setTimeout(resolve, 0));
  }
  flushSync();
}

async function open(): Promise<ReturnType<typeof mount>> {
  const app = mount(ChatView, { target });
  await vi.waitFor(() => {
    expect(target.querySelectorAll("ol.history > li").length).toBeGreaterThan(0);
  });
  return app;
}

function type(text: string): HTMLTextAreaElement {
  const textarea = target.querySelector("textarea") as HTMLTextAreaElement;
  textarea.value = text;
  textarea.dispatchEvent(new Event("input", { bubbles: true }));
  flushSync();
  return textarea;
}

function submit(text: string): void {
  type(text);
  (target.querySelector("form") as HTMLFormElement).dispatchEvent(
    new Event("submit", { bubbles: true, cancelable: true }),
  );
}

async function sendAndSettle(text: string): Promise<void> {
  const before = turnItems().length;
  submit(text);
  await vi.waitFor(() => {
    expect(turnItems()).toHaveLength(before + 2);
    expect(buttonIn(target, "中止").disabled).toBe(true);
  });
  await settle();
}

function lastTurn(): HTMLElement {
  const items = turnItems();
  return items[items.length - 1] as HTMLElement;
}

async function markIn(scope: HTMLElement, label: string): Promise<void> {
  if (hasButtonIn(scope, "印を付ける")) {
    buttonIn(scope, "印を付ける").click();
  }
  await settle();
  buttonIn(scope, `「${label}」の印`).click();
  await settle();
}

beforeEach(() => {
  target = document.createElement("div");
  document.body.append(target);
  calls = [];
  stored = new Map([[112, ["refused"]]]);
  replies = [];
  nextId = 1001;
  alsoWrites = [];
  streamHangs = false;
  chatRejects = false;
  markGate = null;
  readGate = null;
  conversations = new Map([
    [
      41,
      [
        { id: 110, role: "assistant", raw: "「前の返事」" },
        { id: 111, role: "user", raw: "発言111" },
        { id: 112, role: "assistant", raw: "「応答112」" },
        { id: 113, role: "user", raw: "発言113" },
        { id: 114, role: "assistant", raw: "「応答114」" },
      ],
    ],
    [
      12,
      [
        { id: 201, role: "user", raw: "昔の話" },
        { id: 202, role: "assistant", raw: "「覚えてるよ」" },
      ],
    ],
    [
      90,
      [
        { id: 901, role: "user", raw: "凛への話" },
        { id: 902, role: "assistant", raw: "「凛だよ」" },
      ],
    ],
  ]);
  lists = new Map([
    [AOI, [summary(41, 5), summary(12, 2)]],
    [RIN, [summary(90, 2)]],
  ]);
  stubFetch();
});

afterEach(() => {
  vi.unstubAllGlobals();
  target.remove();
});

describe("履歴の返答", () => {
  it("返答にだけ印の操作が出て、利用者の発言には出ず、付いている印は開かなくても読める", async () => {
    const app = await open();
    try {
      for (const id of [110, 112, 114]) {
        expect(hasButtonIn(historyItem(id), "印を付ける"), `返答 ${String(id)}`).toBe(true);
      }
      for (const id of [111, 113]) {
        expect(historyItem(id).querySelectorAll("button"), `発言 ${String(id)}`).toHaveLength(0);
      }
      expect(historyItem(112).textContent).toContain("付いている印: 断った");
      expect(historyItem(110).textContent).not.toContain("付いている印");
      expect(historyItem(114).textContent).not.toContain("付いている印");
    } finally {
      await unmount(app);
    }
  });

  /** **真ん中の返答に付ける**（端の決め打ちを通さない）。 */
  it("付けると、その会話のその返答の番号へ送り、画面を読み直しても付いたまま", async () => {
    const app = await open();
    await markIn(historyItem(112), "良い");
    expect(marksPosts()).toEqual([
      ["/admin/characters/aoi/sessions/41/marks", { message_id: 112, kind: "good", marked: true }],
    ]);
    expect(historyItem(112).textContent).toContain("付いている印: 断った、良い");
    await unmount(app);

    target.replaceChildren();
    const again = await open();
    try {
      expect(historyItem(112).textContent).toContain("付いている印: 断った、良い");
      expect(historyItem(114).textContent).not.toContain("付いている印");
    } finally {
      await unmount(again);
    }
  });

  it("印の操作で、入力中の文章・出している履歴・フォーカスが失われず、会話を読み直さない", async () => {
    const app = await open();
    try {
      const textarea = type("書きかけの発言");
      const before = [...target.querySelectorAll("ol.history > li")];
      const reads = calls.filter((call) => call.url.includes("/messages")).length;

      buttonIn(historyItem(114), "印を付ける").click();
      flushSync();
      const button = buttonIn(historyItem(114), "「長すぎる」の印");
      button.focus();
      button.click();
      await settle();

      expect(pressedIn(historyItem(114))).toEqual(["「長すぎる」の印"]);
      expect(textarea.value).toBe("書きかけの発言");
      expect(target.querySelector("textarea")).toBe(textarea);
      // **同じ要素のまま**（丸ごと差し替えていない）。
      expect([...target.querySelectorAll("ol.history > li")]).toEqual(before);
      expect(document.activeElement).toBe(button);
      expect(calls.filter((call) => call.url.includes("/messages"))).toHaveLength(reads);
    } finally {
      await unmount(app);
    }
  });

  it("返答を受け取っている途中でも、過去の返答に印を付けられる", async () => {
    streamHangs = true;
    const app = await open();
    try {
      submit("いま送る");
      await vi.waitFor(() => expect(lastTurn().textContent).toContain("受信中"));
      // **受信中の回には出ない。**
      expect(lastTurn().querySelectorAll("button")).toHaveLength(0);

      await markIn(historyItem(110), "短すぎる");
      expect(marksPosts()).toEqual([
        [
          "/admin/characters/aoi/sessions/41/marks",
          { message_id: 110, kind: "too_short", marked: true },
        ],
      ]);
      expect(historyItem(110).textContent).toContain("付いている印: 短すぎる");
      expect(lastTurn().textContent).toContain("受信中");
    } finally {
      await unmount(app);
    }
  });
});

describe("この画面で送った回", () => {
  it("保存まで届いた返答にだけ出て、利用者の発言・保存されなかった回には出ない", async () => {
    const app = await open();
    try {
      await sendAndSettle("こんにちは");
      const [user, reply] = turnItems();
      expect(user?.querySelectorAll("button")).toHaveLength(0);
      expect(hasButtonIn(reply as HTMLElement, "印を付ける")).toBe(true);

      chatRejects = true;
      await sendAndSettle("もう一度");
      expect(lastTurn().textContent).toContain("サーバに保存されていません");
      expect(lastTurn().querySelectorAll("button")).toHaveLength(0);
      expect(turnItems()[2]?.querySelectorAll("button")).toHaveLength(0);
    } finally {
      await unmount(app);
    }
  });

  /**
   * **ほかの画面が、同じ会話へ後から書いた**（保存の直後に別の組が足される）。
   * 最後の返答は自分のものではない —— **「最後の返答」で決める実装はここで取り違える。**
   */
  it("付けると、会話を読み直して引き当てたその返答の番号へ送る（後から書かれた組を取り違えない）", async () => {
    replies = ["「やあ」"];
    alsoWrites = [["別の画面の発言", "「別の画面への返事」"]];
    const app = await open();
    try {
      await sendAndSettle("こんにちは");
      await markIn(lastTurn(), "断った");
      expect(calls.filter((call) => call.method === "GET" && call.url.includes("/41/messages")).map((call) => call.url)).toEqual([
        "/admin/characters/aoi/sessions/41/messages",
        "/admin/characters/aoi/sessions/41/messages",
      ]);
      expect(marksPosts()).toEqual([
        ["/admin/characters/aoi/sessions/41/marks", { message_id: 1002, kind: "refused", marked: true }],
      ]);
      expect(stored.get(1004)).toBeUndefined();
      expect(lastTurn().textContent).toContain("付いている印: 断った");
    } finally {
      await unmount(app);
    }
  });

  /**
   * **同じ発言を2回送り、同じ返答が2回来た。** 後の回から先に開く（順番を取り違える実装を通さない）。
   */
  it("同じ文面の返答が続いても、それぞれの返答の番号へ送る", async () => {
    replies = ["「うん」", "「うん」"];
    const app = await open();
    try {
      await sendAndSettle("もう一度");
      await sendAndSettle("もう一度");
      const first = turnItems()[1] as HTMLElement;
      const second = turnItems()[3] as HTMLElement;
      await markIn(second, "良い");
      await markIn(first, "長すぎる");
      expect(marksPosts().map((post) => (post as [string, unknown])[1])).toEqual([
        { message_id: 1004, kind: "good", marked: true },
        { message_id: 1002, kind: "too_long", marked: true },
      ]);
      expect(first.textContent).toContain("付いている印: 長すぎる");
      expect(second.textContent).toContain("付いている印: 良い");
    } finally {
      await unmount(app);
    }
  });

  /**
   * **引き当てた番号が、ほかの回の範囲を狭める。** 1回目「こんにちは」、2回目「別の話」の後に、
   * ほかの画面が1回目と同じ組を書いた。2回目を先に引き当てると、**その番号より後の組は1回目の候補から外れる**。
   * 書き戻さない実装では、1回目の候補が2つになり、付けられない。
   */
  it("先に引き当てた後の回の番号より後の組は、前の回の候補にしない", async () => {
    replies = ["「やあ」", "「その話ね」"];
    const app = await open();
    try {
      await sendAndSettle("こんにちは");
      alsoWrites = [["こんにちは", "「やあ」"]];
      await sendAndSettle("別の話");
      const first = turnItems()[1] as HTMLElement;
      const second = turnItems()[3] as HTMLElement;
      await markIn(second, "良い");
      await markIn(first, "断った");
      expect(marksPosts().map((post) => (post as [string, unknown])[1])).toEqual([
        { message_id: 1004, kind: "good", marked: true },
        { message_id: 1002, kind: "refused", marked: true },
      ]);
      expect(stored.get(1006)).toBeUndefined();
    } finally {
      await unmount(app);
    }
  });

  /**
   * **保存されなかった回を、同じ文面の回に数えない。**
   *
   * 回 A は全文が届いた後、`[DONE]` の前に中止した（保存されていない）。同じ発言の回 B に同じ返答が来て保存され、
   * その後ほかの画面が同じ組を書いた。**A を数えると「この画面の同じ文面の回は2つ、B は2番目」になり、
   * 候補2つと数が合って、ほかの画面の組を B として引き当てる。** 数えなければ候補が多すぎるので決めない。
   */
  it("保存されなかった同じ文面の回は数えず、ほかの画面の組を取り違えない", async () => {
    replies = ["「やあ」", "「やあ」"];
    const app = await open();
    try {
      streamHangs = true;
      submit("こんにちは");
      await vi.waitFor(() => expect(lastTurn().textContent).toContain("「やあ」"));
      buttonIn(target, "中止").click();
      await vi.waitFor(() => expect(lastTurn().textContent).toContain("サーバに保存されていません"));
      await settle();

      streamHangs = false;
      alsoWrites = [["こんにちは", "「やあ」"]];
      await sendAndSettle("こんにちは");
      expect(conversations.get(41)?.slice(-4).map((row) => row.id)).toEqual([1001, 1002, 1003, 1004]);

      buttonIn(lastTurn(), "印を付ける").click();
      await settle();
      expect(lastTurn().querySelector('[role="group"]')).toBeNull();
      expect(lastTurn().textContent).toContain("同じ発言と返答の組が");
      expect(marksPosts()).toEqual([]);
    } finally {
      await unmount(app);
    }
  });

  /** **ほかの画面が、同じ発言と同じ返答の組を同じ会話へ書いた。** どちらか決められないので付けさせない。 */
  it("ほかの画面が同じ文面の組を書いていたら、付けられないままにし、理由を言う", async () => {
    replies = ["「やあ」"];
    alsoWrites = [["こんにちは", "「やあ」"]];
    const app = await open();
    try {
      await sendAndSettle("こんにちは");
      buttonIn(lastTurn(), "印を付ける").click();
      await settle();
      expect(lastTurn().querySelector('[role="group"]')).toBeNull();
      expect(lastTurn().textContent).toContain("同じ発言と返答の組が");
      expect(marksPosts()).toEqual([]);
    } finally {
      await unmount(app);
    }
  });

  /** **送る前に見えていた会話に、同じ組が前からあった。** それは自分の回ではない。 */
  it("前から会話にあった同じ文面の組は、自分の回として引き当てない", async () => {
    replies = ["「応答114」"];
    const app = await open();
    try {
      await sendAndSettle("発言113");
      await markIn(lastTurn(), "良い");
      expect(marksPosts()).toEqual([
        ["/admin/characters/aoi/sessions/41/marks", { message_id: 1002, kind: "good", marked: true }],
      ]);
      expect(historyItem(114).textContent).not.toContain("付いている印");
    } finally {
      await unmount(app);
    }
  });
});

describe("遅れて届いた応答で、別の返答の表示を変えない", () => {
  it("付けている間にキャラクターを変えても、変えた先の返答に印は出ない", async () => {
    const [held, release] = gate();
    markGate = held;
    const app = await open();
    try {
      await markIn(historyItem(114), "良い");
      const select = target.querySelector("select") as HTMLSelectElement;
      select.value = RIN;
      select.dispatchEvent(new Event("change", { bubbles: true }));
      await vi.waitFor(() => expect(historyItem(902)).toBeDefined());

      release();
      await settle();
      expect(historyItem(902).textContent).not.toContain("付いている印");
      expect(target.querySelector('[role="alert"]')).toBeNull();
      buttonIn(historyItem(902), "印を付ける").click();
      flushSync();
      expect(pressedIn(historyItem(902))).toEqual([]);
    } finally {
      await unmount(app);
    }
  });

  it("番号を確かめている間に新しい会話を始めても、何も送らず、何も出さない", async () => {
    replies = ["「やあ」"];
    const app = await open();
    try {
      await sendAndSettle("こんにちは");
      const [held, release] = gate();
      readGate = { match: "/41/messages", gate: held };
      buttonIn(lastTurn(), "印を付ける").click();
      await settle();
      buttonIn(target, "新しい会話を始める").click();
      flushSync();
      release();
      await settle();
      expect(turnItems()).toHaveLength(0);
      expect(marksPosts()).toEqual([]);
      expect(target.querySelector('[role="alert"]')).toBeNull();
    } finally {
      await unmount(app);
    }
  });

  it("付けている間に別の会話を選んでも、選んだ会話の返答に印は出ない", async () => {
    const [held, release] = gate();
    markGate = held;
    const app = await open();
    try {
      await markIn(historyItem(112), "良い");
      buttonIn(target, "過去の会話を選ぶ").click();
      await vi.waitFor(() =>
        expect(target.querySelectorAll("li[data-session-id]")).toHaveLength(2),
      );
      const rows = [...target.querySelectorAll<HTMLElement>("li[data-session-id]")];
      (rows[1]?.querySelector("button") as HTMLButtonElement).click();
      await vi.waitFor(() => expect(historyItem(202)).toBeDefined());

      release();
      await settle();
      expect(historyItem(202).textContent).not.toContain("付いている印");
      expect(target.querySelector('[role="alert"]')).toBeNull();
    } finally {
      await unmount(app);
    }
  });
});
