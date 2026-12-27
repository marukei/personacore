// @vitest-environment jsdom
/**
 * **会話の画面で、空のまま終わった返答をもう一度頼む**（作業単位 A-30 = marukei/personacore#107 / ADR-0073 §決定3・4）。
 *
 * # ここで見るもの（**配線** —— 画面 → 送信の経路）
 *
 * | 見るもの | どこ |
 * |---|---|
 * | 空の判定・言葉・いちばん新しい返答・送り直しの可否 | `empty-reply.test.ts`（純粋関数） |
 * | **どの返答に釦が出るか／押すと何がどこへ送られるか／下書き・二重押し・受信中・面が載っていないとき／回数の読み方** | **ここ** |
 *
 * # 代役のサーバ
 *
 * `fetch` を差し替え、**本物と同じく `[DONE]` の前に往復を続き番号で保存する。** 返答ごとに、出どころの
 * `empty_retries` を台本で決める（`replies`）。
 *
 * **ブラウザは起動しない**（jsdom だけ / CLAUDE.md 4節）。
 */

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import ChatView from "../src/lib/ChatView.svelte";
import type { MessageView, SessionSummaryView } from "../src/lib/api";
import { noProposalsFor } from "./support/no-proposals";
import { externalUpstreamFor } from "./support/upstream-external";
import { readerInZone } from "./support/zone";

readerInZone("Pacific/Marquesas");

const AOI = "aoi";
const RIN = "rin";
const RESEND = "もう一度書いてもらう";
const EMPTY = "応答が空でした。";
const NOT_PASSED = "このやり取りは、次の回から相手に渡りません。";

interface Row {
  id: number;
  role: "user" | "assistant";
  raw: string;
  retries?: number | null;
}

let target: HTMLElement;
let calls: { method: string; url: string; body: unknown }[];
let conversations: Map<number, Row[]>;
let lists: Map<string, SessionSummaryView[]>;
/** 本文の台本（届いた順に使う）。`retries` は保存する出どころの `empty_retries`。 */
let replies: { raw: string; retries: number | null }[];
let nextId: number;
/** 本文を流した後、`[DONE]` を返さずに止める（保存しない）。 */
let streamHangs: boolean;
/** 本文の面を「載せています」にする（送信を止める）。 */
let upstreamLoading: boolean;
/** 本文を流した後、`[DONE]` を返さずに流れを閉じる（打ち切り。保存しない）。 */
let streamTruncates: boolean;
/** 固定していない送信（素の `aoi`）が着地する会話。`null` なら会話の一覧の先頭。 */
let landOn: number | null;
/** 読むと 500 で断る会話。 */
let readFails: Set<number>;
/** 会話の読みの応答を、この約束が解けるまで止める（中身は解けた時点の会話）。 */
let readGate: Promise<void> | null;

function json(body: unknown, status = 200): Response {
  return {
    ok: status >= 200 && status < 300,
    status,
    text: () => Promise.resolve(JSON.stringify(body)),
  } as unknown as Response;
}

function origin(retries: number | null | undefined): MessageView["origin"] {
  if (retries === undefined) {
    return null;
  }
  return {
    version: 1,
    personacore: "personacore 0.0.0",
    profile: null,
    model: "main-model",
    answered_name: null,
    gguf: null,
    adapters: [],
    sent: {
      temperature: null,
      repeat_penalty: 1.1,
      presence_penalty: 0,
      reasoning_effort: "none",
      max_tokens: null,
      end_token_bias: null,
    },
    empty_retries: retries,
  };
}

function view(row: Row): MessageView {
  return {
    id: row.id,
    role: row.role,
    dialogue: null,
    narration: null,
    raw_content: row.raw,
    created_at: "2026-12-27T00:00:00Z",
    origin: row.role === "assistant" ? origin(row.retries) : null,
    marks: [],
  };
}

function summary(id: number): SessionSummaryView {
  return {
    id,
    label: null,
    created_at: "2026-12-20T00:00:00Z",
    updated_at: "2026-12-27T00:00:00Z",
    message_count: 2,
    first_user_message: "最初",
    first_user_message_truncated: false,
  };
}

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
  truncate = false,
): Response {
  const encoder = new TextEncoder();
  const events = [`data: ${JSON.stringify({ model, choices: [{ delta: { content: text } }] })}\n\n`];
  if (!hang && !truncate) {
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
            return hang ? hangUntilAborted(signal) : Promise.resolve({ done: true, value: undefined });
          }
          return Promise.resolve({ done: false, value: encoder.encode(next) });
        },
        cancel: () => Promise.resolve(undefined),
      }),
    },
  } as unknown as Response;
}

function loadingUpstream(): Response {
  const face = (name: string) => ({
    face: name,
    endpoint: "http://127.0.0.1:43001",
    model: "main-model",
    answered_name: null,
    queried_context_tokens: null,
    answered_by: null,
    unauthorized: false,
    checked_at: null,
    check_result: "not_checked",
    measured: { checked: 0, matched: 0, drifted_other: 0, drifted_absent: 0, unanswered: 0 },
    launch: { state: "loading", since: "2026-12-27T10:00:00+09:00", answered_name: null, reason: null, log: null },
  });
  return json({ main: face("main"), sub: face("sub"), profile_sample: null, selected_profile: "beta" });
}

function stubFetch(): void {
  vi.stubGlobal("fetch", (input: unknown, init?: RequestInit) => {
    const url = String(input);
    const method = init?.method ?? "GET";
    const body = init?.body === undefined ? null : (JSON.parse(String(init.body)) as unknown);
    calls.push({ method, url, body });

    if (url === "/admin/upstream" && upstreamLoading) {
      return Promise.resolve(loadingUpstream());
    }
    const upstream = externalUpstreamFor(url);
    if (upstream !== null) {
      return upstream;
    }
    const proposals = noProposalsFor(url, init);
    if (proposals !== null) {
      return proposals;
    }
    if (url === "/admin/characters") {
      return Promise.resolve(
        json({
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
        }),
      );
    }
    if (url === "/v1/chat/completions") {
      const request = body as { model: string; messages: { content: string }[] };
      const [handle, suffix] = request.model.split("@");
      const sessionId =
        suffix !== undefined && suffix !== "new"
          ? Number(suffix)
          : (landOn ?? lists.get(handle ?? "")?.[0]?.id ?? 77);
      const reply = replies.shift() ?? { raw: "「うん」", retries: 0 };
      if (streamTruncates) {
        return Promise.resolve(
          stream(`${handle ?? ""}@${String(sessionId)}`, reply.raw, false, init?.signal, true),
        );
      }
      if (!streamHangs) {
        const rows = conversations.get(sessionId) ?? [];
        rows.push({ id: nextId, role: "user", raw: request.messages.at(-1)?.content ?? "" });
        rows.push({ id: nextId + 1, role: "assistant", raw: reply.raw, retries: reply.retries });
        nextId += 2;
        conversations.set(sessionId, rows);
      }
      return Promise.resolve(stream(`${handle ?? ""}@${String(sessionId)}`, reply.raw, streamHangs, init?.signal));
    }
    const path = new URL(url, "http://127.0.0.1");
    const listed = /^\/admin\/characters\/([^/]+)\/sessions$/u.exec(path.pathname);
    if (listed?.[1] !== undefined) {
      const sessions = lists.get(listed[1]) ?? [];
      return Promise.resolve(
        json({ character: listed[1], sessions, total_sessions: sessions.length, sessions_limit: 100 }),
      );
    }
    const paged = /^\/admin\/characters\/([^/]+)\/sessions\/(\d+)\/messages$/u.exec(path.pathname);
    if (paged?.[1] !== undefined && paged[2] !== undefined) {
      const character = paged[1];
      const sessionId = Number(paged[2]);
      if (readFails.has(sessionId)) {
        return Promise.resolve(
          json({ error: { message: "読めませんでした", type: "server_error" } }, 500),
        );
      }
      return (readGate ?? Promise.resolve()).then(() => {
        const all = (conversations.get(sessionId) ?? []).map(view);
        const before = path.searchParams.get("before");
        const older = before === null ? all : all.filter((m) => m.id < Number(before));
        return json({
          character,
          session_id: sessionId,
          messages: older.slice(-50),
          has_older: older.length > 50,
          total_messages: all.length,
          limit: 50,
        });
      });
    }
    return Promise.resolve(json({ error: { message: "?", type: "invalid_request_error" } }, 404));
  });
}

function historyItem(id: number): HTMLElement {
  const found = target.querySelector<HTMLElement>(`ol.history > li[data-message-id="${String(id)}"]`);
  expect(found, `履歴の ${String(id)} が出ていること`).not.toBeNull();
  return found as HTMLElement;
}

function turnItems(): HTMLElement[] {
  return [...target.querySelectorAll<HTMLElement>("ol.turns > li")];
}

function resendButtons(scope: ParentNode = target): HTMLButtonElement[] {
  return [...scope.querySelectorAll<HTMLButtonElement>("button")].filter(
    (button) => (button.textContent ?? "").trim() === RESEND,
  );
}

function notes(scope: HTMLElement): string[] {
  return [...scope.querySelectorAll<HTMLElement>("p.note")].map((p) => (p.textContent ?? "").trim());
}

function chatPosts(): { model: string; messages: { content: string }[] }[] {
  return calls
    .filter((call) => call.method === "POST" && call.url === "/v1/chat/completions")
    .map((call) => call.body as { model: string; messages: { content: string }[] });
}

function messageReads(): number {
  return calls.filter((call) => call.method === "GET" && call.url.includes("/messages")).length;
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
  await settle();
  return app;
}

function textarea(): HTMLTextAreaElement {
  return target.querySelector("textarea") as HTMLTextAreaElement;
}

function type(text: string): void {
  textarea().value = text;
  textarea().dispatchEvent(new Event("input", { bubbles: true }));
  flushSync();
}

function submit(text: string): void {
  type(text);
  (target.querySelector("form") as HTMLFormElement).dispatchEvent(
    new Event("submit", { bubbles: true, cancelable: true }),
  );
}

function ctrlEnter(): void {
  textarea().dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true, bubbles: true }));
}

beforeEach(() => {
  target = document.createElement("div");
  document.body.appendChild(target);
  calls = [];
  // **会話 41 の最後の返答が空**（その前の空の返答は、いちばん新しくない）。
  conversations = new Map([
    [
      41,
      [
        { id: 10, role: "user", raw: "前の発言" },
        { id: 11, role: "assistant", raw: "", retries: 1 },
        { id: 12, role: "user", raw: "最後の発言" },
        { id: 13, role: "assistant", raw: "<think>考えただけ</think>", retries: 2 },
      ],
    ],
    [
      51,
      [
        { id: 30, role: "user", raw: "凛への発言" },
        { id: 31, role: "assistant", raw: " " },
      ],
    ],
  ]);
  lists = new Map([
    [AOI, [summary(41)]],
    [RIN, [summary(51)]],
  ]);
  replies = [];
  nextId = 100;
  streamHangs = false;
  upstreamLoading = false;
  streamTruncates = false;
  landOn = null;
  readFails = new Set();
  readGate = null;
  stubFetch();
});

afterEach(() => {
  target.remove();
  vi.unstubAllGlobals();
});

describe("過去のやり取りの空の返答", () => {
  it("空だったこと・自動でやり直した回数・次の回から相手に渡らないことを言い、釦はいちばん新しい返答にだけ出る", async () => {
    const app = await open();
    try {
      expect(notes(historyItem(11))).toEqual([
        EMPTY,
        "自動で1回やり直しましたが、空のままでした。",
        NOT_PASSED,
      ]);
      expect(resendButtons(historyItem(11))).toHaveLength(0);
      expect(notes(historyItem(13))).toEqual([
        EMPTY,
        "自動で2回やり直しましたが、空のままでした。",
        NOT_PASSED,
      ]);
      expect(resendButtons(historyItem(13))).toHaveLength(1);
      expect(resendButtons()).toHaveLength(1);
      // **押せる**（`aria-disabled` を名乗らない・本物の釦）。
      const [button] = resendButtons();
      expect(button?.getAttribute("aria-disabled")).toBeNull();
      expect(button?.type).toBe("button");
      expect(button?.disabled).toBe(false);
    } finally {
      void unmount(app);
    }
  });

  it("出どころに回数が無い（古い行）・0 回のときは回数を言わない", async () => {
    conversations.set(41, [
      { id: 10, role: "user", raw: "古い発言" },
      { id: 11, role: "assistant", raw: "" },
      { id: 12, role: "user", raw: "最後の発言" },
      { id: 13, role: "assistant", raw: "", retries: 0 },
    ]);
    const app = await open();
    try {
      expect(notes(historyItem(11))).toEqual([EMPTY, NOT_PASSED]);
      expect(notes(historyItem(13))).toEqual([EMPTY, NOT_PASSED]);
    } finally {
      void unmount(app);
    }
  });

  it("押すと、その前の発言を同じ会話へ番号で送る。下書きには触らず、入力欄へ戻る。届いたら釦は消える", async () => {
    replies = [{ raw: "「おかえり」", retries: 0 }];
    const app = await open();
    try {
      type("書きかけの文");
      const [button] = resendButtons(historyItem(13));
      button?.focus();
      button?.click();
      await settle();
      expect(chatPosts()).toEqual([
        { model: "aoi@41", messages: [{ role: "user", content: "最後の発言" }], stream: true },
      ]);
      expect(textarea().value).toBe("書きかけの文");
      expect(document.activeElement).toBe(textarea());
      // **会話には空の往復と送り直した往復の両方が残る**（画面は送った回を並べる）。
      expect(turnItems().map((li) => (li.textContent ?? "").replace(/\s+/gu, ""))).toEqual([
        "あなた最後の発言",
        expect.stringContaining("「おかえり」"),
      ]);
      expect(notes(historyItem(13))).toContain(EMPTY);
      expect(resendButtons()).toHaveLength(0);
    } finally {
      void unmount(app);
    }
  });

  it("二重に押しても1回しか送らない。受信中は釦も Ctrl+Enter も送らず、中止で保存されなかった回は数えない", async () => {
    streamHangs = true;
    const app = await open();
    try {
      const [button] = resendButtons(historyItem(13));
      button?.click();
      button?.click();
      await settle();
      expect(chatPosts()).toHaveLength(1);
      // **受信中は押せない**（フォーカスを失わないよう `disabled` にはしない）。
      const [busy] = resendButtons(historyItem(13));
      expect(busy?.getAttribute("aria-disabled")).toBe("true");
      expect(busy?.disabled).toBe(false);
      busy?.click();
      type("別の発言");
      ctrlEnter();
      await settle();
      expect(chatPosts()).toHaveLength(1);

      // **中止した回は保存されない**ので、会話のいちばん新しい返答は空のまま。釦はそこに残り、また押せる。
      const stop = [...target.querySelectorAll<HTMLButtonElement>("button")].find(
        (candidate) => (candidate.textContent ?? "").trim() === "中止",
      );
      stop?.click();
      await settle();
      const [again] = resendButtons(historyItem(13));
      expect(again?.getAttribute("aria-disabled")).toBeNull();
      expect(resendButtons()).toHaveLength(1);
      streamHangs = false;
      again?.click();
      await settle();
      expect(chatPosts().map((post) => [post.model, post.messages[0]?.content])).toEqual([
        ["aoi@41", "最後の発言"],
        ["aoi@41", "最後の発言"],
      ]);
      expect(textarea().value).toBe("別の発言");
    } finally {
      void unmount(app);
    }
  });

  it("本文の面が載っていない間は押せない（押しても送らない）", async () => {
    upstreamLoading = true;
    const app = await open();
    try {
      await vi.waitFor(() => {
        expect(target.querySelector("[data-send-hold]")).not.toBeNull();
      });
      const [button] = resendButtons(historyItem(13));
      expect(button?.getAttribute("aria-disabled")).toBe("true");
      button?.click();
      await settle();
      expect(chatPosts()).toHaveLength(0);
    } finally {
      void unmount(app);
    }
  });

  it("相手を変えたら、その相手の会話のいちばん新しい返答に出て、その相手の会話へ送る", async () => {
    const app = await open();
    try {
      const select = target.querySelector("select") as HTMLSelectElement;
      select.value = RIN;
      select.dispatchEvent(new Event("change", { bubbles: true }));
      await vi.waitFor(() => {
        expect(target.querySelector('ol.history > li[data-message-id="31"]')).not.toBeNull();
      });
      await settle();
      expect(resendButtons()).toHaveLength(1);
      resendButtons(historyItem(31))[0]?.click();
      await settle();
      expect(chatPosts().map((post) => [post.model, post.messages[0]?.content])).toEqual([
        ["rin@51", "凛への発言"],
      ]);
    } finally {
      void unmount(app);
    }
  });

  /**
   * **送り先がその返答の会話と違う間は、押せないと言う**（ADR-0073 §決定3）。
   *
   * この状態に入る道: 過去（41。最後が空）を出したまま送る → 別の会話（42）に着地して送り先が `aoi@42` に固定される →
   * `[DONE]` の前に流れが切れて保存されない → 着地した会話の読み直しも失敗する。画面は 41 を出したままで、
   * 会話のいちばん新しい返答は 41 の空の返答のまま（保存されなかった回は数えない）。
   */
  it("送り先が別の会話に固定された後は、押せないと言い、押しても送らない", async () => {
    landOn = 42;
    streamTruncates = true;
    readFails = new Set([42]);
    replies = [{ raw: "「途中まで", retries: null }];
    const app = await open();
    try {
      expect(target.querySelector("[data-resend-elsewhere]")).toBeNull();
      submit("別の発言");
      await settle();
      await vi.waitFor(() => {
        expect(target.querySelector("[data-resend-elsewhere]")).not.toBeNull();
      });
      // **前提**: 画面は 41 を出したまま、送った回は保存されていない。
      expect(historyItem(13)).toBeDefined();
      expect(textarea().value).toBe("");
      const [button] = resendButtons(historyItem(13));
      expect(button?.getAttribute("aria-disabled")).toBe("true");
      expect(notes(historyItem(13))).toContain("送り先がこの会話ではないので、送り直せません。");
      // **一言はその返答の所に出る**（ほかに出ない）。
      expect(target.querySelectorAll("[data-resend-elsewhere]")).toHaveLength(1);
      button?.click();
      await settle();
      expect(chatPosts().map((post) => post.model)).toEqual(["aoi"]);
    } finally {
      void unmount(app);
    }
  });

  it("「新しい会話を始める」を押したら出さない（送り先がその返答の会話ではない）", async () => {
    const app = await open();
    try {
      const begin = [...target.querySelectorAll<HTMLButtonElement>("button")].find(
        (candidate) => (candidate.textContent ?? "").trim() === "新しい会話を始める",
      );
      begin?.click();
      await settle();
      expect(resendButtons()).toHaveLength(0);
    } finally {
      void unmount(app);
    }
  });
});

describe("この画面で届いた空の返答", () => {
  it("いちばん新しい返答に釦が移り、回数は空だった回だけ会話を読んで出す。空でない返答の後は出さない", async () => {
    conversations.set(41, [
      { id: 10, role: "user", raw: "前の発言" },
      { id: 11, role: "assistant", raw: "「前」", retries: 0 },
    ]);
    replies = [
      { raw: "", retries: 2 },
      { raw: "「やあ」", retries: 0 },
    ];
    const app = await open();
    try {
      expect(resendButtons()).toHaveLength(0);
      const readsBefore = messageReads();

      submit("こんにちは");
      await settle();
      await vi.waitFor(() => {
        expect(notes(turnItems()[1] as HTMLElement)).toEqual([
          EMPTY,
          "自動で2回やり直しましたが、空のままでした。",
          NOT_PASSED,
        ]);
      });
      expect(messageReads()).toBe(readsBefore + 1);
      expect(resendButtons(turnItems()[1] as HTMLElement)).toHaveLength(1);
      expect(resendButtons()).toHaveLength(1);

      submit("次の発言");
      await settle();
      expect(resendButtons()).toHaveLength(0);
      // **空でない回では読まない**（送るたびには読まない）。
      expect(messageReads()).toBe(readsBefore + 1);
    } finally {
      void unmount(app);
    }
  });

  it("届いた空の返答の釦を押すと、同じ発言を着地した会話へ送る", async () => {
    replies = [
      { raw: "", retries: 0 },
      { raw: "「ただいま」", retries: 0 },
    ];
    const app = await open();
    try {
      submit("おかえり");
      await settle();
      const [button] = resendButtons(turnItems()[1] as HTMLElement);
      expect(notes(turnItems()[1] as HTMLElement)).toEqual([EMPTY, NOT_PASSED]);
      button?.click();
      await settle();
      expect(chatPosts().map((post) => [post.model, post.messages[0]?.content])).toEqual([
        ["aoi", "おかえり"],
        ["aoi@41", "おかえり"],
      ]);
      expect(resendButtons()).toHaveLength(0);
    } finally {
      void unmount(app);
    }
  });

  /**
   * **遅れて届いた回数は、読みに行った回に付く**（`lookUpEmptyRetries` は回の `key` で引き直す）。
   *
   * 読みを止めている間に送り直し、本文のある回を後ろに足してから読みを返す。回数を「いちばん後ろの返答」に
   * 付けると、空だった回には回数が出ない。あわせて、回数の行が足されても**既にある行のノードは同じまま**
   * であることを見る（鍵が言葉なので、1行足すだけ。読み上げが同じ言葉を言い直さない）。
   */
  it("読みが返る前に送り直しても、回数は空だった回に付き、既にある行は書き換えない", async () => {
    replies = [
      { raw: "", retries: 2 },
      { raw: "「ただいま」", retries: 0 },
    ];
    let release: () => void = () => undefined;
    const app = await open();
    try {
      readGate = new Promise<void>((resolve) => {
        release = resolve;
      });
      submit("おかえり");
      await settle();
      const empty = turnItems()[1] as HTMLElement;
      expect(notes(empty)).toEqual([EMPTY, NOT_PASSED]);
      const notPassed = [...empty.querySelectorAll<HTMLElement>("p.note")].find(
        (p) => (p.textContent ?? "").trim() === NOT_PASSED,
      );
      expect(notPassed).toBeDefined();

      resendButtons(empty)[0]?.click();
      await settle();
      expect(turnItems()).toHaveLength(4);
      expect(chatPosts().map((post) => post.model)).toEqual(["aoi", "aoi@41"]);

      release();
      await settle();
      await vi.waitFor(() => {
        expect(notes(turnItems()[1] as HTMLElement)).toEqual([
          EMPTY,
          "自動で2回やり直しましたが、空のままでした。",
          NOT_PASSED,
        ]);
      });
      expect(notes(turnItems()[3] as HTMLElement)).toEqual([]);
      const after = [...(turnItems()[1] as HTMLElement).querySelectorAll<HTMLElement>("p.note")].find(
        (p) => (p.textContent ?? "").trim() === NOT_PASSED,
      );
      expect(after).toBe(notPassed);
    } finally {
      release();
      void unmount(app);
    }
  });
});
