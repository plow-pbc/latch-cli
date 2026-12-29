// latch's Camoufox helper: the driver contract (`src/browser/driver.rs`)
// over Playwright, for Camoufox. latch's browser worker runs it as
//
//     node helper.mjs RUNTIME
//
// where RUNTIME is the installed runtime folder (this package, with its
// node_modules), and speaks one JSON line each way per operation on the
// helper's standard streams: `{"id": N, "op": "frames", ...}` in, and
// `{"id": N, "ok": VALUE}` or `{"id": N, "error": {"code", "message"}}`
// out, each answer also carrying whether a dialog blocks the session
// (`dialog`) and its active tab (`active`), and `late` if a wait for
// the browser ran out, even one the operation went on without (a page's
// title, a frame's document). The first operation is
// `launch`; `close` closes the browser and ends the helper, as does the
// end of stdin.
//
// The browser is one session's: the page it starts with and every tab
// opened from it (a page whose opener is not one of its tabs is never
// adopted), its dialogs and its downloads, found from the page that
// started them.
//
// Playwright drives Camoufox over its own private pipe (`-juggler-pipe`);
// no port is ever opened. latch's page reader runs in Camoufox's isolated
// world, where `frame.evaluate` runs by default; the agent's `eval` runs in
// the page's own world, through Camoufox's `mw:` prefix. Every input is
// the engine's own (trusted) mouse and keyboard.

import fs from "node:fs";
import path from "node:path";
import { createInterface } from "node:readline";
import { pathToFileURL } from "node:url";

// Only answers go to stdout: the libraries' notices go to the engine log.
for (const name of ["log", "info", "warn", "debug"]) console[name] = console.error;
const send = (message) => process.stdout.write(`${JSON.stringify(message)}\n`);

const runtime = process.argv[2];
const load = (name, file) =>
  import(pathToFileURL(path.join(runtime, "node_modules", name, file)).href);
const { launchOptions } = await load("camoufox-js", "dist/index.js");
const { firefox } = await load("playwright-core", "index.mjs");

/// How long a command, and a page load after an input, may take.
const COMMAND = 30_000;
const LOADING = 15_000;
/// How long after an input a navigation may still start.
const NAVIGATION_STARTS = 350;
/// The most refused requests kept between two answers (latch's `HTTP_ERRORS`).
const HTTP_ERRORS = 5;

class Failure extends Error {
  constructor(code, message) {
    super(message);
    this.code = code;
  }
}
const stale = () => new Failure("stale_snapshot", "that element's document was replaced; observe again");
const dialogOpen = () => new Failure("dialog_open", "a dialog is open; answer it with `dialog accept|dismiss`");

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
/// A person's pause between two inputs.
const pause = (min, max) => sleep(min + Math.random() * (max - min));
const clip = (text, max) => (text.length <= max ? text : `${text.slice(0, max - 1)}…`);

let context;
let reader;
/// The session: its tabs, dialog, events and downloads, and its guard.
let session = null;
/// When the current operation must have answered (`within_ms`).
let due = Infinity;
/// A wait for the browser in the current operation ran out.
let ranOut = false;
/// Pages latch itself is opening: they are not the page's new tabs.
let opening = 0;
/// New pages being taken in as tabs: `settle` waits for them.
let adopting = 0;
/// Popup navigations can start before Playwright exposes their pages.
const openingPages = new Set();
const dialogWaiters = new Set();
const frameIds = new WeakMap();
const framesById = new Map();
let nextFrame = 0;
let nextDocument = 0;
// Filled vault values no GET request may carry as a query parameter
// (`guard`); the session's `stopped` names the last one stopped: its host
// and parameter name, each null where it holds a guarded value, never the
// value. Line breaks
// count alike however written: a form sends a field's as CRLF. A value
// counts as a formatted field holds it (`reader.js`'s `keepsFormatted`),
// for every value: the same characters in order, the separators either
// may put between them aside. A guard would rather stop more than fewer.
const oneNewline = (text) => text.replace(/\r\n?/g, "\n");
const SEPARATORS = new Set([" ", "\u00a0", "-", "/", ".", "(", ")", "+"]);
const SPACES = new Set([" ", "\u00a0"]);
const bare = (text, set) => Array.from(text).filter((ch) => !set.has(ch)).join("");
// A value of separators alone is its own characters: then only spaces go.
const plain = (text, wanted) => bare(text, bare(wanted, SEPARATORS) === "" ? SPACES : SEPARATORS);
const keeps = (held, wanted) => {
  const want = plain(wanted, wanted);
  return held === wanted || (want !== "" && plain(held, wanted) === want);
};
const shows = (text, wanted) => {
  const want = plain(wanted, wanted);
  return text.includes(wanted) || (want !== "" && plain(text, wanted).includes(want));
};
const same = (guarded, param) => keeps(oneNewline(param), oneNewline(guarded));
const guarding = () => Boolean(session?.guard?.length);
const guardRoute = (route, request) => {
  if (request.method() === "GET") {
    let url = null;
    try {
      url = new URL(request.url());
    } catch {}
    const params = url ? [...url.searchParams] : [];
    const carried = params.find(([, param]) => session?.guard?.some((v) => same(v, param)));
    if (carried) {
      const named = (text) => (session.guard.some((v) => shows(oneNewline(text), oneNewline(v))) ? null : text);
      session.stopped = { host: named(url.hostname), param: named(carried[0]) };
      // Aborted, so no error page keeps the address as the tab's.
      return route.abort("aborted");
    }
  }
  return route.fallback();
};
let routed = false;
/// Requests are routed through the guard while the session has one.
async function routeForGuards() {
  if (guarding() && !routed) await guarded(context.route("**/*", guardRoute));
  if (!guarding() && routed) await guarded(context.unroute("**/*", guardRoute));
  routed = guarding();
}

/// `work`, unless a dialog opens or the deadline passes first. Input that
/// opens a dialog is not finished until the dialog is answered, so it is
/// left to finish then.
async function guarded(work, { ms = COMMAND, onDialog = "fail" } = {}) {
  work.catch(() => {});
  ms = Math.max(0, Math.min(ms, due - Date.now()));
  const mine = session;
  if (mine?.dialog && onDialog === "fail") throw dialogOpen();
  let wake;
  const opened = new Promise((resolve) => {
    wake = () => mine?.dialog && resolve("dialog");
    dialogWaiters.add(wake);
  });
  let timer;
  const late = new Promise((resolve) => {
    timer = setTimeout(() => resolve("late"), ms);
  });
  try {
    const first = await Promise.race([work.then((value) => ({ value })), opened, late]);
    if (first === "late") {
      ranOut = true;
      throw new Failure("timeout", "the browser did not answer in time");
    }
    if (first === "dialog") {
      if (onDialog === "fail") throw dialogOpen();
      return undefined;
    }
    return first.value;
  } finally {
    clearTimeout(timer);
    dialogWaiters.delete(wake);
  }
}

function share() {
  if (!session) throw new Failure("engine_error", "the browser has not started");
  return session;
}

function tab(id) {
  const found = share().tabs.find((t) => t.id === id);
  if (!found) throw new Failure("no_such_tab", `no tab ${id}`);
  return found;
}
const activePage = () => tab(share().active).page;

/// The session's tab `page` is, if it is one.
const tabOf = (page) => session?.tabs.find((t) => t.page === page);

/// Takes `page` in as a new tab of the session.
function adopt(page, opener) {
  const known = tabOf(page);
  if (known) return known.id;
  const owner = session;
  const state = {
    id: `t${++owner.nextTab}`,
    page,
    opener,
    chooser: () => owner.pending.push({ event: "file_chooser", tab: state.id }),
    started: false,
    loading: false,
  };
  owner.tabs.push(state);
  if (!owner.handedOff) page.on("filechooser", state.chooser);
  const main = (request) => request.isNavigationRequest() && request.frame() === page.mainFrame();
  page.on("request", (request) => {
    if (main(request)) {
      state.started = true;
      state.loading = true;
    }
  });
  page.on("requestfailed", (request) => {
    if (main(request)) state.loading = false;
  });
  page.on("load", () => {
    state.loading = false;
  });
  page.on("dialog", (opened) => {
    owner.dialog = { tab: state.id, dialog: opened };
    owner.pending.push({ event: "dialog", tab: state.id, kind: opened.type(), message: clip(opened.message(), 300) });
    for (const wake of dialogWaiters) wake();
  });
  page.on("download", (started) => {
    // A navigation that turned into a download loads nothing.
    state.loading = false;
    download(owner, started);
  });
  // A page's own load, XHR or fetch the site refused, in any of its
  // frames: its status and origin, never its path or query.
  page.on("response", (response) => {
    const request = response.request();
    if (response.status() < 400 || !["document", "xhr", "fetch"].includes(request.resourceType())) return;
    if (owner.pending.filter((e) => e.event === "http_error").length >= HTTP_ERRORS) return;
    let origin;
    try {
      origin = new URL(response.url()).origin;
    } catch {
      return;
    }
    const retry = response.headers()["retry-after"];
    owner.pending.push({ event: "http_error", tab: state.id, status: response.status(), origin, ...(retry ? { retry_after: clip(retry, 40) } : {}) });
  });
  page.on("framedetached", (frame) => framesById.delete(frameIds.get(frame)));
  page.on("close", () => {
    const at = owner.tabs.indexOf(state);
    if (at < 0) return;
    owner.tabs.splice(at, 1);
    owner.pending.push({ event: "tab_closed", tab: state.id });
    if (owner.dialog?.tab === state.id) owner.dialog = null;
    if (owner.active === state.id && owner.tabs.length) owner.active = owner.tabs[owner.tabs.length - 1].id;
  });
  return state.id;
}

/// Every download lands in the runtime's downloads folder under its own
/// name (Playwright's guid), and is reported as it starts and as it ends,
/// never opened.
function download(owner, started) {
  const { downloads, pending } = owner;
  const entry = {
    download: `d${downloads.length + 1}`,
    name: started.suggestedFilename() || "download",
    url: started.url(),
    state: "in_progress",
    bytes: 0,
  };
  downloads.push(entry);
  const report = () => pending.push({ event: "download", download: entry.download, name: entry.name, state: entry.state });
  report();
  entry.done = started.path().then(
    (file) => {
      entry.file = file;
      entry.bytes = fs.statSync(file).size;
      entry.state = "completed";
      report();
    },
    () => {
      entry.state = "canceled";
      report();
    },
  );
}

function frameId(frame) {
  let id = frameIds.get(frame);
  if (!id) {
    id = `F${++nextFrame}`;
    frameIds.set(frame, id);
    framesById.set(id, frame);
  }
  return id;
}

function frameOf(id) {
  const frame = framesById.get(id);
  if (!frame || frame.isDetached()) throw stale();
  return frame;
}

/// Runs `work(frame)` in the frame's isolated world; a frame that went
/// away under it, or whose document was replaced, is stale.
async function inFrame(id, work, options) {
  const frame = frameOf(id);
  try {
    return await guarded(work(frame), options);
  } catch (error) {
    if (error instanceof Failure) throw error;
    const message = String(error?.message ?? error);
    if (/latch:stale|detached|destroyed|closed|navigat|Cannot find context/i.test(message)) throw stale();
    throw new Failure("engine_error", `latch's page script: ${clip(message, 200)}`);
  }
}

/// The document check that guards every run of latch's script: the frame
/// still holds the document latch listed.
const checked = (document) =>
  `if (globalThis.__latchDocument !== ${JSON.stringify(document)}) throw new Error("latch:stale");\n${reader}\n`;

/// Whether `check(parent, element)` holds in each parent of `frame`, of
/// that frame's own `<iframe>` element there: it is at a point there
/// (`reaches`), or it is the parent's active element (`holds_focus`).
async function ownersHold(frame, check) {
  let current = frameOf(frame);
  for (let parent = current.parentFrame(); parent; parent = current.parentFrame()) {
    const element = await guarded(current.frameElement());
    try {
      if (!(await check(parent, element))) return false;
    } finally {
      element.dispose().catch(() => {});
    }
    current = parent;
  }
  return true;
}

/// Where `frame`'s viewport starts in the tab's viewport: the content box
/// of each `<iframe>` holding it, added up through its ancestors.
async function offset(frame) {
  const parent = frame.parentFrame();
  if (!parent) return [0, 0];
  const element = await frame.frameElement();
  try {
    const [x, y] = await parent.evaluate(([el]) => {
      const box = el.getBoundingClientRect();
      const style = getComputedStyle(el);
      return [
        box.left + el.clientLeft + Number.parseFloat(style.paddingLeft),
        box.top + el.clientTop + Number.parseFloat(style.paddingTop),
      ];
    }, [element]);
    const [px, py] = await offset(parent);
    return [x + px, y + py];
  } finally {
    element.dispose().catch(() => {});
  }
}

// A window a page opens (`window.open`, with or without features, or a
// `target=_blank` link) becomes a tab that loads in the background: never a
// new window, nor a tab that takes the front.
const BACKGROUND_TABS = {
  "browser.link.open_newwindow": 3,
  "browser.link.open_newwindow.restriction": 0,
  "browser.tabs.loadDivertedInBackground": true,
};

// Every request goes through latch's proxy (`params.proxy`), loopback
// ones too, and WebRTC with it.
const THROUGH_PROXY = {
  "network.proxy.allow_hijacking_localhost": true,
  "media.peerconnection.ice.proxy_only": true,
};

/// The fingerprint's launch settings (`env`, its config in CAMOU_CONFIG_<n>
/// chunks) with its window no larger than `screen`. Camoufox opens its window
/// at the fingerprint's size, and on a smaller screen the window reaches past
/// the screen's edge, where macOS never delivers input: Juggler then waits for
/// that input forever, and every later click and key waits behind it. The
/// profile keeps its fingerprint; only this launch's window is fitted.
function fitted(env, screen) {
  if (!screen) return env;
  // camoufox-js numbers its chunks from 1 with no gaps.
  const settings = { ...env };
  let raw = "";
  for (let i = 1; `CAMOU_CONFIG_${i}` in settings; i++) {
    raw += settings[`CAMOU_CONFIG_${i}`];
    delete settings[`CAMOU_CONFIG_${i}`];
  }
  const config = JSON.parse(raw);
  for (const [side, size] of [["Width", screen.width], ["Height", screen.height]]) {
    const over = config[`window.outer${side}`] - Math.floor(size);
    if (over > 0) {
      config[`window.outer${side}`] -= over;
      config[`window.inner${side}`] -= over;
    }
  }
  // camoufox-js's own chunk size, under the limit on one variable's length.
  const json = JSON.stringify(config);
  for (let at = 0; at < json.length; at += 32767) settings[`CAMOU_CONFIG_${at / 32767 + 1}`] = json.slice(at, at + 32767);
  return settings;
}

async function launch(params) {
  reader = params.reader;
  // The profile's fingerprint, made on its first launch: a site sees the
  // same device in every one of the agent's sessions.
  let identity = params.identity;
  if (!identity) {
    const options = await launchOptions({
      os: params.os,
      headless: params.headless,
      main_world_eval: true,
      exclude_addons: ["UBO"],
      geoip: false,
      enable_cache: true,
      env: {},
    });
    identity = { env: options.env, prefs: options.firefoxUserPrefs };
  }
  context = await firefox.launchPersistentContext(params.data, {
    executablePath: params.executable,
    headless: params.headless,
    env: { ...fitted(identity.env, params.screen), ...params.env },
    firefoxUserPrefs: {
      ...identity.prefs,
      ...BACKGROUND_TABS,
      ...THROUGH_PROXY,
      // Firefox can open a native macOS select menu even with -headless.
      "widget.macos.allow-native-select": !params.headless,
      // Never the OS's client certificates: on macOS, the owner's keychain.
      "security.osclientcerts.autoload": false,
      // Each session starts on a blank page: the profile keeps its sites'
      // storage, never the last session's tabs.
      "browser.startup.page": 0,
      "browser.sessionstore.resume_from_crash": false,
      // A passkey request reaches no authenticator, never the OS's passkey
      // sheet, which no call can reach: it fails at once, and the site
      // offers its password or code instead. The API stays, as on any Firefox.
      "security.webauthn.enable_macos_passkeys": false,
      "security.webauth.webauthn_enable_usbtoken": false,
    },
    proxy: { server: params.proxy },
    acceptDownloads: true,
    downloadsPath: params.downloads,
    viewport: null,
    // A first launch on a busy machine can take a while.
    timeout: 4 * COMMAND,
    handleSIGINT: false,
    handleSIGTERM: false,
    handleSIGHUP: false,
  });
  context.on("request", (request) => {
    if (!request.isNavigationRequest()) return;
    try {
      request.frame();
    } catch {
      // The popup's frame has no Page until the engine reports it ready.
      openingPages.add(request);
    }
  });
  context.on("requestfailed", (request) => openingPages.delete(request));
  context.on("page", async (page) => {
    if (opening > 0) return;
    adopting += 1;
    try {
      const from = await page.opener().catch(() => null);
      const opener = from && tabOf(from);
      // A page none of the session's tabs opened is not the session's.
      if (!opener) return;
      const id = adopt(page, opener.id);
      session.pending.push({ event: "new_tab", tab: id, url: page.url(), opener: opener.id });
    } finally {
      for (const request of openingPages) {
        try {
          if (request.frame().page() === page) openingPages.delete(request);
        } catch {}
      }
      adopting -= 1;
    }
  });
  // The session takes the page the browser started with as its first tab.
  session = { handedOff: false, tabs: [], active: null, nextTab: 0, dialog: null, pending: [], downloads: [] };
  let page = context.pages()[0];
  if (!page || page.isClosed()) {
    opening += 1;
    try {
      page = await guarded(context.newPage(), { onDialog: "ignore" });
    } finally {
      opening -= 1;
    }
  }
  session.active = adopt(page);
  return { identity };
}

async function title(page) {
  try {
    return await guarded(page.title(), { ms: 2000 });
  } catch {
    return "";
  }
}

const ops = {
  launch,

  async tabs() {
    const { tabs, active } = share();
    const listed = [];
    for (const t of tabs) {
      listed.push({
        tab: t.id,
        url: t.page.url(),
        title: await title(t.page),
        ...(t.opener ? { opener: t.opener } : {}),
        active: t.id === active,
      });
    }
    return listed;
  },

  async new_tab({ url }) {
    opening += 1;
    let page;
    try {
      page = await guarded(context.newPage(), { onDialog: "ignore" });
    } finally {
      opening -= 1;
    }
    share().active = adopt(page);
    if (url) await ops.navigate({ url });
    return share().active;
  },

  async switch_tab({ tab: id }) {
    const t = tab(id);
    share().active = id;
    return {};
  },

  /// Brings this session's active tab, its window and the browser to the
  /// front, for the owner: what only a handoff does.
  async handoff({ owner }) {
    const session = share();
    if (session.handedOff === owner) return {};
    session.handedOff = owner;
    for (const { page, chooser } of session.tabs) {
      if (owner) page.off("filechooser", chooser);
      else page.on("filechooser", chooser);
    }
    if (owner) await guarded(activePage().bringToFront());
    return {};
  },

  async close_tab({ tab: id }) {
    const t = tab(id);
    if (share().tabs.length === 1) {
      throw new Failure("last_tab", "a session keeps at least one tab; close the session instead");
    }
    await guarded(t.page.close(), { onDialog: "ignore" });
    return {};
  },

  async navigate({ url }) {
    const page = activePage();
    try {
      // A page that opens a dialog while loading never finishes loading.
      await guarded(page.goto(url, { waitUntil: "load", timeout: COMMAND }), { onDialog: "ignore" });
    } catch (error) {
      if (error instanceof Failure) throw error;
      throw new Failure("navigation_failed", clip(String(error?.message ?? error).split("\n")[0], 300));
    }
    return {};
  },

  async back() {
    const page = activePage();
    const before = page.url();
    const went = await guarded(page.goBack({ waitUntil: "commit", timeout: COMMAND }));
    return went !== null || page.url() !== before;
  },

  async frames() {
    const listed = [];
    for (const frame of activePage().frames()) {
      if (frame.isDetached()) continue;
      const fresh = JSON.stringify(`d${++nextDocument}`);
      let document;
      try {
        document = await guarded(frame.evaluate(`globalThis.__latchDocument ??= ${fresh}`), { ms: 5000 });
      } catch (error) {
        if (error?.code === "dialog_open") throw error;
        // A frame that cannot be read now (it is going away, or loading)
        // has no document refs can be bound to.
        document = "";
      }
      const parent = frame.parentFrame();
      listed.push({ id: frameId(frame), parent: parent ? frameId(parent) : null, document });
    }
    return listed;
  },

  run({ frame, document, expression }) {
    return inFrame(frame, (f) => f.evaluate(`(() => {\n${checked(document)}return (${expression});\n})()`));
  },

  call({ frame, document, function: declaration, args }) {
    // The arguments travel as Playwright's call arguments, never inside
    // the script's text.
    const body = `${checked(document)}return (${declaration})(...args);`;
    return inFrame(frame, (f) => f.evaluate(new Function("args", body), args));
  },

  reaches({ frame, x, y }) {
    return ownersHold(frame, async (parent, element) => {
      const [dx, dy] = await inFrame(frameId(parent), offset);
      return inFrame(frameId(parent), (f) =>
        f.evaluate(([el, px, py]) => document.elementFromPoint(px, py) === el, [element, x - dx, y - dy]),
      );
    });
  },

  holds_focus({ frame }) {
    return ownersHold(frame, (parent, element) =>
      inFrame(frameId(parent), (f) => f.evaluate((el) => document.activeElement === el, element)),
    );
  },

  frame_offset({ frame }) {
    return inFrame(frame, offset);
  },

  async click({ x, y }) {
    const mouse = activePage().mouse;
    const input = { onDialog: "ignore" };
    await guarded(mouse.move(x, y, { steps: 4 }), input);
    await guarded(mouse.down(), input);
    await pause(40, 90);
    await guarded(mouse.up(), input);
    return {};
  },

  async type_text({ text }) {
    const keyboard = activePage().keyboard;
    for (const ch of text) {
      if (share().dialog) break;
      if (ch === "\n") await ops.press({ key: "Enter" });
      else await guarded(keyboard.type(ch), { onDialog: "ignore" });
      await pause(25, 70);
    }
    return {};
  },

  async select_all() {
    await guarded(activePage().keyboard.press("ControlOrMeta+A"), { onDialog: "ignore" });
    return {};
  },

  async press({ key }) {
    const keyboard = activePage().keyboard;
    await guarded(keyboard.down(key), { onDialog: "ignore" });
    await pause(30, 60);
    await guarded(keyboard.up(key), { onDialog: "ignore" });
    return {};
  },

  async wheel({ x, y, delta_y }) {
    const mouse = activePage().mouse;
    await guarded(mouse.move(x, y), { onDialog: "ignore" });
    await guarded(mouse.wheel(0, delta_y), { onDialog: "ignore" });
    return {};
  },

  /// Waits for what an input started (a navigation, a load) to finish, or
  /// a dialog to open, and returns the events since the last call.
  async settle() {
    const mine = share();
    const t = mine.tabs.find((each) => each.id === mine.active);
    const deadline = Math.min(Date.now() + LOADING, due);
    // Give the page's event loop its action window: a busy page's timers
    // can run after a wait of the same length in the helper has ended.
    if (t && !mine.dialog) {
      try {
        await inFrame(
          frameId(t.page.mainFrame()),
          (frame) => frame.evaluate((ms) => new Promise((resolve) => setTimeout(resolve, ms)), NAVIGATION_STARTS),
          { ms: deadline - Date.now() },
        );
      } catch (error) {
        if (!["stale_snapshot", "dialog_open"].includes(error?.code)) throw error;
      }
    }
    while (t?.started && t.loading && !mine.dialog && Date.now() < deadline) await sleep(100);
    if (t) t.started = false;
    await sleep(150);
    // A successful request may finish before Playwright exposes its page.
    while ((openingPages.size > 0 || adopting > 0) && !mine.dialog && Date.now() < deadline) await sleep(20);
    if (!mine.dialog && (openingPages.size > 0 || adopting > 0)) {
      openingPages.clear();
      ranOut = true;
      throw new Failure("timeout", "a popup did not become ready in time");
    }
    return mine.pending.splice(0);
  },

  async answer_dialog({ accept, text }) {
    const mine = share();
    if (!mine.dialog) throw new Failure("no_dialog", "no dialog is open");
    const { dialog: open } = mine.dialog;
    mine.dialog = null;
    await (accept ? open.accept(text ?? undefined) : open.dismiss());
    return {};
  },

  async eval({ script }) {
    try {
      // Camoufox runs a script in the page's own world when it starts `mw:`.
      const value = await guarded(activePage().mainFrame().evaluate(`mw:${script}`));
      return value === undefined ? null : value;
    } catch (error) {
      if (error?.code === "dialog_open") {
        throw new Failure("dialog_open", "the script opened a dialog; answer it with `dialog accept|dismiss`");
      }
      if (error instanceof Failure) throw error;
      throw new Failure("eval_failed", clip(String(error?.message ?? error).replace(/^frame\.evaluate: /, ""), 1000));
    }
  },

  async set_files({ frame, document, element, files }) {
    const handle = await inFrame(frame, (f) =>
      f.evaluateHandle(`(() => {\n${checked(document)}return (${element});\n})()`),
    );
    const input = handle.asElement();
    try {
      if (!input) throw stale();
      await guarded(input.setInputFiles(files));
    } finally {
      handle.dispose().catch(() => {});
    }
    return {};
  },

  downloads() {
    return share().downloads.map(({ download: id, name, url, state, bytes }) => ({ download: id, name, url, state, bytes }));
  },

  /// The file of completed download `id`, waiting a while for one still
  /// in progress.
  async download_file({ download: id }) {
    const entry = share().downloads.find((d) => d.download === id);
    if (!entry) throw new Failure("no_such_download", `no download ${id}`);
    await Promise.race([entry.done, sleep(Math.min(LOADING, due - Date.now()))]);
    if (entry.state === "canceled") throw new Failure("download_failed", `download ${id} was canceled`);
    if (entry.state !== "completed") {
      throw new Failure("download_incomplete", `download ${id} is still in progress; ask again later`);
    }
    const { download: name, url, state, bytes } = entry;
    return { download: { download: name, name: entry.name, url, state, bytes }, path: entry.file };
  },

  async screenshot() {
    const page = activePage();
    const png = await guarded(page.screenshot({ type: "png", timeout: COMMAND }));
    const [width, height, scrollX, scrollY] = await guarded(
      page.mainFrame().evaluate("[innerWidth, innerHeight, scrollX, scrollY]"),
    );
    return { png: png.toString("base64"), css_width: width, css_height: height, scroll_x: scrollX, scroll_y: scrollY };
  },

  /// The session's guard: until called again with none, every GET
  /// request, in any tab, whose address has a query parameter equal to one
  /// of `values` is stopped.
  async guard({ values }) {
    share().guard = values;
    await routeForGuards();
    return {};
  },

  /// Whether the session holds a guard: then the browser is killed, not
  /// closed, as closing its pages lets them send what they hold.
  guarded() {
    return guarding();
  },

  guard_stopped() {
    const stopped = share().stopped ?? null;
    share().stopped = null;
    return stopped;
  },

  async close() {
    await context?.close().catch(() => {});
    return {};
  },
};

async function answer({ id, op, within_ms, ...params }) {
  const reply = { id };
  due = within_ms === undefined ? Infinity : Date.now() + within_ms;
  ranOut = false;
  try {
    const run = ops[op];
    if (!run) throw new Failure("bad_request", `no operation ${op}`);
    const value = await run(params);
    reply.ok = value === undefined ? null : value;
  } catch (error) {
    reply.error =
      error instanceof Failure
        ? { code: error.code, message: error.message }
        : { code: "engine_error", message: clip(String(error?.message ?? error), 300) };
  }
  reply.dialog = Boolean(session?.dialog);
  reply.active = session?.active ?? null;
  if (ranOut) reply.late = true;
  send(reply);
  return op === "close";
}

// One operation at a time, in order.
const lines = createInterface({ input: process.stdin });
for await (const line of lines) {
  let request;
  try {
    request = JSON.parse(line);
  } catch {
    send({ id: null, error: { code: "bad_request", message: "not JSON" } });
    continue;
  }
  if (await answer(request)) process.exit(0);
}
await context?.close().catch(() => {});
process.exit(0);
