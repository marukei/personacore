<script lang="ts">
  /**
   * **上流を短く試す節**（作業単位 A-19 = marukei/personacore#37 / ADR-0074）。
   *
   * 判断（状態・読み直し続けるか・何と言うか）は `upstreamTrial.ts`。ここは読む・送る・描くだけ。
   * **上流モデルの画面（`UpstreamPanel.svelte`）には置くだけ**（差し替えの後の合図 `reloadKey` を渡す）。
   *
   * # 口（`api.ts`）
   *
   * | 操作 | 口 |
   * |---|---|
   * | 開いたとき・差し替えの後・走っている間の読み直し | `GET /admin/upstream/trial` |
   * | 「短く試す」 | `POST /admin/upstream/trial`（202 で始めた直後の記録。断られたら 409） |
   * | 「止める」 | `DELETE /admin/upstream/trial`（送っている依頼ごと打ち切り、試験が落ちてから、そこまでの結果） |
   *
   * # 読み直し
   *
   * * **走っている間だけ**、`pollIntervalMs` ごとに読み直す（`keepsReading`）。**1回の失敗で諦めない**（失敗は見せる）。
   *   **上限の回数は付けない**（ADR-0074 §決定5 —— 全体の時間の上限は置かない。遅い機では長くかかるだけ）。
   * * **始める・止めるの応答を待つ間は読み直さない**（その応答が次の状態を決める）。
   * * **画面を離れたら止める**（タイマーを外し、飛んでいる読みを落とす）。試験そのものはサーバで続き、
   *   戻れば開いたときの読みで途中経過が見える。
   * * **古い応答で新しい状態を巻き戻さない**（`ticket` / `UpstreamPanel.svelte` と同じ考え）。読み・始める・止めるの
   *   どれも、出すときに番号を進め、着いた応答の番号が古ければ捨てる。
   * * **`reloadKey` が変わったら読み直す**（上流の差し替えの後。サーバは上流に触る差し替えで結果を捨てるので、
   *   古い結果を見せ続けない / ADR-0074 §決定6）。結果が無くなっていたら、消えたと言う。
   *
   * # 押す
   *
   * * **「短く試す」と「止める」は、いつも2つ並べて置き、使えない側を押せなくする**（`{#if}` で入れ替えない）。
   *   入れ替えると、(a) 押した・終わった瞬間にフォーカスのある要素が消えて、フォーカスが本文の外へ落ちる、
   *   (b) 同じ位置で入れ替わるので、素早い二度押しの2回目が「止める」に当たり、始めた直後に止まる。
   * * **押せないことは `aria-disabled` で名乗るだけにし、`disabled` にしない**（`ReplyMarks.svelte` / `ChatView.svelte` と同じ）。
   *   HTML の決まりでは、フォーカスのある要素が `disabled` になると押せる場所でなくなり、フォーカスは文書へ戻される
   *   （押した直後に自分で押せなくなるボタンが、キーボードで操作している人の場所を奪う）。押下は関数の頭で捨てる。
   * * **二重押しで2つ送らない** —— 押した瞬間に待っている印を立て、印が立っている間の押下は捨てる
   *   （名乗りが描かれるのは次の描画なので、それだけでは同じ瞬間の2回目を止められない）。
   * * **断られたら（409 等）サーバの文をそのまま、既存の断りと同じ作法（`role="alert"`）で言う。前の結果は消さない。**
   *   **断られたら、最初の読みの前後によらず1回読み直す**（別のタブで走っている試験が見えるように）。読み直しが
   *   失敗しても、断りの文と前の結果は残す。**走っていた試験が走っていない状態に変わったのを見たら**（読み直し・止めた応答）、
   *   断りの文を消す（別のところで走っていた試験への断りは、その試験が終われば古くなる）。
   * * **止める依頼の応答を待つ間は、そう言って「止める」を押せなくする。** サーバは、いま送っている依頼の終わりを待たず、
   *   依頼ごと打ち切る（`src/server/trial/gate.rs` の `abort`）ので、待ちは短い。
   *
   * # 描く
   *
   * * **返答は信頼できない入力。** `{@html}` を使わず、文字として出す（既定は `<details>` に畳む）。
   * * **分かったことはサーバの文のまま**（`findings[].message`）。値の候補は文字で示すだけで、写すボタンも自動入力も作らない。
   * * **`<details>` は往復の番号で並べる**ので、読み直しで作り直されない（利用者が開いた返答は開いたまま）。
   * * **告げる容れ物（`role="status"`）は、中身が変わる前から置く**（`tests/live-region.test.ts` の冒頭と同じ理由）。
   *
   * **ユーティリティと、土台の `.note` / `.muted` / `.error` で組む**（`<style>` は持たない / ADR-0040 §決定4）。
   */
  import { untrack } from "svelte";

  import {
    ApiRequestError,
    getUpstreamTrial,
    startUpstreamTrial,
    stopUpstreamTrial,
    type TrialView,
  } from "./api";
  import {
    CANDIDATE_GUIDANCE,
    DISCARDED_LINE,
    FINISHED_LINE,
    LOADING_LINE,
    RUNNING_NO_CANDIDATES,
    RUN_COLUMNS,
    START_LABEL,
    STARTING_LINE,
    STOPPED_NO_CANDIDATES,
    STOPPING_LINE,
    STOP_LABEL,
    TIMES_NOTE,
    TRIAL_HEADING,
    TRIAL_INTRO,
    TURN_COLUMNS,
    UNREADABLE_DETAIL,
    armHeading,
    candidateRows,
    extractionLine,
    factRows,
    findingHead,
    findingTone,
    hasCandidate,
    keepsReading,
    loadFailureLine,
    phaseOf,
    pollFailureLine,
    progressLine,
    readTrial,
    refusalLine,
    replyText,
    runRow,
    stopFailureLine,
    stoppedLine,
    turnRow,
    unknownStateLine,
  } from "./upstreamTrial";

  let {
    pollIntervalMs = 2000,
    reloadKey = 0,
  }: {
    /**
     * **走っている間に読み直す間隔**（ミリ秒）。**測定由来の値ではない** —— 外しても、途中経過の移り変わりが
     * 遅れて見えるだけで、何も壊れない。テストは短くして回す。
     */
    pollIntervalMs?: number;
    /** **変わったら読み直す合図**（上流の差し替えの後に、置く側が進める）。値そのものに意味は無い。 */
    reloadKey?: number;
  } = $props();

  const componentId = $props.id();
  const headingId = `${componentId}-trial`;

  /** **いまの試験**（`null` は、まだ無い・捨てられた）。 */
  let trial = $state<TrialView | null>(null);
  /** **最初の読みが済んだか**（済むまで `LOADING_LINE` を出す）。 */
  let loaded = $state(false);
  /** 開いたとき・差し替えの後の読みの失敗。 */
  let loadError = $state<string | null>(null);
  /** 走っている間の読み直しの失敗（**諦めない** —— 読み直しは続ける）。 */
  let pollError = $state<string | null>(null);
  /** 始める依頼が断られた理由（次に押したら消す）。 */
  let refusal = $state<string | null>(null);
  /** 止める依頼の失敗。 */
  let stopError = $state<string | null>(null);
  /** 始める依頼の応答を待っているか。 */
  let starting = $state(false);
  /** 止める依頼の応答を待っているか。 */
  let stopping = $state(false);
  /** 差し替えの後に読み直したら、結果が無くなっていたか。 */
  let discarded = $state(false);
  /** いまの試験の状態（試験が無ければ `null`）。 */
  const phase = $derived(trial === null ? null : phaseOf(trial));
  /**
   * **読みが1回済むたびに進む**（同じ途中経過・同じ失敗が続いても、次の読み直しを予約し直すため）。
   */
  let reads = $state(0);

  /** **いちばん新しい依頼の番号。** 着いた応答の番号がこれより古ければ捨てる。**描画には使わない。** */
  let ticket = 0;

  /** **この部品が生きている間。** 消えたら、飛んでいる依頼を落とし、届いても書かない。 */
  const lifetime = new AbortController();
  $effect(() => {
    return () => {
      lifetime.abort();
    };
  });

  function messageOf(thrown: unknown): string {
    if (thrown instanceof ApiRequestError) {
      return thrown.message;
    }
    return "予期しない失敗です";
  }

  /**
   * **見えていた試験が走っていて、次の状態では走っていないなら、断りの文を消す**（読み直し・止めた応答で採る前に呼ぶ）。
   *
   * 別のところで走っている試験があるときの断り（「もう走っています」）は、その試験が終われば古くなり、
   * 「試し終えました。」と食い違う。**走っていないまま断られた・読み直しが失敗した**ときは、ここを通らないか
   * 走っていた試験が無いので、断りの文は残る。
   */
  function clearRefusalIfEnded(next: TrialView | null): void {
    if (keepsReading(trial) && !keepsReading(next)) {
      refusal = null;
    }
  }

  /** 読みの種類（失敗の言い方が違う。`switch` は差し替えの後の読み）。 */
  type ReadKind = "open" | "poll" | "switch";

  async function read(kind: ReadKind): Promise<void> {
    ticket += 1;
    const mine = ticket;
    const had = trial !== null;
    try {
      const raw = await getUpstreamTrial(lifetime.signal);
      if (lifetime.signal.aborted || mine !== ticket) {
        return;
      }
      const found = readTrial(raw);
      if (found.kind === "unreadable") {
        if (kind === "poll") {
          pollError = UNREADABLE_DETAIL;
        } else {
          loadError = UNREADABLE_DETAIL;
        }
      } else {
        const next = found.kind === "trial" ? found.trial : null;
        clearRefusalIfEnded(next);
        // **見えていた結果が無くなったら、消えたと言う**（差し替えの後の読みでも、走っている間の読み直しでも ——
        // 別の画面からの差し替えや再起動でも消える）。新しい結果が来たら言わない。
        discarded = next === null && (had || discarded);
        trial = next;
        loadError = null;
        pollError = null;
      }
    } catch (thrown) {
      if (lifetime.signal.aborted || mine !== ticket) {
        return;
      }
      if (kind === "poll") {
        pollError = messageOf(thrown);
      } else {
        loadError = messageOf(thrown);
      }
    }
    loaded = true;
    reads += 1;
  }

  /** **「短く試す」が押せるか**（走っている間・始める / 止めるの応答を待つ間は押せない）。 */
  const canStart = $derived(phase !== "running" && !starting && !stopping);
  /** **「止める」が押せるか**（走っている間だけ。始める / 止めるの応答を待つ間は押せない）。 */
  const canStop = $derived(phase === "running" && !starting && !stopping);

  /** **「短く試す」**（上の doc の「押す」）。押せないときの押下は捨てる（`aria-disabled` は押下を止めない）。 */
  async function start(): Promise<void> {
    if (starting || stopping || phase === "running") {
      return;
    }
    starting = true;
    refusal = null;
    stopError = null;
    ticket += 1;
    const mine = ticket;
    try {
      const raw = await startUpstreamTrial(lifetime.signal);
      if (lifetime.signal.aborted || mine !== ticket) {
        return;
      }
      const found = readTrial(raw);
      if (found.kind === "trial") {
        trial = found.trial;
        discarded = false;
        loadError = null;
        pollError = null;
        loaded = true;
      } else {
        // **始めたのに試験が読めない。** 何が起きているかを読みに行く。
        loadError = UNREADABLE_DETAIL;
        void read("open");
      }
    } catch (thrown) {
      if (lifetime.signal.aborted) {
        return;
      }
      refusal = refusalLine(messageOf(thrown));
      // **前の結果は消さない。** 最初の読みの前後によらず、1回読み直す（別のタブで走っている試験が見えるように）。
      // 読み直しが失敗しても、`read` は前の結果も断りの文も消さない。
      void read("open");
    } finally {
      starting = false;
    }
  }

  /** **「止める」**（上の doc の「押す」）。押せないときの押下は捨てる（`aria-disabled` は押下を止めない）。 */
  async function stop(): Promise<void> {
    // **`starting` は `phase` の検査と重ならない** —— 始める応答を待つ間に `reloadKey` が進むと、その読みは `start()` より
    // 新しい番号を持つので採られ、`starting` のまま `phase` が `running` になる（見張り番は view の
    // 「始める応答を待つ間に走っている試験が見えても、「止める」は押せず、押しても送らない」）。
    if (stopping || starting || phase !== "running") {
      return;
    }
    stopping = true;
    stopError = null;
    ticket += 1;
    const mine = ticket;
    try {
      const raw = await stopUpstreamTrial(lifetime.signal);
      if (lifetime.signal.aborted || mine !== ticket) {
        return;
      }
      const found = readTrial(raw);
      if (found.kind === "unreadable") {
        stopError = stopFailureLine(UNREADABLE_DETAIL);
      } else {
        const next = found.kind === "trial" ? found.trial : null;
        clearRefusalIfEnded(next);
        trial = next;
        pollError = null;
      }
    } catch (thrown) {
      if (lifetime.signal.aborted) {
        return;
      }
      stopError = stopFailureLine(messageOf(thrown));
    } finally {
      stopping = false;
    }
  }

  // **開いたとき、と `reloadKey` が変わったときに読む**（1回目は開いたときの読み、2回目からは差し替えの後の読み）。
  let seenKey: number | null = null;
  $effect(() => {
    const key = reloadKey;
    untrack(() => {
      const kind: ReadKind = seenKey === null ? "open" : "switch";
      seenKey = key;
      void read(kind);
    });
  });

  // **走っている間だけ、読み直す。** 読みが済むたび（`reads`）・状態が変わるたびに、次の1回を予約し直す。
  $effect(() => {
    void reads;
    const current = trial;
    if (!keepsReading(current) || starting || stopping) {
      return;
    }
    const timer = setTimeout(() => {
      void read("poll");
    }, pollIntervalMs);
    return () => {
      clearTimeout(timer);
    };
  });

</script>

<section class="mt-8 flex flex-col gap-4" aria-labelledby={headingId}>
  <h2 id={headingId} class="m-0">{TRIAL_HEADING}</h2>
  {#each TRIAL_INTRO as paragraph (paragraph)}
    <p class="note m-0">{paragraph}</p>
  {/each}

  <!--
    **2つのボタンをいつも並べて置き、使えない側を `aria-disabled` で押せなくする**（上の doc の「押す」）。
    **要素を作り直さない**（`{#if}` で入れ替えると、フォーカスが落ち、二度押しの2回目が隣のボタンに当たる）。
  -->
  <div class="flex flex-wrap items-center gap-x-3 gap-y-2">
    <button
      type="button"
      class="primary aria-disabled:cursor-not-allowed aria-disabled:opacity-55"
      aria-disabled={canStart ? undefined : "true"}
      onclick={() => void start()}>{START_LABEL}</button
    >
    <button
      type="button"
      class="aria-disabled:cursor-not-allowed aria-disabled:opacity-55"
      aria-disabled={canStop ? undefined : "true"}
      onclick={() => void stop()}>{STOP_LABEL}</button
    >
  </div>

  <!--
    **いまの様子**（最初の読みを待つ間・走っている段と数・終わった・止めた理由・始めている・止めている）。
    **容れ物は中身が変わる前から置く**（現れた中身が告げられるように）。
  -->
  <div class="flex flex-col gap-1" role="status" aria-label="試験の様子">
    {#if !loaded}
      <p class="muted m-0">{LOADING_LINE}</p>
    {:else if trial === null}
      {#if discarded}
        <p class="m-0">{DISCARDED_LINE}</p>
      {/if}
    {:else if phase === "running"}
      <p class="m-0">{progressLine(trial)}</p>
    {:else if phase === "finished"}
      <p class="m-0">{FINISHED_LINE}</p>
    {:else if phase === "stopped"}
      <p class="m-0">{stoppedLine(trial.stopped_by)}</p>
      <p class="m-0">{STOPPED_NO_CANDIDATES}</p>
    {:else}
      <p class="m-0">{unknownStateLine(trial.state)}</p>
    {/if}
    {#if starting}
      <p class="muted m-0">{STARTING_LINE}</p>
    {/if}
    {#if stopping}
      <p class="muted m-0">{STOPPING_LINE}</p>
    {/if}
  </div>

  {#if refusal !== null}
    <p class="error m-0" role="alert">{refusal}</p>
  {/if}
  {#if stopError !== null}
    <p class="error m-0" role="alert">{stopError}</p>
  {/if}
  {#if loadError !== null}
    <p class="error m-0" role="alert">{loadFailureLine(loadError)}</p>
  {/if}
  {#if pollError !== null}
    <p class="error m-0" role="alert">{pollFailureLine(pollError)}</p>
  {/if}

  {#if trial !== null}
    {#if phase === "finished"}
      <!-- **分かったこと**（サーバの文のまま。見出しの文字で「問題なし」と「気をつけること」を分ける —— 色だけに頼らない）。 -->
      <div class="flex flex-col gap-2">
        <h3 class="m-0 text-base font-semibold">分かったこと</h3>
        <ul class="m-0 flex list-none flex-col gap-2 p-0">
          {#each trial.findings as finding, index (index)}
            <li
              class={[
                "flex flex-wrap items-baseline gap-x-3 gap-y-1 rounded-lg border px-4 py-3 text-sm",
                findingTone(finding.kind) === "clear" ? "border-read bg-read-bg" : "border-warn bg-warn-bg",
              ]}
            >
              <strong class={findingTone(finding.kind) === "clear" ? "text-read" : "text-warn"}
                >{findingHead(finding.kind)}</strong
              >
              <span class="min-w-0 wrap-anywhere">{finding.message}</span>
            </li>
          {/each}
        </ul>
      </div>
      <!-- **値の候補**（文字で示すだけ。写すボタン・自動入力は作らない —— 書くのは利用者）。 -->
      <div class="flex flex-col gap-2">
        <h3 class="m-0 text-base font-semibold">値の候補</h3>
        <dl class="m-0 grid grid-cols-[max-content_minmax(0,1fr)] gap-x-4 gap-y-1.5 text-sm">
          {#each candidateRows(trial.candidates) as [field, value] (field)}
            <div class="contents">
              <dt class="font-mono text-ink-2">{field}</dt>
              <dd class="m-0 font-mono">{value}</dd>
            </div>
          {/each}
        </dl>
        <!-- **候補が1つも無ければ、書く場所の案内は出さない**（書くものが無い）。 -->
        {#if hasCandidate(trial.candidates)}
          <p class="note m-0">{CANDIDATE_GUIDANCE}</p>
        {/if}
      </div>
    {:else if phase === "running"}
      <p class="note m-0">{RUNNING_NO_CANDIDATES}</p>
    {/if}

    <div class="flex flex-col gap-2">
      <h3 class="m-0 text-base font-semibold">何で測ったか</h3>
      <dl class="m-0 grid grid-cols-[max-content_minmax(0,1fr)] gap-x-4 gap-y-1.5 text-sm">
        {#each factRows(trial) as [label, value] (label)}
          <div class="contents">
            <dt class="text-muted">{label}</dt>
            <dd class="m-0 break-all">{value}</dd>
          </div>
        {/each}
      </dl>
    </div>

    {#each trial.conversation as arm, armIndex (armIndex)}
      <div class="flex flex-col gap-2">
        <h3 class="m-0 text-base font-semibold">{armHeading(arm.reasoning_effort)}</h3>
        <table class="text-sm">
          <thead>
            <tr>
              {#each TURN_COLUMNS as column (column)}
                <th scope="col">{column}</th>
              {/each}
            </tr>
          </thead>
          <tbody>
            {#each arm.turns as turn, index (index)}
              <tr>
                {#each turnRow(turn, index) as cell, cellIndex (cellIndex)}
                  <td class="wrap-anywhere">{cell}</td>
                {/each}
              </tr>
            {/each}
          </tbody>
        </table>
        <!-- **返答は文字として出す**（信頼できない入力。`{@html}` を使わない）。既定は畳む。 -->
        {#each arm.turns as turn, index (index)}
          <details class="text-sm">
            <summary class="cursor-pointer text-ink-2">{index + 1} 往復目の返答を読む</summary>
            <p class="muted mt-2 mb-1">発言: {turn.user}</p>
            <p class="m-0 whitespace-pre-wrap wrap-anywhere">{replyText(turn.reply)}</p>
          </details>
        {/each}
      </div>
    {/each}
    {#if trial.conversation.length > 0}
      <p class="note m-0">{TIMES_NOTE}</p>
    {/if}

    <div class="flex flex-col gap-2">
      <h3 class="m-0 text-base font-semibold">記憶の抽出</h3>
      <p class="m-0 text-sm">{extractionLine(trial.extraction, phaseOf(trial))}</p>
      {#if trial.extraction.runs.length > 0}
        <table class="text-sm">
          <thead>
            <tr>
              {#each RUN_COLUMNS as column (column)}
                <th scope="col">{column}</th>
              {/each}
            </tr>
          </thead>
          <tbody>
            {#each trial.extraction.runs as run, index (index)}
              <tr>
                {#each runRow(run, index) as cell, cellIndex (cellIndex)}
                  <td class="wrap-anywhere">{cell}</td>
                {/each}
              </tr>
            {/each}
          </tbody>
        </table>
        {#each trial.extraction.runs as run, index (index)}
          <details class="text-sm">
            <summary class="cursor-pointer text-ink-2">{index + 1} 回目の応答を読む</summary>
            <p class="muted mt-2 mb-1">発言: {run.user}</p>
            <p class="m-0 whitespace-pre-wrap wrap-anywhere">{replyText(run.reply)}</p>
          </details>
        {/each}
      {/if}
    </div>
  {/if}
</section>
