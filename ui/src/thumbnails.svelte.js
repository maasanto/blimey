// Pixel thumbnails rendered by the engine (docs/api.md, Pixel thumbnail), so pickers show what
// the lights will do without re-implementing an effect.

import { request } from './engine.svelte.js';

/** Waits for a slider to settle before rendering a picker's worth of thumbnails. */
export const THUMBNAIL_DEBOUNCE_MS = 150;

/**
 * The grid side giving one thumbnail pixel per device pixel of a `cssPixels`-wide picture; the
 * engine renders at most its finest grid and the browser scales that up.
 */
export const thumbnailSide = (cssPixels) => Math.ceil(cssPixels * devicePixelRatio);

export class Thumbnails {
  /** Key → `POST /api/pixel-thumbnail` result, or null when it failed; replaced whole. */
  byKey = $state.raw({});
  /** Why thumbnails are missing, from the engine. */
  error = $state('');
  #generation = 0;
  /** Keys asked for since the last `load` or `clear`, rendering or in. */
  #asked = new Set();

  /**
   * Renders each `[key, layer, place]` as a one-layer cue in `song`'s time signature on a
   * `side` × `side` grid; what an earlier call returns late is dropped. `place` is as `add`'s.
   */
  load(variants, seed, song, side) {
    this.#generation += 1;
    this.#asked.clear();
    this.error = '';
    for (const [key, layer, place] of variants) this.add(key, layer, seed, song, side, place);
  }

  /**
   * As `load` for one more key, unless already asked for, keeping what's rendering. `place`
   * gives the `cycle` to render, 0 the first, and the `layer`'s index in its cue, for its seed.
   */
  add(key, layer, seed, song, side, { cycle = 0, layer: stackIndex = 0 } = {}) {
    if (this.#asked.has(key)) return;
    this.#asked.add(key);
    const current = this.#generation;
    const isCurrent = () => current === this.#generation && this.#asked.has(key);
    const query = new URLSearchParams({
      ...(song && { song }),
      side,
      ...(cycle && { cycle }),
      ...(stackIndex && { layer: stackIndex }),
    });
    request('POST', `/api/pixel-thumbnail?${query}`, { name: 'thumbnail', type: 'pixel', seed, layers: [layer] })
      .then((thumbnail) => {
        if (isCurrent()) this.byKey = { ...this.byKey, [key]: thumbnail };
      })
      .catch((failure) => {
        if (!isCurrent()) return;
        this.byKey = { ...this.byKey, [key]: null };
        this.error = failure.message;
      });
  }

  /** Drops every key but `keys`, and drops what is still rendering for the others. */
  keepOnly(keys) {
    for (const key of this.#asked) if (!keys.includes(key)) this.#asked.delete(key);
    this.byKey = Object.fromEntries(keys.filter((key) => key in this.byKey).map((key) => [key, this.byKey[key]]));
  }

  /** Drops every key and what is still rendering. */
  clear() {
    this.#generation += 1;
    this.#asked.clear();
    this.byKey = {};
  }
}

/**
 * The frame of `thumbnail` showing `now` ms into its loop, played over its `cycle_ms`, or
 * undefined without one. The same array until the next frame is due, so a `{@const}` of it
 * redraws only then.
 */
export function frameAt(thumbnail, now) {
  if (!thumbnail) return undefined;
  const { frames } = thumbnail;
  return frames[Math.floor((now * frames.length) / thumbnail.cycle_ms) % frames.length];
}

/** Draws `frame` of `thumbnail` on `canvas`, one canvas pixel per thumbnail pixel. */
export function paint(canvas, thumbnail, frame) {
  const context = canvas.getContext('2d');
  if (!frame) return context.clearRect(0, 0, canvas.width, canvas.height);
  const image = context.createImageData(thumbnail.columns, thumbnail.rows);
  frame.forEach((colour, index) => {
    const rgb = parseInt(colour.slice(1), 16);
    image.data.set([rgb >> 16, (rgb >> 8) & 0xff, rgb & 0xff, 0xff], index * 4);
  });
  context.putImageData(image, 0, 0);
}
