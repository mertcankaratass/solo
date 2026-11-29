/// Form controls: Checkbox, Switch, RadioGroup, Select, Slider, Tooltip,
/// Popover and Dialog.
///
/// Each is controlled (`checked`/`value`/`open` in, `onChange`/`onOpenChange`
/// out), works with the mouse and the keyboard alone, and has a default look
/// built from theme tokens that follows the system's light or dark
/// appearance. `theme` overrides the tokens; `style` is merged over the
/// control's root. Written against the runtime ops directly, like
/// `components.ts`, so the package builds with plain tsc.

import type { EventPayload } from "@solo/native"
import type { SoloTheme, StyleDesc } from "@solo/core"
import { createContext, createMemo, createSignal, For, onCleanup, Show, useContext } from "solid-js"
import type { Accessor, Element as SolidElement } from "solid-js"
import { createComponent, universal } from "./runtime.js"
import type { SoloSolidNode } from "./runtime.js"
import { createSystemAppearance } from "./system-appearance.js"

// ── Theme ────────────────────────────────────────────────────────────

interface Palette {
  /** Control background. */
  surface: string
  /** Hovered or highlighted control or list row. */
  hover: string
  border: string
  text: string
  muted: string
  accent: string
  /** Text and marks drawn on `accent`. */
  onAccent: string
  /** Floating surfaces: lists, tooltips, popovers, dialogs. */
  popover: string
  /** The dimmed window behind a dialog. */
  scrim: string
}

// The native components' palettes (`SoloTheme`), extended with the extra
// surfaces controls need.
const DARK: Palette = {
  surface: "#262626",
  hover: "#333333",
  border: "#ffffff29",
  text: "#e5e5e5",
  muted: "#a1a1a1",
  accent: "#7c86ff",
  onAccent: "#ffffff",
  popover: "#1f1f1f",
  scrim: "#00000099",
}

const LIGHT: Palette = {
  surface: "#ffffff",
  hover: "#f0f0f0",
  border: "#0000002e",
  text: "#262626",
  muted: "#525252",
  accent: "#4f39f6",
  onAccent: "#ffffff",
  popover: "#ffffff",
  scrim: "#00000059",
}

/// The palette for `theme`, following the system appearance unless the
/// theme names one. Renderers without an appearance observer use dark.
function createPalette(theme: () => SoloTheme | undefined): Accessor<Palette> {
  let system: Accessor<"light" | "dark"> = () => "dark"
  try {
    system = createSystemAppearance()
  } catch {
    // No native appearance observer (a mock renderer): keep the dark default.
  }
  return createMemo(() => {
    const t = theme()
    const base = (t?.appearance ?? system()) === "light" ? LIGHT : DARK
    return {
      ...base,
      surface: t?.bg ?? base.surface,
      border: t?.border ?? base.border,
      text: t?.text ?? base.text,
      muted: t?.textMuted ?? base.muted,
      accent: t?.accent ?? base.accent,
    }
  })
}

// ── Helpers ──────────────────────────────────────────────────────────

/// `For` with its default keying, typed for `createComponent`, which would
/// otherwise pick the key-function overload.
const ForEach = For as <T>(props: {
  each: readonly T[]
  children: (item: T, index: Accessor<number>) => unknown
}) => unknown

function h(type: string, props: Record<string, unknown>): SoloSolidNode {
  const el = universal.createElement(type)
  universal.spread(el, props)
  return el
}

function label(palette: Accessor<Palette>, text: () => string | undefined): unknown {
  return createComponent(Show, {
    get when() {
      return text()
    },
    children: () =>
      h("text", {
        get style(): StyleDesc {
          return { fontSize: 14, color: palette().text }
        },
        children: () => text(),
      }),
  })
}

/// A visible focus ring for keyboard focus.
const focusRing = (palette: Palette): StyleDesc => ({ borderColor: palette.accent })

const testIdFor = (testId: string | undefined, part: string) =>
  testId === undefined ? undefined : `${testId}-${part}`

const clamp = (value: number, min: number, max: number) => Math.min(max, Math.max(min, value))

/// Pixel bounds of an element, from its `onLayout`.
interface Bounds {
  x: number
  y: number
  width: number
  height: number
}

function boundsOf(event: EventPayload): Bounds {
  return { x: event.x ?? 0, y: event.y ?? 0, width: event.width ?? 0, height: event.height ?? 0 }
}

const contains = (bounds: Bounds | undefined, event: EventPayload) =>
  bounds !== undefined &&
  (event.x ?? -1) >= bounds.x &&
  (event.x ?? -1) <= bounds.x + bounds.width &&
  (event.y ?? -1) >= bounds.y &&
  (event.y ?? -1) <= bounds.y + bounds.height

/// Solo hit-tests the painted surface: a filled element blocks the pointer
/// from everything behind it, its ancestors included. Decorative fills inside
/// a control pass the pointer through, so the control itself gets it.
const PASS_THROUGH: StyleDesc = { pointerEvents: "none" }

/// A transparent layer over a control's content that takes pointer events
/// without blocking them, so content that paints its own fill (a `Button`,
/// say) still gets them too. Its parent must be `position: "relative"`.
function pointerLayer(handlers: Record<string, unknown>): SoloSolidNode {
  return h("div", {
    ...handlers,
    style: { position: "absolute", left: 0, top: 0, width: "100%", height: "100%", pointerEvents: "none" },
  })
}

/// A floating surface that closes on Escape or a click outside it: a Popover
/// or Dialog panel, or a Select list. Surfaces opened inside it report to it,
/// so a click in one that reaches past its bounds is not outside it, and the
/// Escape that closes the innermost one closes nothing else.
interface Layer {
  /** Bounds of the surfaces open inside this one. */
  nested: Set<Accessor<Bounds | undefined>>
  /** One inside this layer took the Escape key down that is bubbling now. */
  escapeTaken: boolean
}

// `null` outside any layer: a default-less context throws when unprovided.
const LayerContext = createContext<Layer | null>(null)

const newLayer = (): Layer => ({ nested: new Set(), escapeTaken: false })

/// Call while a surface is open, in the scope that closing disposes.
function reportOpen(parent: Layer | null, bounds: Accessor<Bounds | undefined>) {
  if (parent === null) return
  parent.nested.add(bounds)
  onCleanup(() => parent.nested.delete(bounds))
}

/// Whether an Escape bubbling through `layer` should close it. Key events
/// reach the innermost listener first, so a surface inside it closes first
/// and marks the key taken; the mark travels up with the key.
function escapeCloses(layer: Layer, parent: Layer | null): boolean {
  if (parent !== null) parent.escapeTaken = true
  if (!layer.escapeTaken) return true
  layer.escapeTaken = false
  return false
}

/// A mouse down outside `bounds` and every surface open inside the layer.
const outside = (layer: Layer, bounds: Bounds | undefined, event: EventPayload) =>
  !contains(bounds, event) && ![...layer.nested].some((nested) => contains(nested(), event))

/// `children` with `layer` as the surface they open inside.
const inLayer = (layer: Layer, children: () => unknown) =>
  createComponent(LayerContext, {
    value: layer,
    get children() {
      return children() as SolidElement
    },
  })

interface ControlProps {
  /** Merged over the control's root style. */
  style?: StyleDesc
  /** Token overrides; `appearance` pins light or dark. */
  theme?: SoloTheme
  /** Stable locator id for automation and tests. */
  testId?: string
}

// ── Checkbox and Switch ──────────────────────────────────────────────

export interface CheckboxProps extends ControlProps {
  checked: boolean
  onChange?: (checked: boolean) => void
  /** Text beside the box; clicking it toggles too. */
  label?: string
}

/// A tab stop that toggles on click and on Space (or Enter), with the
/// indicator drawn by `indicator`.
function toggle(props: CheckboxProps, indicator: (palette: Accessor<Palette>) => unknown): SoloSolidNode {
  const palette = createPalette(() => props.theme)
  return h("div", {
    tabIndex: 0,
    get testId() {
      return props.testId
    },
    get style(): StyleDesc {
      return {
        display: "flex",
        flexDirection: "row",
        alignItems: "center",
        gap: 8,
        borderRadius: 4,
        cursor: "pointer",
        focusVisible: { backgroundColor: palette().hover },
        ...props.style,
      }
    },
    // A focused element with a click listener gets a click on Space and Enter.
    onClick: () => props.onChange?.(!props.checked),
    children: [indicator(palette), label(palette, () => props.label)],
  })
}

/// A checkbox. Click it, or focus it and press Space, to toggle `checked`.
export function Checkbox(props: CheckboxProps): SoloSolidNode {
  return toggle(props, (palette) =>
    h("div", {
      get style(): StyleDesc {
        const p = palette()
        return {
          display: "flex",
          alignItems: "center",
          justifyContent: "center",
          width: 18,
          height: 18,
          borderRadius: 4,
          borderWidth: 1,
          borderColor: props.checked ? p.accent : p.border,
          backgroundColor: props.checked ? p.accent : p.surface,
          ...PASS_THROUGH,
        }
      },
      children: createComponent(Show, {
        get when() {
          return props.checked
        },
        children: () =>
          h("text", {
            get style(): StyleDesc {
              return { fontSize: 13, lineHeight: 14, color: palette().onAccent }
            },
            children: "✓",
          }),
      }),
    }),
  )
}

/// An on/off switch. Click it, or focus it and press Space, to toggle
/// `checked`.
export function Switch(props: CheckboxProps): SoloSolidNode {
  return toggle(props, (palette) =>
    h("div", {
      get style(): StyleDesc {
        const p = palette()
        return {
          display: "flex",
          alignItems: "center",
          justifyContent: props.checked ? "flex-end" : "flex-start",
          width: 34,
          height: 20,
          paddingLeft: 2,
          paddingRight: 2,
          borderRadius: 10,
          borderWidth: 1,
          borderColor: props.checked ? p.accent : p.border,
          backgroundColor: props.checked ? p.accent : p.hover,
          ...PASS_THROUGH,
        }
      },
      children: h("div", {
        get style(): StyleDesc {
          const p = palette()
          return {
            width: 14,
            height: 14,
            borderRadius: 7,
            backgroundColor: props.checked ? p.onAccent : p.muted,
            ...PASS_THROUGH,
          }
        },
      }),
    }),
  )
}

// ── RadioGroup ───────────────────────────────────────────────────────

export interface ControlOption<T> {
  value: T
  label: string
}

export interface RadioGroupProps<T> extends ControlProps {
  options: readonly ControlOption<T>[]
  value: T | undefined
  onChange?: (value: T) => void
  /** Default "column". */
  direction?: "row" | "column"
}

/// One choice from a few. The group is one tab stop: the arrow keys move the
/// selection, and clicking an option selects it. Options get the test id
/// `<testId>-option-<index>`.
export function RadioGroup<T>(props: RadioGroupProps<T>): SoloSolidNode {
  const palette = createPalette(() => props.theme)
  const selectedIndex = () => props.options.findIndex((option) => option.value === props.value)
  const step = (delta: number) => {
    const count = props.options.length
    if (count === 0) return
    const current = selectedIndex()
    const next = current < 0 ? (delta > 0 ? 0 : count - 1) : (current + delta + count) % count
    props.onChange?.(props.options[next]!.value)
  }
  return h("div", {
    tabIndex: 0,
    get testId() {
      return props.testId
    },
    get style(): StyleDesc {
      const row = props.direction === "row"
      return {
        display: "flex",
        flexDirection: row ? "row" : "column",
        gap: row ? 16 : 8,
        borderRadius: 4,
        focusVisible: { backgroundColor: palette().hover },
        ...props.style,
      }
    },
    onKeyDown: (event: EventPayload) => {
      if (event.key === "down" || event.key === "right") step(1)
      else if (event.key === "up" || event.key === "left") step(-1)
    },
    children: createComponent(ForEach, {
      get each() {
        return props.options
      },
      children: (option: ControlOption<T>, index: Accessor<number>) => {
        const selected = () => index() === selectedIndex()
        return h("div", {
          get testId() {
            return testIdFor(props.testId, `option-${index()}`)
          },
          style: { display: "flex", flexDirection: "row", alignItems: "center", gap: 8, cursor: "pointer" },
          onClick: () => props.onChange?.(option.value),
          children: [
            h("div", {
              get style(): StyleDesc {
                const p = palette()
                return {
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "center",
                  width: 18,
                  height: 18,
                  borderRadius: 9,
                  borderWidth: 1,
                  borderColor: selected() ? p.accent : p.border,
                  backgroundColor: p.surface,
                  ...PASS_THROUGH,
                }
              },
              children: createComponent(Show, {
                get when() {
                  return selected()
                },
                children: () =>
                  h("div", {
                    get style(): StyleDesc {
                      return { width: 8, height: 8, borderRadius: 4, backgroundColor: palette().accent, ...PASS_THROUGH }
                    },
                  }),
              }),
            }),
            label(palette, () => option.label),
          ],
        })
      },
    }),
  })
}

// ── Select ───────────────────────────────────────────────────────────

export interface SelectProps<T> extends ControlProps {
  options: readonly ControlOption<T>[]
  value: T | undefined
  onChange?: (value: T) => void
  /** Shown while no option matches `value`. */
  placeholder?: string
}

/// A drop-down list in the window. Click the trigger, or focus it and press
/// Space, Enter or an arrow key, to open it. While it is open the arrows move
/// the highlight, Enter or Space picks, and Escape, Tab or a click elsewhere
/// closes it. Options get the test id `<testId>-option-<index>`.
export function Select<T>(props: SelectProps<T>): SoloSolidNode {
  const palette = createPalette(() => props.theme)
  const [open, setOpen] = createSignal(false)
  const [active, setActive] = createSignal(0)
  const [trigger, setTrigger] = createSignal<Bounds>()
  // Read only by event handlers, and plain so the next event in the same
  // drain sees it: a signal write commits at the next flush.
  let listBounds: Bounds | undefined
  const parent = useContext(LayerContext)
  const layer = newLayer()
  const selectedIndex = () => props.options.findIndex((option) => option.value === props.value)
  const show = () => {
    setActive(Math.max(0, selectedIndex()))
    setOpen(true)
  }
  const pick = (index: number) => {
    const option = props.options[index]
    setOpen(false)
    if (option !== undefined && option.value !== props.value) props.onChange?.(option.value)
  }
  const onKeyDown = (event: EventPayload) => {
    const key = event.key
    const last = props.options.length - 1
    if (!open()) {
      if (key === "space" || key === "enter" || key === "down" || key === "up") show()
      return
    }
    if (key === "down") setActive(clamp(active() + 1, 0, last))
    else if (key === "up") setActive(clamp(active() - 1, 0, last))
    else if (key === "home") setActive(0)
    else if (key === "end") setActive(last)
    else if (key === "enter" || key === "space") pick(active())
    else if (key === "escape") {
      if (escapeCloses(layer, parent)) setOpen(false)
    } else if (key === "tab") setOpen(false)
  }

  const list = () => {
    reportOpen(parent, () => listBounds)
    return h("anchored", {
      side: "bottom",
      align: "start",
      gap: 4,
      onLayout: (event: EventPayload) => (listBounds = boundsOf(event)),
      get style(): StyleDesc {
        const p = palette()
        return {
          minWidth: trigger()?.width ?? 0,
          paddingTop: 4,
          paddingBottom: 4,
          borderRadius: 6,
          borderWidth: 1,
          borderColor: p.border,
          backgroundColor: p.popover,
        }
      },
      children: h("div", {
        get testId() {
          return testIdFor(props.testId, "list")
        },
        style: { display: "flex", flexDirection: "column" },
        // Also fires over the filled rows, which block this element; and
        // the trigger toggles on its own mouse down.
        onMouseDownOutside: (event: EventPayload) => {
          if (!contains(listBounds, event) && !contains(trigger(), event)) setOpen(false)
        },
        children: createComponent(ForEach, {
          get each() {
            return props.options
          },
          children: (option: ControlOption<T>, index: Accessor<number>) =>
            h("div", {
              get testId() {
                return testIdFor(props.testId, `option-${index()}`)
              },
              get style(): StyleDesc {
                const p = palette()
                return {
                  display: "flex",
                  flexDirection: "row",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 12,
                  paddingLeft: 10,
                  paddingRight: 10,
                  paddingTop: 5,
                  paddingBottom: 5,
                  cursor: "pointer",
                  backgroundColor: index() === active() ? p.hover : p.popover,
                }
              },
              onMouseEnter: () => setActive(index()),
              onClick: () => pick(index()),
              children: [
                label(palette, () => option.label),
                createComponent(Show, {
                  get when() {
                    return index() === selectedIndex()
                  },
                  children: () =>
                    h("text", {
                      get style(): StyleDesc {
                        return { fontSize: 13, color: palette().accent }
                      },
                      children: "✓",
                    }),
                }),
              ],
            }),
        }),
      }),
    })
  }

  return h("div", {
    tabIndex: 0,
    get testId() {
      return props.testId
    },
    get style(): StyleDesc {
      const p = palette()
      return {
        display: "flex",
        flexDirection: "row",
        alignItems: "center",
        justifyContent: "space-between",
        gap: 8,
        minWidth: 140,
        paddingLeft: 10,
        paddingRight: 8,
        paddingTop: 5,
        paddingBottom: 5,
        borderRadius: 6,
        borderWidth: 1,
        borderColor: open() ? p.accent : p.border,
        backgroundColor: p.surface,
        cursor: "pointer",
        hover: { backgroundColor: p.hover },
        focusVisible: focusRing(p),
        ...props.style,
      }
    },
    onLayout: (event: EventPayload) => setTrigger(boundsOf(event)),
    // Mouse down, not click: a focused element's click also fires on Enter,
    // which would reopen the list right after Enter picks.
    onMouseDown: (event: EventPayload) => {
      if (event.button !== 0) return
      if (open()) setOpen(false)
      else show()
    },
    onKeyDown,
    onBlur: () => setOpen(false),
    children: [
      h("text", {
        get style(): StyleDesc {
          const p = palette()
          return { fontSize: 14, color: selectedIndex() < 0 ? p.muted : p.text }
        },
        children: () => props.options[selectedIndex()]?.label ?? props.placeholder ?? "",
      }),
      h("text", {
        get style(): StyleDesc {
          return { fontSize: 11, color: palette().muted }
        },
        children: "▾",
      }),
      createComponent(Show, {
        get when() {
          return open()
        },
        children: list,
      }),
    ],
  })
}

// ── Slider ───────────────────────────────────────────────────────────

export interface SliderProps extends ControlProps {
  value: number
  onChange?: (value: number) => void
  /** Default 0. */
  min?: number
  /** Default 100. */
  max?: number
  /** Default 1. */
  step?: number
}

const THUMB = 16

/// A value between `min` and `max`. Click or drag along the track, or focus it
/// and press the arrow keys to step, Home and End to jump to the ends. Give
/// it a width with `style`; the default is 200.
export function Slider(props: SliderProps): SoloSolidNode {
  const palette = createPalette(() => props.theme)
  const [bounds, setBounds] = createSignal<Bounds>()
  let dragging = false
  const min = () => props.min ?? 0
  const max = () => props.max ?? 100
  const step = () => props.step ?? 1
  const snap = (value: number) => {
    const snapped = min() + Math.round((value - min()) / step()) * step()
    // Rounding a fractional step can leave float noise.
    return clamp(Number(snapped.toFixed(10)), min(), max())
  }
  const set = (value: number) => {
    const next = snap(value)
    if (next !== props.value) props.onChange?.(next)
  }
  const fraction = () => (max() === min() ? 0 : (clamp(props.value, min(), max()) - min()) / (max() - min()))
  const fromPointer = (x: number) => {
    const b = bounds()
    if (!b || b.width <= THUMB) return
    set(min() + clamp((x - b.x - THUMB / 2) / (b.width - THUMB), 0, 1) * (max() - min()))
  }
  const travel = () => Math.max(0, (bounds()?.width ?? 0) - THUMB)

  return h("div", {
    tabIndex: 0,
    get testId() {
      return props.testId
    },
    get style(): StyleDesc {
      return {
        display: "flex",
        alignItems: "center",
        width: 200,
        height: 20,
        cursor: "pointer",
        ...props.style,
      }
    },
    onLayout: (event: EventPayload) => setBounds(boundsOf(event)),
    // A drag keeps moving the value after the pointer leaves the slider.
    pointerCapture: true,
    onMouseDown: (event: EventPayload) => {
      if (event.button !== 0) return
      dragging = true
      fromPointer(event.x ?? 0)
    },
    onMouseMove: (event: EventPayload) => {
      // A move without the left button down ends a drag released elsewhere.
      if (event.pressedButton !== 0) dragging = false
      if (dragging) fromPointer(event.x ?? 0)
    },
    onMouseUp: () => {
      dragging = false
    },
    onKeyDown: (event: EventPayload) => {
      const key = event.key
      if (key === "right" || key === "up") set(props.value + step())
      else if (key === "left" || key === "down") set(props.value - step())
      else if (key === "home") set(min())
      else if (key === "end") set(max())
    },
    children: h("div", {
      get style(): StyleDesc {
        return {
          position: "relative",
          flexGrow: 1,
          height: 4,
          borderRadius: 2,
          backgroundColor: palette().hover,
          ...PASS_THROUGH,
        }
      },
      children: [
        h("div", {
          get style(): StyleDesc {
            return {
              position: "absolute",
              left: 0,
              top: 0,
              width: THUMB / 2 + fraction() * travel(),
              height: 4,
              borderRadius: 2,
              backgroundColor: palette().accent,
              ...PASS_THROUGH,
            }
          },
        }),
        h("div", {
          get testId() {
            return testIdFor(props.testId, "thumb")
          },
          get style(): StyleDesc {
            const p = palette()
            return {
              position: "absolute",
              left: fraction() * travel(),
              top: (4 - THUMB) / 2,
              width: THUMB,
              height: THUMB,
              borderRadius: THUMB / 2,
              borderWidth: 2,
              borderColor: p.accent,
              backgroundColor: p.onAccent,
              ...PASS_THROUGH,
            }
          },
        }),
      ],
    }),
  })
}

// ── Tooltip ──────────────────────────────────────────────────────────

export interface TooltipProps extends ControlProps {
  /** The tooltip's text. */
  content: string
  /** Milliseconds before it shows. Default 500. */
  delay?: number
  /** Default "top". */
  side?: "top" | "right" | "bottom" | "left"
  children?: unknown
}

/// Shows `content` beside its children after `delay`, while the pointer is
/// over them or keyboard focus is inside them. `style` styles the bubble.
export function Tooltip(props: TooltipProps): SoloSolidNode {
  const palette = createPalette(() => props.theme)
  const [visible, setVisible] = createSignal(false)
  let timer: ReturnType<typeof setTimeout> | undefined
  const cancel = () => {
    if (timer !== undefined) clearTimeout(timer)
    timer = undefined
  }
  const schedule = () => {
    cancel()
    timer = setTimeout(() => {
      timer = undefined
      setVisible(true)
    }, props.delay ?? 500)
  }
  const hide = () => {
    cancel()
    setVisible(false)
  }
  onCleanup(cancel)

  return h("div", {
    style: { display: "flex", position: "relative" },
    onFocusIn: schedule,
    onFocusOut: hide,
    children: [
      () => props.children,
      pointerLayer({ onMouseEnter: schedule, onMouseLeave: hide }),
      createComponent(Show, {
        get when() {
          return visible()
        },
        children: () =>
          h("anchored", {
            get side() {
              return props.side ?? "top"
            },
            align: "center",
            gap: 6,
            // Never take the pointer from what it is over.
            occlude: false,
            get testId() {
              return props.testId
            },
            get style(): StyleDesc {
              const p = palette()
              return {
                paddingLeft: 8,
                paddingRight: 8,
                paddingTop: 4,
                paddingBottom: 4,
                borderRadius: 4,
                borderWidth: 1,
                borderColor: p.border,
                backgroundColor: p.popover,
                ...props.style,
              }
            },
            children: h("text", {
              get style(): StyleDesc {
                return { fontSize: 12, color: palette().text }
              },
              children: () => props.content,
            }),
          }),
      }),
    ],
  })
}

// ── Popover ──────────────────────────────────────────────────────────

export interface PopoverProps extends ControlProps {
  open: boolean
  onOpenChange?: (open: boolean) => void
  /** What the popover is attached to. Clicking it, or Space/Enter on it, toggles. */
  trigger: unknown
  /** The popover's content. */
  children?: unknown
  /** Default "bottom". */
  side?: "top" | "right" | "bottom" | "left"
  /** Default "start". */
  align?: "start" | "center" | "end"
}

/// Floating content attached to `trigger`. Escape or a click outside both
/// closes it. `style` styles the floating panel.
export function Popover(props: PopoverProps): SoloSolidNode {
  const palette = createPalette(() => props.theme)
  const [trigger, setTrigger] = createSignal<Bounds>()
  let panel: Bounds | undefined
  const parent = useContext(LayerContext)
  const layer = newLayer()
  const close = () => props.onOpenChange?.(false)
  const toggleOpen = () => props.onOpenChange?.(!props.open)
  return h("div", {
    style: { display: "flex" },
    onKeyDown: (event: EventPayload) => {
      if (event.key === "escape" && props.open && escapeCloses(layer, parent)) close()
    },
    children: [
      h("div", {
        tabIndex: 0,
        get testId() {
          return testIdFor(props.testId, "trigger")
        },
        get style(): StyleDesc {
          return {
            display: "flex",
            position: "relative",
            borderRadius: 4,
            focusVisible: { backgroundColor: palette().hover },
          }
        },
        onLayout: (event: EventPayload) => setTrigger(boundsOf(event)),
        // Keys here, clicks on the layer: a click listener here would also
        // fire, and toggle twice, wherever the trigger paints no fill.
        onKeyDown: (event: EventPayload) => {
          if (event.key === "enter" || event.key === "space") toggleOpen()
        },
        children: [() => props.trigger, pointerLayer({ onClick: toggleOpen })],
      }),
      createComponent(Show, {
        get when() {
          return props.open
        },
        children: () => {
          reportOpen(parent, () => panel)
          return h("anchored", {
            get side() {
              return props.side ?? "bottom"
            },
            get align() {
              return props.align ?? "start"
            },
            gap: 6,
            onLayout: (event: EventPayload) => (panel = boundsOf(event)),
            get style(): StyleDesc {
              const p = palette()
              return {
                padding: 12,
                borderRadius: 8,
                borderWidth: 1,
                borderColor: p.border,
                backgroundColor: p.popover,
                ...props.style,
              }
            },
            children: h("div", {
              get testId() {
                return props.testId
              },
              style: { display: "flex", flexDirection: "column" },
              // Also fires over filled content, which blocks this element;
              // and the trigger toggles on its own click.
              onMouseDownOutside: (event: EventPayload) => {
                if (outside(layer, panel, event) && !contains(trigger(), event)) close()
              },
              children: inLayer(layer, () => props.children),
            }),
          })
        },
      }),
    ],
  })
}

// ── Dialog ───────────────────────────────────────────────────────────

export interface DialogProps extends ControlProps {
  open: boolean
  onOpenChange?: (open: boolean) => void
  /** Bold heading at the top. */
  title?: string
  children?: unknown
}

/// A modal dialog over a dimmed window. While it is open, Tab and Shift-Tab
/// stay inside it; it focuses its first tab stop on opening and gives focus
/// back on closing. Escape or a click on the dimmed area closes it. `style`
/// styles the panel.
export function Dialog(props: DialogProps): SoloSolidNode {
  const palette = createPalette(() => props.theme)
  let panel: Bounds | undefined
  const parent = useContext(LayerContext)
  const layer = newLayer()
  const close = () => props.onOpenChange?.(false)
  return createComponent(Show, {
    get when() {
      return props.open
    },
    children: () => {
      reportOpen(parent, () => panel)
      return h("anchored", {
        cover: true,
        get style(): StyleDesc {
          return {
            display: "flex",
            alignItems: "center",
            justifyContent: "center",
            backgroundColor: palette().scrim,
          }
        },
        children: h("div", {
          trapFocus: true,
          get testId() {
            return props.testId
          },
          get style(): StyleDesc {
            const p = palette()
            return {
              display: "flex",
              flexDirection: "column",
              gap: 12,
              minWidth: 320,
              maxWidth: 560,
              padding: 20,
              borderRadius: 10,
              borderWidth: 1,
              borderColor: p.border,
              backgroundColor: p.popover,
              ...props.style,
            }
          },
          onKeyDown: (event: EventPayload) => {
            if (event.key === "escape" && escapeCloses(layer, parent)) close()
          },
          onLayout: (event: EventPayload) => (panel = boundsOf(event)),
          // Also fires over filled content, which blocks the panel.
          onMouseDownOutside: (event: EventPayload) => {
            if (outside(layer, panel, event)) close()
          },
          children: [
            createComponent(Show, {
              get when() {
                return props.title
              },
              children: () =>
                h("text", {
                  get style(): StyleDesc {
                    return { fontSize: 16, fontWeight: "bold", color: palette().text }
                  },
                  children: () => props.title,
                }),
            }),
            inLayer(layer, () => props.children),
          ],
        }),
      })
    },
  }) as SoloSolidNode
}
