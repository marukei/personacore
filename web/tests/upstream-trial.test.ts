/**
 * **短く試した結果を、利用者が読む文と表の行にする**（作業単位 A-19 = marukei/personacore#37 / `src/lib/upstreamTrial.ts`）。
 *
 * **期待値は直書き**（`upstreamTrial.ts` の定数から作らない —— 文面を緩める変異が、期待値も一緒に動かして緑になる）。
 *
 * # ⚠ フィクスチャは、取り違えが見える形にしてある
 *
 * * **main と sub のモデル名・上限は別の値**（取り違えると行の値が入れ替わって赤）。
 * * **none と low の会話は、返答・トークン数・時間が全部違う。**
 *
 * **jsdom は要らない**（DOM を触らない / 既定の `node` 環境で走る）。
 */

import { describe, expect, it } from "vitest";

import type { TrialRunView, TrialTurnView, TrialView } from "../src/lib/api";
import {
  CANDIDATE_GUIDANCE,
  STOPPED_NO_CANDIDATES,
  STOPPING_LINE,
  TRIAL_INTRO,
  armHeading,
  candidateRows,
  extractionLine,
  factRows,
  findingHead,
  findingTone,
  hasCandidate,
  keepsReading,
  phaseOf,
  progressLine,
  readTrial,
  replyText,
  runRow,
  stoppedLine,
  turnRow,
} from "../src/lib/upstreamTrial";

function turn(overrides: Partial<TrialTurnView> = {}): TrialTurnView {
  return {
    user: "こんにちは",
    reply: "「こんにちは」",
    failed: false,
    over_budget: false,
    empty: false,
    cut: false,
    leaked: false,
    completion_tokens: 120,
    first_char_ms: 850,
    turn_ms: 4200,
    ...overrides,
  };
}

function run(overrides: Partial<TrialRunView> = {}): TrialRunView {
  return { exchange: 2, user: "猫を飼っています", reply: "[]", failed: false, cut: false, found: true, ...overrides };
}

function trial(overrides: Partial<TrialView> = {}): TrialView {
  return {
    state: "finished",
    stopped_by: null,
    stage: "done",
    done: 14,
    total: 14,
    main: { model: "body-model.gguf", reasoning_effort: "low", response_tokens: 2048, context_tokens: 16384 },
    sub: { model: "background-model.gguf", response_tokens: 320 },
    conversation: [],
    extraction: { state: "tested", untested_because: null, runs: [] },
    findings: [],
    candidates: { response_tokens: null, reasoning_effort: null },
    ...overrides,
  };
}

describe("応答を読む", () => {
  it("`trial: null` は「まだ試していない」", () => {
    expect(readTrial({ trial: null })).toEqual({ kind: "none" });
  });

  it("試験があれば、その試験", () => {
    const view = trial();
    expect(readTrial({ trial: view })).toEqual({ kind: "trial", trial: view });
  });

  /** **対照: 要素が揃っていれば読める**（下の「要素が null」の腕が、要素のある形そのものを拒んでいないこと）。 */
  it("要素の揃った試験は読める", () => {
    const view = trial({
      conversation: [{ reasoning_effort: "none", turns: [turn()] }],
      extraction: { state: "tested", untested_because: null, runs: [run()] },
      findings: [{ kind: "nothing_found", message: "x" }],
    });
    expect(readTrial({ trial: view })).toEqual({ kind: "trial", trial: view });
  });

  /** **欄が欠けた応答を、結果として描かない**（描くと `$derived` の中で `TypeError` になり、画面が固まる）。 */
  it.each([
    ["`trial` が無い", { main: {}, sub: {} }],
    ["本文でない", "not json"],
    ["`null`", null],
    ["会話が配列でない", { trial: { ...trial(), conversation: null } }],
    ["抽出の回が配列でない", { trial: { ...trial(), extraction: { state: "tested", untested_because: null } } }],
    ["分かったことが配列でない", { trial: { ...trial(), findings: {} } }],
    ["状態が文字列でない", { trial: { ...trial(), state: 3 } }],
    ["モデルが無い", { trial: { ...trial(), main: null } }],
    ["候補が無い", { trial: { ...trial(), candidates: undefined } }],
    ["往復が配列でない", { trial: { ...trial(), conversation: [{ reasoning_effort: "none", turns: "x" }] } }],
    ["段が文字列でない", { trial: { ...trial(), stage: 3 } }],
    ["sub が無い", { trial: { ...trial(), sub: undefined } }],
    ["抽出が null", { trial: { ...trial(), extraction: null } }],
    // **要素の1つが `null` でも、画面全体が投げる**（要素の欄を読むので）。入れ物だけでなく要素も見る。
    ["会話の要素が null", { trial: { ...trial(), conversation: [null] } }],
    ["往復の要素が null", { trial: { ...trial(), conversation: [{ reasoning_effort: "none", turns: [turn(), null] }] } }],
    [
      "抽出の回の要素が null",
      { trial: { ...trial(), extraction: { state: "tested", untested_because: null, runs: [run(), null] } } },
    ],
    ["分かったことの要素が null", { trial: { ...trial(), findings: [{ kind: "nothing_found", message: "x" }, null] } }],
  ])("%s → 読めない", (_name, raw) => {
    expect(readTrial(raw)).toEqual({ kind: "unreadable" });
  });
});

describe("状態", () => {
  it.each([
    ["running", "running"],
    ["finished", "finished"],
    ["stopped", "stopped"],
    ["paused", "unknown"],
  ])("`%s` → %s", (state, phase) => {
    expect(phaseOf(trial({ state }))).toBe(phase);
  });

  /** **読み直し続けるのは走っている間だけ**（知らない状態では読み直さない —— 終わる見込みが分からない）。 */
  it("読み直し続けるのは `running` のときだけ", () => {
    expect(keepsReading(trial({ state: "running" }))).toBe(true);
    expect(keepsReading(trial({ state: "finished" }))).toBe(false);
    expect(keepsReading(trial({ state: "stopped" }))).toBe(false);
    expect(keepsReading(trial({ state: "paused" }))).toBe(false);
    expect(keepsReading(null)).toBe(false);
  });

  it("走っている間は、いまの段と終わった数を言う", () => {
    expect(progressLine(trial({ state: "running", stage: "conversation", done: 3, total: 14 }))).toBe(
      "試しています（いま: 会話）。14 回のうち 3 回が終わりました。",
    );
    expect(progressLine(trial({ state: "running", stage: "extraction", done: 9, total: 14 }))).toBe(
      "試しています（いま: 記憶の抽出）。14 回のうち 9 回が終わりました。",
    );
  });

  /** **知らない段の綴りは、そのまま見せる**（固まらない・黙って別の段と言わない）。 */
  it("知らない段は、綴りのまま", () => {
    expect(progressLine(trial({ state: "running", stage: "warmup", done: 0, total: 20 }))).toBe(
      "試しています（いま: warmup）。20 回のうち 0 回が終わりました。",
    );
  });
});

describe("止めた理由", () => {
  /** **5つとも別の文**（取り違えると赤）。 */
  it("5つの理由に、それぞれの文がある", () => {
    expect(
      ["reply", "switch", "requested", "shutdown", "interrupted"].map((reason) => stoppedLine(reason)),
    ).toEqual([
      "会話の発言が届いたので、会話を先に通すために試験を止めました。",
      "上流を切り替え始めたので、試験を止めました。",
      "「止める」を押したので、試験を止めました。",
      "personacore を止めたので、試験も止まりました。",
      "試験が、予期しない理由で途中で止まりました。もう一度試してください。",
    ]);
  });

  it("知らない理由は綴りのまま、理由が無ければ止めたことだけ", () => {
    expect(stoppedLine("timeout")).toBe("試験を止めました（理由: timeout）。");
    expect(stoppedLine(null)).toBe("試験を止めました。");
  });

  /**
   * **止めている間の一言**（サーバは送っている依頼の終わりを待たず、依頼ごと打ち切る —— `src/server/trial/gate.rs` の
   * `abort`）。「終わるまで待つ」と言わない。
   */
  it("止めている間は、止めているとだけ言う", () => {
    expect(STOPPING_LINE).toBe("止めています…");
  });

  it("止めた試験に候補が無いのは、最後まで走っていないから", () => {
    expect(STOPPED_NO_CANDIDATES).toBe(
      "最後まで試していないので、分かったことと値の候補は出していません。止めるまでの結果だけを残しています。",
    );
  });
});

describe("何で測ったか", () => {
  it("main と sub のモデル名と上限を、それぞれの行に言う", () => {
    expect(factRows(trial())).toEqual([
      ["会話の返答を作るモデル（main）", "body-model.gguf"],
      ["記憶の抽出をするモデル（sub）", "background-model.gguf"],
      ["プロファイルに書いた思考の量", "low"],
      ["会話の返答の上限", "2048 トークン"],
      ["記憶の抽出の応答の上限", "320 トークン"],
      ["コンテキスト長", "16384 トークン"],
    ]);
  });

  it("書いていない思考の量と、分からないコンテキスト長は、そう言う", () => {
    const rows = factRows(
      trial({ main: { model: "m", reasoning_effort: null, response_tokens: 1024, context_tokens: null } }),
    );
    // **試験は none と low の両方を送る**ので「none で送った」とは言わない。書かなければ none と同じ扱い。
    expect(rows[2]).toEqual(["プロファイルに書いた思考の量", "書いていない（none と同じ扱い）"]);
    expect(rows[5]).toEqual(["コンテキスト長", "分からない"]);
  });
});

describe("会話の往復", () => {
  it("思考の量ごとの見出し", () => {
    expect(armHeading("none")).toBe("思考の量が none の会話");
    expect(armHeading("low")).toBe("思考の量が low の会話");
  });

  it("何も起きなかった往復", () => {
    expect(turnRow(turn(), 0)).toEqual(["1", "こんにちは", "なし", "120", "0.9 秒", "4.2 秒"]);
  });

  /** **起きたことは全部並べる**（1つの往復で2つ起きることがある）。 */
  it("起きたことを並べ、数と時間が無ければそう言う", () => {
    expect(
      turnRow(turn({ cut: true, leaked: true, completion_tokens: null, first_char_ms: null, turn_ms: 61_250 }), 2),
    ).toEqual(["3", "こんにちは", "返答の上限に達して途中で切れた・返答に思考が混ざった", "上流が返さなかった", "文字が届かなかった", "61.3 秒"]);
    expect(turnRow(turn({ failed: true }), 1)[2]).toBe("依頼が失敗した");
    expect(turnRow(turn({ empty: true }), 1)[2]).toBe("空の返答");
  });

  /** **送れなかった往復は上流に送っていない**ので、数と時間の3列を値として見せない（「—」）。 */
  it("送れなかった往復は、数と時間を「—」にする", () => {
    expect(turnRow(turn({ over_budget: true, completion_tokens: null, first_char_ms: null, turn_ms: 3 }), 1)).toEqual([
      "2",
      "こんにちは",
      "送れなかった（コンテキスト長に収まらない）",
      "—",
      "—",
      "—",
    ]);
  });

  it("空の返答は、空だったと言う（そのほかは本文のまま）", () => {
    expect(replyText("")).toBe("（返答は空でした）");
    expect(replyText("<b>そのまま</b>")).toBe("<b>そのまま</b>");
  });
});

describe("記憶の抽出", () => {
  it("回ごとの結果", () => {
    expect(runRow(run(), 0)).toEqual(["1", "2 つ目", "猫を飼っています", "話した事実を拾えた"]);
    expect(runRow(run({ found: false }), 1)[3]).toBe("話した事実を拾えなかった");
    expect(runRow(run({ cut: true, found: false }), 2)[3]).toBe("応答の上限に達して途中で切れた・話した事実を拾えなかった");
    expect(runRow(run({ failed: true, found: false }), 3)[3]).toBe("依頼が失敗した");
  });

  /**
   * **走っている・止めた試験の抽出の一言**（`[試験の状態, 抽出, 送った回の数, 一言]`）。
   *
   * **1回も送っていないのに「そこでやめました」と言わない**（送った回があるときだけ「やめた」）。
   * **止めた試験の `pending` は、始める前に止まったと言う**（「まだ始めていない」は、これから始まるように読める）。
   */
  it.each([
    ["running", { state: "pending", untested_because: null }, 0, "記憶の抽出は、まだ始めていません。"],
    ["stopped", { state: "pending", untested_because: null }, 0, "記憶の抽出を始める前に、試験が止まりました。"],
    ["running", { state: "running", untested_because: null }, 2, "記憶の抽出を試しています。"],
    ["stopped", { state: "running", untested_because: null }, 2, "記憶の抽出を試している途中で、試験が止まりました。"],
    ["finished", { state: "tested", untested_because: null }, 6, "記憶の抽出の依頼を、全部の回で送りました。"],
    [
      "running",
      { state: "untested", untested_because: "unavailable" },
      0,
      "記憶の抽出をする上流（sub）が答えられる状態ではなかったので、記憶の抽出は試していません。",
    ],
    [
      "running",
      { state: "untested", untested_because: "over_window" },
      0,
      "記憶の抽出の依頼がコンテキスト長に収まらなかったので、記憶の抽出は試していません。",
    ],
    [
      "running",
      { state: "untested", untested_because: "over_window" },
      3,
      "記憶の抽出の依頼がコンテキスト長に収まらなかったので、そこでやめました。",
    ],
    [
      "running",
      { state: "untested", untested_because: "failed" },
      0,
      "記憶の抽出の依頼が失敗したので、記憶の抽出は試していません。",
    ],
    ["running", { state: "untested", untested_because: "failed" }, 2, "記憶の抽出の依頼が失敗したので、そこでやめました。"],
    ["running", { state: "untested", untested_because: null }, 0, "記憶の抽出は、最後まで試せませんでした。"],
    [
      "running",
      { state: "untested", untested_because: "later" },
      0,
      "記憶の抽出は、最後まで試せませんでした（理由: later）。",
    ],
    ["running", { state: "queued", untested_because: null }, 0, "記憶の抽出の状態: queued"],
  ] as const)("%s / %o / 送った回 %i", (state, extraction, sent, line) => {
    const runs = Array.from({ length: sent }, (_, index) => run({ exchange: index + 1 }));
    expect(extractionLine({ ...extraction, runs }, phaseOf(trial({ state })))).toBe(line);
  });

  /**
   * **終わった試験では短く言う** —— 理由はサーバが分かったこと（`memory_untested`）で言うので、二重に言わない。
   * 理由ごとに長い文へ分けない（どの理由でも同じ一言）。
   */
  it.each(["unavailable", "over_window", "failed", null, "later"])("終わった試験の抽出を試せなかった理由 %s", (reason) => {
    expect(
      extractionLine({ state: "untested", untested_because: reason, runs: [run()] }, phaseOf(trial({ state: "finished" }))),
    ).toBe("記憶の抽出は、最後まで試せませんでした。理由は「分かったこと」にあります。");
  });
});

describe("分かったことと候補", () => {
  /** **見た目を色だけに頼らない** —— 「問題なし」と「気をつけること」は文字で分ける。知らない種類は気をつける側。 */
  it("問題なしとそれ以外を、文字でも分ける", () => {
    expect([findingHead("nothing_found"), findingTone("nothing_found")]).toEqual(["問題なし", "clear"]);
    expect([findingHead("memory_at_risk"), findingTone("memory_at_risk")]).toEqual(["気をつけること", "trouble"]);
    expect([findingHead("later_kind"), findingTone("later_kind")]).toEqual(["気をつけること", "trouble"]);
  });

  /**
   * **候補は、案内する先のフォームの言い方で言う**（面は「本文生成」、欄は「返答の上限」「思考」、思考は2択の文面）。
   * **JSON の綴りは括弧で残す**（サーバの「分かったこと」の文は JSON の綴りで言うので、突き合わせられるように）。
   */
  it("候補は、フォームの欄の名前と、そこで選ぶものの名前で言う", () => {
    expect(candidateRows({ response_tokens: 4096, reasoning_effort: "none" })).toEqual([
      ["「本文生成」の返答の上限（response_tokens）", "4096"],
      ["「本文生成」の思考（reasoning_effort）", "「切る（既定）」を選ぶ（\"none\"）"],
    ]);
    expect(candidateRows({ response_tokens: null, reasoning_effort: "low" })).toEqual([
      ["「本文生成」の返答の上限（response_tokens）", "候補なし"],
      ["「本文生成」の思考（reasoning_effort）", "「入れる（low）」を選ぶ（\"low\"）"],
    ]);
    // **フォームに無い綴り**（後の版）は、フォームでは選べないと言い、綴りは残す。
    expect(candidateRows({ response_tokens: 8192, reasoning_effort: "medium" })).toEqual([
      ["「本文生成」の返答の上限（response_tokens）", "8192"],
      ["「本文生成」の思考（reasoning_effort）", "フォームの選択肢に無い値です（\"medium\"）"],
    ]);
    expect(candidateRows({ response_tokens: null, reasoning_effort: null })).toEqual([
      ["「本文生成」の返答の上限（response_tokens）", "候補なし"],
      ["「本文生成」の思考（reasoning_effort）", "候補なし"],
    ]);
  });

  it("候補が1つでもあるか", () => {
    expect(hasCandidate({ response_tokens: null, reasoning_effort: null })).toBe(false);
    expect(hasCandidate({ response_tokens: 4096, reasoning_effort: null })).toBe(true);
    expect(hasCandidate({ response_tokens: null, reasoning_effort: "none" })).toBe(true);
  });

  /**
   * **書くのは利用者で、書く場所はこの画面の下** —— 節の見出しは `UpstreamProfiles.svelte` の `h2` と同じ綴り。
   * **保存しただけでは効かず、「切り替え直す」で効き、そのとき試験の結果が消える**ことまで言う。
   */
  it("候補を書く場所と、効かせ方と、そのとき結果が消えることを案内する", () => {
    expect(CANDIDATE_GUIDANCE).toBe(
      "この画面はプロファイルに値を書きません。書くときは、下の「upstreams.json に書いたプロファイル」で、いま選んでいるプロファイルの「直す」から書いてください。保存したら、同じプロファイルの「切り替え直す」を押すと効きます。押すと、この試験の結果は消えます。",
    );
  });
});

describe("始める前の説明", () => {
  it("作り物の会話・読まないもの・時間・会話で止まること・分からないことを言う", () => {
    const said = TRIAL_INTRO.join("");
    for (const part of [
      "作り物の会話",
      "あなたのキャラクター・会話・記憶は読みません",
      "数分かかります",
      "会話を送ると、会話を先に通すために試験は止まります",
      "長い会話で起きる問題は分かりません",
    ]) {
      expect(said).toContain(part);
    }
  });
});
