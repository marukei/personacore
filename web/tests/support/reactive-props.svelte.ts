/**
 * **測定の中から、描いた部品の props を変える**（`mount` に渡す props を `$state` にする）。
 *
 * 普通のオブジェクトを `mount` に渡すと、後から値を変えても部品には届かない。`$state` の proxy なら、
 * 代入がそのまま部品の props の変化になる（置く側が `reloadKey` を進めるのと同じ）。
 * **runes を使うので、拡張子は `.svelte.ts`。**
 */
export function reactiveProps<T extends object>(initial: T): T {
  const props = $state(initial);
  return props;
}
