/**
 * **返答の印の判断**（作業単位 A-29b / `src/lib/replyMarks.ts`）。
 *
 * # ここで見るもの
 *
 * | 見るもの | どこ |
 * |---|---|
 * | **印の種類・並び・画面の言葉**（ADR-0071 §決定1 の表） | **ここ** |
 * | **付け外しの状態の移り方**（二重押し・成功を正とする・失敗で戻す・読み直しの採用） | **ここ** |
 * | **届いたばかりの返答を、保存された会話の中で引き当てる規則** | **ここ** |
 * | 部品が何を描くか・何を送るか | `reply-marks-view.test.ts` |
 * | 会話の画面の配線 | `chat-view-reply-marks.test.ts` |
 *
 * **期待値は検査対象の定数から作らない**（CLAUDE.md「写しを1つにまとめても、値の正しさは守られない」）——
 * 表の順と言葉は、ここに手で書いた。
 */

import { describe, expect, it } from "vitest";

import type { MessageView, ReplyMarkKind } from "../src/lib/api";
import {
  REPLY_MARK_KINDS,
  beginToggle,
  boundsAmong,
  initialMarking,
  isBusy,
  locateReply,
  markLabel,
  marksOf,
  marksSummary,
  needsOlder,
  orderedMarks,
  rereadSettled,
  responseMatches,
  seenOf,
  shownMarks,
  toggleFailed,
  toggleSucceeded,
} from "../src/lib/replyMarks";

/** **ADR-0071 §決定1 の表に ADR-0073 §決定1 の1行を足したものを、そのまま手で写したもの。** */
const TABLE: [ReplyMarkKind, string][] = [
  ["refused", "断った"],
  ["too_long", "長すぎる"],
  ["too_short", "短すぎる"],
  ["out_of_voice", "口調が違う"],
  ["unnatural_wording", "日本語が不自然"],
  ["confused_identity", "自分と相手を取り違えた"],
  ["good", "良い"],
  // ADR-0073 §決定1（作業単位 A-30）。
  ["empty_reply", "空だった"],
];

function message(
  id: number,
  role: "user" | "assistant",
  raw: string,
  marks: ReplyMarkKind[] = [],
): MessageView {
  return {
    id,
    role,
    dialogue: null,
    narration: null,
    raw_content: raw,
    created_at: "2026-12-25T00:00:00Z",
    origin: null,
    marks,
  };
}

describe("印の種類と言葉", () => {
  it("8種類（ADR-0071 の7種類と ADR-0073 の「空だった」）が表の順に並び、画面の言葉は表のとおり", () => {
    expect(REPLY_MARK_KINDS.map((kind) => [kind, markLabel(kind)])).toEqual(TABLE);
  });

  it("並べ直すと表の順になり、知らない綴りと重なりは落ちる", () => {
    expect(orderedMarks(["good", "refused", "mystery", "good", 3, "too_short"])).toEqual([
      "refused",
      "too_short",
      "good",
    ]);
    expect(orderedMarks([])).toEqual([]);
  });

  it("付いている印の一言は、表の順で全部を言う。無ければ何も言わない", () => {
    expect(marksSummary(["good", "refused"])).toBe("付いている印: 断った、良い");
    expect(marksSummary([])).toBeNull();
  });
});

describe("付け外しの状態", () => {
  it("押すと、すぐにその印の見え方が変わり、送る依頼が1つ決まる", () => {
    const start = initialMarking(["too_long"]);
    const pressed = beginToggle(start, "good");
    expect(pressed?.request).toEqual({ kind: "good", marked: true });
    expect(shownMarks(pressed?.next ?? start)).toEqual(["too_long", "good"]);
    // **付いている印を押すと外す依頼になる。**
    const removing = beginToggle(start, "too_long");
    expect(removing?.request).toEqual({ kind: "too_long", marked: false });
    expect(shownMarks(removing?.next ?? start)).toEqual([]);
  });

  it("送っている間は、次の押下を受けない（二重押し）", () => {
    const pressed = beginToggle(initialMarking([]), "refused");
    expect(pressed).not.toBeNull();
    const next = pressed?.next ?? initialMarking([]);
    expect(isBusy(next)).toBe(true);
    expect(beginToggle(next, "refused")).toBeNull();
    expect(beginToggle(next, "good")).toBeNull();
  });

  it("成功したら、応答が返した印の全部を正とする（押した印以外も）", () => {
    const settled = toggleSucceeded(["good", "refused", "unknown_kind"]);
    expect(shownMarks(settled)).toEqual(["refused", "good"]);
    expect(isBusy(settled)).toBe(false);
    expect(settled.error).toBeNull();
  });

  it("失敗したら、最後に確かめた印へ戻し、何が起きたかを言い、読み直しを待つ", () => {
    const pressed = beginToggle(initialMarking(["too_short"]), "good");
    const failed = toggleFailed(pressed?.next ?? initialMarking([]), "接続できませんでした");
    expect(shownMarks(failed)).toEqual(["too_short"]);
    expect(failed.error).toBe("「良い」の印を付けられませんでした: 接続できませんでした");
    // **読み直している間も押せない**（古い読みで新しい結果を上書きしない）。
    expect(isBusy(failed)).toBe(true);
    expect(beginToggle(failed, "refused")).toBeNull();

    const removing = beginToggle(initialMarking(["too_short"]), "too_short");
    expect(toggleFailed(removing?.next ?? initialMarking([]), "x").error).toBe(
      "「短すぎる」の印を外せませんでした: x",
    );
  });

  it("読み直せたら、その印を正とし、言ったことは残す", () => {
    const pressed = beginToggle(initialMarking([]), "good");
    const failed = toggleFailed(pressed?.next ?? initialMarking([]), "応答が遅れました");
    // **実は保存されていた**（応答だけが失われた）。
    const reread = rereadSettled(failed, ["good"]);
    expect(shownMarks(reread)).toEqual(["good"]);
    expect(isBusy(reread)).toBe(false);
    expect(reread.error).toBe(
      "「良い」の印を付けられませんでした: 応答が遅れました いまの印を読み直して表示しています。",
    );
  });

  it("読み直せなかったら、最後に確かめた印のまま、そう言う", () => {
    const pressed = beginToggle(initialMarking(["refused"]), "good");
    const failed = toggleFailed(pressed?.next ?? initialMarking([]), "x");
    const reread = rereadSettled(failed, null);
    expect(shownMarks(reread)).toEqual(["refused"]);
    expect(isBusy(reread)).toBe(false);
    expect(reread.error).toBe(
      "「良い」の印を付けられませんでした: x いまの印を読み直せませんでした。表示は最後に確かめた状態です。",
    );
  });

  it("次に押したら、前の失敗の一言は消える", () => {
    const pressed = beginToggle(initialMarking([]), "good");
    const failed = rereadSettled(toggleFailed(pressed?.next ?? initialMarking([]), "x"), null);
    expect(failed.error).not.toBeNull();
    expect(beginToggle(failed, "good")?.next.error).toBeNull();
  });

  it("応答が、頼んだ返答のものかを確かめる", () => {
    const view = { character: "aoi", session_id: 41, message_id: 1002, marks: [] };
    expect(responseMatches(view, "aoi", 41, 1002)).toBe(true);
    expect(responseMatches({ ...view, message_id: 1004 }, "aoi", 41, 1002)).toBe(false);
    expect(responseMatches({ ...view, session_id: 12 }, "aoi", 41, 1002)).toBe(false);
    expect(responseMatches({ ...view, character: "rin" }, "aoi", 41, 1002)).toBe(false);
  });

  it("読み直したページから、その返答の印だけを取る", () => {
    const page = [message(1001, "user", "a"), message(1002, "assistant", "b", ["good"])];
    expect(marksOf(page, 1002)).toEqual(["good"]);
    expect(marksOf(page, 1004)).toBeNull();
  });
});

describe("届いたばかりの返答を引き当てる", () => {
  const SENT = { userText: "こんにちは", raw: "「やあ」" };
  /** 範囲に制限が無く、この画面で同じ文面を送ったのはこの回だけ。 */
  const OPEN = { after: 0, before: null, claimed: [], rank: 0, of: 1 };

  it("送った発言と返答が続き番号の組で1つだけあれば、それを引き当てる", () => {
    const page = [
      message(101, "user", "前の話"),
      message(102, "assistant", "「前の返事」"),
      message(1001, "user", "こんにちは"),
      message(1002, "assistant", "「やあ」"),
      // **後から別の画面が書いた組**（引き当てない）。
      message(1003, "user", "別の発言"),
      message(1004, "assistant", "「別の返事」"),
    ];
    expect(locateReply(page, SENT, OPEN)).toEqual({ kind: "found", message: page[3] });
  });

  it("同じ文面の組が2つあれば、どちらとも決めない", () => {
    const page = [
      message(1001, "user", "こんにちは"),
      message(1002, "assistant", "「やあ」"),
      message(1003, "user", "こんにちは"),
      message(1004, "assistant", "「やあ」"),
    ];
    expect(locateReply(page, SENT, OPEN)).toEqual({ kind: "ambiguous", count: 2 });
  });

  /**
   * **この画面から同じ文面を2回送り、同じ返答が2回来た。** 送信は1本ずつなので、番号は送った順に増える。
   * **範囲の中の組の数が、この画面で送った同じ文面の回の数と一致するときだけ**、順番で決める。
   */
  it("この画面で同じ文面を2回送ったなら、組の数が合うときだけ送った順に引き当てる", () => {
    const page = [
      message(1001, "user", "こんにちは"),
      message(1002, "assistant", "「やあ」"),
      message(1003, "user", "こんにちは"),
      message(1004, "assistant", "「やあ」"),
    ];
    expect(locateReply(page, SENT, { ...OPEN, rank: 0, of: 2 })).toEqual({
      kind: "found",
      message: page[1],
    });
    expect(locateReply(page, SENT, { ...OPEN, rank: 1, of: 2 })).toEqual({
      kind: "found",
      message: page[3],
    });
    // **数が合わない**（ほかの画面も同じ組を書いた／どれかが保存されていない）なら決めない。
    const three = [...page, message(1005, "user", "こんにちは"), message(1006, "assistant", "「やあ」")];
    expect(locateReply(three, SENT, { ...OPEN, rank: 1, of: 2 })).toEqual({
      kind: "ambiguous",
      count: 3,
    });
    expect(locateReply(page.slice(0, 2), SENT, { ...OPEN, rank: 1, of: 2 })).toEqual({
      kind: "ambiguous",
      count: 1,
    });
  });

  it("送る前に見えていた番号より前の組は、候補にしない", () => {
    const page = [
      message(101, "user", "こんにちは"),
      message(102, "assistant", "「やあ」"),
      message(1001, "user", "こんにちは"),
      message(1002, "assistant", "「やあ」"),
    ];
    expect(locateReply(page, SENT, { ...OPEN, after: 102 })).toEqual({
      kind: "found",
      message: page[3],
    });
  });

  it("後に送った回が引き当てた番号より後の組は、候補にしない", () => {
    const page = [
      message(1001, "user", "こんにちは"),
      message(1002, "assistant", "「やあ」"),
      message(1003, "user", "こんにちは"),
      message(1004, "assistant", "「やあ」"),
    ];
    expect(locateReply(page, SENT, { ...OPEN, before: 1003 })).toEqual({
      kind: "found",
      message: page[1],
    });
  });

  it("ほかの回が引き当てた番号は、候補にしない", () => {
    const page = [
      message(1001, "user", "こんにちは"),
      message(1002, "assistant", "「やあ」"),
      message(1003, "user", "こんにちは"),
      message(1004, "assistant", "「やあ」"),
    ];
    expect(locateReply(page, SENT, { ...OPEN, claimed: [1002] })).toEqual({
      kind: "found",
      message: page[3],
    });
  });

  it("発言・返答の文面、役割、続き番号のどれかが違えば、組とみなさない", () => {
    const cases: MessageView[][] = [
      [message(1001, "user", "こんにちは!"), message(1002, "assistant", "「やあ」")],
      [message(1001, "user", "こんにちは"), message(1002, "assistant", "「やあ」 ")],
      [message(1001, "assistant", "こんにちは"), message(1002, "assistant", "「やあ」")],
      [message(1001, "user", "こんにちは"), message(1002, "user", "「やあ」")],
      // **間が空いている**（往復は1つの書き込みで続き番号になる）。
      [message(1001, "user", "こんにちは"), message(1003, "assistant", "「やあ」")],
    ];
    for (const page of cases) {
      expect(locateReply(page, SENT, OPEN)).toEqual({ kind: "missing" });
    }
  });

  it("下限は発言の番号で見る（下限ちょうどの発言は候補にしない）", () => {
    const page = [message(1001, "user", "こんにちは"), message(1002, "assistant", "「やあ」")];
    expect(locateReply(page, SENT, { ...OPEN, after: 1001 })).toEqual({ kind: "missing" });
    expect(locateReply(page, SENT, { ...OPEN, after: 1000 }).kind).toBe("found");
  });

  it("前のページを読むのは、下限より新しい行がまだ前にありうるときだけ", () => {
    const page = (first: number, hasOlder: boolean) => ({
      messages: [message(first, "user", "x"), message(first + 1, "assistant", "y")],
      has_older: hasOlder,
    });
    expect(needsOlder(page(1001, true), 0)).toBe(true);
    expect(needsOlder(page(1001, true), 1000)).toBe(true);
    expect(needsOlder(page(1001, true), 1001)).toBe(false);
    expect(needsOlder(page(1001, false), 0)).toBe(false);
    expect(needsOlder({ messages: [], has_older: true }, 0)).toBe(false);
  });
});

describe("この画面の回どうしで、引き当てる範囲を狭める", () => {
  /**
   * **真ん中の回**の範囲を求める（端の決め打ちを通さない）。前後の回はどちらも同じ会話で引き当て済み、
   * 別の会話の回が間に1つ挟まる。
   */
  const SEEN = { sessionId: 41, id: 900 };

  function entry(
    key: number,
    sessionId: number | null,
    messageId: number | null,
    seen: { sessionId: number; id: number } | null = SEEN,
    userText = `発言${key}`,
    raw = `「返答${key}」`,
  ) {
    return { key, sessionId, messageId, seen, userText, raw };
  }

  it("前の回の番号が下限、後の回の番号が上限になり、別の会話の回は使わない", () => {
    const entries = [
      entry(1, 41, 1002),
      entry(2, 12, 5002),
      entry(3, 41, null),
      entry(4, 41, 1010),
      entry(5, 12, 6000),
    ];
    expect(boundsAmong(entries, 3)).toEqual({
      after: 1002,
      before: 1010,
      claimed: [1002, 5002, 1010, 6000],
      rank: 0,
      of: 1,
    });
  });

  it("送る前に見えていた会話が着地した会話と同じなら、その最後の番号が下限", () => {
    expect(boundsAmong([entry(7, 41, null, { sessionId: 41, id: 114 })], 7)).toEqual({
      after: 114,
      before: null,
      claimed: [],
      rank: 0,
      of: 1,
    });
    // **別の会話を見ていたなら、その番号は使わない。**
    expect(boundsAmong([entry(7, 12, null, { sessionId: 41, id: 114 })], 7)).toMatchObject({
      after: 0,
    });
    expect(boundsAmong([entry(7, 12, null, null)], 7)).toMatchObject({ after: 0 });
  });

  /**
   * **同じ文面の回が3つ**（同じ会話）。**引き当て済みの回が範囲を割る**ので、数えるのは割られた範囲の中だけ。
   * 別の文面の回・別の会話の同じ文面の回は数えない。
   */
  it("範囲の中で、まだ番号の分からない同じ文面の回の中の何番目かを数える", () => {
    const same = (key: number, sessionId: number, messageId: number | null) =>
      entry(key, sessionId, messageId, SEEN, "もう一度", "「うん」");
    const entries = [
      same(1, 41, null),
      entry(2, 41, null),
      same(3, 41, null),
      same(4, 12, null),
      same(5, 41, null),
    ];
    expect(boundsAmong(entries, 1)).toMatchObject({ rank: 0, of: 3 });
    expect(boundsAmong(entries, 3)).toMatchObject({ rank: 1, of: 3 });
    expect(boundsAmong(entries, 5)).toMatchObject({ rank: 2, of: 3 });
    expect(boundsAmong(entries, 4)).toMatchObject({ rank: 0, of: 1 });
    expect(boundsAmong(entries, 2)).toMatchObject({ rank: 0, of: 1 });

    // **真ん中の同じ文面の回が引き当て済み**なら、範囲が割れて数え直す。
    const split = [same(1, 41, null), same(3, 41, 1006), same(5, 41, null)];
    expect(boundsAmong(split, 1)).toMatchObject({ after: 900, before: 1006, rank: 0, of: 1 });
    expect(boundsAmong(split, 5)).toMatchObject({ after: 1006, before: null, rank: 0, of: 1 });
  });

  it("送る前に見えていた最後の番号は、出しているページの中でいちばん大きい番号", () => {
    // **並びの端ではなく最大を取る**（遡って先頭へ足した後も同じ答え）。
    expect(seenOf(41, [{ id: 105 }, { id: 114 }, { id: 110 }])).toEqual({ sessionId: 41, id: 114 });
    expect(seenOf(41, [])).toEqual({ sessionId: 41, id: 0 });
  });

  /**
   * **その回が見つからなければ、決めない側に倒す。** 範囲を狭めないうえに `of: 0` にし、
   * **候補がちょうど1つでも決めない**ことを `locateReply` まで通して見る（候補が0なら「見つからない」）。
   */
  it("その回が見つからなければ、候補が1つでも決めない範囲を返す", () => {
    const bounds = boundsAmong([entry(1, 41, 1002)], 99);
    expect(bounds).toEqual({ after: 0, before: null, claimed: [1002], rank: 0, of: 0 });
    const sent = { userText: "こんにちは", raw: "「やあ」" };
    const one = [message(2001, "user", "こんにちは"), message(2002, "assistant", "「やあ」")];
    expect(locateReply(one, sent, bounds)).toEqual({ kind: "ambiguous", count: 1 });
    expect(locateReply([], sent, bounds)).toEqual({ kind: "missing" });
  });
});
