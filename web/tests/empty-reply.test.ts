/**
 * **空のまま終わった返答の判断**（作業単位 A-30 / ADR-0073 §決定3・4 / `src/lib/emptyReply.ts`）。
 *
 * # ここで見るもの
 *
 * | 見るもの | どこ |
 * |---|---|
 * | **空かどうかの判定**（画面が「応答が空でした。」を出す条件と同じ） | **ここ** |
 * | **出どころの引き直しの回数の読み方**（0〜2 の整数だけ） | **ここ** |
 * | **何を言うか**（回数は分かるときだけ・0 回なら言わない） | **ここ** |
 * | **会話のいちばん新しい返答はどれか**（保存された回だけを数える） | **ここ** |
 * | **送り直しを出すか・押せるか・どこへ何を送るか** | **ここ** |
 * | 画面の配線（どの返答に出るか・押すと何が送られるか・下書き・二重押し） | `chat-view-empty-reply.test.ts` |
 *
 * **期待値は検査対象の定数から作らない** —— 文言はここに手で書いた。
 */

import { describe, expect, it } from "vitest";

import type { MessageView } from "../src/lib/api";
import {
  emptyReplyLines,
  emptyRetriesOf,
  isEmptyReply,
  latestReply,
  resendOf,
  type LatestReply,
  type SendState,
  type TurnReply,
} from "../src/lib/emptyReply";

function message(id: number, role: "user" | "assistant", raw: string): MessageView {
  return {
    id,
    role,
    dialogue: null,
    narration: null,
    raw_content: raw,
    created_at: "2026-12-27T00:00:00Z",
    origin: null,
    marks: [],
  };
}

function turn(key: number, overrides: Partial<TurnReply> = {}): TurnReply {
  return {
    key,
    persisted: true,
    raw: "",
    character: "aoi",
    sessionId: 41,
    userText: `発言${String(key)}`,
    ...overrides,
  };
}

const READY: SendState = { handle: "aoi", pinned: "aoi@41", fresh: false, inFlight: false, hold: null };

describe("空かどうか", () => {
  it("空・空白だけ・思考だけ・閉じない思考は空。本文が1文字でもあれば空ではない", () => {
    for (const raw of ["", "  \n", "<think>考え中</think>", "<think>考え中のまま", "<think>a</think>\n "]) {
      expect(isEmptyReply(raw), JSON.stringify(raw)).toBe(true);
    }
    for (const raw of ["「」", "あ", "<think>a</think>「やあ」", " . "]) {
      expect(isEmptyReply(raw), JSON.stringify(raw)).toBe(false);
    }
  });
});

describe("出どころの引き直しの回数", () => {
  it("0〜2 の整数だけを採り、それ以外（欄が無い・null・範囲の外・整数でない・文字列）は分からない", () => {
    expect(emptyRetriesOf({ empty_retries: 0 })).toBe(0);
    expect(emptyRetriesOf({ empty_retries: 1 })).toBe(1);
    expect(emptyRetriesOf({ empty_retries: 2 })).toBe(2);
    for (const origin of [
      null,
      undefined,
      {},
      { empty_retries: null },
      { empty_retries: 3 },
      { empty_retries: -1 },
      { empty_retries: 1.5 },
      { empty_retries: "1" },
      { empty_retries: Number.NaN },
    ]) {
      expect(emptyRetriesOf(origin), JSON.stringify(origin)).toBeNull();
    }
  });
});

describe("空の返答に出す言葉", () => {
  it("空だったことと、次の回から相手に渡らないことは常に言う。自動のやり直しは回数が分かって 1 回以上のときだけ", () => {
    expect(emptyReplyLines(null)).toEqual([
      "応答が空でした。",
      "このやり取りは、次の回から相手に渡りません。",
    ]);
    expect(emptyReplyLines(0)).toEqual([
      "応答が空でした。",
      "このやり取りは、次の回から相手に渡りません。",
    ]);
    expect(emptyReplyLines(1)).toEqual([
      "応答が空でした。",
      "自動で1回やり直しましたが、空のままでした。",
      "このやり取りは、次の回から相手に渡りません。",
    ]);
    expect(emptyReplyLines(2)).toEqual([
      "応答が空でした。",
      "自動で2回やり直しましたが、空のままでした。",
      "このやり取りは、次の回から相手に渡りません。",
    ]);
  });
});

describe("会話のいちばん新しい返答", () => {
  const history = {
    sessionId: 41,
    messages: [message(10, "user", "前の発言"), message(11, "assistant", "「前」"), message(12, "user", "最後の発言"), message(13, "assistant", "")],
  };

  it("この画面で保存まで届いた回があれば、その最後。過去のやり取りではない", () => {
    expect(latestReply([turn(2), turn(4, { raw: "「やあ」" }), turn(6)], history)).toEqual<LatestReply>({
      kind: "turn",
      key: 6,
      character: "aoi",
      sessionId: 41,
      userText: "発言6",
      raw: "",
    });
  });

  it("保存されなかった回（受信中・中止・失敗）は数えない —— その手前の保存された回が、いちばん新しい", () => {
    expect(
      latestReply([turn(2), turn(4), turn(6, { persisted: false, raw: "途中まで" })], history),
    ).toMatchObject({ kind: "turn", key: 4 });
    expect(latestReply([turn(2, { persisted: false })], history)).toMatchObject({
      kind: "history",
      messageId: 13,
    });
  });

  it("保存された回が無ければ、過去のやり取りの最後の返答と、その直前の発言", () => {
    expect(latestReply([], history)).toEqual<LatestReply>({
      kind: "history",
      messageId: 13,
      sessionId: 41,
      userText: "最後の発言",
      raw: "",
    });
  });

  it("過去の最後が返答でない・直前の発言がページに無い・番号が続いていないときは、発言が分からない", () => {
    expect(latestReply([], { sessionId: 41, messages: [message(12, "user", "発言だけ")] })).toBeNull();
    expect(latestReply([], { sessionId: 41, messages: [message(13, "assistant", "")] })).toMatchObject({
      kind: "history",
      userText: null,
    });
    expect(
      latestReply([], {
        sessionId: 41,
        messages: [message(10, "user", "離れた発言"), message(13, "assistant", "")],
      }),
    ).toMatchObject({ kind: "history", userText: null });
  });

  it("何も無ければ無い", () => {
    expect(latestReply([], null)).toBeNull();
    expect(latestReply([], { sessionId: 41, messages: [] })).toBeNull();
  });
});

describe("送り直し", () => {
  const emptyTurn = latestReply([turn(4)], null);
  const emptyHistory = latestReply([], {
    sessionId: 41,
    messages: [message(12, "user", "最後の発言"), message(13, "assistant", "<think>考えただけ</think>")],
  });

  it("いちばん新しい返答が空なら、その前の発言を、その返答の会話へ（`aoi@<id>`）送る", () => {
    expect(resendOf(emptyTurn, READY)).toEqual({ kind: "ready", model: "aoi@41", text: "発言4" });
    // **固定していない（最新の会話の続き）ときも、送り先は番号で指す**（素の名前は、ほかの画面が書いた会話へ着地しうる）。
    expect(resendOf(emptyHistory, { ...READY, pinned: null })).toEqual({
      kind: "ready",
      model: "aoi@41",
      text: "最後の発言",
    });
  });

  it("空でない・会話が分からない・発言が分からない・相手が違う・相手を選んでいないときは出さない", () => {
    expect(resendOf(null, READY)).toEqual({ kind: "none" });
    expect(resendOf(latestReply([turn(4, { raw: "「やあ」" })], null), READY)).toEqual({ kind: "none" });
    expect(resendOf(latestReply([turn(4, { sessionId: null })], null), READY)).toEqual({ kind: "none" });
    expect(resendOf(latestReply([turn(4, { userText: " " })], null), READY)).toEqual({ kind: "none" });
    expect(resendOf(latestReply([turn(4, { character: "rin" })], null), READY)).toEqual({ kind: "none" });
    expect(resendOf(emptyTurn, { ...READY, handle: null })).toEqual({ kind: "none" });
    const noUser = latestReply([], { sessionId: 41, messages: [message(13, "assistant", "")] });
    expect(resendOf(noUser, READY)).toEqual({ kind: "none" });
  });

  it("送り先がその返答の会話と違う（新しい会話・別の会話に固定）ときは押せない", () => {
    expect(resendOf(emptyTurn, { ...READY, fresh: true, pinned: null })).toEqual({
      kind: "blocked",
      reason: "elsewhere",
    });
    expect(resendOf(emptyTurn, { ...READY, pinned: "aoi@42" })).toEqual({
      kind: "blocked",
      reason: "elsewhere",
    });
    // 番号の前方一致で同じと見なさない（`aoi@4` は `aoi@41` ではない）。
    expect(resendOf(latestReply([turn(4, { sessionId: 4 })], null), READY)).toEqual({
      kind: "blocked",
      reason: "elsewhere",
    });
  });

  it("受信中と、本文の面が載っていないときは押せない", () => {
    expect(resendOf(emptyTurn, { ...READY, inFlight: true })).toEqual({ kind: "blocked", reason: "busy" });
    expect(resendOf(emptyTurn, { ...READY, hold: "本文のモデルを載せています。" })).toEqual({
      kind: "blocked",
      reason: "hold",
    });
  });
});
