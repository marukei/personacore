// @vitest-environment jsdom
/**
 * **上流モデルの画面に「上流を短く試す」を置いた配線**（作業単位 A-19 = marukei/personacore#37）。
 *
 * | 見るもの | どこ |
 * |---|---|
 * | 部品そのもの（始める・止める・読み直す・結果の見え方） | `upstream-trial-view.test.ts` |
 * | **画面に置いたこと・置いた場所・差し替えの後に読み直すこと・案内が名指す節とボタンが在ること** | **ここ** |
 *
 * # ⚠ 選ぶプロファイルは、一覧の端に置かない
 *
 * **一覧は3件（`alpha` / `beta` / `gamma`）。** 選んでいるのは先頭の `alpha`、切り替える先は真ん中の `beta`
 * （CLAUDE.md「選ぶ操作のテストは対象を端に置かない」）。
 *
 * **ブラウザは起動しない**（jsdom だけ）。実の上流も起こさない（`fetch` の代役）。
 */

import { mount, unmount } from "svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import UpstreamPanel from "../src/lib/UpstreamPanel.svelte";
import type { LaunchView, ProfilesView, TrialView, UpstreamReport, UpstreamView, WrittenProfile } from "../src/lib/api";
import { readerInZone } from "./support/zone";

readerInZone("America/New_York");

const UPSTREAM_PATH = "/admin/upstream";
const PROFILES_PATH = "/admin/upstream/profiles";
const SWITCH_PATH = "/admin/upstream/profile";
const TRIAL_PATH = "/admin/upstream/trial";

const NOW_HEADING = "いまの上流";
const TRIAL_HEADING = "上流を短く試す";
const WRITTEN_HEADING = "upstreams.json に書いたプロファイル";
const DISCARDED = "前の試験の結果は消えました。上流を切り替えたときと、personacore を起動し直したときに消えます。";

function profile(name: string, port: number): WrittenProfile {
  return {
    name,
    main: {
      endpoint: `http://127.0.0.1:${port}`,
      model: `${name}-main`,
      gguf: `~/models/${name}.gguf`,
      args: null,
      command: null,
      context_tokens: null,
      api_key_set: false,
      api_key_hint: null,
      allow_key_over_plain_http: false,
      sampling: null,
      response_tokens: null,
    },
    sub: null,
  };
}

const LISTING: ProfilesView = {
  path: "C:\\Users\\someone\\AppData\\Local\\personacore\\upstreams.json",
  editable: true,
  state: "ok",
  revision: "rev",
  problem: null,
  profiles: [profile("alpha", 41001), profile("beta", 41002), profile("gamma", 41003)],
};

function launch(state: string): LaunchView {
  return { state, since: null, answered_name: null, reason: null, log: null };
}

function view(face: string, launched: LaunchView): UpstreamView {
  return {
    face,
    endpoint: face === "main" ? "http://127.0.0.1:41001/v1/chat/completions" : "http://127.0.0.1:41011/v1/chat/completions",
    model: face === "main" ? "alpha-main" : "alpha-sub",
    answered_name: null,
    queried_context_tokens: null,
    answered_by: null,
    unauthorized: false,
    checked_at: null,
    check_result: "not_checked",
    measured: { checked: 0, matched: 0, drifted_other: 0, drifted_absent: 0, unanswered: 0 },
    launch: launched,
  };
}

function report(state: string, selected: string): UpstreamReport {
  return {
    main: view("main", launch(state)),
    sub: view("sub", launch(state)),
    profile_sample: null,
    selected_profile: selected,
  };
}

const FINISHED: TrialView = {
  state: "finished",
  stopped_by: null,
  stage: "done",
  done: 14,
  total: 14,
  main: { model: "alpha-main.gguf", reasoning_effort: null, response_tokens: 2048, context_tokens: 16384 },
  sub: { model: "alpha-sub.gguf", response_tokens: 320 },
  conversation: [],
  extraction: { state: "tested", untested_because: null, runs: [] },
  findings: [{ kind: "nothing_found", message: "この試験では問題は見つかりませんでした。配線の測定の文。" }],
  // **候補が1つは要る**（候補が無いと、書く場所の案内そのものを出さない）。
  candidates: { response_tokens: 4096, reasoning_effort: null },
};

let target: HTMLElement;
let sent: string[];
let upstream: UpstreamReport;
/** **サーバが持っている試験**（差し替えが済んだら `null` にする —— サーバは上流に触る差し替えで結果を捨てる）。 */
let trial: TrialView | null;
let switched: string[];
let views: ReturnType<typeof mount>[];

function json(body: unknown, status = 200): Response {
  return { ok: status >= 200 && status < 300, status, text: () => Promise.resolve(JSON.stringify(body)) } as unknown as Response;
}

function stubFetch(): void {
  vi.stubGlobal("fetch", (input: unknown, init?: RequestInit) => {
    const url = String(input);
    const method = init?.method ?? "GET";
    sent.push(`${method} ${url}`);
    if (url === UPSTREAM_PATH || url === `${UPSTREAM_PATH}/check`) {
      return Promise.resolve(json(upstream));
    }
    if (url === PROFILES_PATH) {
      return Promise.resolve(json(LISTING));
    }
    if (url === TRIAL_PATH && method === "GET") {
      return Promise.resolve(json({ trial }));
    }
    if (url === SWITCH_PATH && method === "POST") {
      const name = (JSON.parse(String(init?.body)) as { name: string }).name;
      switched.push(name);
      trial = null;
      upstream = report("loading", name);
      return Promise.resolve(json(upstream));
    }
    return Promise.resolve(json({ error: { message: "?", type: "invalid_request_error" } }, 404));
  });
}

function flat(element: Element | null | undefined): string {
  return (element?.textContent ?? "").replace(/\s+/gu, " ").trim();
}

function sectionNamed(name: string): HTMLElement {
  const found = [...target.querySelectorAll("section")].filter((section) => flat(section.querySelector(":scope > h2")) === name);
  expect(found, `節「${name}」が1つだけあること`).toHaveLength(1);
  return found[0] as HTMLElement;
}

function trialReads(): number {
  return sent.filter((line) => line === `GET ${TRIAL_PATH}`).length;
}

function trialStatus(): string[] {
  const region = sectionNamed(TRIAL_HEADING).querySelector('[role="status"][aria-label="試験の様子"]');
  expect(region).not.toBeNull();
  return [...(region as Element).querySelectorAll("p")].map((line) => flat(line));
}

function findingTexts(): string[] {
  return [...sectionNamed(TRIAL_HEADING).querySelectorAll("li")].map((item) => flat(item));
}

async function open(): Promise<void> {
  views.push(mount(UpstreamPanel, { target, props: { pollIntervalMs: 5 } }));
  await vi.waitFor(() => {
    expect(target.querySelectorAll("section.profile")).toHaveLength(3);
    expect(trialReads()).toBeGreaterThanOrEqual(1);
    expect(trialStatus().join("")).not.toContain("読み込み中");
  });
}

function profileButton(name: string, label: string): HTMLButtonElement {
  const block = [...sectionNamed(WRITTEN_HEADING).querySelectorAll("section.profile")].find(
    (section) => flat(section.querySelector(":scope > h3")) === name,
  );
  expect(block, `プロファイル「${name}」の塊があること`).toBeDefined();
  const found = [...(block as Element).querySelectorAll("button")].find((button) => flat(button) === label);
  expect(found, `「${name}」の「${label}」があること`).toBeDefined();
  return found as HTMLButtonElement;
}

beforeEach(() => {
  sent = [];
  switched = [];
  views = [];
  upstream = report("external", "alpha");
  trial = FINISHED;
  target = document.createElement("div");
  document.body.append(target);
  stubFetch();
});

afterEach(async () => {
  for (const mounted of views) {
    await unmount(mounted, { outro: false });
  }
  vi.unstubAllGlobals();
  target.remove();
});

describe("上流モデルの画面に置いた", () => {
  /** **観測の節の後、書いたプロファイルの節の前**（観測の節の中には置かない —— そこは押せるものを増やさない）。 */
  it("「上流を短く試す」の節が、観測の節と書いたプロファイルの節の間に在り、開いたら前の結果を読む", async () => {
    await open();
    expect([...target.querySelectorAll("section > h2")].map((h2) => flat(h2))).toEqual([
      NOW_HEADING,
      TRIAL_HEADING,
      WRITTEN_HEADING,
    ]);
    expect(sectionNamed(NOW_HEADING).contains(sectionNamed(TRIAL_HEADING))).toBe(false);
    expect(trialReads()).toBe(1);
    expect(findingTexts()).toEqual(["問題なし この試験では問題は見つかりませんでした。配線の測定の文。"]);
  });

  /**
   * **候補を書く場所の案内が名指す節とボタンが、同じ画面に在る**（節の見出しや「直す」の綴りを変えると、
   * 案内だけが黙って嘘になる）。
   */
  it("候補を書く場所として名指す節とボタンが、同じ画面に在る", async () => {
    await open();
    const said = flat(sectionNamed(TRIAL_HEADING));
    const named = [...said.matchAll(/下の「([^」]+)」で、いま選んでいるプロファイルの「([^」]+)」から/gu)].map((found) => [
      found[1],
      found[2],
    ]);
    expect(named).toEqual([[WRITTEN_HEADING, "直す"]]);
    expect(profileButton("alpha", "直す")).toBeDefined();
    // **効かせるボタン**も、いま選んでいるプロファイルの塊に在る（選んでいる枠は「切り替える」ではなく「切り替え直す」）。
    const reswitch = [...said.matchAll(/同じプロファイルの「([^」]+)」を押す/gu)].map((found) => found[1]);
    expect(reswitch).toEqual(["切り替え直す"]);
    expect(profileButton("alpha", "切り替え直す")).toBeDefined();
  });
});

describe("上流を差し替えたら読み直す", () => {
  /** **「A が B になる」** —— 前の結果が見えていることを確かめてから切り替える。 */
  it("一覧から切り替えたら読み直し、前の結果を見せ続けず、消えたと言う", async () => {
    await open();
    expect(findingTexts()).toHaveLength(1);
    const before = trialReads();

    profileButton("beta", "このプロファイルに切り替える").click();
    await vi.waitFor(() => expect(switched).toEqual(["beta"]));
    await vi.waitFor(() => expect(trialReads()).toBe(before + 1));
    await vi.waitFor(() => expect(trialStatus()).toEqual([DISCARDED]));
    expect(findingTexts()).toEqual([]);
  });

  it("起こすボタンで差し替えても、読み直す", async () => {
    upstream = report("not_started", "beta");
    await open();
    expect(findingTexts()).toHaveLength(1);
    const before = trialReads();

    const start = [...target.querySelectorAll("button")].find((button) => flat(button) === "「beta」を起こす");
    expect(start).toBeDefined();
    (start as HTMLButtonElement).click();
    await vi.waitFor(() => expect(switched).toEqual(["beta"]));
    await vi.waitFor(() => expect(trialReads()).toBe(before + 1));
    await vi.waitFor(() => expect(trialStatus()).toEqual([DISCARDED]));
    expect(findingTexts()).toEqual([]);
  });

  /** **対照: いま確かめる（照会）は差し替えではない**ので、読み直さない。 */
  it("対照: 「いま確かめる」では読み直さない", async () => {
    await open();
    const before = trialReads();
    const check = [...target.querySelectorAll("button")].find((button) => flat(button) === "いま確かめる");
    expect(check).toBeDefined();
    (check as HTMLButtonElement).click();
    await vi.waitFor(() => expect(sent).toContain(`POST /admin/upstream/check`));
    await new Promise((resolve) => setTimeout(resolve, 40));
    expect(trialReads()).toBe(before);
    expect(findingTexts()).toHaveLength(1);
  });
});
