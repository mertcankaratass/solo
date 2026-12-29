/**
 * Solo Tasks — a small native task manager built entirely from Solid 2.
 *
 * Dogfood app for the @solo/solid runtime: list, add, toggle and delete
 * tasks. In-memory mock data only. All state is ordinary Solid primitives;
 * every interaction must reach GPUI as fine-grained native mutations.
 *
 * Layout notes (learned by dogfooding):
 * - Every flex container sets `display: "flex"` explicitly. GPUI's default
 *   display is Block, which ignores flexDirection/flexGrow entirely.
 * - The scrollable list relies on build_div's min-height 0 so it can shrink
 *   below its content inside a flex column (Taffy's automatic minimum size
 *   would otherwise pin it to content height → nothing to scroll).
 */

import { createMemo, createSignal, For, onSettled, Show } from "solid-js"
import { createStore } from "solid-js"
import {
  beep,
  createContextMenu,
  createSystemAppearance,
  registerApplicationCommand,
  showAlert,
  View,
  Text,
  Button,
  Checkbox,
  Select,
  Tooltip,
  getScreens,
  onOpenUrls,
  openWindow,
} from "@solo/solid"
import type {
  AppWindow,
  ContextMenuAnchor,
  StyleDesc,
  TextareaController,
  TextHighlight,
} from "@solo/solid"

interface Task {
  id: number
  title: string
  completed: boolean
}

let nextTaskId = 1

function makeTasks(): Task[] {
  const seedTitles = [
    "Finish renderer cleanup",
    "Decouple GPUI from Zed",
    "Add lifecycle tests",
    "Test native scrolling",
    "Wire up text input focus",
    "Try hover styling on rows",
    "Check retained-tree reuse",
    "Profile applyBatch size",
    "Read GPUI paint docs",
    "Compare with opentui reconciler",
    "Clean up mutation queue",
    "Write task app README",
    "Verify window resize",
    "Try keyboard navigation",
    "Review event payload shape",
    "Delete-task lifecycle test",
    "Reorder regression test",
    "Dispose-root regression test",
    "Style completed rows dimly",
    "Add empty state",
    "Ship milestone report",
    "Plan next milestone",
    "Take a break",
    "Stretch goals triage",
    "Water the plants",
  ]
  return seedTitles.map((title) => ({
    id: nextTaskId++,
    title,
    completed: false,
  }))
}

const ROW_STYLE: StyleDesc = {
  display: "flex",
  flexDirection: "row",
  alignItems: "center",
  paddingLeft: 12,
  paddingRight: 8,
  paddingTop: 6,
  paddingBottom: 6,
}

/** The app's Catppuccin colours over the controls' dark defaults. */
const CONTROL_THEME = { appearance: "dark", accent: "#a6e3a1", border: "#45475a" } as const

type Filter = "all" | "active" | "done"

const FILTERS = [
  { value: "all", label: "All" },
  { value: "active", label: "Active" },
  { value: "done", label: "Done" },
] as const

function TaskRow(props: {
  task: () => Task
  onToggle: () => void
  onDelete: () => void
  onOpenMenu: (anchor: ContextMenuAnchor) => void
  /** Another row, carrying its task id, was dropped on this one. */
  onDropTask: (sourceId: number) => void
}) {
  return (
    <div
      style={{
        ...ROW_STYLE,
        hover: { backgroundColor: "#181825" },
        dragOver: { backgroundColor: "#313244" },
      }}
      testId={`task-${props.task().id}`}
      draggable
      dragData={props.task().id}
      onDrop={(e) => props.onDropTask(e.data as number)}
      onMouseDown={(e) => {
        if (e.button === 2) {
          props.onOpenMenu(e)
        }
      }}
    >
      <Checkbox
        checked={props.task().completed}
        onChange={() => props.onToggle()}
        theme={CONTROL_THEME}
        style={{ marginRight: 10 }}
        testId={`checkbox-${props.task().completed ? "on" : "off"}`}
      />
      <Text
        style={{
          flexGrow: 1,
          fontSize: 15,
          lineHeight: 20,
          color: props.task().completed ? "#585b70" : "#cdd6f4",
        }}
      >
        {props.task().title}
      </Text>
      <div
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "center",
          width: 24,
          height: 24,
          borderRadius: 5,
          cursor: "pointer",
          marginRight: 4,
          hover: { backgroundColor: "#45475a" },
        }}
        onClick={(e) => props.onOpenMenu(e)}
        testId="task-menu-btn"
      >
        <Text style={{ color: "#cdd6f4", fontSize: 14 }}>⋮</Text>
      </div>
      <div
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "center",
          width: 24,
          height: 24,
          borderRadius: 5,
          cursor: "pointer",
          hover: { backgroundColor: "#45475a" },
        }}
        onClick={() => props.onDelete()}
        testId="delete"
      >
        <Text style={{ color: "#f38ba8", fontSize: 14 }}>×</Text>
      </div>
    </div>
  )
}

function RefreshCommand(props: { enabled: () => boolean; onRun: () => void }) {
  registerApplicationCommand({
    id: "tasks.refresh",
    label: "Refresh Tasks",
    shortcut: "cmd-r",
    menu: "Tasks",
    enabled: props.enabled,
    run: props.onRun,
  })
  return null
}

function AppearanceStatus() {
  const appearance = createSystemAppearance()
  return (
    <Text testId="system-appearance" style={{ fontSize: 12, color: "#a6adc8" }}>
      {`appearance:${appearance()}`}
    </Text>
  )
}

function StatsWindow(props: {
  tasks: () => Task[]
  windowRef: () => AppWindow | undefined
  closeRequested: () => boolean
  onConfirmedClose: () => void
}) {
  const [subCount, setSubCount] = createSignal(0)
  const [stateLog, setStateLog] = createSignal("")

  return (
    <View
      style={{
        display: "flex",
        flexDirection: "column",
        width: "100%",
        height: "100%",
        backgroundColor: "#1e1e2e",
        paddingLeft: 16,
        paddingRight: 16,
        paddingTop: 12,
        paddingBottom: 12,
      }}
      testId="secondary-window-root"
    >
      <Text style={{ fontSize: 18, fontWeight: "bold", color: "#cdd6f4", marginBottom: 8 }}>
        Task Statistics
      </Text>
      <Text testId="secondary-total-tasks" style={{ color: "#a6adc8", fontSize: 14 }}>
        {`Total tasks: ${props.tasks().length}`}
      </Text>
      <Text testId="secondary-counter" style={{ color: "#a6adc8", fontSize: 14 }}>
        {`Counter: ${subCount()}`}
      </Text>
      <Text testId="secondary-state-log" style={{ color: "#a6adc8", fontSize: 12 }}>
        {stateLog()}
      </Text>

      {/* Button to click inside the secondary window */}
      <div
        testId="secondary-increment-btn"
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "center",
          marginTop: 8,
          paddingTop: 6,
          paddingBottom: 6,
          backgroundColor: "#89b4fa",
          borderRadius: 4,
          cursor: "pointer",
        }}
        onClick={() => setSubCount((c) => c + 1)}
      >
        <Text style={{ color: "#11111b", fontWeight: "bold" }}>Increment</Text>
      </div>

      {/* Button to test window state: resize, maximize, fullscreen, background */}
      <div
        testId="secondary-test-state-btn"
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "center",
          marginTop: 8,
          paddingTop: 6,
          paddingBottom: 6,
          backgroundColor: "#b4befe",
          borderRadius: 4,
          cursor: "pointer",
        }}
        onClick={() => {
          const win = props.windowRef()
          if (!win) return
          const initialSize = win.size()
          win.resize({ width: 420, height: 320 })
          const resizedSize = win.size()

          win.setBackground("transparent")
          win.setBackground("opaque")

          const wasMax = win.isMaximized()
          win.maximize()
          const isMax = win.isMaximized()
          win.restore()
          const restored = !win.isMaximized()

          const beforeFs = win.isFullscreen()
          win.toggleFullscreen()
          const inFs = win.isFullscreen()
          win.toggleFullscreen()
          const outFs = win.isFullscreen()

          win.setDocumentEdited(true)
          const isWindows =
            (globalThis as { process?: { platform?: string } }).process?.platform === "win32"
          const dummyPath = isWindows ? "C:\\notes.txt" : "/tmp/notes.txt"
          win.setDocumentPath(dummyPath)
          win.setDocumentEdited(false)
          win.setDocumentPath(null)

          win.setTabbingIdentifier("stats-group")
          let tabOverviewThrew = false
          try {
            win.toggleTabOverview()
          } catch {
            tabOverviewThrew = true
          }

          let charPaletteThrew = false
          try {
            win.showCharacterPalette()
          } catch {
            charPaletteThrew = true
          }

          win.setTitle("Task Statistics (Active)")
          win.focus()

          setStateLog(
            `ok;initial:${initialSize.width}x${initialSize.height};resized:${resizedSize.width}x${resizedSize.height};wasMax:${wasMax};isMax:${isMax};restored:${restored};fs:${inFs};tabThrew:${tabOverviewThrew};charThrew:${charPaletteThrew}`
          )
        }}
      >
        <Text style={{ color: "#11111b" }}>Test Window State</Text>
      </div>

      {/* Guarded close request trigger */}
      <div
        testId="secondary-request-close-btn"
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "center",
          marginTop: 8,
          paddingTop: 6,
          paddingBottom: 6,
          backgroundColor: "#f9e2af",
          borderRadius: 4,
          cursor: "pointer",
        }}
        onClick={() => {
          const win = props.windowRef()
          win?.requestClose()
        }}
      >
        <Text style={{ color: "#11111b" }}>Request Close</Text>
      </div>

      {/* Close confirmation button, shown when close was requested */}
      <Show when={props.closeRequested()}>
        <div
          testId="secondary-confirm-close-btn"
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "center",
            marginTop: 8,
            paddingTop: 6,
            paddingBottom: 6,
            backgroundColor: "#f38ba8",
            borderRadius: 4,
            cursor: "pointer",
          }}
          onClick={() => {
            props.onConfirmedClose()
            props.windowRef()?.close()
          }}
        >
          <Text style={{ color: "#11111b" }}>Confirm Close</Text>
        </div>
      </Show>
    </View>
  )
}

const SQL_KEYWORDS = new Set(
  "SELECT FROM WHERE AND OR NOT IN IS NULL TRUE FALSE ORDER BY GROUP LIMIT AS JOIN ON".split(" ")
)

// The editor paints whatever highlights the app gives it; this one is a
// small regex tokenizer. A real app could use Tree-sitter or Shiki instead.
function sqlHighlights(text: string): TextHighlight[] {
  const highlights: TextHighlight[] = []
  for (const match of text.matchAll(/--[^\n]*|'(?:[^']|'')*'?|\b\d+\b|\b[A-Za-z_]+\b/g)) {
    const word = match[0]
    const token = word.startsWith("--")
      ? "comment"
      : word.startsWith("'")
        ? "string"
        : /^\d/.test(word)
          ? "number"
          : SQL_KEYWORDS.has(word.toUpperCase())
            ? "keyword"
            : undefined
    if (token) highlights.push({ start: match.index, end: match.index + word.length, token })
  }
  return highlights
}

export function TasksApp() {
  // A store keeps every task object identity-stable: toggling mutates one
  // property in place so only that row's style/marker updates natively.
  const [tasks, setTasks] = createStore<Task[]>(makeTasks())
  const [draft, setDraft] = createSignal("")
  const [query, setQuery] = createSignal("SELECT title FROM tasks WHERE completed = false")
  const [querySelection, setQuerySelection] = createSignal("none")
  let queryEditor: TextareaController | undefined
  onSettled(() => {
    if (queryEditor) {
      queryEditor.setHighlights(queryEditor.revision(), sqlHighlights(queryEditor.getText()))
    }
  })
  const [menuStatus, setMenuStatus] = createSignal("idle")
  const [alertStatus, setAlertStatus] = createSignal("idle")
  const [beepStatus, setBeepStatus] = createSignal("idle")
  const triggerAlert = () => {
    setAlertStatus("open")
    const first = showAlert({
      message: "Delete 3 files?",
      detail: "They move to the Trash.",
      level: "warning",
      buttons: ["Delete", "Keep", "Cancel"],
    })
    const second = showAlert({ message: "Second alert" }).then(
      () => "allowed",
      (err) => (String(err).includes("already open") ? "rejected" : `error:${String(err)}`),
    )
    void first.then(
      async (index) => setAlertStatus(`answer:${index};concurrent:${await second}`),
      (err) => setAlertStatus(`error:${String(err)}`),
    )
  }
  const triggerBeep = () => {
    try {
      beep()
      setBeepStatus("ok")
    } catch (err) {
      setBeepStatus(`error: ${String(err)}`)
    }
  }
  const [commandCount, setCommandCount] = createSignal(0)
  const [commandEnabled, setCommandEnabled] = createSignal(true)
  const [commandMounted, setCommandMounted] = createSignal(true)
  const [appearanceMounted, setAppearanceMounted] = createSignal(true)
  const [filter, setFilter] = createSignal<Filter>("all")
  const visibleTasks = createMemo(() => {
    const show = filter()
    return show === "all" ? tasks : tasks.filter((t) => t.completed === (show === "done"))
  })

  // Drag a row onto another to move it to that row's place.
  const moveTask = (sourceId: number, targetId: number) => {
    if (sourceId === targetId) return
    setTasks((state) => {
      const next = [...state]
      const from = next.findIndex((t) => t.id === sourceId)
      const to = next.findIndex((t) => t.id === targetId)
      if (from < 0 || to < 0) return next
      next.splice(to, 0, ...next.splice(from, 1))
      return next
    })
  }

  const openMenu = (taskId: number, anchor: ContextMenuAnchor) => {
    const task = tasks.find((t) => t.id === taskId)
    if (!task) return
    const menu = createContextMenu(
      [
        { id: "toggle", label: "Toggle complete", checked: task.completed },
        { type: "separator" },
        { id: "inspect", label: "Inspect Task", disabled: true },
        { type: "separator" },
        { id: "priority", label: "Set Priority" },
        { id: "delete", label: "Delete task" },
      ],
      (id) => {
        setMenuStatus(id)
        if (id === "toggle") {
          setTasks((state) => {
            const row = state.find((t) => t.id === taskId)
            if (row) row.completed = !row.completed
          })
        } else if (id === "delete") {
          setTasks((state) => state.filter((t) => t.id !== taskId))
        }
      },
    )

    setMenuStatus("open")
    void menu.show(anchor).then(
      (id) => setMenuStatus(id ?? "cancelled"),
      (err) => setMenuStatus(`error: ${String(err)}`),
    )
  }

  let secondaryWindow: AppWindow | undefined
  const [closeRequested, setCloseRequested] = createSignal(false)
  const [secondaryClosed, setSecondaryClosed] = createSignal(false)

  const openSecondary = () => {
    if (secondaryWindow && !secondaryWindow.closed) {
      secondaryWindow.focus()
      return
    }
    setCloseRequested(false)
    setSecondaryClosed(false)

    const screens = getScreens()
    const primaryScreen = screens.find((s) => s.primary) ?? screens[0]

    secondaryWindow = openWindow(
      () => (
        <StatsWindow
          tasks={() => tasks}
          windowRef={() => secondaryWindow}
          closeRequested={closeRequested}
          onConfirmedClose={() => setSecondaryClosed(true)}
        />
      ),
      {
        title: "Task Statistics",
        width: 360,
        height: 300,
        screen: primaryScreen?.id,
        onCloseRequest: () => {
          setCloseRequested(true)
        },
        onClose: () => {
          setSecondaryClosed(true)
        },
      }
    )
  }

  onOpenUrls((urls) => {
    setTasks((state) => {
      for (const url of urls) {
        state.push({ id: nextTaskId++, title: `Link: ${url}`, completed: false })
      }
    })
  })

  const addTask = () => {
    const title = draft().trim()
    if (!title) return
    setTasks((state) => {
      state.push({ id: nextTaskId++, title, completed: false })
    })
    setDraft("")
  }

  return (
    <View
      style={{
        display: "flex",
        flexDirection: "column",
        width: "100%",
        height: "100%",
        backgroundColor: "#1e1e2e",
        paddingLeft: 16,
        paddingRight: 16,
        paddingTop: 12,
        paddingBottom: 12,
      }}
    >
      {/* Header */}
      <Show when={commandMounted()}>
        <RefreshCommand
          enabled={commandEnabled}
          onRun={() => setCommandCount((count) => count + 1)}
        />
      </Show>
      <View
        style={{
          display: "flex",
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "space-between",
          marginBottom: 8,
        }}
      >
        <Text style={{ fontSize: 20, fontWeight: "bold", color: "#cdd6f4" }}>Tasks</Text>
        <Text testId="menu-status" style={{ fontSize: 12, color: "#a6adc8" }}>
          {menuStatus()}
        </Text>
        <Text testId="beep-status" style={{ fontSize: 12, color: "#a6adc8" }}>
          {beepStatus()}
        </Text>
        <View style={{ display: "flex", flexDirection: "row", alignItems: "center", gap: 8 }}>
          <Select
            options={FILTERS}
            value={filter()}
            onChange={setFilter}
            theme={CONTROL_THEME}
            style={{ minWidth: 100 }}
            testId="filter-select"
          />
          <div
            testId="beep-btn"
            style={{
              display: "flex",
              alignItems: "center",
              paddingLeft: 10,
              paddingRight: 10,
              paddingTop: 4,
              paddingBottom: 4,
              borderRadius: 5,
              backgroundColor: "#313244",
              cursor: "pointer",
              hover: { backgroundColor: "#45475a" },
            }}
            onClick={triggerBeep}
          >
            <Text style={{ color: "#cdd6f4", fontSize: 13 }}>Beep</Text>
          </div>
          <div
            testId="open-secondary-window"
            style={{
              display: "flex",
              alignItems: "center",
              paddingLeft: 10,
              paddingRight: 10,
              paddingTop: 4,
              paddingBottom: 4,
              borderRadius: 5,
              backgroundColor: "#313244",
              cursor: "pointer",
              hover: { backgroundColor: "#45475a" },
            }}
            onClick={openSecondary}
          >
            <Text style={{ color: "#cdd6f4", fontSize: 13 }}>Stats</Text>
          </div>
        </View>
      </View>

      {/* Scrollable task list */}
      <View
        style={{
          display: "flex",
          flexGrow: 1,
          overflow: "scroll",
          flexDirection: "column",
        }}
        testId="task-list"
      >
        {/* Keyed by id: reordering moves native nodes instead of rebuilding.
            Key-function mode hands the children an accessor. */}
        <For each={visibleTasks()} keyed={(t) => (t as Task).id}>
          {(item) => {
            // Key-function mode hands us an accessor; read it lazily so every
            // property read lands in a tracking scope.
            const task = item as unknown as () => Task
            return (
              <TaskRow
                task={task}
                onToggle={() =>
                  setTasks((state) => {
                    const row = state.find((t) => t.id === task().id)
                    if (row) row.completed = !row.completed
                  })
                }
                onDelete={() =>
                  setTasks((state) => state.filter((t) => t.id !== task().id))
                }
                onOpenMenu={(anchor) => openMenu(task().id, anchor)}
                onDropTask={(sourceId) => moveTask(sourceId, task().id)}
              />
            )
          }}
        </For>
      </View>

      {/* Composer */}
      <View
        style={{
          display: "flex",
          flexDirection: "row",
          alignItems: "center",
          gap: 8,
          paddingTop: 10,
          borderTopWidth: 1,
          borderColor: "#313244",
        }}
      >
        <input
          value={draft()}
          placeholder="Describe the task…"
          onChange={(e) => setDraft(String(e.value ?? ""))}
          onSubmit={addTask}
          testId="new-task-input"
          style={{ flexGrow: 1, height: 32 }}
        />
        <Tooltip content="Adds the task to the list" theme={CONTROL_THEME} testId="add-tooltip">
          <Button onClick={addTask} tabIndex={0} testId="add">
            <Text style={{ fontSize: 14, fontWeight: "bold", color: "#1e1e2e" }}>+ Add task</Text>
          </Button>
        </Tooltip>
      </View>

      {/* Saved query: a SQL editor that reports its selection */}
      <textarea
        ref={(editor: TextareaController) => (queryEditor = editor)}
        value={query()}
        maxRows={3}
        onChange={() => {
          // A textarea's change carries edits, not its text: read the text
          // and its revision together from the editor.
          if (!queryEditor) return
          const text = queryEditor.getText()
          setQuery(text)
          queryEditor.setHighlights(queryEditor.revision(), sqlHighlights(text))
        }}
        onSelectionChange={(e) => {
          const selection = e.selections?.[0]
          if (selection) setQuerySelection(`${selection.anchor}-${selection.head}`)
        }}
        testId="query-editor"
        style={{ marginTop: 8 }}
      />
      <Text testId="query-selection" style={{ fontSize: 12, color: "#a6adc8" }}>
        {`Selection ${querySelection()}`}
      </Text>
      <View
        style={{
          display: "flex",
          flexDirection: "row",
          alignItems: "center",
          gap: 8,
          marginTop: 4,
        }}
      >
        <Text testId="cmd-status" style={{ fontSize: 12, color: "#a6adc8" }}>
          {`count:${commandCount()} enabled:${commandEnabled()} mounted:${commandMounted()}`}
        </Text>
        <div
          testId="toggle-cmd-enabled"
          style={{
            display: "flex",
            alignItems: "center",
            paddingLeft: 8,
            paddingRight: 8,
            paddingTop: 2,
            paddingBottom: 2,
            borderRadius: 4,
            backgroundColor: "#313244",
            cursor: "pointer",
          }}
          onClick={() => setCommandEnabled((v) => !v)}
        >
          <Text style={{ color: "#cdd6f4", fontSize: 11 }}>Toggle Cmd</Text>
        </div>
        <div
          testId="toggle-cmd-mounted"
          style={{
            display: "flex",
            alignItems: "center",
            paddingLeft: 8,
            paddingRight: 8,
            paddingTop: 2,
            paddingBottom: 2,
            borderRadius: 4,
            backgroundColor: "#313244",
            cursor: "pointer",
          }}
          onClick={() => setCommandMounted((v) => !v)}
        >
          <Text style={{ color: "#cdd6f4", fontSize: 11 }}>Mount Cmd</Text>
        </div>
      </View>
      <View
        style={{
          display: "flex",
          flexDirection: "row",
          alignItems: "center",
          gap: 8,
          marginTop: 4,
        }}
      >
        <Text testId="alert-status" style={{ fontSize: 12, color: "#a6adc8" }}>
          {alertStatus()}
        </Text>
        <div
          testId="show-alert-btn"
          style={{
            display: "flex",
            alignItems: "center",
            paddingLeft: 8,
            paddingRight: 8,
            paddingTop: 2,
            paddingBottom: 2,
            borderRadius: 4,
            backgroundColor: "#313244",
            cursor: "pointer",
          }}
          onClick={triggerAlert}
        >
          <Text style={{ color: "#cdd6f4", fontSize: 11 }}>Alert</Text>
        </div>
      </View>
      <View
        style={{
          display: "flex",
          flexDirection: "row",
          alignItems: "center",
          gap: 8,
          marginTop: 4,
        }}
      >
        <Show when={appearanceMounted()}>
          <AppearanceStatus />
        </Show>
        <div
          testId="toggle-appearance-mounted"
          style={{
            display: "flex",
            alignItems: "center",
            paddingLeft: 8,
            paddingRight: 8,
            paddingTop: 2,
            paddingBottom: 2,
            borderRadius: 4,
            backgroundColor: "#313244",
            cursor: "pointer",
          }}
          onClick={() => setAppearanceMounted((v) => !v)}
        >
          <Text style={{ color: "#cdd6f4", fontSize: 11 }}>Mount Appearance</Text>
        </div>
      </View>
    </View>
  )
}
