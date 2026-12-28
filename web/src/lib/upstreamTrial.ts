/**
 * **上流を短く試した結果を、利用者が読む文と表の行にする**（作業単位 A-19 = marukei/personacore#37）。
 *
 * 判断（どの状態か・読み直し続けるか・何と言うか）はここが持ち、`UpstreamTrial.svelte` は読む・送る・描くだけ。
 * **I/O を持たない。** 見張り番は `tests/upstream-trial.test.ts`（文と行）と `tests/upstream-trial-view.test.ts`（画面）。
 *
 * 仕様の権威は ADR-0074（上流を短く試す）。口の形は `src/server/trial/view.rs`（写しは `api.ts`）。
 *
 * # 書いたこと・書かなかったこと
 *
 * * **`findings[].message` はサーバの文のまま出す**（ここで言い換えない）。ここが持つのは、その前に付ける
 *   「問題なし」「気をつけること」の見出しだけ —— **見た目を色だけに頼らない**ため。
 * * **値の候補は文字で示すだけ。** 写すボタンも自動入力も作らない（書くのは利用者 / ADR-0074 §決定3）。
 * * **知らない綴りは綴りのまま見せる**（後の版の `stopped_by` / `stage` / `state` …）。黙って別の綴りと読まない。
 * * **利用者に内輪の言葉（面・段・漏れ・ADR の番号）を見せない。** 値の候補は、案内する先のフォームの言い方
 *   （「本文生成」の「返答の上限」「思考」）で言い、JSON の綴り（`response_tokens` / `reasoning_effort`）を括弧で添える。
 */

import type { TrialCandidatesView, TrialExtractionView, TrialRunView, TrialTurnView, TrialView } from "./api";
import { THINKING_LABEL, faceLabel, fieldLabel, thinkingLabel } from "./upstreamProfiles";

/** 節の見出し。 */
export const TRIAL_HEADING = "上流を短く試す";

/** 始めるボタン。 */
export const START_LABEL = "短く試す";

/** 止めるボタン。 */
export const STOP_LABEL = "止める";

/**
 * **始める前に言うこと**（ADR-0074 §決定1・2・4・5 と「守れないもの」）。段落ごと。
 *
 * 作り物の会話で試すこと・利用者のものを読まないこと・数分かかること・会話を送ると止まること・
 * 画面を離れても続くこと・長い会話のことは分からないこと・プロファイルを書き換えないこと。
 */
export const TRIAL_INTRO: readonly string[] = [
  "いま選んでいる上流に、この試験のために用意した作り物の会話を送って、返答と記憶の抽出を短く試します。あなたのキャラクター・会話・記憶は読みません。",
  "数分かかります。試している間に会話を送ると、会話を先に通すために試験は止まります。この画面を離れても試験は続き、戻ってくると途中経過が見えます。",
  "4往復だけの試験なので、長い会話で起きる問題は分かりません。値の候補が出ても、プロファイルは書き換えません。",
];

/** 始める依頼の応答を待っている間。 */
export const STARTING_LINE = "始めています…";

/**
 * **止める依頼の応答を待っている間**（`DELETE /admin/upstream/trial`）。
 *
 * サーバは、いま送っている依頼の終わりを待たず、**依頼ごと打ち切って**から、そこまでの結果を返す
 * （`src/server/trial/gate.rs` の `abort`）。だから「終わるまで待つ」とは言わない。
 */
export const STOPPING_LINE = "止めています…";

/** 開いたときの最初の読み。 */
export const LOADING_LINE = "前の試験の結果を読み込み中…";

/** 走っている間、まだ候補を出さないこと（ADR-0074 §決定3「候補は最後まで走った試験からだけ出す」）。 */
export const RUNNING_NO_CANDIDATES = "分かったことと値の候補は、最後まで試し終えてから出します。";

/** **止めた試験に候補が無い理由**（最後まで走っていないから / ADR-0074 §決定3）。 */
export const STOPPED_NO_CANDIDATES =
  "最後まで試していないので、分かったことと値の候補は出していません。止めるまでの結果だけを残しています。";

/**
 * **見えていた結果が、読み直したら無くなっていたこと**（サーバは上流に触る差し替えで結果を捨て、再起動でも消える /
 * ADR-0074 §決定6）。どちらだったかは画面から分からないので、2つとも言う。
 */
export const DISCARDED_LINE =
  "前の試験の結果は消えました。上流を切り替えたときと、personacore を起動し直したときに消えます。";

/** 時間の欄は目安（ADR-0035 / ADR-0074 §決定3 —— 値の候補にも合否にも使わない）。 */
export const TIMES_NOTE = "時間は目安です。同じ上流でも、パソコンがほかの処理で忙しいと長くなります。";

/**
 * **候補を書く場所と、効かせ方**（書くのは利用者 / ADR-0074 §決定3）。**候補が1つも無いときは出さない**（[`hasCandidate`]）。
 *
 * 節の名前は `UpstreamProfiles.svelte` の `h2` と同じ綴り、「直す」「切り替え直す」はその節の、いま選んでいる
 * プロファイルのボタン（`upstreamStatus.ts` の鍵の帯も同じ言い方をする）。**保存しただけでは動いている上流に効かず**
 * （`upstreamProfiles.ts` の `SAMPLING_APPLY_NOTE`）、**切り替え直すとサーバはこの試験の結果を捨てる**（ADR-0074 §決定6）ので、
 * 両方を言う。**綴りを変えたら、案内だけが黙って嘘になる** —— 見張り番は `tests/upstream-panel-trial.test.ts` の
 * 「候補を書く場所として名指す節とボタンが、同じ画面に在る」。
 */
export const CANDIDATE_GUIDANCE =
  "この画面はプロファイルに値を書きません。書くときは、下の「upstreams.json に書いたプロファイル」で、いま選んでいるプロファイルの「直す」から書いてください。保存したら、同じプロファイルの「切り替え直す」を押すと効きます。押すと、この試験の結果は消えます。";

/** 断られたとき（409 等。サーバの文をそのまま後ろに付ける）。 */
export function refusalLine(message: string): string {
  return `短く試せませんでした: ${message}`;
}

/** 止める依頼が失敗したとき。 */
export function stopFailureLine(message: string): string {
  return `止められませんでした: ${message}`;
}

/** 走っている間の読み直しが失敗したとき（**諦めない** —— 読み直しは続ける）。 */
export function pollFailureLine(message: string): string {
  return `途中経過を読めませんでした: ${message}。読み直しを続けます。`;
}

/** 開いたときの読みが失敗したとき。 */
export function loadFailureLine(message: string): string {
  return `前の試験の結果を読めませんでした: ${message}`;
}

/** 応答の形が読めなかったとき（[`loadFailureLine`] / [`pollFailureLine`] の後ろに付ける）。 */
export const UNREADABLE_DETAIL = "応答の形を読めませんでした";

// ----------------------------------------------------------------------
// 応答を読む
// ----------------------------------------------------------------------

/** 応答を読んだ結果。 */
export type TrialRead = { kind: "none" } | { kind: "trial"; trial: TrialView } | { kind: "unreadable" };

function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

/** **配列で、要素が全部オブジェクトか。** */
function objects(value: unknown): boolean {
  return Array.isArray(value) && value.every((element) => isObject(element));
}

/**
 * **応答を読む。欄が欠けていれば「読めない」**（`api.ts` は形を検証しない）。
 *
 * **描く側が触る入れ物（配列・入れ子）と、配列の要素がオブジェクトであることを見る** —— 欠けたまま描くと
 * `TypeError` で画面が固まる（要素の1つが `null` でも、その欄を読んだところで投げる）。
 * 欄名そのものの一致は `tests/api-fields.test.ts` が `trial/view.rs` と突き合わせる。
 */
export function readTrial(raw: unknown): TrialRead {
  if (!isObject(raw) || !("trial" in raw)) {
    return { kind: "unreadable" };
  }
  const found = raw["trial"];
  if (found === null) {
    return { kind: "none" };
  }
  if (!isObject(found)) {
    return { kind: "unreadable" };
  }
  const { state, stage, main, sub, conversation, extraction, findings, candidates } = found;
  const readable =
    typeof state === "string" &&
    typeof stage === "string" &&
    isObject(main) &&
    isObject(sub) &&
    Array.isArray(conversation) &&
    conversation.every((arm) => isObject(arm) && objects(arm["turns"])) &&
    isObject(extraction) &&
    objects(extraction["runs"]) &&
    objects(findings) &&
    isObject(candidates);
  return readable ? { kind: "trial", trial: found as unknown as TrialView } : { kind: "unreadable" };
}

// ----------------------------------------------------------------------
// 状態
// ----------------------------------------------------------------------

/** 試験の状態（知らない綴りは `unknown`）。 */
export type TrialPhase = "running" | "finished" | "stopped" | "unknown";

export function phaseOf(trial: TrialView): TrialPhase {
  switch (trial.state) {
    case "running":
      return "running";
    case "finished":
      return "finished";
    case "stopped":
      return "stopped";
    default:
      return "unknown";
  }
}

/**
 * **読み直し続けるか**（走っている間だけ）。
 *
 * **知らない状態では読み直さない** —— 終わる見込みが分からないものを、上限なく読み続けない。
 * 画面は綴りのまま見せる（[`unknownStateLine`]）。
 */
export function keepsReading(trial: TrialView | null): boolean {
  return trial !== null && phaseOf(trial) === "running";
}

/** 知らない状態のとき。 */
export function unknownStateLine(state: string): string {
  return `この画面が知らない試験の状態です（${state}）。`;
}

/** いまの段の名前（知らない綴りはそのまま）。 */
export function stageLabel(stage: string): string {
  switch (stage) {
    case "conversation":
      return "会話";
    case "extraction":
      return "記憶の抽出";
    case "done":
      return "終わり";
    default:
      return stage;
  }
}

/** **走っている間の一言**（いまの段と、終わった数 / 全部の数 / ADR-0074 §決定5）。 */
export function progressLine(trial: TrialView): string {
  return `試しています（いま: ${stageLabel(trial.stage)}）。${trial.total} 回のうち ${trial.done} 回が終わりました。`;
}

/** 最後まで試し終えたとき。 */
export const FINISHED_LINE = "試し終えました。";

/** **止めた理由**（`stopped_by` の5つ / ADR-0074 §決定4。知らない綴りはそのまま）。 */
export function stoppedLine(stoppedBy: string | null): string {
  switch (stoppedBy) {
    case "reply":
      return "会話の発言が届いたので、会話を先に通すために試験を止めました。";
    case "switch":
      return "上流を切り替え始めたので、試験を止めました。";
    case "requested":
      return "「止める」を押したので、試験を止めました。";
    case "shutdown":
      return "personacore を止めたので、試験も止まりました。";
    case "interrupted":
      return "試験が、予期しない理由で途中で止まりました。もう一度試してください。";
    case null:
      return "試験を止めました。";
    default:
      return `試験を止めました（理由: ${stoppedBy}）。`;
  }
}

// ----------------------------------------------------------------------
// 何で測ったか
// ----------------------------------------------------------------------

function tokens(count: number): string {
  return `${count} トークン`;
}

/**
 * **何で測ったか**（ADR-0074 §決定6 —— どのモデル名と思考の量で測ったか）。`[見出し, 値]` の行。
 *
 * **`null` は値と同じ見え方にしない**（書いていない思考の量・分からないコンテキスト長）。
 */
export function factRows(trial: TrialView): [string, string][] {
  return [
    ["会話の返答を作るモデル（main）", trial.main.model],
    ["記憶の抽出をするモデル（sub）", trial.sub.model],
    // **試験は none と low の両方を送る**ので「none で送った」とは言わない（書かなければ none と同じ扱い / ADR-0060）。
    ["プロファイルに書いた思考の量", trial.main.reasoning_effort ?? "書いていない（none と同じ扱い）"],
    ["会話の返答の上限", tokens(trial.main.response_tokens)],
    ["記憶の抽出の応答の上限", tokens(trial.sub.response_tokens)],
    ["コンテキスト長", trial.main.context_tokens === null ? "分からない" : tokens(trial.main.context_tokens)],
  ];
}

// ----------------------------------------------------------------------
// 会話
// ----------------------------------------------------------------------

/** 思考の量ごとの会話の見出し（綴りは利用者がプロファイルに書く値のまま）。 */
export function armHeading(effort: string): string {
  return `思考の量が ${effort} の会話`;
}

/** 往復の表の見出し。 */
export const TURN_COLUMNS: readonly string[] = [
  "往復",
  "発言",
  "起きたこと",
  "生成したトークン数",
  "最初の文字まで（目安）",
  "1往復（目安）",
];

/** ミリ秒を「n.n 秒」に（小数1桁。四捨五入は整数の上で行う —— `toFixed` は 0.85 を 0.8 にする）。 */
function seconds(ms: number): string {
  return `${(Math.round(ms / 100) / 10).toFixed(1)} 秒`;
}

/** **その往復で起きたこと**（全部並べる。何も無ければ「なし」）。 */
export function turnEvents(turn: TrialTurnView): string {
  const happened: string[] = [];
  if (turn.failed) {
    happened.push("依頼が失敗した");
  }
  if (turn.over_budget) {
    happened.push("送れなかった（コンテキスト長に収まらない）");
  }
  if (turn.empty) {
    happened.push("空の返答");
  }
  if (turn.cut) {
    happened.push("返答の上限に達して途中で切れた");
  }
  if (turn.leaked) {
    happened.push("返答に思考が混ざった");
  }
  return happened.length === 0 ? "なし" : happened.join("・");
}

/** **送れなかった往復の、数と時間の欄**（上流に送っていないので、値として見せない）。 */
const NOT_SENT = "—";

/** 往復の表の1行（`index` は 0 から）。 */
export function turnRow(turn: TrialTurnView, index: number): string[] {
  if (turn.over_budget) {
    return [String(index + 1), turn.user, turnEvents(turn), NOT_SENT, NOT_SENT, NOT_SENT];
  }
  return [
    String(index + 1),
    turn.user,
    turnEvents(turn),
    turn.completion_tokens === null ? "上流が返さなかった" : String(turn.completion_tokens),
    turn.first_char_ms === null ? "文字が届かなかった" : seconds(turn.first_char_ms),
    seconds(turn.turn_ms),
  ];
}

/**
 * **返答の本文として出す文字**（空なら、空だったと言う）。
 *
 * **返答は信頼できない入力**なので、描く側は `{@html}` を使わず文字として出す（`UpstreamTrial.svelte`）。
 */
export function replyText(reply: string): string {
  return reply === "" ? "（返答は空でした）" : reply;
}

// ----------------------------------------------------------------------
// 記憶の抽出
// ----------------------------------------------------------------------

/** 抽出の表の見出し。 */
export const RUN_COLUMNS: readonly string[] = ["回", "どの往復から", "発言", "結果"];

/** 抽出の1回の結果。 */
function runResult(run: TrialRunView): string {
  if (run.failed) {
    return "依頼が失敗した";
  }
  const parts: string[] = [];
  if (run.cut) {
    parts.push("応答の上限に達して途中で切れた");
  }
  parts.push(run.found ? "話した事実を拾えた" : "話した事実を拾えなかった");
  return parts.join("・");
}

/** 抽出の表の1行（`index` は 0 から）。 */
export function runRow(run: TrialRunView, index: number): string[] {
  return [String(index + 1), `${run.exchange} つ目`, run.user, runResult(run)];
}

/**
 * **抽出の段の一言**（試せなかったときは理由ごと / ADR-0074 §決定3）。`phase` は試験の状態（[`phaseOf`]）。
 *
 * * **終わった試験で試せなかったときは短く言う** —— 理由はサーバが分かったこと（`memory_untested`）の文で言うので、
 *   ここで二重に言わない（終わった試験は、試せなかった抽出を必ず分かったことに載せる / `trial/suggest.rs`）。
 * * **1回も送っていないのに「そこでやめました」と言わない**（送った回があるときだけ「やめた」）。
 * * **止めた試験の `pending` / `running` は、試験が止まったと言う**（「まだ始めていない」は、これから始まるように読める）。
 */
export function extractionLine(extraction: TrialExtractionView, phase: TrialPhase): string {
  switch (extraction.state) {
    case "pending":
      return phase === "stopped" ? "記憶の抽出を始める前に、試験が止まりました。" : "記憶の抽出は、まだ始めていません。";
    case "running":
      return phase === "stopped" ? "記憶の抽出を試している途中で、試験が止まりました。" : "記憶の抽出を試しています。";
    case "tested":
      return "記憶の抽出の依頼を、全部の回で送りました。";
    case "untested":
      return phase === "finished"
        ? "記憶の抽出は、最後まで試せませんでした。理由は「分かったこと」にあります。"
        : untestedLine(extraction);
    default:
      return `記憶の抽出の状態: ${extraction.state}`;
  }
}

/** 試せなかった理由ごとの一言（走っている・止めた試験の側 / [`extractionLine`]）。 */
function untestedLine(extraction: TrialExtractionView): string {
  // **送った回があるときだけ「そこでやめた」**。1回も送っていなければ「試していない」。
  const stoppedThere = extraction.runs.length > 0 ? "そこでやめました。" : "記憶の抽出は試していません。";
  switch (extraction.untested_because) {
    case "unavailable":
      return "記憶の抽出をする上流（sub）が答えられる状態ではなかったので、記憶の抽出は試していません。";
    case "over_window":
      return `記憶の抽出の依頼がコンテキスト長に収まらなかったので、${stoppedThere}`;
    case "failed":
      return `記憶の抽出の依頼が失敗したので、${stoppedThere}`;
    case null:
      return "記憶の抽出は、最後まで試せませんでした。";
    default:
      return `記憶の抽出は、最後まで試せませんでした（理由: ${extraction.untested_because}）。`;
  }
}

// ----------------------------------------------------------------------
// 分かったことと候補
// ----------------------------------------------------------------------

/** 分かったことの見た目の種類。 */
export type FindingTone = "clear" | "trouble";

/** **問題なしか**（知らない種類は気をつける側に倒す）。 */
export function findingTone(kind: string): FindingTone {
  return kind === "nothing_found" ? "clear" : "trouble";
}

/** **分かったことの前に付ける見出し**（見た目を色だけに頼らない）。 */
export function findingHead(kind: string): string {
  return findingTone(kind) === "clear" ? "問題なし" : "気をつけること";
}

/** **候補が1つでもあるか**（無ければ、書く場所の案内 [`CANDIDATE_GUIDANCE`] を出さない）。 */
export function hasCandidate(candidates: TrialCandidatesView): boolean {
  return candidates.response_tokens !== null || candidates.reasoning_effort !== null;
}

/** 候補が無い欄。 */
const NO_CANDIDATE = "候補なし";

/**
 * **思考の候補を、フォームで選ぶものの名前で**（2択の文面は `upstreamProfiles.ts` の [`thinkingLabel`]。写しを作らない）。
 * JSON の綴りは括弧で残す。**フォームに無い綴り**（後の版）は、選べないと言い、綴りは残す。
 */
function thinkingCandidate(effort: string): string {
  if (effort === "none" || effort === "low") {
    return `「${thinkingLabel(effort)}」を選ぶ（"${effort}"）`;
  }
  return `フォームの選択肢に無い値です（"${effort}"）`;
}

/**
 * **値の候補**（`[欄, 値]`）。**欄は、案内する先のフォーム（`UpstreamProfiles.svelte`）の言い方**で言う ——
 * 面は [`faceLabel`]、欄は [`fieldLabel`] / [`THINKING_LABEL`]（どれも `upstreamProfiles.ts` の定数・関数を使い回す）。
 * **JSON の綴りも括弧で残る**（サーバの分かったことの文は JSON の綴りで言うので、突き合わせられるように）。
 */
export function candidateRows(candidates: TrialCandidatesView): [string, string][] {
  const face = `「${faceLabel("main")}」の`;
  return [
    [
      // **返答の上限の見出しは、起こす面でも繋ぐ面でも同じ**（`fieldLabel` の `response_tokens`）。
      `${face}${fieldLabel("launch", "response_tokens")}`,
      candidates.response_tokens === null ? NO_CANDIDATE : String(candidates.response_tokens),
    ],
    [
      `${face}${THINKING_LABEL}`,
      candidates.reasoning_effort === null ? NO_CANDIDATE : thinkingCandidate(candidates.reasoning_effort),
    ],
  ];
}
