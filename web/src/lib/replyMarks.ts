/**
 * **返答の印の判断**（作業単位 A-29b / ADR-0071 §決定1・§決定3・§決定6）。
 *
 * **I/O を持たない。** 読む・送るのは部品（`ReplyMarks.svelte`）で、ここは
 * 「何を見せるか」「何を送るか」「届いた応答をどう採るか」「届いたばかりの返答はどれか」だけを決める。
 * 見張り番は `tests/reply-marks.test.ts`（部品は `reply-marks-view.test.ts`、配線は `chat-view-reply-marks.test.ts`）。
 */

import type { MessageView, ReplyMarkKind, ReplyMarksView } from "./api";

/**
 * **印の種類。並びは ADR-0071 §決定1 の表の順に、ADR-0073 §決定1 の `empty_reply` を最後に足したもの**
 * （サーバが `marks` を返す順と同じ）。
 *
 * **使い始めた種類の意味は変えない**（同 §決定1）。言葉を変えるときも、同じ意味の言い換えに留める。
 */
export const REPLY_MARK_KINDS: readonly ReplyMarkKind[] = [
  "refused",
  "too_long",
  "too_short",
  "out_of_voice",
  "unnatural_wording",
  "confused_identity",
  "good",
  // ADR-0073 §決定1（作業単位 A-30）で足した。一覧の最後。
  "empty_reply",
];

/** **画面の言葉**（表のとおり）。`Record` なので、種類を足したら言葉を書くまで型検査が通らない。 */
const LABELS: Record<ReplyMarkKind, string> = {
  refused: "断った",
  too_long: "長すぎる",
  too_short: "短すぎる",
  out_of_voice: "口調が違う",
  unnatural_wording: "日本語が不自然",
  confused_identity: "自分と相手を取り違えた",
  good: "良い",
  empty_reply: "空だった",
};

export function markLabel(kind: ReplyMarkKind): string {
  return LABELS[kind];
}

/**
 * **表の順に並べ、知らない綴りと重なりを落とす。**
 *
 * サーバは知らない綴りの行を飛ばして返す（ADR-0071 §決定4）が、**この画面より新しいサーバ**が
 * 種類を足した場合に備え、ここでも落とす（知らない印を、知っている印として出さない）。
 */
export function orderedMarks(values: readonly unknown[]): ReplyMarkKind[] {
  return REPLY_MARK_KINDS.filter((kind) => values.includes(kind));
}

/** **開かなくても読める一言。** 印が無ければ `null`（何も出さない）。 */
export function marksSummary(marks: readonly ReplyMarkKind[]): string | null {
  const ordered = orderedMarks(marks);
  if (ordered.length === 0) {
    return null;
  }
  return `付いている印: ${ordered.map(markLabel).join("、")}`;
}

// ---------------------------------------------------------------- 付け外しの状態

/** 送っている依頼（ADR-0071 §決定3 の `kind` と `marked`）。 */
export interface MarkRequest {
  kind: ReplyMarkKind;
  marked: boolean;
}

/**
 * **1つの返答の、付け外しの状態。**
 *
 * * `confirmed` は**サーバが最後に言った印**（読んだページか、付け外しの応答）。**表示の正。**
 * * `pending` は送っている依頼。**送っている間は、その印を押した後の見え方で出す**（すぐに分かるように）。
 * * `rereading` は、失敗の後に実際の印を読み直している間。
 *
 * **送っている間・読み直している間は、次の押下を受けない**（[`beginToggle`]）。依頼を重ねると、
 * 応答が前後したときに古い応答で新しい結果を上書きしうる。**1つの返答につき、飛んでいるのは常に1本。**
 */
export interface Marking {
  confirmed: readonly ReplyMarkKind[];
  pending: MarkRequest | null;
  rereading: boolean;
  error: string | null;
}

export function initialMarking(marks: readonly unknown[] | undefined): Marking {
  return { confirmed: orderedMarks(marks ?? []), pending: null, rereading: false, error: null };
}

/** いま見せる印（送っている依頼を反映した姿）。 */
export function shownMarks(state: Marking): ReplyMarkKind[] {
  const pending = state.pending;
  if (pending === null) {
    return [...state.confirmed];
  }
  return REPLY_MARK_KINDS.filter((kind) =>
    kind === pending.kind ? pending.marked : state.confirmed.includes(kind),
  );
}

export function isBusy(state: Marking): boolean {
  return state.pending !== null || state.rereading;
}

/**
 * **押した。** 送る依頼と、送っている間の状態を返す。**送っている間・読み直している間は `null`**（二重押し）。
 * 前の失敗の一言は、次に押した時点で消す。
 */
export function beginToggle(
  state: Marking,
  kind: ReplyMarkKind,
): { next: Marking; request: MarkRequest } | null {
  if (isBusy(state)) {
    return null;
  }
  const request = { kind, marked: !state.confirmed.includes(kind) };
  return { next: { ...state, pending: request, error: null }, request };
}

/**
 * **成功した。応答が返したその返答の印の全部を正とする**（押した印以外も / ADR-0071 §決定3）。
 * 前の状態は何も持ち越さない（送っていた依頼も、前の失敗の一言も、もう古い）。
 */
export function toggleSucceeded(marks: readonly unknown[]): Marking {
  return { confirmed: orderedMarks(marks), pending: null, rereading: false, error: null };
}

/**
 * **失敗した。** 最後に確かめた印へ戻し、何が起きたかを言い、**実際の印を読み直す間は押せない**。
 * 失敗の中には「保存されたが応答だけが失われた」がありうるので、戻した姿は正とは限らない —— だから読み直す。
 */
export function toggleFailed(state: Marking, detail: string): Marking {
  const request = state.pending;
  const line =
    request === null
      ? `印を変えられませんでした: ${detail}`
      : `「${markLabel(request.kind)}」の印を${request.marked ? "付けられませんでした" : "外せませんでした"}: ${detail}`;
  return { confirmed: state.confirmed, pending: null, rereading: true, error: line };
}

/**
 * **読み直しが終わった。** 読めたら（`marks` が配列）その印を正とし、読めなければ最後に確かめた印のまま、そう言う。
 * **失敗の一言は残す**（何が起きたかは、読み直しても消えない）。
 */
export function rereadSettled(state: Marking, marks: readonly unknown[] | null): Marking {
  const said = state.error ?? "";
  if (marks === null) {
    return {
      ...state,
      rereading: false,
      error: `${said} いまの印を読み直せませんでした。表示は最後に確かめた状態です。`,
    };
  }
  return {
    confirmed: orderedMarks(marks),
    pending: null,
    rereading: false,
    error: `${said} いまの印を読み直して表示しています。`,
  };
}

/** **応答が、頼んだ返答のものか。** 違えば採らない（別の返答の印を、この返答の印として出さない）。 */
export function responseMatches(
  view: ReplyMarksView,
  handle: string,
  sessionId: number,
  messageId: number,
): boolean {
  return view.character === handle && view.session_id === sessionId && view.message_id === messageId;
}

/** 読み直したページから、その返答の印を取る。**その返答が無ければ `null`。** */
export function marksOf(messages: readonly MessageView[], messageId: number): unknown[] | null {
  const found = messages.find((message) => message.id === messageId && message.role === "assistant");
  return found === undefined ? null : [...(found.marks ?? [])];
}

// ---------------------------------------------------------------- 届いたばかりの返答を引き当てる

/** この画面で送った回の、送った発言と届いた生出力。 */
export interface SentPair {
  userText: string;
  raw: string;
}

/**
 * **引き当てる範囲。**
 *
 * * `after` —— **発言の番号がこれより大きい組だけ**を候補にする（送る前に見えていた最後の番号・
 *   この画面で先に送り、番号の分かっている回の返答の番号）。
 * * `before` —— **返答の番号がこれより小さい組だけ**（この画面で後に送り、番号の分かっている回の返答の番号）。
 * * `claimed` —— ほかの回が引き当てた番号（候補にしない）。
 * * `rank` / `of` —— **範囲の中で、まだ番号の分からない同じ文面の回**が `of` 個あり、この回はその `rank` 番目
 *   （0 始まり・送った順）。**`of: 0` は「決めない」**（候補の数は 0 になりえないので、決まる組が無い）。
 */
export interface LocateBounds {
  after: number;
  before: number | null;
  claimed: readonly number[];
  rank: number;
  of: number;
}

export type Located =
  | { kind: "found"; message: MessageView }
  | { kind: "missing" }
  | { kind: "ambiguous"; count: number };

/**
 * **送った発言と届いた返答の組を、保存された会話の中で引き当てる。**
 *
 * # 組とみなす条件（全部満たすこと）
 *
 * 1. **並びで隣り合う「利用者の発言 → 返答」**で、**番号が続いている**（サーバは往復を1つの書き込みで
 *    続けて保存する —— `Store::append_turn`。間に他の行は入らない）。
 * 2. **発言の `raw_content` が送った文と一致し、返答の `raw_content` が画面に届いた生出力と一致する**（どちらも完全一致）。
 * 3. 範囲（[`LocateBounds`]）の中にあり、ほかの回が引き当てていない。
 *
 * # 決め方
 *
 * * 候補が 0 → `missing`。
 * * **候補の数が、この画面で送った同じ文面の回の数（`of`）と一致する** → 送った順に `rank` 番目。
 *   この画面の送信は1本ずつなので、番号は送った順に増える。
 * * それ以外（ほかの画面が同じ組を書いた／どれかが保存されていない） → `ambiguous`。**決めない。**
 *
 * **取り違えた返答に印が付くのが一番悪い失敗**なので、確かでなければ決めない側に倒す。
 * 限界は `ReplyMarks.svelte` の doc。
 */
export function locateReply(
  messages: readonly MessageView[],
  sent: SentPair,
  bounds: LocateBounds,
): Located {
  const candidates: MessageView[] = [];
  for (let at = 1; at < messages.length; at += 1) {
    const user = messages[at - 1];
    const reply = messages[at];
    if (user === undefined || reply === undefined) {
      continue;
    }
    if (
      user.role === "user" &&
      reply.role === "assistant" &&
      user.id + 1 === reply.id &&
      user.raw_content === sent.userText &&
      reply.raw_content === sent.raw &&
      user.id > bounds.after &&
      (bounds.before === null || reply.id < bounds.before) &&
      !bounds.claimed.includes(reply.id)
    ) {
      candidates.push(reply);
    }
  }
  if (candidates.length === 0) {
    return { kind: "missing" };
  }
  const chosen = candidates[bounds.rank];
  if (candidates.length === bounds.of && chosen !== undefined) {
    return { kind: "found", message: chosen };
  }
  return { kind: "ambiguous", count: candidates.length };
}

/**
 * **前のページも読むか。** 下限（`after`）より新しい行がまだ前にありうるときだけ読む。
 * 候補が下限より前に無いと分かるまで読まないと、**同じ組が2つあることを見落とす**（1つだけに見える）。
 */
export function needsOlder(
  page: { messages: readonly MessageView[]; has_older: boolean },
  after: number,
): boolean {
  const oldest = page.messages[0];
  return page.has_older && oldest !== undefined && oldest.id > after;
}

/** **この画面で送った回の1つ**（引き当ての範囲を決めるのに使う分だけ）。 */
export interface SentEntry {
  /** 画面の中で回を見分ける番号（送った順に増える）。 */
  key: number;
  /** 着地した会話（分からなければ `null`）。 */
  sessionId: number | null;
  /** 引き当てた返答の番号（まだなら `null`）。 */
  messageId: number | null;
  /** **送る前に見えていた会話と、その最後の番号**（過去を出していなければ `null`）。 */
  seen: { sessionId: number; id: number } | null;
  userText: string;
  raw: string;
}

/** **送る前に見えていた会話と、その最後の番号**（出しているページの中でいちばん大きい番号。空なら 0）。 */
export function seenOf(
  sessionId: number,
  messages: readonly { id: number }[],
): { sessionId: number; id: number } {
  return { sessionId, id: messages.reduce((most, message) => Math.max(most, message.id), 0) };
}

/**
 * **その回の引き当ての範囲を、この画面で送った回どうしから決める**（`entries` は送った順）。
 *
 * * 下限: 送る前に見えていた最後の番号（同じ会話を見ていたときだけ）と、**前の回のうち同じ会話で番号の分かっている
 *   いちばん近いもの**の大きい方。
 * * 上限: **後の回のうち同じ会話で番号の分かっているいちばん近いもの。**
 * * `rank` / `of`: その範囲の中の、まだ番号の分からない同じ文面・同じ会話の回の中での順番と数。
 *
 * その回が `entries` に無ければ（保存まで届いていない回・一覧から落ちた回）、**決めない側に倒す**:
 * 範囲を狭めず（`after: 0`）、**`of: 0` にする。** `locateReply` は候補の数が `of` と等しいときしか決めないので、
 * 候補がちょうど1つでも決まらない（`of: 1` だと、範囲を狭めないせいで過去の同じ組1つを引き当てる）。
 */
export function boundsAmong(entries: readonly SentEntry[], key: number): LocateBounds {
  const claimed = entries
    .filter((entry) => entry.key !== key && entry.messageId !== null)
    .map((entry) => entry.messageId as number);
  const at = entries.findIndex((entry) => entry.key === key);
  const self = entries[at];
  if (self === undefined) {
    return { after: 0, before: null, claimed, rank: 0, of: 0 };
  }
  const sameSession = (entry: SentEntry) =>
    self.sessionId !== null && entry.sessionId === self.sessionId;

  let after = self.seen !== null && self.seen.sessionId === self.sessionId ? self.seen.id : 0;
  let from = 0;
  for (let index = at - 1; index >= 0; index -= 1) {
    const entry = entries[index];
    if (entry !== undefined && sameSession(entry) && entry.messageId !== null) {
      after = Math.max(after, entry.messageId);
      from = index + 1;
      break;
    }
  }
  let before: number | null = null;
  let to = entries.length;
  for (let index = at + 1; index < entries.length; index += 1) {
    const entry = entries[index];
    if (entry !== undefined && sameSession(entry) && entry.messageId !== null) {
      before = entry.messageId;
      to = index;
      break;
    }
  }
  const twins = entries
    .slice(from, to)
    .filter(
      (entry) =>
        sameSession(entry) &&
        entry.messageId === null &&
        entry.userText === self.userText &&
        entry.raw === self.raw,
    );
  const rank = twins.findIndex((entry) => entry.key === key);
  return { after, before, claimed, rank: Math.max(rank, 0), of: Math.max(twins.length, 1) };
}

/**
 * **引き当てで読むページの上限**（1ページはサーバの既定の件数）。下限まで届かないまま上限に当たったら、
 * **決めない**（`too-deep`）。読み続けると、長い会話で画面が会話を丸ごと読みに行く。
 * **測定由来の値ではない** —— 外しても「長い会話の届いたばかりの返答に、ここから付けられない」だけで、何も壊れない
 * （下限は普通、送る前に見えていた最後の番号なので、1ページ目で届く）。
 */
export const LOCATE_PAGE_LIMIT = 10;

/**
 * **部品に渡す、印を付ける相手。**
 *
 * * `known` —— 番号の分かっている返答（読み直した過去のやり取り）。`marks` は読んだときの印。
 * * `sent` —— **この画面で送り、保存まで届いた返答。** 番号は、開いたときに会話を読んで引き当てる
 *   （OpenAI 互換の応答は番号を返さない / ADR-0071 §決定6）。`bounds` は引き当てる時点の範囲を返し、
 *   `onLocated` は引き当てた番号を画面へ返す（ほかの回の範囲に使う）。
 */
export type ReplyTarget =
  | { kind: "known"; sessionId: number; messageId: number; marks: readonly unknown[] }
  | {
      kind: "sent";
      sessionId: number | null;
      userText: string;
      raw: string;
      bounds: () => LocateBounds;
      onLocated: (messageId: number) => void;
    };

/** **引き当てられなかった理由**（画面の言葉）。 */
export type Unresolved =
  | { kind: "no-session" }
  | { kind: "missing" }
  | { kind: "ambiguous" }
  | { kind: "too-deep" }
  | { kind: "unreadable"; detail: string };

/**
 * **付けられる場所への案内。** どちらも実在する操作である —— 画面を読み込み直すと最新の会話の過去が出る
 * （`ChatView.svelte` の `openLatest`）。最新でない会話は一覧から開く（**いま出している会話は一覧から選べない**
 * —— `SessionPicker.svelte` —— ので、読み込み直しを先に言う）。
 */
const REOPEN =
  "画面を読み込み直すか、「過去の会話を選ぶ」からこの会話を開くと、過去のやり取りとして出て、そこから付けられます。";

export function unresolvedLine(reason: Unresolved): string {
  switch (reason.kind) {
    case "no-session":
      return "この返答がどの会話に保存されたかが分からないため、印を付けられません。";
    case "missing":
      return `保存された会話の中に、この返答が見つかりませんでした。取り違えを避けるため、ここからは印を付けられません。${REOPEN}`;
    case "ambiguous":
      return `同じ発言と返答の組が会話の中に複数あり、どれがこの返答かを確かめられません。取り違えを避けるため、ここからは印を付けられません。${REOPEN}`;
    case "too-deep":
      return `会話が長く、この返答を確かめきれませんでした。取り違えを避けるため、ここからは印を付けられません。${REOPEN}`;
    case "unreadable":
      return `会話を読めませんでした: ${reason.detail}`;
  }
}
