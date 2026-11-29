// Solo — Solid bindings for Solo.

export { openWindow, render } from "./root.js"
export type { AppWindow, CloseRequestHandler, OpenWindowOptions, Root, RenderOptions, WindowBackground } from "./root.js"
export { registerApplicationCommand } from "./commands.js"
export { configureMenuBar } from "./menu-bar.js"
export type { MenuBarConfiguration, MenuBarItem } from "./menu-bar.js"
export { addRecentDocument, configureDockMenu, onApplicationReopen } from "./dock.js"
export type { DockMenuItem } from "./dock.js"
export { createContextMenu } from "./context-menu.js"
export type { ContextMenu, ContextMenuAnchor, ContextMenuItem } from "./context-menu.js"
export type { ApplicationCommand } from "./commands.js"
export {
  moveToTrash,
  openExternalUrl,
  openPath,
  readClipboardText,
  revealPath,
  writeClipboardText,
} from "./desktop.js"
export type { TrashResult } from "./desktop.js"
export {
  credentials,
  deleteCredential,
  readCredential,
  writeCredential,
} from "./credentials.js"
export type { CredentialEntry } from "./credentials.js"
export { appInfo, appPaths, ensureDir } from "./app.js"
export type { AppInfo, AppPaths } from "./app.js"
export { getScreens, onScreensChanged } from "./screens.js"
export { measureText } from "./measure-text.js"
export type { TextFont } from "./measure-text.js"
export type { Screen, ScreenRect } from "./screens.js"
export {
  beep,
  createKeyboardLayout,
  createThermalState,
  hideApplication,
  hideOtherApplications,
  restartApplication,
  shouldAutoHideScrollbars,
  showAllApplications,
} from "./application.js"
export type { KeyboardLayout, ThermalState } from "./application.js"
export { onOpenUrls, registerUrlScheme } from "./open-urls.js"
export { dismissNotification, onNotificationResponse, showNotification } from "./notifications.js"
export type {
  NotificationAction,
  NotificationResponse,
  NotificationResponseListener,
  ShowNotificationOptions,
} from "./notifications.js"
export type { OpenUrlsListener } from "./open-urls.js"
export { showAlert } from "./alert.js"
export type { AlertLevel, ShowAlertOptions } from "./alert.js"
export { selectFiles, selectSavePath } from "./file-dialogs.js"
export type { SelectFilesOptions, SelectSavePathOptions } from "./file-dialogs.js"
export { createSystemAppearance } from "./system-appearance.js"
export type { SystemAppearance } from "./system-appearance.js"
export { View, Text, Button, VirtualList, DataGrid } from "./components.js"
export type { ViewProps, TextProps, ButtonProps, VirtualListProps, DataGridProps } from "./components.js"
export { Checkbox, Dialog, Popover, RadioGroup, Select, Slider, Switch, Tooltip } from "./controls.js"
export type {
  CheckboxProps,
  ControlOption,
  DialogProps,
  PopoverProps,
  RadioGroupProps,
  SelectProps,
  SliderProps,
  TooltipProps,
} from "./controls.js"
export type { CellPosition, CellRange, DataGridCellEvent, DataGridColumn, DataGridController } from "./data-grid.js"
export type { CanvasCommand, CanvasProps } from "./jsx-runtime.js"
export {
  resetIdCounter,
  flushMutations,
  setSoloRenderer,
  getSoloRenderer,
} from "./runtime.js"
export type { SoloSolidNode } from "./runtime.js"
export type {
  BoxShadowDesc,
  MotionEase,
  MotionProps,
  MotionStyle,
  MotionTransition,
  SoloTheme,
  StyleDesc,
} from "@solo/core"
export type { EventPayload } from "@solo/native"
export type {
  ApplyEditsResult,
  HighlightToken,
  SetHighlightsResult,
  TextareaController,
  TextEdit,
  TextHighlight,
  TextSelection,
} from "./textarea.js"
export type { ScrollController, ScrollOffset } from "./scroll.js"
export type {
  WebviewController,
  WebviewNavigationRequestEvent,
  WebviewValue,
} from "./webview.js"

// The test harness lives only in `@solo/solid/testing`: testing.ts looks up
// the native test renderer at load time, which would put napi-rs's loader and
// its `node:fs`/`child_process` into every app bundle.
