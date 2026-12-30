// The browser's side of the client (src/web.rs has Rust's): the data, saves, music, the phone's keyboard, connections.
import start, { command, answer } from "./client.js";
import { use } from "./wasi.js";

const page = (id) => document.getElementById(id);
const steps = { bar: page("bar").firstElementChild, text: page("step") };
const show = (text, part) => {
  steps.text.textContent = text;
  if (part !== undefined) steps.bar.style.width = `${Math.round(part * 100)}%`;
};

// `?gl` draws with WebGL 2 even where there's WebGPU, as a phone on the home network does.
if (new URLSearchParams(location.search).has("gl")) Object.defineProperty(navigator, "gpu", { value: undefined });

let version = "", index = "", scene = "start";
/** Files a bundle brought, until the client asks for them. */
const ready = new Map();
/** The bundles asked for: a promise while under way, true once in. */
const bundles = new Map();

const address = (kind, path) => `${kind}/${encodeURIComponent(path)}?v=${version}`;

/** Waits for the file: the client reads as if from a disk. Bundles see to it that it's seldom. */
function fetchNow(url, headers = {}) {
  const request = new XMLHttpRequest();
  request.open("GET", url, false);
  // A page may ask for bytes only when it doesn't wait for them; this passes them through as text.
  request.overrideMimeType("text/plain; charset=x-user-defined");
  for (const [name, value] of Object.entries(headers)) request.setRequestHeader(name, value);
  try { request.send(); } catch { return undefined; }
  if (request.status !== 200) return undefined;
  const text = request.responseText, bytes = new Uint8Array(text.length);
  for (let at = 0; at < text.length; at++) bytes[at] = text.charCodeAt(at) & 255;
  return bytes;
}

async function fetchBytes(url, seen) {
  const reply = await fetch(url);
  if (!reply.ok) throw new Error(`${url}: ${reply.status}`);
  if (!seen) return new Uint8Array(await reply.arrayBuffer());
  const parts = [];
  let size = 0;
  for (const reader = reply.body.getReader(); ;) {
    const { done, value } = await reader.read();
    if (done) break;
    parts.push(value);
    seen(size += value.length);
  }
  const whole = new Uint8Array(size);
  parts.reduce((at, part) => (whole.set(part, at), at + part.length), 0);
  return whole;
}

async function bundle(name, seen) {
  const whole = await fetchBytes(`bundle/${name}?v=${version}${name === "start" ? "" : "&start"}`, seen);
  const view = new DataView(whole.buffer), names = new TextDecoder();
  for (let at = 0; at < whole.length;) {
    const next = () => { const size = view.getUint32(at, true); at += 4 + size; return whole.subarray(at - size, at); };
    const path = names.decode(next());
    ready.set(path, next().slice());
  }
}

// ---- Music and sound: a browser plays nothing until the page is touched. ----
const song = new Audio();
song.loop = true;
let playing = "";
const contexts = window.roContexts; // index.html's
const wake = () => {
  for (const context of contexts) if (context.state === "suspended") context.resume();
  if (playing && song.paused) song.play().catch(() => {});
};
for (const kind of ["pointerdown", "pointerup", "keydown", "touchend"]) document.addEventListener(kind, wake, true);
document.addEventListener("visibilitychange", () => {
  if (document.hidden) { song.pause(); contexts.forEach((context) => context.suspend()); } else wake();
});

// ---- The phone's keyboard: what's typed in a hidden field goes to the client as keys. ----
const keys = page("keys"), canvas = page("game");
const HELD = "\u200b\u200b\u200b\u200b"; // Something to delete, or an empty field sends no Backspace.
// 0: nothing takes letters, 1: the chat line does, 2: a field does. The chat line stays open while playing, so it asks
// for the keyboard only as it opens; a field asks at every tap.
let wanted = 0, asked = false, before = HELD, touched = false;
const press = (key) => command(JSON.stringify({ cmd: "key", key }));
const settle = () => { keys.value = before = HELD; };
const follow = () => {
  if (touched && (wanted === 2 || wanted === 1 && asked)) { asked = false; if (document.activeElement !== keys) { settle(); keys.focus({ preventScroll: true }); } }
  else if (!wanted && document.activeElement === keys) { keys.blur(); canvas.focus({ preventScroll: true }); }
};
document.addEventListener("pointerdown", (event) => { touched = event.pointerType === "touch"; }, true);
// The keyboard covers the bottom of the page: the game moves up, by all of it for the chat line, half for a field.
const lift = () => {
  const view = window.visualViewport, covered = view ? Math.max(0, canvas.offsetHeight - view.height * view.scale) : 0;
  const up = covered > 80 && document.activeElement === keys ? (wanted === 1 ? covered : covered / 2) : 0;
  canvas.style.transform = up ? `translateY(${-Math.round(up)}px)` : "";
};
window.visualViewport?.addEventListener("resize", lift);
for (const kind of ["focus", "blur"]) keys.addEventListener(kind, () => setTimeout(lift, 50));
for (const kind of ["touchend", "pointerup"]) document.addEventListener(kind, () => { follow(); setTimeout(follow, 60); });
keys.addEventListener("input", () => {
  const now = [...keys.value], was = [...before];
  let same = 0;
  while (same < was.length && was[same] === now[same]) same++;
  for (let gone = same; gone < was.length; gone++) press("backspace");
  const more = now.slice(same).join("").replaceAll("\u200b", "");
  if (more) command(JSON.stringify({ cmd: "type", text: more }));
  before = keys.value;
  if (now.length < 2) settle();
});
keys.addEventListener("keydown", (event) => {
  if (event.key === "Enter") { event.preventDefault(); press("enter"); settle(); }
  if (event.key === "Escape") press("escape");
  event.stopPropagation();
});

let copied = "";
document.addEventListener("paste", (event) => { copied = event.clipboardData?.getData("text") ?? copied; });
document.addEventListener("contextmenu", (event) => event.preventDefault());

window.ro = {
  data(path) {
    const found = ready.get(path);
    if (found) { ready.delete(path); return found; }
    return fetchNow(address("data", path), { "X-Scene": scene });
  },
  loose: (path) => fetchNow(address("loose", path)),
  disk: (path) => fetchNow(address("disk", path)),
  listing(folder) {
    const bytes = fetchNow(address("list", folder));
    return bytes ? new TextDecoder().decode(bytes) : "";
  },
  takeIndex() { const taken = index; index = ""; return taken; },
  /** Whether what the map needs is in; asks for it the first time. */
  scene(name) {
    if (!/^[\w@-]+$/.test(name)) return true;
    if (!bundles.has(name)) {
      ready.clear();
      bundles.set(name, false);
      scene = name;
      bundle(name).catch(() => {}).then(() => bundles.set(name, true));
    }
    if (!bundles.get(name)) return false;
    bundles.delete(name);
    return true;
  },

  saved: (key) => localStorage.getItem(key) ?? undefined,
  save: (key, text) => { try { localStorage.setItem(key, text); } catch (error) { console.warn(key, error); } },
  forget: (key) => localStorage.removeItem(key),

  music(path, volume) {
    song.volume = Math.min(Math.max(volume, 0), 1);
    if (path === playing || (!path && !playing)) return;
    playing = path ?? "";
    if (!playing) { song.pause(); return; }
    song.src = address("disk", playing);
    song.play().catch(() => {});
  },
  openPage: (url) => { if (/^https?:/.test(url)) window.open(url, "_blank", "noopener"); },
  copyText(text) { copied = text; navigator.clipboard?.writeText(text).catch(() => {}); },
  pastedText: () => copied,
  typing(what) { if (wanted !== what) { asked = what > 0; wanted = what; follow(); } },
  progress(text) { if (text) show(text); else page("cover")?.remove(); },
  log: (text) => console.log(text),
  quit: () => location.reload(),

  connect(port, heard, closed) {
    const socket = new WebSocket(`${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/ws/${port}`);
    socket.binaryType = "arraybuffer";
    const early = [];
    let over = false;
    const end = () => { if (!over) { over = true; closed(); } };
    socket.onopen = () => early.splice(0).forEach((bytes) => socket.send(bytes));
    socket.onmessage = (event) => { if (!over) heard(new Uint8Array(event.data)); };
    socket.onclose = end;
    return {
      send(bytes) { bytes = bytes.slice(); if (socket.readyState === WebSocket.OPEN) socket.send(bytes); else if (socket.readyState === WebSocket.CONNECTING) early.push(bytes); },
      close() { socket.close(); },
      forget() { over = true; socket.close(); },
    };
  },
};
// What plays, for a test.
window.roSound = () => ({ song: song.currentSrc, paused: song.paused, at: song.currentTime, volume: song.volume, contexts: contexts.map((context) => context.state) });
// Drives the client from the page's console or a test, with the control socket's commands (src/control.rs).
window.roCommand = async (order) => {
  command(typeof order === "string" ? order : JSON.stringify(order));
  for (let tries = 0; tries < 400; tries++) {
    const got = answer();
    if (got) return JSON.parse(got);
    await new Promise((done) => setTimeout(done, 25));
  }
  return { ok: false, error: "no answer from the client" };
};

try {
  version = await (await fetch("version", { cache: "no-store" })).text();
  show("กำลังโหลดรายการไฟล์เกม", .05);
  const megabytes = (size) => `${(size / 1048576).toFixed(0)} MB`;
  const [names] = await Promise.all([
    fetchBytes(`index?v=${version}`),
    bundle("start", (size) => show(`กำลังโหลดข้อมูลเกม ${megabytes(size)}`, .1 + .6 * (1 - Math.exp(-size / 4e7)))),
  ]);
  index = new TextDecoder().decode(names);
  show("กำลังเปิดเกม", .75);
  const client = await WebAssembly.compileStreaming(fetch("client_bg.wasm"));
  show("กำลังอ่านตารางเกม", .9);
  await new Promise((done) => setTimeout(done, 30));
  // The C library's calls need the memory before the client's start.
  await start({ module_or_path: client }).then((exports) => use(exports.memory));
} catch (error) {
  console.error(error);
  show(`เปิดเกมไม่สำเร็จ: ${error.message ?? error}`);
}
