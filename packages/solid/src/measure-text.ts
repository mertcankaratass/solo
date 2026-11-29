import * as native from "@solo/native"

/** The font to measure in. Each field means what the style property of the same name means. */
export interface TextFont {
  fontFamily?: string
  /** In pixels. Default 16, the size of text with no `fontSize`. */
  fontSize?: number
  fontWeight?: number | string
  fontStyle?: "normal" | "italic"
}

/**
 * How wide each string is when Solo paints it on one line in `font`, in
 * logical pixels. It shapes with the same text system as `<text>` and
 * `DataGrid`, so a width sized from it fits the painted text; a string with
 * newlines measures its widest line. A field left out of `font` takes the
 * default of a `<text>` with no style; a `DataGrid` cell defaults to
 * `fontSize: 13` and its theme's `fontSans`.
 *
 * It runs on the calling thread without waiting for a frame, but it needs a
 * running app (after `render()`). Measure many strings in one call: each
 * call crosses into native code once.
 */
export function measureText(texts: readonly string[], font?: TextFont): number[] {
  if (!Array.isArray(texts)) throw new TypeError("measureText expects an array of strings")
  return native.measureText([...texts], font)
}
