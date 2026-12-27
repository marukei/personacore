// @vitest-environment jsdom
/**
 * **返答の印の部品**（作業単位 A-29b / `src/lib/ReplyMarks.svelte`）。
 *
 * **ここは部品だけを見る。** 会話の画面がこの部品をどの返答に繋ぐか（履歴・この画面で送った回・
 * 出さない回）は `chat-view-reply-marks.test.ts` が見る（CLAUDE.md「配線は部品の被覆とは別に見る」）。
 *
 * # 代役のサーバ
 *
 * `fetch` を差し替え、**印を返答ごとに覚え、付け外しの応答でその返答の印の全部を返す**（ADR-0071 §決定3）。
 * 読む口（`GET …/messages`）は覚えた印を載せて返す。
 *
 * **ブラウザは起動しない**（jsdom だけ / CLAUDE.md 4節）。
 */

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import ReplyMarks from "../src/lib/ReplyMarks.svelte";
import type { MessageView, ReplyMarkKind } from "../src/lib/api";
import type { ReplyTarget } from "../src/lib/replyMarks";

const HANDLE = "aoi";
const SESSION = 41;

let target: HTMLElement;
/** 叩かれた要求（メソッドと URL と本文）。 */
let calls: { method: string; url: string; body: unknown }[];
/** 返答の番号 → 付いている印。 */
let stored: Map<number, ReplyMarkKind[]>;
/** 会話の中身（古い順）。 */
let conversation: MessageView[];
/** `true` なら付け外しの要求を 500 で断る（**保存はしない**）。 */
let markFails: boolean;
/** `true` なら付け外しを保存したうえで、応答だけを失わせる（接続の失敗として返す）。 */
let markLosesReply: boolean;
/** `true` なら読む口が 500 で断る。 */
let readFails: boolean;
/** 応答の `message_id` を差し替える（`null` なら頼まれた番号のまま）。 */
let answerAs: number | null;
/** 付け外しの応答を、門が開くまで止める。 */
let markGate: Promise<void> | null;
/** 読む口の応答を、門が開くまで止める。 */
let readGate: Promise<void> | null;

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

function message(id: number, role: "user" | "assistant", raw: string): MessageView {
  return {
    id,
    role,
    dialogue: null,
    narration: null,
    raw_content: raw,
    created_at: "2026-12-25T00:00:00Z",
    origin: null,
    marks: stored.get(id) ?? [],
  };
}

function json(body: unknown, status = 200): Response {
  return {
    ok: status >= 200 && status < 300,
    status,
    text: () => Promise.resolve(JSON.stringify(body)),
  } as unknown as Response;
}

function failure(status: number, text: string): Response {
  return json({ error: { message: text, type: "server_error" } }, status);
}

function stubFetch(): void {
  vi.stubGlobal("fetch", async (input: unknown, init?: RequestInit) => {
    const url = String(input);
    const method = init?.method ?? "GET";
    const body = init?.body === undefined ? null : (JSON.parse(String(init.body)) as unknown);
    calls.push({ method, url, body });
    const path = new URL(url, "http://127.0.0.1");
    if (method === "POST" && path.pathname === `/admin/characters/${HANDLE}/sessions/${SESSION}/marks`) {
      if (markGate !== null) {
        await markGate;
      }
      if (markFails) {
        return failure(500, "内部エラーが発生しました");
      }
      const request = body as { message_id: number; kind: ReplyMarkKind; marked: boolean };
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
      if (markLosesReply) {
        throw new TypeError("network");
      }
      return json({
        character: HANDLE,
        session_id: SESSION,
        message_id: answerAs ?? request.message_id,
        // **別の返答の番号を名乗るときは、その返答の印を返す**（採ったら画面に出る）。
        marks: stored.get(answerAs ?? request.message_id) ?? [],
      });
    }
    if (method === "GET" && path.pathname === `/admin/characters/${HANDLE}/sessions/${SESSION}/messages`) {
      if (readGate !== null) {
        await readGate;
      }
      if (readFails) {
        return failure(500, "読めませんでした");
      }
      const before = path.searchParams.get("before");
      const all = conversation.map((m) => message(m.id, m.role, m.raw_content));
      const older = before === null ? all : all.filter((m) => m.id < Number(before));
      return json({
        character: HANDLE,
        session_id: SESSION,
        messages: older.slice(-50),
        has_older: older.length > 50,
        total_messages: all.length,
        limit: 50,
      });
    }
    return failure(404, "?");
  });
}

function render(targetProps: ReplyTarget): ReturnType<typeof mount> {
  return mount(ReplyMarks, { target, props: { handle: HANDLE, target: targetProps } });
}

function known(messageId: number, marks: ReplyMarkKind[] = []): ReplyTarget {
  return { kind: "known", sessionId: SESSION, messageId, marks };
}

function buttons(): HTMLButtonElement[] {
  return [...target.querySelectorAll<HTMLButtonElement>("button")];
}

function byName(name: string): HTMLButtonElement {
  const found = buttons().find((button) => accessibleName(button) === name);
  expect(found, `「${name}」という名前の釦があること`).toBeDefined();
  return found as HTMLButtonElement;
}

function accessibleName(button: HTMLButtonElement): string {
  return (button.getAttribute("aria-label") ?? button.textContent ?? "").trim();
}

/** 印の釦（名前 → 押されているか）。**表の順に並ぶ。** */
function pressed(): [string, string | null][] {
  return [...target.querySelectorAll<HTMLButtonElement>('[role="group"] button')].map((button) => [
    accessibleName(button),
    button.getAttribute("aria-pressed"),
  ]);
}

function marksPosts(): unknown[] {
  return calls.filter((call) => call.method === "POST").map((call) => call.body);
}

async function settle(): Promise<void> {
  for (let i = 0; i < 5; i += 1) {
    await new Promise((resolve) => setTimeout(resolve, 0));
  }
  flushSync();
}

function openPanel(): void {
  byName("印を付ける").click();
  flushSync();
}

beforeEach(() => {
  target = document.createElement("div");
  document.body.append(target);
  calls = [];
  stored = new Map();
  conversation = [];
  markFails = false;
  markLosesReply = false;
  readFails = false;
  answerAs = null;
  markGate = null;
  readGate = null;
  stubFetch();
});

afterEach(() => {
  vi.unstubAllGlobals();
  target.remove();
});

describe("畳んでおき、付いている印は開かなくても読める", () => {
  it("印の無い返答は、開く釦1つだけで、印の一言も操作も出さない", () => {
    const view = render(known(1002));
    try {
      expect(buttons().map(accessibleName)).toEqual(["印を付ける"]);
      expect(byName("印を付ける").getAttribute("aria-expanded")).toBe("false");
      expect(target.textContent).not.toContain("付いている印");
    } finally {
      void unmount(view);
    }
  });

  it("印の付いた返答は、開かなくても表の順で全部が読める", () => {
    const view = render(known(1002, ["good", "too_long"]));
    try {
      expect(target.textContent).toContain("付いている印: 長すぎる、良い");
      expect(target.querySelector('[role="group"]')).toBeNull();
    } finally {
      void unmount(view);
    }
  });

  it("開くと8つの印の釦が表の順に並び、どれが付いているかを `aria-pressed` で名乗る", () => {
    const view = render(known(1002, ["too_short"]));
    try {
      openPanel();
      expect(byName("印の操作を閉じる").getAttribute("aria-expanded")).toBe("true");
      expect(pressed()).toEqual([
        ["「断った」の印", "false"],
        ["「長すぎる」の印", "false"],
        ["「短すぎる」の印", "true"],
        ["「口調が違う」の印", "false"],
        ["「日本語が不自然」の印", "false"],
        ["「自分と相手を取り違えた」の印", "false"],
        ["「良い」の印", "false"],
        ["「空だった」の印", "false"],
      ]);
      // **キーボードで押せる**（本物の釦で、押せなくしていない）。
      for (const button of buttons()) {
        expect(button.type).toBe("button");
        expect(button.disabled).toBe(false);
        expect(button.tabIndex).not.toBe(-1);
      }
      // **見える文字は名前に含まれる**（名前だけで、何の操作か分かる）。
      const group = target.querySelector('[role="group"]') as HTMLElement;
      expect(group.getAttribute("aria-label")).toBe("この返答に付ける印");
      expect(
        [...group.querySelectorAll("button")].every((button) =>
          accessibleName(button).includes(button.textContent?.trim() ?? "?"),
        ),
      ).toBe(true);
    } finally {
      void unmount(view);
    }
  });

  it("部品の囲みは、告げる要素にならない（`aria-live=\"off\"`）", () => {
    const view = render(known(1002, ["good"]));
    try {
      const root = target.firstElementChild as HTMLElement;
      expect(root.getAttribute("aria-live")).toBe("off");
      openPanel();
      expect(
        [...target.querySelectorAll("[aria-live]")].filter(
          (element) => element.getAttribute("aria-live") !== "off",
        ),
      ).toEqual([]);
    } finally {
      void unmount(view);
    }
  });
});

describe("付け外し", () => {
  /** **真ん中の印を押す**（端の決め打ちを通さない）。 */
  it("押すと、その返答の番号と種類で付ける依頼を送り、応答の印の全部を正とする", async () => {
    stored.set(1002, ["refused"]);
    const view = render(known(1002, ["refused"]));
    try {
      openPanel();
      const button = byName("「口調が違う」の印");
      button.focus();
      button.click();
      flushSync();
      // **すぐに押した見え方になる。**
      expect(button.getAttribute("aria-pressed")).toBe("true");
      await settle();
      expect(marksPosts()).toEqual([{ message_id: 1002, kind: "out_of_voice", marked: true }]);
      expect(calls[0]?.url).toBe(`/admin/characters/${HANDLE}/sessions/${SESSION}/marks`);
      expect(pressed().filter(([, state]) => state === "true").map(([name]) => name)).toEqual([
        "「断った」の印",
        "「口調が違う」の印",
      ]);
      expect(target.textContent).toContain("付いている印: 断った、口調が違う");
      // **フォーカスは押した釦のまま。**
      expect(document.activeElement).toBe(button);

      // **外す。**
      byName("「断った」の印").click();
      await settle();
      expect(marksPosts()[1]).toEqual({ message_id: 1002, kind: "refused", marked: false });
      expect(target.textContent).toContain("付いている印: 口調が違う");
      expect(target.textContent).not.toContain("断った、");
    } finally {
      void unmount(view);
    }
  });

  it("応答が別の印を返したら、それを正とする（ほかの画面が先に付けていた）", async () => {
    stored.set(1002, ["good"]);
    const view = render(known(1002, []));
    try {
      openPanel();
      byName("「断った」の印").click();
      await settle();
      expect(target.textContent).toContain("付いている印: 断った、良い");
    } finally {
      void unmount(view);
    }
  });

  it("送っている間にもう一度押しても、依頼は1つしか飛ばない", async () => {
    let open: () => void = () => undefined;
    markGate = new Promise<void>((resolve) => {
      open = resolve;
    });
    const view = render(known(1002));
    try {
      openPanel();
      const button = byName("「良い」の印");
      button.focus();
      button.click();
      flushSync();
      button.click();
      byName("「断った」の印").click();
      flushSync();
      // **押せない間も、釦は押せなくせず（フォーカスを失わせない）、塞いでいることを名乗る。**
      expect(button.disabled).toBe(false);
      expect(button.getAttribute("aria-disabled")).toBe("true");
      expect(document.activeElement).toBe(button);
      expect(byName("「断った」の印").getAttribute("aria-pressed")).toBe("false");
      open();
      await settle();
      expect(marksPosts()).toEqual([{ message_id: 1002, kind: "good", marked: true }]);
      expect(button.getAttribute("aria-disabled")).not.toBe("true");
      expect(pressed().filter(([, state]) => state === "true")).toEqual([["「良い」の印", "true"]]);
    } finally {
      void unmount(view);
    }
  });

  it("断られたら、何が起きたかを言い、読み直した実際の印へ戻す", async () => {
    markFails = true;
    stored.set(1002, ["too_long"]);
    conversation = [message(1001, "user", "a"), message(1002, "assistant", "b")];
    const view = render(known(1002, ["too_long"]));
    try {
      openPanel();
      const button = byName("「良い」の印");
      button.focus();
      button.click();
      await settle();
      const alert = target.querySelector('p.error[role="alert"]');
      expect(alert?.textContent).toContain("「良い」の印を付けられませんでした: 内部エラーが発生しました");
      expect(pressed().filter(([, state]) => state === "true")).toEqual([["「長すぎる」の印", "true"]]);
      // **その返答の行で終わるページを読み直す**（`before` は番号の次）。
      expect(calls.map((call) => `${call.method} ${call.url}`)).toEqual([
        `POST /admin/characters/${HANDLE}/sessions/${SESSION}/marks`,
        `GET /admin/characters/${HANDLE}/sessions/${SESSION}/messages?before=1003`,
      ]);
      expect(document.activeElement).toBe(button);
    } finally {
      void unmount(view);
    }
  });

  it("応答が失われても、読み直して、実は付いていた印を出す", async () => {
    markLosesReply = true;
    conversation = [message(1001, "user", "a"), message(1002, "assistant", "b")];
    const view = render(known(1002));
    try {
      openPanel();
      byName("「良い」の印").click();
      await settle();
      expect(target.querySelector('p.error[role="alert"]')?.textContent).toContain(
        "いまの印を読み直して表示しています。",
      );
      expect(pressed().filter(([, state]) => state === "true")).toEqual([["「良い」の印", "true"]]);
    } finally {
      void unmount(view);
    }
  });

  it("読み直しもできなければ、最後に確かめた印のまま、そう言う", async () => {
    markFails = true;
    readFails = true;
    const view = render(known(1002, ["refused"]));
    try {
      openPanel();
      byName("「良い」の印").click();
      await settle();
      expect(target.querySelector('p.error[role="alert"]')?.textContent).toContain(
        "いまの印を読み直せませんでした。表示は最後に確かめた状態です。",
      );
      expect(pressed().filter(([, state]) => state === "true")).toEqual([["「断った」の印", "true"]]);
    } finally {
      void unmount(view);
    }
  });

  it("応答が別の返答のものだったら、採らずに失敗として扱う", async () => {
    answerAs = 1004;
    stored.set(1004, ["refused", "too_long"]);
    conversation = [message(1001, "user", "a"), message(1002, "assistant", "b")];
    const view = render(known(1002));
    try {
      openPanel();
      byName("「良い」の印").click();
      await settle();
      expect(target.querySelector('p.error[role="alert"]')?.textContent).toContain(
        "応答が別の返答のものでした",
      );
      // **読み直した実際の印**（代役は 1002 に付けている）。1004 の印は出さない。
      expect(pressed().filter(([, state]) => state === "true")).toEqual([["「良い」の印", "true"]]);
    } finally {
      void unmount(view);
    }
  });

  it("部品が消えた後に応答が届いても、何も書かない（投げない）", async () => {
    let open: () => void = () => undefined;
    markGate = new Promise<void>((resolve) => {
      open = resolve;
    });
    const view = render(known(1002));
    openPanel();
    byName("「良い」の印").click();
    flushSync();
    await unmount(view);
    open();
    await settle();
    expect(target.textContent).toBe("");
  });
});

describe("番号の分からない返答（この画面で送った回）", () => {
  function sent(extra: Partial<Extract<ReplyTarget, { kind: "sent" }>> = {}): {
    target: ReplyTarget;
    located: number[];
  } {
    const located: number[] = [];
    return {
      located,
      target: {
        kind: "sent",
        sessionId: SESSION,
        userText: "こんにちは",
        raw: "「やあ」",
        bounds: () => ({ after: 900, before: null, claimed: [], rank: 0, of: 1 }),
        onLocated: (id: number) => located.push(id),
        ...extra,
      },
    };
  }

  it("開くまで読まない。開くと会話を読んで番号を引き当て、付けられるようになる", async () => {
    conversation = [
      message(899, "user", "こんにちは"),
      message(900, "assistant", "「やあ」"),
      message(1001, "user", "こんにちは"),
      message(1002, "assistant", "「やあ」"),
    ];
    const { target: props, located } = sent();
    const view = render(props);
    try {
      expect(calls).toEqual([]);
      openPanel();
      await settle();
      expect(calls.map((call) => call.url)).toEqual([
        `/admin/characters/${HANDLE}/sessions/${SESSION}/messages`,
      ]);
      expect(located).toEqual([1002]);
      byName("「断った」の印").click();
      await settle();
      expect(marksPosts()).toEqual([{ message_id: 1002, kind: "refused", marked: true }]);
    } finally {
      void unmount(view);
    }
  });

  it("下限より新しい行が前のページにありうるなら、前を読んでから決める", async () => {
    conversation = [];
    // **60 件**: 最新のページ（50 件）には自分の組だけ。前のページに同じ文面の組がある。
    for (let id = 901; id <= 960; id += 2) {
      conversation.push(message(id, "user", id === 901 ? "こんにちは" : `x${id}`));
      conversation.push(message(id + 1, "assistant", id === 901 ? "「やあ」" : `y${id}`));
    }
    conversation.push(message(1001, "user", "こんにちは"));
    conversation.push(message(1002, "assistant", "「やあ」"));
    const { target: props, located } = sent();
    const view = render(props);
    try {
      openPanel();
      await settle();
      expect(calls.map((call) => call.url)).toEqual([
        `/admin/characters/${HANDLE}/sessions/${SESSION}/messages`,
        `/admin/characters/${HANDLE}/sessions/${SESSION}/messages?before=913`,
      ]);
      // **同じ文面の組が2つ**（下限 900 より新しい）。決めない。
      expect(located).toEqual([]);
      expect(target.querySelector('[role="group"]')).toBeNull();
      expect(target.textContent).toContain("同じ発言と返答の組が");
    } finally {
      void unmount(view);
    }
  });

  it("見つからなければ、付けられないままにし、理由を言う", async () => {
    conversation = [message(1001, "user", "こんにちは"), message(1002, "assistant", "「やあ!」")];
    const { target: props, located } = sent();
    const view = render(props);
    try {
      openPanel();
      await settle();
      expect(located).toEqual([]);
      expect(target.querySelector('[role="group"]')).toBeNull();
      expect(target.textContent).toContain("この返答が見つかりませんでした");
      expect(marksPosts()).toEqual([]);
    } finally {
      void unmount(view);
    }
  });

  it("どの会話に保存されたか分からなければ、読まずに理由を言う", async () => {
    const { target: props } = sent({ sessionId: null });
    const view = render(props);
    try {
      openPanel();
      await settle();
      expect(calls).toEqual([]);
      expect(target.textContent).toContain("どの会話に保存されたかが分からない");
    } finally {
      void unmount(view);
    }
  });

  it("読めなければ、そう言い、もう一度確かめられる", async () => {
    readFails = true;
    conversation = [message(1001, "user", "こんにちは"), message(1002, "assistant", "「やあ」")];
    const { target: props, located } = sent();
    const view = render(props);
    try {
      openPanel();
      await settle();
      expect(target.textContent).toContain("会話を読めませんでした: 読めませんでした");
      readFails = false;
      byName("もう一度確かめる").click();
      await settle();
      expect(located).toEqual([1002]);
      expect(pressed()).toHaveLength(8);
    } finally {
      void unmount(view);
    }
  });

  /**
   * **読む回数に上限がある。** 下限（900）より新しい行が 600 件あり、1ページ 50 件では前が尽きない。
   * **10 ページ読んだところで止め、決めずに理由を言う**（回数は定数から作らず、ここに直書きした）。
   */
  it("上限のページ数を読んでも下限に届かなければ、そこで止めて決めない", async () => {
    conversation = [];
    for (let id = 1001; id <= 1600; id += 2) {
      conversation.push(message(id, "user", `x${String(id)}`));
      conversation.push(message(id + 1, "assistant", `y${String(id)}`));
    }
    // **自分の組は最後にある**（読み切れば引き当てられてしまう）。
    conversation.push(message(1601, "user", "こんにちは"));
    conversation.push(message(1602, "assistant", "「やあ」"));
    const { target: props, located } = sent();
    const view = render(props);
    try {
      openPanel();
      await vi.waitFor(() => expect(target.querySelector('[role="status"]')).toBeNull());
      await settle();
      expect(calls.filter((call) => call.method === "GET")).toHaveLength(10);
      expect(located).toEqual([]);
      expect(target.querySelector('[role="group"]')).toBeNull();
      expect(target.textContent).toContain("会話が長く、この返答を確かめきれませんでした");
    } finally {
      void unmount(view);
    }
  });

  it("確かめている最中に閉じて開き直しても、二度読まない", async () => {
    let open: () => void = () => undefined;
    readGate = new Promise<void>((resolve) => {
      open = resolve;
    });
    conversation = [message(1001, "user", "こんにちは"), message(1002, "assistant", "「やあ」")];
    const { target: props, located } = sent();
    const view = render(props);
    try {
      openPanel();
      flushSync();
      expect(target.textContent).toContain("確かめています");
      byName("印の操作を閉じる").click();
      flushSync();
      openPanel();
      flushSync();
      open();
      await settle();
      expect(calls).toHaveLength(1);
      expect(located).toEqual([1002]);
    } finally {
      void unmount(view);
    }
  });

  it("決められなかった後に閉じて開き直しても、読み直さない", async () => {
    conversation = [message(1001, "user", "こんにちは"), message(1002, "assistant", "「別の返事」")];
    const { target: props } = sent();
    const view = render(props);
    try {
      openPanel();
      await settle();
      expect(target.textContent).toContain("この返答が見つかりませんでした");
      byName("印の操作を閉じる").click();
      flushSync();
      openPanel();
      await settle();
      expect(calls).toHaveLength(1);
      expect(target.textContent).toContain("この返答が見つかりませんでした");
    } finally {
      void unmount(view);
    }
  });

  it("閉じて開き直しても、引き当て直さない", async () => {
    conversation = [message(1001, "user", "こんにちは"), message(1002, "assistant", "「やあ」")];
    const { target: props } = sent();
    const view = render(props);
    try {
      openPanel();
      await settle();
      byName("印の操作を閉じる").click();
      flushSync();
      openPanel();
      await settle();
      expect(calls).toHaveLength(1);
      expect(pressed()).toHaveLength(8);
    } finally {
      void unmount(view);
    }
  });
});
