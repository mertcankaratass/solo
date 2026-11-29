// Runs in a Worker that the app's own Worker starts.
self.onmessage = (event: MessageEvent<number>) => {
  postMessage(event.data * 2)
}
