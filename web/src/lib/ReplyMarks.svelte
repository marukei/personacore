<script lang="ts">
  /**
   * **返答1つぶんの、印の付け外し**（作業単位 A-29b / ADR-0071 §決定6）。
   *
   * 判断（何を見せ、何を送り、届いた応答をどう採り、届いたばかりの返答がどれか）は `replyMarks.ts`。
   * ここは読む・送ると、描くだけ。**会話の画面（`ChatView.svelte`）には配線だけを置く。**
   *
   * # 見え方
   *
   * * **操作は畳んでおく**（「印を付ける」の釦1つ）。会話を読む邪魔をしない。
   * * **付いている印は、開かなくても読める**（「付いている印: …」の一言）。印が無ければ何も出さない。
   * * 開くと8つの釦（ADR-0073 で「空だった」を足した）が表の順に並び、**`aria-pressed` でどれが付いているかを名乗る。**
   *
   * # 付け外し
   *
   * * **押したら、すぐにその見え方にする**（送っている間も）。**成功の応答（その返答の印の全部）を正とする。**
   * * **送っている間は、その返答の次の押下を受けない**（二重押し・応答の前後）。**釦は `disabled` にしない** ——
   *   押せなくするとフォーカスが外れ、キーボードで操作していた人が場所を失う。`aria-disabled` で名乗るだけにする。
   * * **失敗したら、何が起きたかをその返答の所に出し、実際の印を読み直してそれを出す**（応答だけが失われた回は、
   *   保存されているかもしれない）。読み直せなければ、最後に確かめた印のまま、そう言う。
   * * **応答が、頼んだ返答のものでなければ採らない**（`responseMatches`）。
   *
   * # 届いたばかりの返答（`target.kind === "sent"`）
   *
   * **番号は、開いたときに会話を読む口で引き当てる**（`locateReply`。規則は `replyMarks.ts` の doc）。
   * **開くまで読まない** —— 送るたびに読みに行くと、届いたばかりの全部の回で会話を1回ずつ読むことになる。
   * **確かでなければ付けられないままにし、理由を出す**（取り違えた返答に印が付くのが一番悪い失敗）。
   *
   * ## 守れていないこと
   *
   * * **サーバが保存に失敗しても `[DONE]` は届く**（`src/server/relay.rs` の「保存の失敗で中継は壊さない」）。
   *   その回の組は会話に無い。**そのうえで、範囲の中に同じ発言と同じ返答の組がほかに1つあれば**、
   *   組の数が合ってしまい、その組を引き当てる。**ほかの画面が書いた組に限らない。** 送る前に過去を
   *   出していなかった回（読み込み終える前や、読み込めなかったときに送った回）と、出していた会話とは別の会話に
   *   着地した回は下限が無く、**会話の過去全体が範囲**なので、
   *   その会話の過去に同じ組が1つあるだけで起きる。画面からは保存の失敗が見えないので、ここでは防げない。
   * * **空の返答を引き直した回**（`src/server/relay.rs` の「本文が空なら最大2回引き直す」）は、画面に届いた生出力と
   *   保存された生出力が**違いうる**。保存は最後に送った回の生出力だけだが、画面には捨てた回が流した差分
   *   （空白・閉じタグなど）も前に連なる。**捨てた回が差分を1つも流していなければ一致し、ふつうに引き当てる。**
   *   流していれば一致しないので見つからず、ここからは付けられない（安全な側。過去のやり取りとして読み直せば付けられる）。
   *
   * # 告げ方
   *
   * **囲みは `aria-live="off"`。** 届いたばかりの返答の部品は、受信の本文を告げる囲み（`ChatView.svelte` の
   * `ol.turns`）の中に生える。**開くたびに8つの釦が読み上げの列へ積まれると、受信中の増分に割り込む。**
   * 失敗の一言は `role="alert"`、確かめている間は `role="status"` で、それぞれ自分で告げる。
   * 見張り番は `tests/live-region.test.ts` と `tests/reply-marks-view.test.ts`。
   *
   * # 追随しない
   *
   * **`handle` と `target` は作られたときのものを使う**（`untrack`）。部品は返答1つと一緒に生まれて消える
   * （会話の画面は返答の番号・回の番号で並べる）。**消えた後に届いた応答は、何も書かない**（`lifetime`）。
   */
  import { untrack } from "svelte";

  import {
    ApiRequestError,
    listSessionMessages,
    markReply,
    type MessageView,
    type ReplyMarkKind,
  } from "./api";
  import {
    LOCATE_PAGE_LIMIT,
    REPLY_MARK_KINDS,
    beginToggle,
    initialMarking,
    isBusy,
    locateReply,
    markLabel,
    marksOf,
    marksSummary,
    needsOlder,
    rereadSettled,
    responseMatches,
    shownMarks,
    toggleFailed,
    toggleSucceeded,
    unresolvedLine,
    type Marking,
    type ReplyTarget,
    type Unresolved,
  } from "./replyMarks";

  let { handle, target }: { handle: string; target: ReplyTarget } = $props();

  const fixed = untrack(() => ({ handle, target }));
  const componentId = $props.id();
  const panelId = `${componentId}-reply-marks`;

  /** **この部品が生きている間。** 消えたら、飛んでいる読み・送りを落とし、届いても書かない。 */
  const lifetime = new AbortController();
  $effect(() => {
    return () => {
      lifetime.abort();
    };
  });

  type Locating =
    | { kind: "idle" }
    | { kind: "locating" }
    | { kind: "unresolved"; reason: Unresolved };

  let open = $state(false);
  let messageId = $state<number | null>(
    fixed.target.kind === "known" ? fixed.target.messageId : null,
  );
  let locating = $state<Locating>({ kind: "idle" });
  let marking = $state<Marking>(
    initialMarking(fixed.target.kind === "known" ? fixed.target.marks : []),
  );

  const shown = $derived(shownMarks(marking));
  const summary = $derived(marksSummary(shown));
  const busy = $derived(isBusy(marking));

  function messageOf(error: unknown): string {
    if (error instanceof ApiRequestError) {
      return error.message;
    }
    return "予期しない失敗です";
  }

  function toggleOpen(): void {
    open = !open;
    if (open && messageId === null && locating.kind === "idle") {
      void locate();
    }
  }

  /** **届いたばかりの返答の番号を、会話を読んで引き当てる**（上の doc）。 */
  async function locate(): Promise<void> {
    const sent = fixed.target;
    if (sent.kind !== "sent") {
      return;
    }
    const sessionId = sent.sessionId;
    if (sessionId === null) {
      locating = { kind: "unresolved", reason: { kind: "no-session" } };
      return;
    }
    locating = { kind: "locating" };
    const bounds = sent.bounds();
    let collected: MessageView[] = [];
    let before: number | undefined = undefined;
    try {
      for (let page = 0; page < LOCATE_PAGE_LIMIT; page += 1) {
        const read = await listSessionMessages(fixed.handle, sessionId, before, lifetime.signal);
        if (lifetime.signal.aborted) {
          return;
        }
        collected = [...read.messages, ...collected];
        if (!needsOlder(read, bounds.after)) {
          const found = locateReply(collected, sent, bounds);
          if (found.kind === "found") {
            messageId = found.message.id;
            marking = initialMarking(found.message.marks);
            locating = { kind: "idle" };
            sent.onLocated(found.message.id);
          } else {
            locating = { kind: "unresolved", reason: { kind: found.kind } };
          }
          return;
        }
        before = read.messages[0]?.id;
      }
      locating = { kind: "unresolved", reason: { kind: "too-deep" } };
    } catch (error) {
      if (lifetime.signal.aborted) {
        return;
      }
      locating = { kind: "unresolved", reason: { kind: "unreadable", detail: messageOf(error) } };
    }
  }

  function retryLocate(): void {
    locating = { kind: "idle" };
    void locate();
  }

  /** **押した**（上の doc の「付け外し」）。 */
  async function toggle(kind: ReplyMarkKind): Promise<void> {
    const id = messageId;
    const sessionId = fixed.target.sessionId;
    if (id === null || sessionId === null) {
      return;
    }
    const begun = beginToggle(marking, kind);
    if (begun === null) {
      return;
    }
    marking = begun.next;
    try {
      const answered = await markReply(
        fixed.handle,
        sessionId,
        { message_id: id, kind: begun.request.kind, marked: begun.request.marked },
        lifetime.signal,
      );
      if (lifetime.signal.aborted) {
        return;
      }
      if (!responseMatches(answered, fixed.handle, sessionId, id)) {
        await failed(sessionId, id, "応答が別の返答のものでした");
        return;
      }
      marking = toggleSucceeded(answered.marks);
    } catch (error) {
      if (lifetime.signal.aborted) {
        return;
      }
      await failed(sessionId, id, messageOf(error));
    }
  }

  /**
   * **失敗した。** 言って、**その返答の行で終わるページを読み直し**（`before` は番号の次）、実際の印を出す。
   */
  async function failed(sessionId: number, id: number, detail: string): Promise<void> {
    marking = toggleFailed(marking, detail);
    let actual: unknown[] | null = null;
    try {
      const page = await listSessionMessages(fixed.handle, sessionId, id + 1, lifetime.signal);
      if (lifetime.signal.aborted) {
        return;
      }
      actual = marksOf(page.messages, id);
    } catch {
      if (lifetime.signal.aborted) {
        return;
      }
    }
    marking = rereadSettled(marking, actual);
  }
</script>

<div class="reply-marks" aria-live="off">
  {#if summary !== null}
    <span class="reply-marks-summary">{summary}</span>
  {/if}
  <button
    type="button"
    class="reply-marks-toggle"
    aria-expanded={open}
    aria-controls={open ? panelId : undefined}
    onclick={toggleOpen}>{open ? "印の操作を閉じる" : "印を付ける"}</button
  >
  {#if open}
    <div class="reply-marks-panel" id={panelId}>
      {#if messageId !== null}
        <div role="group" aria-label="この返答に付ける印" class="flex flex-wrap gap-2">
          {#each REPLY_MARK_KINDS as kind (kind)}
            <button
              type="button"
              class="min-h-9 px-3 text-ink-2 aria-pressed:bg-ink aria-pressed:font-semibold aria-pressed:text-paper"
              aria-label={`「${markLabel(kind)}」の印`}
              aria-pressed={shown.includes(kind) ? "true" : "false"}
              aria-disabled={busy ? "true" : undefined}
              onclick={() => void toggle(kind)}>{markLabel(kind)}</button
            >
          {/each}
        </div>
        {#if marking.pending !== null}
          <span class="muted" role="status">送っています…</span>
        {:else if marking.rereading}
          <span class="muted" role="status">いまの印を読み直しています…</span>
        {/if}
      {:else if locating.kind === "locating"}
        <span class="muted" role="status">この返答を、保存された会話の中で確かめています…</span>
      {:else if locating.kind === "unresolved"}
        <span class="reply-marks-reason">{unresolvedLine(locating.reason)}</span>
        {#if locating.reason.kind === "unreadable"}
          <button type="button" onclick={retryLocate}>もう一度確かめる</button>
        {/if}
      {/if}
    </div>
  {/if}
  {#if marking.error !== null}
    <p class="error" role="alert">{marking.error}</p>
  {/if}
</div>

<style>
  /* **枠・字・色は `src/app.css` にある**（作業単位 D-10）。ここは並べ方と、控えめな見た目だけ。 */

  .reply-marks {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 0.25rem 0.75rem;
    margin-top: 0.2rem;
    font-size: 0.8rem;
  }

  .reply-marks-summary {
    color: var(--color-ink-2);
  }

  /*
   * **開く釦は、地の文より目立たせない**（会話を読む邪魔をしない）。枠と地を消し、字を小さく薄くする。
   * **押せる高さは残す**（2rem）。フォーカスの輪は土台のまま（`:focus-visible` / `src/app.css`）。
   */
  .reply-marks-toggle {
    min-height: 2rem;
    padding: 0 0.5rem;
    border-color: transparent;
    background: none;
    color: var(--color-muted);
    font-size: 0.8rem;
  }

  .reply-marks-panel {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 0.25rem 0.75rem;
    flex-basis: 100%;
  }

  .reply-marks-reason {
    color: var(--color-muted);
  }

  .reply-marks > p {
    flex-basis: 100%;
    margin: 0;
  }
</style>
