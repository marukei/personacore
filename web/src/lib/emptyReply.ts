/**
 * **空のまま終わった返答の判断**（作業単位 A-30 / ADR-0073 §決定3・4）。
 *
 * Issue の番号はここに書かない（3桁の番号は、色の走査 `tests/design-tokens.test.ts` が 16 進の色と読む）。
 *
 * **I/O を持たない。** 読む・送るのは会話の画面（`ChatView.svelte`）で、ここは
 * 「空か」「何を言うか」「会話のいちばん新しい返答はどれか」「送り直せるか・どこへ何を送るか」だけを決める。
 * 見張り番は `tests/empty-reply.test.ts`（配線は `chat-view-empty-reply.test.ts`）。
 */

import type { MessageView } from "./api";
import { continueSession } from "./chat";
import { stripThinking } from "./thinking";

/**
 * **画面が「応答が空でした。」を出す返答か。** 漏れた思考を剥がした後が、空か空白だけ。
 *
 * **`ChatView.svelte` の `replyBody` もこれを通す**（判定を1つにする —— 送り直しの釦は「応答が空でした。」を
 * 出している返答にだけ出す / ADR-0073 §決定3）。`trim()` に寄せた理由と、サーバの `ParseOutcome::Empty` との差は
 * `replyBody` の注記にある。
 */
export function isEmptyReply(raw: string): boolean {
  return stripThinking(raw).text.trim() === "";
}

/**
 * **返答の出どころの `empty_retries`**（ADR-0073 §決定2）。**0〜2 の整数のときだけ**採り、それ以外は分からない（`null`）。
 *
 * サーバは範囲の外の値を出どころごと `null` にして返す（ADR-0070 §決定5）が、この画面より新しい・古いサーバに備え、
 * ここでも確かめる（分からない回数を、分かった回数として言わない）。
 */
export function emptyRetriesOf(origin: { empty_retries?: unknown } | null | undefined): number | null {
  const value = origin?.empty_retries;
  return typeof value === "number" && Number.isInteger(value) && value >= 0 && value <= 2
    ? value
    : null;
}

/**
 * **空の返答に出す言葉**（ADR-0073 §決定4）。空だったこと・自動でやり直した回数（分かって 1 回以上のときだけ）・
 * この往復が次の回から相手に渡らないこと（空の往復は履歴から往復ごと落ちる）。
 */
export function emptyReplyLines(retries: number | null): string[] {
  const lines = ["応答が空でした。"];
  if (retries !== null && retries > 0) {
    lines.push(`自動で${String(retries)}回やり直しましたが、空のままでした。`);
  }
  lines.push("このやり取りは、次の回から相手に渡りません。");
  return lines;
}

/** 送り直しの釦の言葉。 */
export const RESEND_LABEL = "もう一度書いてもらう";

/** 送り先が違うので押せないことを言う一言。 */
export const RESEND_ELSEWHERE_LINE = "送り先がこの会話ではないので、送り直せません。";

/** **この画面で送った回のうち、いちばん新しい返答を決めるのに使う分。** */
export interface TurnReply {
  /** 画面の中で回を見分ける番号。 */
  key: number;
  /** **保存まで届いたか**（`[DONE]` まで届いた回 / `chat.ts` の `isPersisted`）。 */
  persisted: boolean;
  /** 届いた生出力。 */
  raw: string;
  /** 送った相手。 */
  character: string;
  /** 着地した会話（分からなければ `null`）。 */
  sessionId: number | null;
  /** 送った発言。 */
  userText: string;
}

/** 画面に出している過去のやり取り（古い順）。 */
export interface ShownHistory {
  sessionId: number;
  messages: readonly Pick<MessageView, "id" | "role" | "raw_content">[];
}

/** **会話のいちばん新しい返答**（どこに出ているか・どの会話か・その前の発言）。 */
export type LatestReply =
  | {
      kind: "turn";
      key: number;
      character: string;
      sessionId: number | null;
      userText: string;
      raw: string;
    }
  | {
      kind: "history";
      messageId: number;
      sessionId: number;
      /** **その返答の前の発言**（ページに無い・番号が続いていなければ `null`）。 */
      userText: string | null;
      raw: string;
    };

/**
 * **会話のいちばん新しい返答**（ADR-0073 §決定3）。
 *
 * * **この画面で保存まで届いた回があれば、その最後**（過去のやり取りより後に保存されている）。
 * * 無ければ、**過去のやり取りの最後の返答**。
 *
 * **保存されなかった回（受信中・中止・失敗）は数えない。** その回は会話に1行も書かれていないので、
 * 会話のいちばん新しい返答は、その手前の保存された回のままである。送り直しが上流の失敗で保存されなかったときに、
 * 釦が消えて打ち直しに戻らないようにする。
 *
 * 過去のやり取りの返答の前の発言は、**ページの中で直前にあり、番号が続いているときだけ**採る
 * （サーバは往復を1つの書き込みで続けて保存する —— `Store::append_turn`）。
 */
export function latestReply(
  turns: readonly TurnReply[],
  history: ShownHistory | null,
): LatestReply | null {
  const saved = turns.filter((turn) => turn.persisted);
  const last = saved[saved.length - 1];
  if (last !== undefined) {
    return {
      kind: "turn",
      key: last.key,
      character: last.character,
      sessionId: last.sessionId,
      userText: last.userText,
      raw: last.raw,
    };
  }
  if (history === null) {
    return null;
  }
  const reply = history.messages[history.messages.length - 1];
  if (reply === undefined || reply.role !== "assistant") {
    return null;
  }
  const before = history.messages[history.messages.length - 2];
  const userText =
    before !== undefined && before.role === "user" && before.id + 1 === reply.id
      ? before.raw_content
      : null;
  return {
    kind: "history",
    messageId: reply.id,
    sessionId: history.sessionId,
    userText,
    raw: reply.raw_content,
  };
}

/** **送り直しの判断に要る、画面のいまの状態。** */
export interface SendState {
  /** 選んでいる相手。 */
  handle: string | null;
  /** 固定した送り先（`aoi@<id>`）。 */
  pinned: string | null;
  /** 次の送信で新しい会話を始める。 */
  fresh: boolean;
  /** 受信中。 */
  inFlight: boolean;
  /** 送信を止めている理由（本文の面が載っていない / `bodyFace.ts`）。 */
  hold: string | null;
}

/** 送り直しの釦の状態。 */
export type Resend =
  /** 出さない。 */
  | { kind: "none" }
  /** 押せる。押したら `model` へ `text` を送る。 */
  | { kind: "ready"; model: string; text: string }
  /** 出すが押せない。 */
  | { kind: "blocked"; reason: "elsewhere" | "busy" | "hold" };

/**
 * **送り直しを出すか・押せるか・どこへ何を送るか**（ADR-0073 §決定3）。
 *
 * # 出さない
 *
 * いちばん新しい返答が無い・空でない・その会話が分からない（別のキャラクターの会話を名乗った回）・
 * その前の発言が分からない・いま選んでいる相手の返答でない。
 *
 * # 押せない
 *
 * 1. **送り先がその返答の会話と違う**（別の会話に固定している・「新しい会話」を選んでいる）。画面では、「新しい会話」を
 *    選ぶと回と過去が空になるので、ここまで来ない（釦が出ない）。固定が食い違う道は `chat-view-empty-reply.test.ts` の
 *    「送り先が別の会話に固定された後は…」。
 * 2. 受信中。
 * 3. 本文の面が載っていない。
 *
 * # 送り先
 *
 * **その返答の会話を番号で指す**（`aoi@<id>`）。固定していない（最新の会話の続き）ときに素の名前で送ると、
 * ほかの画面が別の会話に書いた後なら、そちらへ着地する。
 */
export function resendOf(latest: LatestReply | null, state: SendState): Resend {
  const handle = state.handle;
  if (latest === null || handle === null || !isEmptyReply(latest.raw)) {
    return { kind: "none" };
  }
  if (latest.kind === "turn" && latest.character !== handle) {
    return { kind: "none" };
  }
  const sessionId = latest.sessionId;
  const text = latest.userText;
  if (sessionId === null || text === null || text.trim() === "") {
    return { kind: "none" };
  }
  const model = continueSession(handle, sessionId);
  if (state.fresh || (state.pinned !== null && state.pinned !== model)) {
    return { kind: "blocked", reason: "elsewhere" };
  }
  if (state.inFlight) {
    return { kind: "blocked", reason: "busy" };
  }
  if (state.hold !== null) {
    return { kind: "blocked", reason: "hold" };
  }
  return { kind: "ready", model, text };
}
