/// <reference types="vite/client" />
import { createSignal } from "solid-js"
import { render, Text } from "@solo/solid"
import Doubler from "./nested-worker-helper.ts?worker&inline"

// On macOS the app itself runs in a Worker; this starts another one from it.
function App() {
  const [reply, setReply] = createSignal("waiting")
  const worker: Worker = new Doubler()
  worker.onmessage = (event: MessageEvent<number>) => setReply(`reply:${event.data}`)
  worker.onerror = (event) => setReply(`error:${event.message}`)
  worker.postMessage(21)
  return <Text testId="reply">{reply()}</Text>
}

render(() => <App />, { title: "Solo Nested Worker", width: 300, height: 120 })
