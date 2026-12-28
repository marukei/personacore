// @vitest-environment jsdom
/**
 * **「上流を短く試す」の節**（作業単位 A-19 = marukei/personacore#37 / `src/lib/UpstreamTrial.svelte`）。
 *
 * # ここで見るもの
 *
 * | 見るもの | どこ |
 * |---|---|
 * | 文と表の行（純粋関数） | `upstream-trial.test.ts` |
 * | **始める・止める・読み直す・断り・結果の見え方**（部品そのもの） | **ここ** |
 * | 上流モデルの画面に置いたこと・差し替えの後の読み直し（配線） | `upstream-panel-trial.test.ts` |
 *
 * # ⚠ フィクスチャは、取り違えが見える形にしてある
 *
 * * **main と sub のモデル名・上限は別の値。**
 * * **none と low の会話は、往復の数・返答・トークン数・時間が全部違う**（low は3往復にしてある）。
 * * **分かったことは2件**（並び順と文のままを見る）。
 *
 * **期待値は直書き**（`upstreamTrial.ts` の定数から作らない）。**ブラウザは起動しない**（jsdom だけ）。
 * 実の上流も起こさない（`fetch` の代役）。
 */

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import UpstreamTrial from "../src/lib/UpstreamTrial.svelte";
import type { TrialArmView, TrialReport, TrialRunView, TrialTurnView, TrialView } from "../src/lib/api";
import { reactiveProps } from "./support/reactive-props.svelte";

const TRIAL_PATH = "/admin/upstream/trial";

// ----------------------------------------------------------------------
// フィクスチャ
// ----------------------------------------------------------------------

function turn(user: string, reply: string, overrides: Partial<TrialTurnView> = {}): TrialTurnView {
  return {
    user,
    reply,
    failed: false,
    over_budget: false,
    empty: false,
    cut: false,
    leaked: false,
    completion_tokens: 100,
    first_char_ms: 1000,
    turn_ms: 5000,
    ...overrides,
  };
}

/** **none の会話**（4往復。2往復目は上限で切れた）。 */
const NONE_ARM: TrialArmView = {
  reasoning_effort: "none",
  turns: [
    turn("おはよう", "「おはようございます」と none が答えた", { completion_tokens: 111, first_char_ms: 1200, turn_ms: 4100 }),
    turn("今日の予定は", "none の2つ目の返答", { cut: true, completion_tokens: 512, first_char_ms: 900, turn_ms: 9300 }),
    turn("猫の話をしよう", "none の3つ目の返答", { completion_tokens: 133, first_char_ms: 1100, turn_ms: 4400 }),
    turn("また明日", "none の4つ目の返答", { completion_tokens: 144, first_char_ms: 1000, turn_ms: 3900 }),
  ],
};

/** **low の会話**（3往復で止めた形。3往復目は空の返答で、上流が数を返さなかった）。 */
const LOW_ARM: TrialArmView = {
  reasoning_effort: "low",
  turns: [
    turn("おはよう", "low の1つ目の返答", { completion_tokens: 222, first_char_ms: 2500, turn_ms: 7700 }),
    turn("今日の予定は", "<b>low の2つ目</b> の返答", { leaked: true, completion_tokens: 233, first_char_ms: 2600, turn_ms: 8800 }),
    turn("猫の話をしよう", "", { empty: true, completion_tokens: null, first_char_ms: null, turn_ms: 6000 }),
  ],
};

function run(index: number, overrides: Partial<TrialRunView> = {}): TrialRunView {
  return {
    exchange: Math.floor(index / 2) + 1,
    user: `抽出の発言 ${index + 1}`,
    reply: `抽出の応答 ${index + 1}`,
    failed: false,
    cut: false,
    found: true,
    ...overrides,
  };
}

const FINDING_ROOM = "返答が、いまの返答の上限（2048 トークン）で途中で切れました。サーバの文そのもの。";
const FINDING_MEMORY = "記憶の抽出が 6 回のうち 1 回、上限で途中で切れました。サーバの文そのもの。";

function trialView(overrides: Partial<TrialView> = {}): TrialView {
  return {
    state: "finished",
    stopped_by: null,
    stage: "done",
    done: 13,
    total: 14,
    main: { model: "body-model-for-trial.gguf", reasoning_effort: "low", response_tokens: 2048, context_tokens: 16384 },
    sub: { model: "background-model-for-trial.gguf", response_tokens: 320 },
    conversation: [NONE_ARM, LOW_ARM],
    extraction: {
      state: "tested",
      untested_because: null,
      runs: [0, 1, 2, 3, 4, 5].map((index) =>
        index === 2
          ? run(index, { cut: true, found: false, reply: '{"facts": ["<i>抽出の応答 3</i>"]}' })
          : index === 4
            ? run(index, { found: false })
            : run(index),
      ),
    },
    findings: [
      { kind: "response_tokens", message: FINDING_ROOM },
      { kind: "memory_at_risk", message: FINDING_MEMORY },
    ],
    candidates: { response_tokens: 4096, reasoning_effort: "none" },
    ...overrides,
  };
}

const FINISHED: TrialView = trialView();

function running(stage: string, done: number): TrialView {
  return trialView({
    state: "running",
    stage,
    done,
    conversation: [NONE_ARM],
    extraction: { state: "pending", untested_because: null, runs: [] },
    findings: [],
    candidates: { response_tokens: null, reasoning_effort: null },
  });
}

function stopped(stoppedBy: string): TrialView {
  return trialView({
    state: "stopped",
    stopped_by: stoppedBy,
    stage: "conversation",
    done: 7,
    conversation: [NONE_ARM, LOW_ARM],
    extraction: { state: "pending", untested_because: null, runs: [] },
    findings: [],
    candidates: { response_tokens: null, reasoning_effort: null },
  });
}

const REFUSED_MESSAGE = "会話の返答を作っています。返答が終わってから頼んでください";

// ----------------------------------------------------------------------
// fetch の代役
// ----------------------------------------------------------------------

interface Reply {
  status: number;
  body: unknown;
}

function ok(trial: TrialView | null): Reply {
  return { status: 200, body: { trial } satisfies TrialReport };
}

function refused(message: string): Reply {
  return { status: 409, body: { error: { message, type: "invalid_request_error", code: "upstream_trial_reply_in_progress" } } };
}

/** **待たせる応答**（`release` で返す）。 */
interface Held {
  promise: Promise<Reply>;
  release: (reply: Reply) => void;
}

function hold(): Held {
  let release: (reply: Reply) => void = () => undefined;
  const promise = new Promise<Reply>((resolve) => {
    release = resolve;
  });
  return { promise, release };
}

let sent: string[];
/** **`GET` のいまの答え**（台本が空のとき）。 */
let current: Reply;
/** **`GET` の台本**（先頭から使う。空なら `current`）。 */
let gets: (Reply | Held | "fail")[];
let posts: (Reply | Held)[];
let deletes: (Reply | Held | "fail")[];
let target: HTMLElement;
let views: ReturnType<typeof mount>[];

function settle(entry: Reply | Held | "fail"): Promise<Response> {
  if (entry === "fail") {
    return Promise.reject(new TypeError("failed to fetch"));
  }
  const reply = "release" in entry ? entry.promise : Promise.resolve(entry);
  return reply.then(
    (settled) =>
      ({
        ok: settled.status >= 200 && settled.status < 300,
        status: settled.status,
        text: () => Promise.resolve(JSON.stringify(settled.body)),
      }) as unknown as Response,
  );
}

function stubFetch(): void {
  vi.stubGlobal("fetch", (input: unknown, init?: RequestInit) => {
    const url = String(input);
    const method = init?.method ?? "GET";
    sent.push(`${method} ${url}`);
    if (url !== TRIAL_PATH) {
      return Promise.resolve({ ok: false, status: 404, text: () => Promise.resolve("not found") } as unknown as Response);
    }
    if (method === "GET") {
      return settle(gets.shift() ?? current);
    }
    if (method === "POST") {
      return settle(posts.shift() ?? ok(running("conversation", 0)));
    }
    return settle(deletes.shift() ?? current);
  });
}

function count(method: string): number {
  return sent.filter((line) => line === `${method} ${TRIAL_PATH}`).length;
}

// ----------------------------------------------------------------------
// 画面を読む道具
// ----------------------------------------------------------------------

function flat(element: Element | null | undefined): string {
  return (element?.textContent ?? "").replace(/\s+/gu, " ").trim();
}

function buttonsNamed(name: string): HTMLButtonElement[] {
  return [...target.querySelectorAll("button")].filter((button) => flat(button) === name);
}

function button(name: string): HTMLButtonElement {
  const found = buttonsNamed(name);
  expect(found, `「${name}」が1つだけあること`).toHaveLength(1);
  return found[0] as HTMLButtonElement;
}

/**
 * **そのボタンが押せるか**（`aria-disabled` を名乗らず、`disabled` でもない）。
 *
 * **2つのボタンはいつも並んでいる**（`UpstreamTrial.svelte` の「押す」）ので、「在るか」ではなく「押せるか」で見る。
 */
function pressable(name: string): boolean {
  const found = button(name);
  return found.getAttribute("aria-disabled") !== "true" && !found.disabled;
}

/** **節の中の、押せるもの・入力欄の名前**（並び順のまま）。 */
function controls(): string[] {
  return [...target.querySelectorAll("button, input, select, textarea, a")].map((found) => flat(found));
}

/** **告げる容れ物の中の段落**（いまの様子）。 */
function statusLines(): string[] {
  const region = target.querySelector('[role="status"][aria-label="試験の様子"]');
  expect(region, "試験の様子を告げる容れ物があること").not.toBeNull();
  return [...(region as Element).querySelectorAll("p")].map((line) => flat(line));
}

function alerts(): string[] {
  return [...target.querySelectorAll('[role="alert"]')].map((element) => flat(element));
}

/** **見出し（`h3`）の文面で塊を引く**（見出しの親）。無ければ `null`。 */
function block(heading: string): HTMLElement | null {
  const found = [...target.querySelectorAll("h3")].filter((h3) => flat(h3) === heading);
  expect(found.length, `見出し「${heading}」は高々1つ`).toBeLessThanOrEqual(1);
  return (found[0]?.parentElement as HTMLElement | undefined) ?? null;
}

function mustBlock(heading: string): HTMLElement {
  const found = block(heading);
  expect(found, `見出し「${heading}」の塊があること`).not.toBeNull();
  return found as HTMLElement;
}

/** 塊の中の表を、行ごとのセルの配列で（見出しの行を含む）。 */
function cells(container: HTMLElement): string[][] {
  const table = container.querySelector("table");
  expect(table, "表があること").not.toBeNull();
  return [...(table as HTMLTableElement).querySelectorAll("tr")].map((row) =>
    [...row.querySelectorAll("th, td")].map((cell) => flat(cell)),
  );
}

/** 塊の中の `[dt, dd]` の組。 */
function pairs(container: HTMLElement): string[][] {
  return [...container.querySelectorAll("dt")].map((dt) => [flat(dt), flat(dt.nextElementSibling)]);
}

/** 塊の中の、返答を読む `<details>` の `[summary, 本文]`。 */
function replies(container: HTMLElement): string[][] {
  return [...container.querySelectorAll("details")].map((details) => [
    flat(details.querySelector("summary")),
    [...details.querySelectorAll("p")].map((paragraph) => paragraph.textContent ?? "").join(" | "),
  ]);
}

function findings(): string[][] {
  const found = block("分かったこと");
  if (found === null) {
    return [];
  }
  return [...found.querySelectorAll("li")].map((item) => [flat(item.querySelector("strong")), flat(item.querySelector("span"))]);
}

async function open(props: { pollIntervalMs?: number; reloadKey?: number } = {}): Promise<ReturnType<typeof mount>> {
  const view = mount(UpstreamTrial, { target, props: { pollIntervalMs: 5, ...props } });
  views.push(view);
  await vi.waitFor(() => expect(count("GET")).toBeGreaterThanOrEqual(1));
  await vi.waitFor(() => expect(statusLines().join("")).not.toContain("読み込み中"));
  return view;
}

/** 少し待つ（読み直しの間隔の何倍か）。 */
async function pause(ms = 60): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, ms));
  flushSync();
}

beforeEach(() => {
  sent = [];
  current = ok(null);
  gets = [];
  posts = [];
  deletes = [];
  views = [];
  target = document.createElement("div");
  document.body.append(target);
  stubFetch();
});

afterEach(async () => {
  for (const view of views) {
    try {
      await unmount(view, { outro: false });
    } catch {
      // **既に外した部品**（画面を離れる測定）。
    }
  }
  vi.unstubAllGlobals();
  target.remove();
});

// ----------------------------------------------------------------------
// 測定
// ----------------------------------------------------------------------

describe("始める前", () => {
  it("何をするかを言い、押せるのは「短く試す」だけで、押すまで何も送らない", async () => {
    await open();
    const said = [...target.querySelectorAll("p.note")].map((note) => flat(note)).join("");
    expect(said).toContain("作り物の会話");
    expect(said).toContain("あなたのキャラクター・会話・記憶は読みません");
    expect(said).toContain("数分かかります");
    expect(said).toContain("会話を送ると、会話を先に通すために試験は止まります");
    expect(said).toContain("長い会話で起きる問題は分かりません");
    // **2つはいつも並び、「止める」は押せない**（走っていない）。
    expect(controls()).toEqual(["短く試す", "止める"]);
    expect([pressable("短く試す"), pressable("止める")]).toEqual([true, false]);
    // **走っていないときの「止める」の押下は捨てる**（`aria-disabled` は押下を止めない）。
    button("止める").click();
    await pause(20);
    expect(count("DELETE")).toBe(0);
    expect(count("POST")).toBe(0);
    expect(alerts()).toEqual([]);
    // **まだ何も見せていないので、「消えた」とは言わない**（見えていた結果が無くなったときだけ言う）。
    expect(statusLines()).toEqual([]);
  });
});

describe("始める・走っている間", () => {
  /** **「A が B になる」** —— 始める前（「短く試す」）を確かめてから押す。 */
  it("押すと1回だけ送り、いまの段と終わった数を出し、読み直して進み、終わったら読み直しを止める", async () => {
    await open();
    expect([pressable("短く試す"), pressable("止める")]).toEqual([true, false]);
    posts = [ok(running("conversation", 2))];
    current = ok(running("extraction", 9));

    button("短く試す").click();
    await vi.waitFor(() => expect(statusLines()).toContain("試しています（いま: 記憶の抽出）。14 回のうち 9 回が終わりました。"));
    expect(count("POST")).toBe(1);
    expect([pressable("短く試す"), pressable("止める")]).toEqual([false, true]);
    // **走っている間は候補を出さない**ことを言う。
    expect(flat(target)).toContain("分かったことと値の候補は、最後まで試し終えてから出します。");

    current = ok(FINISHED);
    await vi.waitFor(() => expect(statusLines()).toEqual(["試し終えました。"]));
    const reads = count("GET");
    await pause();
    expect(count("GET"), "終わったら読み直さない").toBe(reads);
    expect([pressable("短く試す"), pressable("止める")]).toEqual([true, false]);
  });

  /**
   * **始める→走る→終わるを通して、2つのボタンは同じ要素のままで、フォーカスも残る**（`{#if}` で入れ替えない）。
   *
   * **`disabled` にしない**ことも見る —— HTML の決まりではフォーカスのある要素が `disabled` になるとフォーカスは文書へ戻るが、
   * **jsdom はその戻しをしない**ので、`activeElement` だけでは `disabled` の変異を見逃す。
   */
  it("始めてから終わるまで、2つのボタンは同じ要素で、押したボタンにフォーカスが残る", async () => {
    await open();
    const start = button("短く試す");
    const stop = button("止める");
    const held = hold();
    posts = [held];
    current = ok(running("conversation", 1));
    start.focus();
    start.click();
    flushSync();
    expect(document.activeElement).toBe(start);
    expect([start.disabled, stop.disabled]).toEqual([false, false]);
    held.release(ok(running("conversation", 0)));
    await vi.waitFor(() => expect(pressable("止める")).toBe(true));
    expect([button("短く試す"), button("止める")]).toEqual([start, stop]);
    expect(document.activeElement).toBe(start);

    current = ok(FINISHED);
    await vi.waitFor(() => expect(statusLines()).toEqual(["試し終えました。"]));
    expect(button("短く試す")).toBe(start);
    expect(button("止める")).toBe(stop);
    expect(document.activeElement).toBe(start);
    expect([start.disabled, stop.disabled]).toEqual([false, false]);
  });

  it("止めても、押した「止める」にフォーカスが残る", async () => {
    current = ok(running("conversation", 4));
    await open({ pollIntervalMs: 60_000 });
    const stop = button("止める");
    deletes = [ok(stopped("requested"))];
    stop.focus();
    stop.click();
    await vi.waitFor(() => expect(statusLines()[0]).toBe("「止める」を押したので、試験を止めました。"));
    expect(button("止める")).toBe(stop);
    expect(document.activeElement).toBe(stop);
    expect([pressable("短く試す"), pressable("止める")]).toEqual([true, false]);
  });

  it("応答が返る前の最初の段を出す（読み直しの前）", async () => {
    await open({ pollIntervalMs: 60_000 });
    posts = [ok(running("conversation", 2))];
    button("短く試す").click();
    await vi.waitFor(() => expect(statusLines()).toEqual(["試しています（いま: 会話）。14 回のうち 2 回が終わりました。"]));
  });

  /**
   * **二重押しで2つ送らない**（応答を待つ間に、もう一度押しても）。**2回目で止めもしない** —— 隣の「止める」を
   * 待つ間に押しても、始めた直後に走り出した後に同じ「短く試す」をもう一度押しても、`DELETE` は飛ばない。
   */
  it("続けて2回押しても、送るのは1回で、止める依頼は飛ばない", async () => {
    await open();
    const held = hold();
    posts = [held];
    const start = button("短く試す");
    start.click();
    start.click();
    button("止める").click();
    flushSync();
    await pause(20);
    expect(count("POST")).toBe(1);
    // **待っている間の見え方**: どちらも押せず、始めていると言う。
    expect([start.getAttribute("aria-disabled"), button("止める").getAttribute("aria-disabled")]).toEqual(["true", "true"]);
    expect(statusLines()).toContain("始めています…");
    current = ok(running("conversation", 1));
    held.release(ok(running("conversation", 0)));
    await vi.waitFor(() => expect(pressable("止める")).toBe(true));
    // **走り出した後の、同じ位置への2回目**（「短く試す」のまま。押下は捨てる）。
    start.click();
    await pause(20);
    expect(count("POST")).toBe(1);
    expect(count("DELETE")).toBe(0);
  });

  it("開いたときに走っていれば、途中経過と「止める」が見える", async () => {
    current = ok(running("conversation", 3));
    await open({ pollIntervalMs: 60_000 });
    expect(statusLines()).toEqual(["試しています（いま: 会話）。14 回のうち 3 回が終わりました。"]);
    expect([pressable("短く試す"), pressable("止める")]).toEqual([false, true]);
  });

  /** **読み直しの1回の失敗で諦めない**（失敗したことは見せる。前の途中経過は消さない）。 */
  it("読み直しが1回失敗しても、失敗を言って読み直し続け、次に読めたら失敗の文を消す", async () => {
    current = ok(running("conversation", 3));
    const next = hold();
    gets = [ok(running("conversation", 3)), "fail", next];
    const view = await open({ pollIntervalMs: 20 });
    await vi.waitFor(() =>
      expect(alerts()).toEqual([
        "途中経過を読めませんでした: サーバへ接続できませんでした（personacore は動いていますか）。読み直しを続けます。",
      ]),
    );
    expect(statusLines()).toEqual(["試しています（いま: 会話）。14 回のうち 3 回が終わりました。"]);
    // **失敗の後も、次の読み直しを出している**（諦めていない）。
    await vi.waitFor(() => expect(count("GET")).toBe(3));
    current = ok(running("extraction", 10));
    next.release(ok(running("extraction", 10)));
    await vi.waitFor(() => expect(statusLines()).toEqual(["試しています（いま: 記憶の抽出）。14 回のうち 10 回が終わりました。"]));
    expect(alerts()).toEqual([]);
    await unmount(view, { outro: false });
  });

  /** **読み直したら試験が無くなっていた**（別の画面からの差し替え・再起動）。前の途中経過を見せ続けず、消えたと言う。 */
  it("走っている間に試験が無くなったら、消えたと言い、読み直しを止める", async () => {
    current = ok(running("conversation", 3));
    await open({ pollIntervalMs: 10 });
    expect(pressable("止める")).toBe(true);
    current = ok(null);
    await vi.waitFor(() =>
      expect(statusLines()).toEqual([
        "前の試験の結果は消えました。上流を切り替えたときと、personacore を起動し直したときに消えます。",
      ]),
    );
    expect(target.querySelectorAll("h3")).toHaveLength(0);
    const reads = count("GET");
    await pause();
    expect(count("GET")).toBe(reads);
    expect([pressable("短く試す"), pressable("止める")]).toEqual([true, false]);
  });

  /** **画面を離れたら読み直しを止める**（試験そのものはサーバで続く）。 */
  it("外したら、読み直さない", async () => {
    current = ok(running("conversation", 3));
    const view = await open({ pollIntervalMs: 10 });
    await vi.waitFor(() => expect(count("GET")).toBeGreaterThanOrEqual(3));
    await unmount(view, { outro: false });
    const reads = count("GET");
    await pause(80);
    expect(count("GET")).toBe(reads);
  });
});

describe("止める", () => {
  it("押すと止める依頼を1回送り、待つ間はそう言って押せず、読み直さず、返ったら止めた理由を出す", async () => {
    current = ok(running("conversation", 5));
    await open({ pollIntervalMs: 10 });
    const held = hold();
    deletes = [held];

    // **続けて2回押しても、送るのは1回**（「短く試す」と同じ —— `disabled` が描かれる前の2回目）。
    const stopButton = button("止める");
    stopButton.click();
    stopButton.click();
    // **サーバは送っている依頼ごと打ち切る**ので、「終わるまで待つ」とは言わない。
    await vi.waitFor(() => expect(statusLines()).toContain("止めています…"));
    expect([pressable("短く試す"), pressable("止める")]).toEqual([false, false]);
    const reads = count("GET");
    await pause(60);
    expect(count("GET"), "止めるのを待つ間は読み直さない").toBe(reads);
    expect(count("DELETE")).toBe(1);

    current = ok(stopped("requested"));
    held.release(ok(stopped("requested")));
    await vi.waitFor(() =>
      expect(statusLines()).toEqual([
        "「止める」を押したので、試験を止めました。",
        "最後まで試していないので、分かったことと値の候補は出していません。止めるまでの結果だけを残しています。",
      ]),
    );
    expect(count("DELETE")).toBe(1);
    expect([pressable("短く試す"), pressable("止める")]).toEqual([true, false]);
  });

  it("止められなかったら、そう言って、読み直しを続ける", async () => {
    current = ok(running("conversation", 5));
    await open({ pollIntervalMs: 10 });
    deletes = ["fail"];
    button("止める").click();
    await vi.waitFor(() =>
      expect(alerts()).toEqual(["止められませんでした: サーバへ接続できませんでした（personacore は動いていますか）"]),
    );
    const reads = count("GET");
    await vi.waitFor(() => expect(count("GET")).toBeGreaterThan(reads + 1));
    expect(pressable("止める")).toBe(true);
  });

  /**
   * **古い応答で新しい状態を巻き戻さない**（`UpstreamPanel` の `ticket` と同じ考え）。
   * 止める前に出した読み直しが、止めた応答の後に「走っている」を持って着いても、採らない。
   */
  it("止める前に出した読み直しが後から着いても、止めた状態のまま", async () => {
    current = ok(running("conversation", 5));
    const late = hold();
    gets = [ok(running("conversation", 5)), late];
    await open({ pollIntervalMs: 10 });
    await vi.waitFor(() => expect(count("GET")).toBe(2));

    deletes = [ok(stopped("requested"))];
    button("止める").click();
    await vi.waitFor(() => expect(statusLines()[0]).toBe("「止める」を押したので、試験を止めました。"));

    late.release(ok(running("conversation", 6)));
    await pause(60);
    expect(statusLines()[0]).toBe("「止める」を押したので、試験を止めました。");
    expect(pressable("止める")).toBe(false);
    expect(count("GET")).toBe(2);
  });
});

describe("終わったとき", () => {
  beforeEach(() => {
    current = ok(FINISHED);
  });

  /** **サーバの文のまま、並びのまま**（画面で言い換えない）。見た目を色だけに頼らない見出しつき。 */
  it("分かったことを、サーバの文のまま並べる", async () => {
    await open();
    expect(findings()).toEqual([
      ["気をつけること", FINDING_ROOM],
      ["気をつけること", FINDING_MEMORY],
    ]);
  });

  it("問題が見つからなかったときは「問題なし」の見出しで、ほかと見分けられる", async () => {
    current = ok(trialView({ findings: [{ kind: "nothing_found", message: "この試験では問題は見つかりませんでした。" }] }));
    await open();
    expect(findings()).toEqual([["問題なし", "この試験では問題は見つかりませんでした。"]]);
  });

  it("値の候補を、フォームの欄の名前とそこで選ぶもので示し、自動では書かず、書く場所を案内する", async () => {
    await open();
    const candidates = mustBlock("値の候補");
    expect(pairs(candidates)).toEqual([
      ["「本文生成」の返答の上限（response_tokens）", "4096"],
      ["「本文生成」の思考（reasoning_effort）", "「切る（既定）」を選ぶ（\"none\"）"],
    ]);
    expect(flat(candidates)).toContain(
      "この画面はプロファイルに値を書きません。書くときは、下の「upstreams.json に書いたプロファイル」で、いま選んでいるプロファイルの「直す」から書いてください。保存したら、同じプロファイルの「切り替え直す」を押すと効きます。押すと、この試験の結果は消えます。",
    );
    // **写すボタン・入力欄は置かない。**
    expect(candidates.querySelectorAll("button, input, textarea, select")).toHaveLength(0);
  });

  /** **終わった試験でも、節の中で押せるものは「短く試す」と「止める」の2つだけ**（候補を写すボタンを作らない）。 */
  it("終わった試験の節で押せるものは、2つのボタンだけ", async () => {
    await open();
    expect(statusLines()).toEqual(["試し終えました。"]);
    expect(controls()).toEqual(["短く試す", "止める"]);
  });

  /** **候補が2つとも無ければ、書く場所の案内は出さない**（書くものが無い）。対照は上の測定。 */
  it("候補が無いときは、書く場所を案内しない", async () => {
    current = ok(trialView({ candidates: { response_tokens: null, reasoning_effort: null } }));
    await open();
    const candidates = mustBlock("値の候補");
    expect(pairs(candidates)).toEqual([
      ["「本文生成」の返答の上限（response_tokens）", "候補なし"],
      ["「本文生成」の思考（reasoning_effort）", "候補なし"],
    ]);
    expect(flat(candidates)).not.toContain("この画面はプロファイルに値を書きません");
  });

  it("何で測ったかを、main と sub を取り違えずに言う", async () => {
    await open();
    expect(pairs(mustBlock("何で測ったか"))).toEqual([
      ["会話の返答を作るモデル（main）", "body-model-for-trial.gguf"],
      ["記憶の抽出をするモデル（sub）", "background-model-for-trial.gguf"],
      ["プロファイルに書いた思考の量", "low"],
      ["会話の返答の上限", "2048 トークン"],
      ["記憶の抽出の応答の上限", "320 トークン"],
      ["コンテキスト長", "16384 トークン"],
    ]);
  });

  it("書いていない思考の量と、分からないコンテキスト長は、そう言う", async () => {
    current = ok(
      trialView({ main: { model: "body-model-for-trial.gguf", reasoning_effort: null, response_tokens: 1024, context_tokens: null } }),
    );
    await open();
    const facts = pairs(mustBlock("何で測ったか"));
    expect(facts[2]).toEqual(["プロファイルに書いた思考の量", "書いていない（none と同じ扱い）"]);
    expect(facts[5]).toEqual(["コンテキスト長", "分からない"]);
  });

  /** **思考の量ごとの会話は、見出しとその中身が合っている**（none は4往復、low は3往復）。 */
  it("思考の量ごとの会話を、見出しと表と返答が合う形で出す", async () => {
    await open();
    const head = ["往復", "発言", "起きたこと", "生成したトークン数", "最初の文字まで（目安）", "1往復（目安）"];
    expect(cells(mustBlock("思考の量が none の会話"))).toEqual([
      head,
      ["1", "おはよう", "なし", "111", "1.2 秒", "4.1 秒"],
      ["2", "今日の予定は", "返答の上限に達して途中で切れた", "512", "0.9 秒", "9.3 秒"],
      ["3", "猫の話をしよう", "なし", "133", "1.1 秒", "4.4 秒"],
      ["4", "また明日", "なし", "144", "1.0 秒", "3.9 秒"],
    ]);
    expect(cells(mustBlock("思考の量が low の会話"))).toEqual([
      head,
      ["1", "おはよう", "なし", "222", "2.5 秒", "7.7 秒"],
      ["2", "今日の予定は", "返答に思考が混ざった", "233", "2.6 秒", "8.8 秒"],
      ["3", "猫の話をしよう", "空の返答", "上流が返さなかった", "文字が届かなかった", "6.0 秒"],
    ]);
    expect(replies(mustBlock("思考の量が none の会話")).map((pair) => pair[1])).toEqual([
      "発言: おはよう | 「おはようございます」と none が答えた",
      "発言: 今日の予定は | none の2つ目の返答",
      "発言: 猫の話をしよう | none の3つ目の返答",
      "発言: また明日 | none の4つ目の返答",
    ]);
    // **時間は目安だと言う。**
    expect(flat(target)).toContain("時間は目安です。");
  });

  /** **返答を読める**（既定は畳む）。**返答は信頼できない入力なので、文字として出す**（`{@html}` を使わない）。 */
  it("返答は畳んで出し、開けば読め、タグを含んでも文字のまま", async () => {
    await open();
    const low = mustBlock("思考の量が low の会話");
    const details = [...low.querySelectorAll("details")];
    expect(details).toHaveLength(3);
    expect(details.every((found) => !found.open)).toBe(true);
    expect(replies(low)).toEqual([
      ["1 往復目の返答を読む", "発言: おはよう | low の1つ目の返答"],
      ["2 往復目の返答を読む", "発言: 今日の予定は | <b>low の2つ目</b> の返答"],
      ["3 往復目の返答を読む", "発言: 猫の話をしよう | （返答は空でした）"],
    ]);
    expect(low.querySelector("b")).toBeNull();
  });
});

/**
 * **利用者が開いた返答は、読み直しで閉じない**（`<details>` は往復・回の番号で並べ、作り直さない）。
 *
 * 読み直しのたびに応答のオブジェクトは新しくなるので、オブジェクトを鍵にすると毎回作り直され、開いた返答が閉じる。
 * **「A が B になる」** —— 開いたことを確かめてから、終わった数が進むのを待つ。
 */
describe("開いた返答", () => {
  it("会話の返答を開いたまま、読み直しで往復が増えても開いたまま", async () => {
    const two = trialView({
      state: "running",
      stage: "conversation",
      done: 2,
      conversation: [{ reasoning_effort: "none", turns: NONE_ARM.turns.slice(0, 2) }],
      extraction: { state: "pending", untested_because: null, runs: [] },
      findings: [],
      candidates: { response_tokens: null, reasoning_effort: null },
    });
    current = ok(two);
    await open({ pollIntervalMs: 10 });
    const opened = mustBlock("思考の量が none の会話").querySelectorAll("details")[1] as HTMLDetailsElement;
    opened.open = true;
    current = ok({ ...two, done: 3, conversation: [{ reasoning_effort: "none", turns: NONE_ARM.turns.slice(0, 3) }] });
    await vi.waitFor(() => expect(statusLines()).toEqual(["試しています（いま: 会話）。14 回のうち 3 回が終わりました。"]));
    const now = [...mustBlock("思考の量が none の会話").querySelectorAll("details")];
    expect(now).toHaveLength(3);
    expect(now[1]).toBe(opened);
    expect(now.map((found) => found.open)).toEqual([false, true, false]);
  });

  it("抽出の応答を開いたまま、読み直しで回が増えても開いたまま", async () => {
    const runs = FINISHED.extraction.runs;
    const two = trialView({
      state: "running",
      stage: "extraction",
      done: 10,
      extraction: { state: "running", untested_because: null, runs: runs.slice(0, 2) },
      findings: [],
      candidates: { response_tokens: null, reasoning_effort: null },
    });
    current = ok(two);
    await open({ pollIntervalMs: 10 });
    const opened = mustBlock("記憶の抽出").querySelectorAll("details")[1] as HTMLDetailsElement;
    opened.open = true;
    current = ok({ ...two, done: 11, extraction: { state: "running", untested_because: null, runs: runs.slice(0, 3) } });
    await vi.waitFor(() => expect(statusLines()).toEqual(["試しています（いま: 記憶の抽出）。14 回のうち 11 回が終わりました。"]));
    const now = [...mustBlock("記憶の抽出").querySelectorAll("details")];
    expect(now).toHaveLength(3);
    expect(now[1]).toBe(opened);
    expect(now.map((found) => found.open)).toEqual([false, true, false]);
  });
});

describe("終わったとき（抽出）", () => {
  beforeEach(() => {
    current = ok(FINISHED);
  });

  it("記憶の抽出の各回を出す", async () => {
    await open();
    const extraction = mustBlock("記憶の抽出");
    expect(flat(extraction)).toContain("記憶の抽出の依頼を、全部の回で送りました。");
    expect(cells(extraction)).toEqual([
      ["回", "どの往復から", "発言", "結果"],
      ["1", "1 つ目", "抽出の発言 1", "話した事実を拾えた"],
      ["2", "1 つ目", "抽出の発言 2", "話した事実を拾えた"],
      ["3", "2 つ目", "抽出の発言 3", "応答の上限に達して途中で切れた・話した事実を拾えなかった"],
      ["4", "2 つ目", "抽出の発言 4", "話した事実を拾えた"],
      ["5", "3 つ目", "抽出の発言 5", "話した事実を拾えなかった"],
      ["6", "3 つ目", "抽出の発言 6", "話した事実を拾えた"],
    ]);
    // **応答も信頼できない入力**（タグを含んでも文字のまま。会話の返答と同じ）。
    expect(replies(extraction)[2]).toEqual([
      "3 回目の応答を読む",
      '発言: 抽出の発言 3 | {"facts": ["<i>抽出の応答 3</i>"]}',
    ]);
    expect(extraction.querySelector("i")).toBeNull();
  });
});

describe("止めたとき", () => {
  it("止めた理由と、そこまでの結果を出し、候補が無い理由を言い、分かったことは出さない", async () => {
    current = ok(stopped("reply"));
    await open();
    expect(statusLines()).toEqual([
      "会話の発言が届いたので、会話を先に通すために試験を止めました。",
      "最後まで試していないので、分かったことと値の候補は出していません。止めるまでの結果だけを残しています。",
    ]);
    expect(block("分かったこと")).toBeNull();
    expect(block("値の候補")).toBeNull();
    // **そこまでの結果は残す。**
    expect(cells(mustBlock("思考の量が low の会話"))).toHaveLength(4);
    // **止めた試験の `pending` は、始める前に止まったと言う**（「まだ始めていない」はこれから始まるように読める）。
    expect(flat(mustBlock("記憶の抽出"))).toContain("記憶の抽出を始める前に、試験が止まりました。");
  });

  it.each([
    ["switch", "上流を切り替え始めたので、試験を止めました。"],
    ["shutdown", "personacore を止めたので、試験も止まりました。"],
    ["interrupted", "試験が、予期しない理由で途中で止まりました。もう一度試してください。"],
  ])("止めた理由 %s", async (reason, line) => {
    current = ok(stopped(reason));
    await open();
    expect(statusLines()[0]).toBe(line);
  });
});

describe("断られたとき", () => {
  /** **サーバの文をそのまま、既存の断りと同じ作法で**。**始められなくても前の結果は消さない。** */
  it("断りをそのまま言い、前の結果は残し、もう一度押せる", async () => {
    current = ok(FINISHED);
    await open();
    expect(findings()).toHaveLength(2);
    const reads = count("GET");
    posts = [refused(REFUSED_MESSAGE)];
    button("短く試す").click();
    await vi.waitFor(() => expect(alerts()).toEqual([`短く試せませんでした: ${REFUSED_MESSAGE}`]));
    // **走っていないまま断られたら、断りの後の読み直しが済んでも断りの文は残す**（走っていた試験が終わったのではない）。
    await vi.waitFor(() => expect(count("GET")).toBe(reads + 1));
    await pause(20);
    expect(alerts()).toEqual([`短く試せませんでした: ${REFUSED_MESSAGE}`]);
    expect(findings()).toEqual([
      ["気をつけること", FINDING_ROOM],
      ["気をつけること", FINDING_MEMORY],
    ]);
    expect(statusLines()).toEqual(["試し終えました。"]);
    expect(pressable("短く試す")).toBe(true);

    posts = [ok(running("conversation", 0))];
    current = ok(running("conversation", 1));
    button("短く試す").click();
    await vi.waitFor(() => expect(pressable("止める")).toBe(true));
    expect(alerts()).toEqual([]);
    expect(count("POST")).toBe(2);
  });

  /**
   * **断られたら、最初の読みの後でも1回読み直す**（別のタブで走り出した試験が見えるように）。
   * **「A が B になる」** —— 押す前は終わった試験が見えていて、読み直しで走っている試験に変わる。
   */
  it("最初の読みの後に断られても、1回読み直して、別のところで走っている試験を見せる", async () => {
    current = ok(FINISHED);
    await open({ pollIntervalMs: 60_000 });
    expect(statusLines()).toEqual(["試し終えました。"]);
    const reads = count("GET");
    posts = [refused("ほかで試験が走っています。サーバの文そのもの")];
    current = ok(running("extraction", 9));
    button("短く試す").click();
    await vi.waitFor(() => expect(statusLines()).toEqual(["試しています（いま: 記憶の抽出）。14 回のうち 9 回が終わりました。"]));
    expect(count("GET")).toBe(reads + 1);
    expect(alerts()).toEqual(["短く試せませんでした: ほかで試験が走っています。サーバの文そのもの"]);
    expect(pressable("止める")).toBe(true);
  });

  /**
   * **断りの理由だった試験が終わったら、断りの文を消す**（残すと「試し終えました。」と食い違う）。
   * **走っている間の読み直しでは消さない**（まだ断りのとおり）—— 1回読み直してから終わらせる。
   */
  it("別のところで走っていた試験が終わったのを読み直しで見たら、断りの文を消す", async () => {
    const said = "短く試せませんでした: 上流の短い試験がもう走っています。サーバの文そのもの";
    current = ok(FINISHED);
    await open({ pollIntervalMs: 10 });
    posts = [refused("上流の短い試験がもう走っています。サーバの文そのもの")];
    current = ok(running("extraction", 9));
    button("短く試す").click();
    await vi.waitFor(() => expect(statusLines()).toEqual(["試しています（いま: 記憶の抽出）。14 回のうち 9 回が終わりました。"]));
    // **まだ走っている間の読み直し**（断りの文は残る）。
    const reads = count("GET");
    current = ok(running("extraction", 10));
    await vi.waitFor(() => expect(statusLines()).toEqual(["試しています（いま: 記憶の抽出）。14 回のうち 10 回が終わりました。"]));
    expect(count("GET")).toBeGreaterThan(reads);
    expect(alerts()).toEqual([said]);

    current = ok(FINISHED);
    await vi.waitFor(() => expect(statusLines()).toEqual(["試し終えました。"]));
    expect(alerts()).toEqual([]);
  });

  /** **断りの理由だった試験を自分で止めても、断りの文を消す**（止めた応答で、走っていない状態に変わったのを見た）。 */
  it("別のところで走っていた試験を止めたら、断りの文を消す", async () => {
    current = ok(FINISHED);
    await open({ pollIntervalMs: 60_000 });
    posts = [refused("上流の短い試験がもう走っています。サーバの文そのもの")];
    current = ok(running("conversation", 4));
    button("短く試す").click();
    await vi.waitFor(() => expect(pressable("止める")).toBe(true));
    expect(alerts()).toHaveLength(1);
    deletes = [ok(stopped("requested"))];
    button("止める").click();
    await vi.waitFor(() => expect(statusLines()[0]).toBe("「止める」を押したので、試験を止めました。"));
    expect(alerts()).toEqual([]);
  });

  /** **断りの後の読み直しが失敗しても、断りの文と前の結果は消さない**（読めなかったことは言う）。 */
  it("断りの後の読み直しが失敗しても、断りの文と前の結果を残す", async () => {
    current = ok(FINISHED);
    await open({ pollIntervalMs: 60_000 });
    posts = [refused(REFUSED_MESSAGE)];
    gets = ["fail"];
    button("短く試す").click();
    await vi.waitFor(() =>
      expect(alerts()).toEqual([
        `短く試せませんでした: ${REFUSED_MESSAGE}`,
        "前の試験の結果を読めませんでした: サーバへ接続できませんでした（personacore は動いていますか）",
      ]),
    );
    expect(findings()).toHaveLength(2);
    expect(statusLines()).toEqual(["試し終えました。"]);
  });

  /** **最初の読みが返る前に押して断られても、前の結果を読みに行く**（読み込み中のまま固まらない）。 */
  it("最初の読みより先に押して断られたら、読み直して前の結果を出す", async () => {
    const first = hold();
    gets = [first];
    current = ok(FINISHED);
    const view = mount(UpstreamTrial, { target, props: { pollIntervalMs: 5 } });
    views.push(view);
    await vi.waitFor(() => expect(count("GET")).toBe(1));
    posts = [refused(REFUSED_MESSAGE)];
    button("短く試す").click();
    await vi.waitFor(() => expect(alerts()).toEqual([`短く試せませんでした: ${REFUSED_MESSAGE}`]));
    first.release(ok(null));
    await vi.waitFor(() => expect(findings()).toHaveLength(2));
    expect(statusLines()).toEqual(["試し終えました。"]);
  });
});

describe("始める応答を待つ間に差し替えの後の読みが着いたとき", () => {
  /**
   * **始める応答を待つ間に `reloadKey` が進むと、その読みは `start()` より新しい番号を持つので採られる** ——
   * そのとき `starting` のまま `phase` が `running` になる。**その間の「止める」は押せず、押しても送らない**
   * （`stop()` の関所の `starting`。`phase` の検査だけでは通ってしまう）。
   */
  it("始める応答を待つ間に走っている試験が見えても、「止める」は押せず、押しても送らない", async () => {
    const props = reactiveProps({ pollIntervalMs: 60_000, reloadKey: 0 });
    views.push(mount(UpstreamTrial, { target, props }));
    await vi.waitFor(() => expect(count("GET")).toBe(1));
    await vi.waitFor(() => expect(statusLines().join("")).not.toContain("読み込み中"));
    const held = hold();
    posts = [held];
    button("短く試す").click();
    current = ok(running("conversation", 1));
    props.reloadKey = 1;
    await vi.waitFor(() => expect(count("GET")).toBe(2));
    await vi.waitFor(() => expect(statusLines()[0]).toBe("試しています（いま: 会話）。14 回のうち 1 回が終わりました。"));
    // **「A が B になる」の前提**: まだ始める応答を待っている（`starting`）のに、走っている試験が見えている。
    expect(statusLines()).toContain("始めています…");
    expect(pressable("止める")).toBe(false);
    button("止める").click();
    await pause(20);
    expect(count("DELETE")).toBe(0);
    held.release(ok(running("conversation", 0)));
    await vi.waitFor(() => expect(pressable("止める")).toBe(true));
    expect(count("DELETE")).toBe(0);
  });
});

describe("最初の読みより先に押したとき", () => {
  /**
   * **最初の読みより先に押して始まったら、後から着いた最初の読み（押す前の状態）で巻き戻さない**
   * （`start()` が `ticket` を進める理由。進めないと、押す前の「まだ試していない」が走っている試験を消す）。
   */
  it("最初の読みより先に押して始まったら、後から着いた最初の読みで巻き戻さない", async () => {
    const first = hold();
    gets = [first];
    current = ok(running("conversation", 1));
    // **読み直しの間隔は長くする** —— 短いと、間に入った読み直しが `ticket` を進めて、`start()` が進めなくても
    // 古い読みが捨てられる（この測定が見たいものが隠れる。変異で実測）。
    const view = mount(UpstreamTrial, { target, props: { pollIntervalMs: 60_000 } });
    views.push(view);
    await vi.waitFor(() => expect(count("GET")).toBe(1));
    posts = [ok(running("conversation", 0))];
    button("短く試す").click();
    await vi.waitFor(() => expect(pressable("止める")).toBe(true));
    first.release(ok(FINISHED));
    await pause();
    expect(findings()).toEqual([]);
    expect(pressable("止める")).toBe(true);
    expect(statusLines()[0]).toMatch(/^試しています（いま: 会話）。/u);
  });
});

describe("知らない綴り・読めない応答", () => {
  it("知らない状態・段・理由・種類が来ても固まらず、綴りのまま見せ、読み直さない", async () => {
    current = ok(
      trialView({
        state: "paused",
        stopped_by: "timeout",
        stage: "warmup",
        findings: [{ kind: "later_kind", message: "後の版の文" }],
        extraction: { state: "queued", untested_because: null, runs: [] },
      }),
    );
    await open();
    expect(statusLines()).toEqual(["この画面が知らない試験の状態です（paused）。"]);
    expect(flat(mustBlock("記憶の抽出"))).toContain("記憶の抽出の状態: queued");
    const reads = count("GET");
    await pause();
    expect(count("GET")).toBe(reads);
    expect([pressable("短く試す"), pressable("止める")]).toEqual([true, false]);
  });

  it("形の読めない応答は、読めなかったと言い、結果として描かない", async () => {
    current = { status: 200, body: { main: {}, sub: {} } };
    await open();
    expect(alerts()).toEqual(["前の試験の結果を読めませんでした: 応答の形を読めませんでした"]);
    expect(target.querySelectorAll("h3")).toHaveLength(0);
    expect([pressable("短く試す"), pressable("止める")]).toEqual([true, false]);
  });
});
