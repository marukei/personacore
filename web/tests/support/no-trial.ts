/**
 * **上流モデルの画面の測定が返す `GET /admin/upstream/trial`**（作業単位 A-19 = marukei/personacore#37）。
 *
 * 上流モデルの画面は開くと「上流を短く試す」の節が前の結果を読む（`UpstreamTrial.svelte`）。
 * **台本や未知のパスを 404 にする代役は、この読みを失敗として画面に出す**（`role="alert"` が1つ増える）。
 * 会話の画面の `upstream-external.ts` と同じ形で、足す。
 *
 * **返すのは「まだ試していない」**（`trial: null`）。試験の2つのボタンのうち押せるのは「短く試す」だけで、何も読み直さない。
 * 試験の中身の測定は `upstream-trial-view.test.ts` と `upstream-panel-trial.test.ts` が持つ。
 */

/** 試験の口のパス。 */
export const TRIAL_PATH = "/admin/upstream/trial";

/** **その要求が試験の読みなら、「まだ試していない」を返す。** それ以外は `null`。 */
export function noTrialFor(url: string, method = "GET"): Promise<Response> | null {
  if (url !== TRIAL_PATH || method !== "GET") {
    return null;
  }
  return Promise.resolve({
    ok: true,
    status: 200,
    text: () => Promise.resolve(JSON.stringify({ trial: null })),
  } as unknown as Response);
}
