// @vitest-environment jsdom
/**
 * **一覧から「複製して新しく始める」**（作業単位 A-25 / ADR-0068 §決定5 / `src/lib/CharacterList.svelte`）。
 *
 * # 何を見るのか
 *
 * | 見るもの | どう |
 * |---|---|
 * | **押した行が複製の元になる** | 送った `POST` の URL と本文を、値まで `toEqual` |
 * | **識別子の欄は作成と同じ説明と記入例** | 描かれた説明 = `HANDLE_RULES`、`placeholder` = `HANDLE_EXAMPLE`（写し元との突き合わせは `character-form-examples.test.ts`） |
 * | **「元をしまう」は複製に成功してからだけ** | 書いた要求の列（順番まで）。失敗した複製の後に `PATCH` が1本も無い |
 * | **「性格値を入れ直す」で、新しいキャラクターの性格値の画面へ移る** | `location.hash` |
 * | 表示名を空にすると送らない（サーバが元と同じ表示名で作る） | 本文のキー |
 * | **送っている間は、どの行の複製も押せない**（遅れて返った応答が別の行のダイアログを書き換えない） | 行ごとの `disabled` と、要求の列（二重押しで1本） |
 * | **しまった一覧からも複製できる。「元をしまう」は出さない** | 欄が無いこと、要求の列に `PATCH` が無いこと |
 * | しまえなかった知らせの「性格値と変容へ」は、入れ直すを選んだときだけ | リンクの有無 |
 *
 * # ⚠ **押す行を端に置かない**
 *
 * 「選ぶ」操作なので、3件のうち**真ん中（MIO）**を押す（`character-list-archiving.test.ts` と同じ理由）。
 *
 * **ブラウザは起動しない**（jsdom だけ / CLAUDE.md 4節）。
 */

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import CharacterList from "../src/lib/CharacterList.svelte";
import type { CharacterView } from "../src/lib/api";
import { HANDLE_EXAMPLE, HANDLE_RULES } from "../src/lib/characterEdit";

function character(id: number, handle: string, display_name: string): CharacterView {
  return {
    id,
    handle,
    display_name,
    base_persona: "静かな声で話す。",
    output_format_instruction: null,
    stat_scale: 5,
    stat_drift_mode: null,
    axis_discovery_slots: 0,
    response_length: null,
    created_at: "2026-12-16T00:00:00Z",
    archived_at: null,
  };
}

const AOI = character(1, "aoi", "藍生");
const MIO = character(2, "mio", "澪");
const NAR = character(3, "nar", "奈落");

/** しまった時刻（サーバが書く綴り）。 */
const ARCHIVED_AT = "2026-12-16T03:04:05.678Z";

interface Call {
  method: string;
  url: string;
  body: unknown;
}

let calls: Call[];
let target: HTMLElement;
/** サーバの側の状態。**一覧はここを引いた結果を返す。** */
let characters: CharacterView[];
let archived: Set<string>;
/** 複製を断るときの応答（`null` なら作る）。 */
let copyRefusal: { status: number; code: string; message: string } | null;
/** しまうのを断るなら `true`。 */
let archiveRefused: boolean;
/**
 * **複製の応答を止めておく門**（`null` なら止めない）。止めている間、`POST .../copies` は返らない
 * —— 「送っている間」を作るため。`release()` で開ける。
 */
let copyGate: Promise<void> | null;
let release: () => void;

/** 門を閉じる（以後の複製の応答は `release()` まで返らない）。 */
function holdCopies(): void {
  copyGate = new Promise((resolve) => {
    release = resolve;
  });
}

function stubFetch(): void {
  vi.stubGlobal("fetch", (input: unknown, init?: RequestInit) => {
    const url = String(input);
    const method = init?.method ?? "GET";
    const body: unknown =
      typeof init?.body === "string" ? JSON.parse(init.body) : undefined;
    calls.push({ method, url, body });

    const view = (c: CharacterView): CharacterView => ({
      ...c,
      archived_at: archived.has(c.handle) ? ARCHIVED_AT : null,
    });

    if (url === "/admin/characters" && method === "GET") {
      return respond({ characters: characters.map(view), unreadable: [] });
    }
    if (url.endsWith("/stats")) {
      return respond({ character: "?", stat_scale: 5, stats: [] });
    }
    const copies = /^\/admin\/characters\/([^/]+)\/copies$/u.exec(url);
    if (copies !== null && method === "POST") {
      // **門が閉じていれば、開くまで返さない**（開いたら、門の無いときと同じ応答）。
      return (copyGate ?? Promise.resolve()).then(() => answerCopy(copies[1] ?? "", body));
    }
    const handle = url.slice("/admin/characters/".length);
    const found = characters.find((c) => c.handle === handle);
    if (method === "PATCH" && found !== undefined) {
      if (archiveRefused) {
        return respond(
          { error: { message: "しまえませんでした（テスト）", type: "server_error" } },
          500,
        );
      }
      if ((body as { archived?: boolean }).archived === true) {
        archived.add(handle);
      }
      return respond({ id: found.id, character: view(found) });
    }
    return respond({ error: { message: "?", type: "invalid_request_error" } }, 500);
  });
}

function respond(payload: unknown, status = 200): Promise<Response> {
  return Promise.resolve({
    ok: status >= 200 && status < 300,
    status,
    text: () => Promise.resolve(JSON.stringify(payload)),
  } as unknown as Response);
}

/** 複製の応答（サーバの側の状態を書き換える）。 */
function answerCopy(sourceHandle: string, body: unknown): Promise<Response> {
  if (copyRefusal !== null) {
    return respond(
      {
        error: {
          message: copyRefusal.message,
          type: "invalid_request_error",
          code: copyRefusal.code,
        },
      },
      copyRefusal.status,
    );
  }
  const source = characters.find((c) => c.handle === sourceHandle);
  const request = body as { handle: string; display_name?: string };
  if (source === undefined) {
    return respond({ error: { message: "?", type: "invalid_request_error" } }, 404);
  }
  const made: CharacterView = {
    ...source,
    id: characters.length + 1,
    handle: request.handle,
    display_name: request.display_name ?? source.display_name,
    archived_at: null,
  };
  characters = [...characters, made];
  return respond(made, 201);
}

/** 上の一覧（しまっていないキャラクター）の識別子。 */
function activeShown(): string[] {
  return [...target.querySelectorAll("[data-active-character]")].map(
    (row) => (row as HTMLElement).dataset["activeCharacter"] ?? "",
  );
}

/** しまった一覧の識別子。 */
function archivedShown(): string[] {
  return [...target.querySelectorAll("[data-archived-character]")].map(
    (row) => (row as HTMLElement).dataset["archivedCharacter"] ?? "",
  );
}

/** 行の中のボタン（**行から引く**。全体から引くと1件目に当たり続ける）。 */
function buttonIn(selector: string, label: string): HTMLButtonElement {
  const row = target.querySelector(selector);
  expect(row, `${selector} があること`).not.toBeNull();
  const found = [...(row as HTMLElement).querySelectorAll("button")].find(
    (button) => button.textContent?.trim() === label,
  );
  expect(found, `${selector} に「${label}」があること`).toBeDefined();
  return found as HTMLButtonElement;
}

function dialog(): HTMLElement {
  const found = target.querySelector("[data-confirm-copy]");
  expect(found, "複製のダイアログが開いていること").not.toBeNull();
  return found as HTMLElement;
}

function field(name: string): HTMLInputElement {
  const found = dialog().querySelector(`[name="${name}"]`);
  expect(found, `${name} の欄があること`).not.toBeNull();
  return found as HTMLInputElement;
}

function type(name: string, text: string): void {
  const input = field(name);
  input.value = text;
  input.dispatchEvent(new Event("input", { bubbles: true }));
  flushSync();
}

function check(name: string): void {
  const box = field(name);
  box.checked = true;
  box.dispatchEvent(new Event("change", { bubbles: true }));
  flushSync();
}

function flat(element: Element | null | undefined): string {
  return (element?.textContent ?? "").replace(/\s+/gu, " ").trim();
}

function writes(): Call[] {
  return calls.filter((call) => call.method !== "GET");
}

async function openOnMio(): Promise<ReturnType<typeof mount>> {
  const view = mount(CharacterList, { target });
  await vi.waitFor(() => {
    expect(activeShown()).toEqual(["aoi", "mio", "nar"]);
  });
  buttonIn('[data-active-character="mio"]', "複製して新しく始める").click();
  flushSync();
  return view;
}

beforeEach(() => {
  calls = [];
  characters = [AOI, MIO, NAR];
  archived = new Set();
  copyRefusal = null;
  archiveRefused = false;
  copyGate = null;
  release = () => {};
  window.location.hash = "";
  target = document.createElement("div");
  document.body.append(target);
  stubFetch();
});

afterEach(() => {
  vi.unstubAllGlobals();
  target.remove();
  window.location.hash = "";
});

describe("ダイアログ", () => {
  it("押した行のキャラクターを名乗り、押しただけでは何も送らない", async () => {
    const view = await openOnMio();

    expect(dialog().dataset["confirmCopy"]).toBe("mio");
    expect(flat(dialog())).toContain("澪（mio）の設定を写して");
    expect(writes()).toEqual([]);
    await unmount(view, { outro: false });
  });

  it("識別子の欄は、作成と同じ説明と記入例を出す", async () => {
    const view = await openOnMio();

    expect(flat(dialog().querySelector('[data-hint="copy_handle"]'))).toBe(HANDLE_RULES);
    expect(field("copy_handle").getAttribute("placeholder")).toBe(HANDLE_EXAMPLE);
    // 表示名の記入例は**元の表示名**（省くとそれになる）。
    expect(field("copy_display_name").getAttribute("placeholder")).toBe("澪");
    await unmount(view, { outro: false });
  });

  it("新しい識別子が空のうちは「複製する」を押せない", async () => {
    const view = await openOnMio();

    expect(buttonIn("[data-confirm-copy]", "複製する").disabled).toBe(true);
    type("copy_handle", "   ");
    expect(buttonIn("[data-confirm-copy]", "複製する").disabled).toBe(true);
    type("copy_handle", "mio-v2");
    expect(buttonIn("[data-confirm-copy]", "複製する").disabled).toBe(false);
    await unmount(view, { outro: false });
  });

  it("やめると閉じて、何も送らない", async () => {
    const view = await openOnMio();
    type("copy_handle", "mio-v2");

    buttonIn("[data-confirm-copy]", "やめる").click();
    flushSync();

    expect(target.querySelector("[data-confirm-copy]")).toBeNull();
    expect(writes()).toEqual([]);
    await unmount(view, { outro: false });
  });
});

describe("複製する", () => {
  it("押した行の識別子へ、新しい識別子だけを送る（表示名が空なら送らない）。一覧に新しい行が出る", async () => {
    const view = await openOnMio();
    type("copy_handle", "mio-v2");

    buttonIn("[data-confirm-copy]", "複製する").click();

    await vi.waitFor(() => {
      expect(activeShown()).toEqual(["aoi", "mio", "nar", "mio-v2"]);
    });
    expect(writes()).toEqual([
      { method: "POST", url: "/admin/characters/mio/copies", body: { handle: "mio-v2" } },
    ]);
    expect(target.querySelector("[data-confirm-copy]")).toBeNull();
    expect(flat(target.querySelector('[data-copied="mio-v2"]'))).toBe(
      "mio を複製して mio-v2 を作りました。",
    );
    expect(window.location.hash).toBe("");
    await unmount(view, { outro: false });
  });

  it("表示名を書けば、それも送る", async () => {
    const view = await openOnMio();
    type("copy_handle", "mio-v2");
    type("copy_display_name", "澪（二代目）");

    buttonIn("[data-confirm-copy]", "複製する").click();

    await vi.waitFor(() => {
      expect(writes()).toHaveLength(1);
    });
    expect(writes()).toEqual([
      {
        method: "POST",
        url: "/admin/characters/mio/copies",
        body: { handle: "mio-v2", display_name: "澪（二代目）" },
      },
    ]);
    await unmount(view, { outro: false });
  });

  it("断られたら、サーバの理由をダイアログに出し、ダイアログは開いたまま", async () => {
    copyRefusal = {
      status: 409,
      code: "character_already_exists",
      message: "同じ識別子のキャラクターが既に存在します",
    };
    const view = await openOnMio();
    type("copy_handle", "nar");

    buttonIn("[data-confirm-copy]", "複製する").click();

    await vi.waitFor(() => {
      expect(dialog().querySelector('[data-copy-failure="mio"]')).not.toBeNull();
    });
    expect(flat(dialog().querySelector('[data-copy-failure="mio"]'))).toBe(
      "複製できませんでした: 同じ識別子のキャラクターが既に存在します",
    );
    expect(field("copy_handle").value).toBe("nar");
    // **断られた後は「送っている間」の錠が外れる**（直して送り直せる・別の行から複製し直せる）。
    expect(buttonIn("[data-confirm-copy]", "複製する").disabled).toBe(false);
    expect(field("copy_handle").disabled).toBe(false);
    expect(copyButtonsDisabled("data-active-character", ["aoi", "mio", "nar"])).toEqual({
      aoi: false,
      mio: false,
      nar: false,
    });
    await unmount(view, { outro: false });
  });
});

describe("元のキャラクターをしまう", () => {
  it("複製に成功してから、押した行へ `archived: true` を送る（順番まで）", async () => {
    const view = await openOnMio();
    type("copy_handle", "mio-v2");
    check("copy_archive_source");

    buttonIn("[data-confirm-copy]", "複製する").click();

    await vi.waitFor(() => {
      expect(archivedShown()).toEqual(["mio"]);
    });
    expect(writes()).toEqual([
      { method: "POST", url: "/admin/characters/mio/copies", body: { handle: "mio-v2" } },
      { method: "PATCH", url: "/admin/characters/mio", body: { archived: true } },
    ]);
    expect(activeShown()).toEqual(["aoi", "nar", "mio-v2"]);
    await unmount(view, { outro: false });
  });

  it("複製に失敗したら、しまわない（`PATCH` を1本も送らない）", async () => {
    copyRefusal = {
      status: 400,
      code: "character_handle_charset",
      message: "キャラクター識別子に使えない文字が含まれています",
    };
    const view = await openOnMio();
    type("copy_handle", "Mio");
    check("copy_archive_source");

    buttonIn("[data-confirm-copy]", "複製する").click();

    await vi.waitFor(() => {
      expect(dialog().querySelector('[data-copy-failure="mio"]')).not.toBeNull();
    });
    expect(writes()).toEqual([
      { method: "POST", url: "/admin/characters/mio/copies", body: { handle: "Mio" } },
    ]);
    expect(archived.size).toBe(0);
    await unmount(view, { outro: false });
  });

  it("しまえなかったら、作れたことと、しまえなかったことの両方を言う（性格値の画面へは移らない）", async () => {
    archiveRefused = true;
    const view = await openOnMio();
    type("copy_handle", "mio-v2");
    check("copy_archive_source");
    check("copy_restart_stats");

    buttonIn("[data-confirm-copy]", "複製する").click();

    await vi.waitFor(() => {
      expect(target.querySelector('[data-copied="mio-v2"]')).not.toBeNull();
    });
    const notice = target.querySelector('[data-copied="mio-v2"]') as HTMLElement;
    expect(notice.getAttribute("role")).toBe("alert");
    expect(flat(notice)).toContain("mio を複製して mio-v2 を作りましたが、元のキャラクターをしまえませんでした");
    expect(flat(notice)).toContain("しまえませんでした（テスト）");
    expect(notice.querySelector("a")?.getAttribute("href")).toBe("#/stats/mio-v2");
    expect(window.location.hash).toBe("");
    await unmount(view, { outro: false });
  });
});

describe("続けて性格値を入れ直す", () => {
  it("複製の後に、新しいキャラクターの性格値の画面へ移る（元はしまわない）", async () => {
    const view = await openOnMio();
    type("copy_handle", "mio-v2");
    check("copy_restart_stats");

    buttonIn("[data-confirm-copy]", "複製する").click();

    await vi.waitFor(() => {
      expect(window.location.hash).toBe("#/stats/mio-v2");
    });
    expect(writes()).toEqual([
      { method: "POST", url: "/admin/characters/mio/copies", body: { handle: "mio-v2" } },
    ]);
    await unmount(view, { outro: false });
  });

  it("しまうのと一緒に選べば、複製 → しまう → 移る の順", async () => {
    const view = await openOnMio();
    type("copy_handle", "mio-v2");
    check("copy_restart_stats");
    check("copy_archive_source");

    buttonIn("[data-confirm-copy]", "複製する").click();

    await vi.waitFor(() => {
      expect(window.location.hash).toBe("#/stats/mio-v2");
    });
    expect(writes()).toEqual([
      { method: "POST", url: "/admin/characters/mio/copies", body: { handle: "mio-v2" } },
      { method: "PATCH", url: "/admin/characters/mio", body: { archived: true } },
    ]);
    await unmount(view, { outro: false });
  });

  it("しまえなかった知らせの「性格値と変容へ」は、入れ直すを選んだときだけ出る", async () => {
    archiveRefused = true;
    const view = await openOnMio();
    type("copy_handle", "mio-v2");
    check("copy_archive_source");

    buttonIn("[data-confirm-copy]", "複製する").click();

    await vi.waitFor(() => {
      expect(target.querySelector('[data-copied="mio-v2"]')).not.toBeNull();
    });
    const notice = target.querySelector('[data-copied="mio-v2"]') as HTMLElement;
    expect(flat(notice)).toContain("元のキャラクターをしまえませんでした");
    expect(notice.querySelectorAll("a")).toHaveLength(0);
    expect(window.location.hash).toBe("");
    await unmount(view, { outro: false });
  });

  it("対照: 選ばなければ移らない", async () => {
    const view = await openOnMio();
    type("copy_handle", "mio-v2");

    buttonIn("[data-confirm-copy]", "複製する").click();

    await vi.waitFor(() => {
      expect(target.querySelector('[data-copied="mio-v2"]')).not.toBeNull();
    });
    expect(window.location.hash).toBe("");
    await unmount(view, { outro: false });
  });
});

/** その表の各行の「複製して新しく始める」が押せないか（行の識別子 → `disabled`）。 */
function copyButtonsDisabled(rowAttribute: string, handles: string[]): Record<string, boolean> {
  return Object.fromEntries(
    handles.map((handle) => [
      handle,
      buttonIn(`[${rowAttribute}="${handle}"]`, "複製して新しく始める").disabled,
    ]),
  );
}

describe("送っている間（ADR-0068 §決定5）", () => {
  it("どの行の「複製して新しく始める」も押せない。返ったら押せるように戻る", async () => {
    holdCopies();
    const view = await openOnMio();
    type("copy_handle", "mio-v2");
    expect(copyButtonsDisabled("data-active-character", ["aoi", "mio", "nar"])).toEqual({
      aoi: false,
      mio: false,
      nar: false,
    });

    buttonIn("[data-confirm-copy]", "複製する").click();
    await vi.waitFor(() => {
      expect(writes()).toHaveLength(1);
    });
    flushSync();

    expect(copyButtonsDisabled("data-active-character", ["aoi", "mio", "nar"])).toEqual({
      aoi: true,
      mio: true,
      nar: true,
    });
    // 押しても（押せないので）ダイアログは元の行のまま。
    buttonIn('[data-active-character="nar"]', "複製して新しく始める").click();
    flushSync();
    expect(dialog().dataset["confirmCopy"]).toBe("mio");

    release();
    await vi.waitFor(() => {
      expect(activeShown()).toEqual(["aoi", "mio", "nar", "mio-v2"]);
    });
    expect(target.querySelector("[data-confirm-copy]")).toBeNull();
    expect(flat(target.querySelector('[data-copied="mio-v2"]'))).toBe(
      "mio を複製して mio-v2 を作りました。",
    );
    expect(
      copyButtonsDisabled("data-active-character", ["aoi", "mio", "nar", "mio-v2"]),
    ).toEqual({ aoi: false, mio: false, nar: false, "mio-v2": false });
    expect(writes()).toEqual([
      { method: "POST", url: "/admin/characters/mio/copies", body: { handle: "mio-v2" } },
    ]);
    await unmount(view, { outro: false });
  });

  it("「複製する」を二重に押しても、要求は1本だけ", async () => {
    holdCopies();
    const view = await openOnMio();
    type("copy_handle", "mio-v2");

    // **描き直しを挟まずに2回押す**（ボタンが押せなくなる前の2回目も、送る側で止まること）。
    const send = buttonIn("[data-confirm-copy]", "複製する");
    send.click();
    send.click();
    flushSync();
    buttonIn("[data-confirm-copy]", "複製する").click();

    release();
    await vi.waitFor(() => {
      expect(target.querySelector('[data-copied="mio-v2"]')).not.toBeNull();
    });
    expect(writes()).toEqual([
      { method: "POST", url: "/admin/characters/mio/copies", body: { handle: "mio-v2" } },
    ]);
    await unmount(view, { outro: false });
  });
});

describe("しまったキャラクターから複製する（ADR-0068 §決定5）", () => {
  it("しまった一覧の真ん中の行から複製でき、「元をしまう」は出ず、`PATCH` は1本も出ない", async () => {
    archived = new Set(["aoi", "mio", "nar"]);
    const view = mount(CharacterList, { target });
    await vi.waitFor(() => {
      expect(archivedShown()).toEqual(["aoi", "mio", "nar"]);
    });
    expect(activeShown()).toEqual([]);

    buttonIn('[data-archived-character="mio"]', "複製して新しく始める").click();
    flushSync();
    expect(dialog().dataset["confirmCopy"]).toBe("mio");
    expect(flat(dialog())).toContain("澪（mio）の設定を写して");
    // しまった元をしまう選択肢は意味が無いので、欄ごと出さない。
    expect(dialog().querySelector('[name="copy_archive_source"]')).toBeNull();
    expect(dialog().querySelector('[name="copy_restart_stats"]')).not.toBeNull();

    holdCopies();
    type("copy_handle", "mio-v2");
    buttonIn("[data-confirm-copy]", "複製する").click();
    await vi.waitFor(() => {
      expect(writes()).toHaveLength(1);
    });
    flushSync();
    // 送っている間は、しまった一覧の行の複製も押せない。
    expect(copyButtonsDisabled("data-archived-character", ["aoi", "mio", "nar"])).toEqual({
      aoi: true,
      mio: true,
      nar: true,
    });

    release();
    await vi.waitFor(() => {
      expect(activeShown()).toEqual(["mio-v2"]);
    });
    expect(archivedShown()).toEqual(["aoi", "mio", "nar"]);
    expect(writes()).toEqual([
      { method: "POST", url: "/admin/characters/mio/copies", body: { handle: "mio-v2" } },
    ]);
    await unmount(view, { outro: false });
  });
});
