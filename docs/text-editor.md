# Text editors

`<input>` and `<textarea>` are native editors: GPUI owns the text, the caret,
the selection, IME composition and undo. JavaScript sees the text through
`change` events and drives it through a controller.

```tsx
import type { TextareaController } from "@solo/solid"

function QueryEditor() {
  let editor!: TextareaController
  const [query, setQuery] = createSignal("SELECT 1")

  return (
    <textarea
      ref={(controller) => (editor = controller)}
      value={query()}
      minRows={6}
      onChange={() => {
        const text = editor.getText()
        setQuery(text)
        // highlightSql: the app's own highlighter. See "Highlighting".
        editor.setHighlights(editor.revision(), highlightSql(text))
      }}
      onSelectionChange={(event) => showCaret(event.selections![0])}
      style={{ flexGrow: 1, minHeight: 0 }}
    />
  )
}
```

Every offset is in UTF-16 code units, the unit JavaScript strings index by.

## Events

`onChange` fires after every change to the text, whatever caused it:

| Field | Meaning |
|---|---|
| `value` | `<input>` only: the whole new text. A `<textarea>` leaves it out, because copying a large document on every keystroke would make typing slower as the document grows. Read it with `getText()`, or keep it by applying `edits`. |
| `revision` | The text's revision after the change. |
| `edits` | `{ start, end, text }` replacements that turn the previous text into the new one. Apply them **in order**: each one's offsets are on the text the previous one left. |
| `origin` | What caused the change: `"user"` (typing, paste, cut, IME), `"undo"`, `"redo"`, `"api"` (`applyEdits`) or `"value"` (a new `value` prop). |

`onSelectionChange` fires when the caret or selection moves, at most once per
frame, after layout:

| Field | Meaning |
|---|---|
| `selections` | `{ anchor, head }` pairs, primary last. `head` is the caret; it equals `anchor` when nothing is selected. |
| `revision` | The revision the offsets refer to. |
| `caret` | `{ x, y, height }` of the primary caret as drawn, in window coordinates. Absent before the first layout. |

## Keys

The editor handles its own keys: arrows, Home and End move the caret, and
the usual chords select, delete words, copy, paste, undo and redo. Enter
fires `onSubmit`; in a `<textarea>`, Shift+Enter inserts a newline. Tab and
Shift+Tab move focus to the next and previous focusable element.

`onKeyDown` sees a key only when the editor does nothing with it, such as
Escape or a function key. To take a key the editor uses, for example while
the app shows a completion list, list it in `captureKeys`:

```tsx
<textarea
  captureKeys={completions.open() ? ["up", "down", "enter", "tab", "escape"] : []}
  onKeyDown={(event) => completions.handleKey(event.key!)}
/>
```

A captured key does nothing in the editor: no caret move, newline, submit,
focus step or typed text. `onKeyDown` reports it, and it goes no further, so
an ancestor's `onKeyDown`, such as a `Dialog` closing on Escape, does not see
it. Entries are spelled like [application command](application-commands.md)
shortcuts and match their exact modifiers: `"enter"` leaves `shift-enter` to
the editor. An enabled application command with the same shortcut still runs
first.

## The controller

The `ref` of an `<input>` or `<textarea>` is a `TextareaController`. Its
methods run synchronously. Each one first flushes pending prop changes, so a
`value` set just before a call is applied first.

```ts
interface TextareaController {
  readonly id: number
  revision(): number
  getText(): string
  getSelections(): TextSelection[]
  setSelections(selections: TextSelection[], options?: { reveal?: boolean }): void
  applyEdits(
    revision: number,
    edits: TextEdit[],
    options?: { selections?: TextSelection[]; undoable?: boolean },
  ): ApplyEditsResult
  setHighlights(
    revision: number,
    highlights: TextHighlight[],
    options?: { range?: { start: number; end: number } },
  ): SetHighlightsResult
}
```

- `setSelections` replaces the selection. `reveal: true` scrolls the caret into
  view; without it the scroll position stays where it is.
- `applyEdits` applies non-overlapping edits as **one** revision, and by
  default as one undo step. It returns `{ applied: true, revision }` or
  `{ applied: false, reason, revision }`, where `revision` is the current
  one. Nothing is applied when a call is rejected.
  - `selections` sets the selection afterwards, in offsets of the new text.
    Without it the selection moves with the edits.
  - `undoable: false` keeps the edits out of the undo history. The history
    stays, moved past them, so undo still reverts the user's own typing.

Malformed arguments (negative offsets, an edit that ends before it starts,
overlapping edits, an edit past the end of the text) throw instead of
returning a result.

### Edits from an older revision

An app that computes an edit asynchronously, such as a formatter or a
completion, can pass the revision it read the text at. The editor moves the
edit past everything that happened since:

```ts
const revision = editor.revision()
const formatted = await format(editor.getText())
const result = editor.applyEdits(revision, [{ start: 0, end: length, text: formatted }])
if (!result.applied) {
  // The user typed inside the range meanwhile, or it is too old.
}
```

The rules:

- An edit entirely before or after a later change moves with it.
- A later change that reaches into the edit's range rejects the call with
  `conflict`. A change that only touches its boundary does not.
- An insertion at the same point as a later insertion goes after it.
- The editor remembers the last 512 revisions. When the log fills, it keeps
  the newest 256. A call from a revision older than that is rejected with
  `expired`: read the text again and recompute.

## `value`

`value` is the text the app wants. When it changes, the editor replaces only
the part that differs, so the caret, the selection, the scroll position and
the undo history stay where they were, moved past the replaced text. The
change is reported with origin `"value"`, and undo does not revert it.

Writing back a text the editor reported is recognised as an echo and
changes nothing, even when it arrives after later changes, so a controlled
editor adds no revisions. For an `<input>`, write back `event.value`. For a
`<textarea>`, write back `getText()`, or a text the app keeps by applying each
change's `edits`; skip changes with origin `"value"`, which are the app's own
`value` coming back:

```tsx
let text = initial
<textarea
  value={value()}
  onChange={(event) => {
    if (event.origin === "value") return
    for (const edit of event.edits!) {
      text = text.slice(0, edit.start) + edit.text + text.slice(edit.end)
    }
    setValue(text)
  }}
/>
```

## Highlighting

The editor paints highlights the app gives it, and does not parse the text
itself. Use whatever fits the app: a hand-written tokenizer, Tree-sitter
through `web-tree-sitter`, Shiki, Lezer or a language server.

```ts
editor.setHighlights(revision, [
  { start: 0, end: 6, token: "keyword" },
  { start: 14, end: 17, token: "string" },
])
```

- Each highlight paints `start..end` in the colour the `theme` prop's
  `syntax` palette gives its `token`, such as `keyword`, `string`, `number`
  or `comment`. Highlights must not overlap.
- A call replaces every highlight. With `range`, it replaces only those
  inside the range, keeping the parts of any that cross its edges, so an
  incremental highlighter sends only the lines it re-highlighted. Every one
  of `highlights` must lie inside `range`.
- Highlights made against an older `revision` are moved past the edits since,
  as if they had been set then; a revision the editor no longer remembers is
  rejected with `expired`, like `applyEdits`.
- Edits move highlights as they move text: text typed inside a highlight
  joins it, text typed at its edges stays plain, and deleted text takes its
  part of the highlight with it. So typing does not flash colours off while
  the app computes the next highlights.
- Edits and calls with `range` cost about the same however many highlights
  the document has. A call without `range` sends every highlight, which takes
  about a second for 800,000 of them; on a large document, send the lines in
  view first and the rest in ranged calls.

Malformed highlights (an unknown token, overlaps, one outside `range` or past
the end of the text) throw.

## Current boundaries

- One selection. The API takes and returns arrays so that multiple
  selections can land without a breaking change; for now only the last
  (primary) selection is kept.
- A `<textarea>` line longer than 8 KB is laid out in segments of about
  2 KB, and each segment starts a new row, so such a line wraps at segment
  ends as well as at the editor's width. An `<input>` lays out its whole
  line.
