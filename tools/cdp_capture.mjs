// Developer-only visual QA helper for the running Tauri WebView2 window.
// Usage: node tools/cdp_capture.mjs [screenshot.png] [javascript-expression]
import fs from "node:fs";
import path from "node:path";

const port = process.env.CDP_PORT || "9222";
const targets = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
const page = targets.find((t) => t.type === "page" && /127\.0\.0\.1:1420|tauri\.localhost/.test(t.url)) || targets.find((t) => t.type === "page");
if (!page) throw new Error("No WebView2 page target on CDP port " + port);
const ws = new WebSocket(page.webSocketDebuggerUrl);
let nextId = 0;
const pending = new Map();
ws.addEventListener("message", (event) => {
  const message = JSON.parse(String(event.data));
  if (message.id && pending.has(message.id)) {
    const { resolve, reject } = pending.get(message.id);
    pending.delete(message.id);
    if (message.error) reject(new Error(JSON.stringify(message.error)));
    else resolve(message.result);
  }
});
await new Promise((resolve, reject) => {
  ws.addEventListener("open", resolve, { once: true });
  ws.addEventListener("error", reject, { once: true });
});
function call(method, params = {}) {
  return new Promise((resolve, reject) => {
    const id = ++nextId;
    pending.set(id, { resolve, reject });
    ws.send(JSON.stringify({ id, method, params }));
  });
}
await call("Page.enable");
await call("Runtime.enable");

const outArg = process.argv[2];
const out = outArg && outArg !== "-" ? outArg : null;
const expression = process.argv[3] ?? (out ? null : outArg);
if (expression) {
  const result = await call("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true, userGesture: true });
  if (result.exceptionDetails) {
    console.error(JSON.stringify(result.exceptionDetails, null, 2));
    process.exitCode = 1;
  } else {
    console.log(typeof result.result?.value === "string" ? result.result.value : JSON.stringify(result.result?.value, null, 2));
  }
}
if (out) {
  const metrics = await call("Page.getLayoutMetrics");
  const vp = metrics.cssVisualViewport || metrics.visualViewport;
  console.log("viewport", JSON.stringify(vp));
  const shot = await call("Page.captureScreenshot", { format: "png", fromSurface: true, captureBeyondViewport: false });
  const absolute = path.resolve(out);
  fs.mkdirSync(path.dirname(absolute), { recursive: true });
  fs.writeFileSync(absolute, Buffer.from(shot.data, "base64"));
  console.log("screenshot", absolute);
}
ws.close();
