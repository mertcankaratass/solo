/// Scroll control from app code, for scroll containers and virtual lists.

import type { NativeRenderer } from "@solo/core"
import { requireCapability } from "./capability.js"

/** A scroll position in pixels from the start of the content. */
export interface ScrollOffset {
  x: number
  y: number
}

/**
 * The `ref` of a `View` or `<div>`, and of a `VirtualList`. Offsets are
 * positive pixels, like DOM `scrollLeft`/`scrollTop`.
 *
 * Each method first flushes pending mutations, so content mounted just
 * before a call is in the native tree, and a scroll asked for before the
 * element's first frame, such as from the `ref` callback, applies when it
 * is first drawn. Whether an element scrolls is its
 * style, which can change: on one that does not scroll, `scrollOffset`
 * returns `{ x: 0, y: 0 }` and the other methods do nothing.
 */
export interface ScrollController {
  readonly id: number
  /** The current offset. */
  scrollOffset(): ScrollOffset
  /**
   * Scroll to `offset`. An axis left out keeps its offset. The offset is
   * clamped to the content: a negative one to 0, and one past the end to
   * the end when the next frame lays the content out.
   */
  scrollTo(offset: { x?: number; y?: number }): void
  /** Scroll the least distance that brings child or row `index` into view. */
  scrollToItem(index: number): void
}

function checkAxis(value: unknown, path: string): number | undefined {
  if (value === undefined) return undefined
  if (typeof value !== "number" || !Number.isFinite(value)) {
    throw new TypeError(`${path} must be a finite number`)
  }
  return value
}

/**
 * The `ScrollController` methods, shared by every node through its
 * prototype so that creating an element allocates nothing for them. They
 * read the element from `this.id`. The public offsets are positive and the
 * native ones negative; this is the one place that converts between them.
 */
export function createScrollMethods(
  renderer: () => NativeRenderer,
  flush: () => void,
): Omit<ScrollController, "id"> & ThisType<{ id: number }> {
  const nativeOffset = (r: NativeRenderer, id: number): ScrollOffset => {
    const offset = requireCapability(r, "getScrollOffset", "scroll from code")(id)
    // `0 - v` rather than `-v`, so an unscrolled axis reads 0, not -0.
    return offset ? { x: 0 - offset[0]!, y: 0 - offset[1]! } : { x: 0, y: 0 }
  }

  return {
    scrollOffset(this: { id: number }) {
      flush()
      return nativeOffset(renderer(), this.id)
    },
    scrollTo(this: { id: number }, offset) {
      let x = checkAxis(offset?.x, "offset.x")
      let y = checkAxis(offset?.y, "offset.y")
      if (x === undefined && y === undefined) return
      const r = renderer()
      const scrollTo = requireCapability(r, "scrollTo", "scroll from code")
      flush()
      if (x === undefined || y === undefined) {
        const current = nativeOffset(r, this.id)
        x ??= current.x
        y ??= current.y
      }
      scrollTo(this.id, 0 - Math.max(0, x), 0 - Math.max(0, y))
    },
    scrollToItem(this: { id: number }, index) {
      if (!Number.isSafeInteger(index) || index < 0) {
        throw new TypeError("index must be a non-negative integer")
      }
      const scrollToItem = requireCapability(renderer(), "scrollToItem", "scroll from code")
      flush()
      scrollToItem(this.id, index)
    },
  }
}
