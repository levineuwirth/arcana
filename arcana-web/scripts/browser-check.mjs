#!/usr/bin/env node
// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
// browser-check.mjs — the web client in headless Chrome: every page, in every
// theme, at three widths.
//
//   node arcana-web/scripts/browser-check.mjs --server "$CARGO_TARGET_DIR/debug/arcana-web" \
//        [--chrome PATH] [--shots DIR] [--require-narrow]
//   node arcana-web/scripts/browser-check.mjs --base http://127.0.0.1:8080 [...]
//
// With --server it starts that binary on a spare loopback port with scratch
// deck-store, game-store and art-cache directories and Scryfall unreachable (the proxy
// variables point at a closed port), so the check is offline and leaves
// nothing behind, and seeds three decks (a list, its variation and a fork)
// so My Decks and the hub have something to lay out, three lists in a deck
// library (two ready to play, one with a missing card), and plays a short game
// so Games has one to list and to open; with --base it checks
// a server already running and seeds nothing. Chrome is
// --chrome, $CHROME, or the Playwright cache's Chrome for Testing; it is
// driven over the DevTools protocol with Node's own WebSocket, no package.
//
// For each of /, /duel, /deck, /decks, its library, /games, /analysis, the record
// of the seeded game's deck and the seeded game's own page,
// in dark, light and cappuccino, at
// 390x844, 1000x800 and 1440x900, it requires:
//   - no uncaught exception, while the page loads and is measured or during
//     any of the checks below that drive it: each is listed against the check
//     it was raised under;
//   - no failed request for /assets/, /theme.css or /app.js, and no
//     @font-face that failed to load;
//   - (the saved game's page is measured once its review is up, at a choice
//     with its scores shown);
//   - the page's serif and sans text, and any mana symbol, drawn from the
//     served web fonts (Spectral, Fira Sans, Mana), not from fonts installed
//     on this machine (CSS.getPlatformFontsForNode);
//   - the theme it was asked for on <html>;
//   - text at 4.5:1 (3:1 when large) against the background as rendered:
//     each text box's pixels are sampled from a screenshot taken with the
//     text hidden, so gradients, washes and glows count. Text over card art,
//     in the zoom, on a disabled control or covered by another element is
//     skipped; the contrast test in arcana-web/src/theme_contrast.rs holds
//     scrims over art at their worst;
//   - text on a glow (a radial-gradient background: My Decks' hall) in one
//     of the inks that hold there: --text, --text-on-glow, --link or
//     --link-hover;
//   - on the play screen, lethal poison drawn opaque through its whole pulse,
//     with the pulse on its ring;
//   - one top bar built by app.js (A5.2): one wordmark, which is the link to
//     the hub; the one link set (Games, Analysis, Decks, Deckbuilder, in that
//     order, D58) on every page but the hub, which lists the places itself,
//     with aria-current on the page's own link and on no other; a small Play
//     on every page but the hub and the table; and one theme
//     switcher, in the bar or (on the play screen) its menu;
//   - on each page, once (dark, 1000 px), Arcana.Dialog: a confirm opens as an
//     alertdialog with focus on its accept button, Tab keeps focus inside,
//     Escape resolves false, removes it and returns focus where it was; a
//     prompt resolves its default on Enter and typed text in its place; an
//     alert closes on Enter; two requests at once show one dialog at a time,
//     and dismissing the first leaves the second pending until its own
//     answer; and a keydown listener on document (where the play screen's keys
//     are heard) sees none of those keystrokes;
//   - on the play screen, once (dark, 1000 px): the log, the menu and the
//     skips are closed until opened, no chance to win shows until coach mode
//     is on, and the space bar does what the main button says;
//   - on the play screen, once (dark, 1000 px): accepting Concede after the legal
//     list changed under the open confirmation sends the current Concede's
//     index, and sends nothing once Concede is no longer legal;
//   - in the deckbuilder, once (dark, 1000 px), with a seeded deck open: every
//     stat meter's fill is drawn, with a height and a width in proportion to
//     the share it was given;
//   - in the deckbuilder, once (dark, 1000 px): the cards found are reached,
//     moved between and added from the keyboard, and read by name and count;
//     a card added or taken out changes its own tile's count and words and
//     leaves every tile the element it was;
//   - in the library, once (dark, 1000 px): only the lists that can be played
//     are shown until the rest are asked for; a list opens to its cards;
//     "Play against" and the hub's "Choose from the library" set the two
//     sides on the hub, each kept while the other is chosen;
//   - on My Decks, once (dark, 1000 px): importing a list with missing cards
//     says which, apart for the sideboard, and keeps nothing until told to;
//   - on My Decks, once (dark, 1000 px): a deck's export is its name, main
//     deck and sideboard, and imports again as them;
//   - on the saved game, once (dark, 1000 px): its review counts the choices
//     checked, draws one curve with the place in the game marked on it, and
//     shows a choice's options with the move made among them; the other
//     seat's moves are checked only once the button asks, then counted and
//     scored from your side, and are there on the next visit; "Play on from
//     here", once confirmed, opens the play screen on that turn at those
//     life totals. A server built without optimization takes a minute or
//     more to make each review;
//   - on the saved game, once (dark, 1000 px): the arrow keys and the move
//     list step it, the opponent's hand stays face down until asked for,
//     "Every step" adds the passes, and Delete, once confirmed, empties Games;
//   - on the play screen, once: ways that differ only in their X are one
//     stepper, which starts at the most that can be paid for and plays the
//     X it shows;
//   - on the play screen, once: a setting changed, or a concede confirmed,
//     while a request is under way is sent once its answer is in, the setting
//     once; changing the wait for a shown spell logs nothing again; a name
//     with "$" in it is logged as typed; a search drawn again keeps the
//     keyboard on the card it was on; one Escape closes an enlarged card and
//     leaves the pile under it;
//   - on My Decks, once: with the browser's storage full, a save and a new
//     deck answer null, the decks read back as they were, nothing is pushed
//     to the server, and one dialog says so;
//   - once: the play screen, opened, tells the server the level its player
//     has set, whether or not it is the default;
//   - once, with a duel this script joins as the guest: a solo game begun on
//     the hub, and one played on from a saved game, opens as itself, not as
//     the remembered duel; a dropped
//     socket is opened again; with no socket to be had, the seat says it is
//     there while its player thinks, and the socket returns once it can; and
//     the guest's moves are in the host's log, each once;
//   - once, with the page told that its tab is hidden: a duel with no socket
//     and the hub's lobby stop asking every second or two, and ask at once
//     when the tab is shown;
//   - on the hub, once: the solo game begun there is offered to go back to
//     while it is going, under the decks it was begun with, and a choice made
//     by hand is for a new game;
//   - on the hub, once: with "Start games in full screen" on, Begin enters
//     full screen and opens the game without leaving it; Back returns;
//   - no sideways scroll at 1000 px and wider, nor at 390 on any page but
//     the deckbuilder, whose overflow at 390 px is reported and fails only
//     with --require-narrow (A5.3 makes it a requirement).
// --shots DIR writes a PNG per case as <page>-<theme>-<width>.png, and one
// with a dialog open as <page>-<theme>-<width>-dialog.png. For
// screenshots with card art, --online lets the server reach Scryfall and
// --art-cache DIR gives it a cache to fill and reuse across runs.
// Exit status 1 on any failure, with the failures listed.

import { spawn } from "node:child_process";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync, existsSync } from "node:fs";
import { createServer } from "node:net";
import { inflateSync } from "node:zlib";
import { tmpdir, homedir } from "node:os";
import { join } from "node:path";

const PAGES = [["hub", "/"], ["play", "/duel"], ["deckbuilder", "/deck"], ["decks", "/decks"], ["library", "/decks?view=library"], ["games", "/games"],
               ["analysis", "/analysis"]];
const THEMES = ["dark", "light", "cappuccino"];
const WIDTHS = [[390, 844], [1000, 800], [1440, 900]];
// A served face may be reported by its CSS family or by the name in the font
// itself: Fira Sans's subsets are named Arcana Sans (its Reserved Font Name).
const WEB_FAMILIES = { serif: ["Spectral"], sans: ["Fira Sans", "Arcana Sans"], mana: ["Mana"] };

const args = process.argv.slice(2);
const opt = (name) => { const i = args.indexOf(name); return i >= 0 ? args[i + 1] : undefined; };
const flag = (name) => args.includes(name);
const shots = opt("--shots");
const requireNarrow = flag("--require-narrow");

function chromePath() {
  const given = opt("--chrome") || process.env.CHROME;
  if (given) return given;
  const pw = join(homedir(), ".cache/ms-playwright/chromium-1243/chrome-linux64/chrome");
  if (existsSync(pw)) return pw;
  throw new Error("no Chrome: pass --chrome or set CHROME");
}

function freePort() {
  return new Promise((resolve, reject) => {
    const s = createServer();
    s.listen(0, "127.0.0.1", () => { const { port } = s.address(); s.close(() => resolve(port)); });
    s.on("error", reject);
  });
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function waitFor(url, ms) {
  const until = Date.now() + ms;
  while (Date.now() < until) {
    try { if ((await fetch(url)).ok) return; } catch (e) { /* not up yet */ }
    await sleep(200);
  }
  throw new Error("server did not answer " + url);
}

async function startServer(bin, scratch) {
  const port = await freePort();
  const env = { ...process.env, HOST: "127.0.0.1", PORT: String(port),
    ARCANA_DECK_STORE: join(scratch, "decks"), ARCANA_GAME_STORE: join(scratch, "games"),
    ARCANA_DECK_LIBRARY: seedLibrary(join(scratch, "library")),
    ARCANA_ART_CACHE: opt("--art-cache") || join(scratch, "art") };
  if (!flag("--online")) {
    for (const k of ["HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy"]) env[k] = "http://127.0.0.1:9";
  }
  delete env.MATCH_STATE_DIR;
  const child = spawn(bin, [], { env, stdio: ["ignore", "ignore", "pipe"] });
  child.stderr.on("data", () => {});
  const base = "http://127.0.0.1:" + port;
  await waitFor(base + "/theme.css", 120000);
  return { child, base };
}

async function startChrome(path, scratch) {
  const env = { ...process.env };
  for (const k of ["HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy"]) delete env[k];
  const child = spawn(path, ["--headless=new", "--remote-debugging-port=0", "--no-proxy-server",
    "--user-data-dir=" + join(scratch, "chrome"), "--no-first-run", "--no-default-browser-check",
    "--hide-scrollbars", "about:blank"], { env, stdio: ["ignore", "ignore", "pipe"] });
  const port = await new Promise((resolve, reject) => {
    let buf = "";
    child.stderr.on("data", (d) => {
      buf += d;
      const m = buf.match(/DevTools listening on ws:\/\/[^:]+:(\d+)\//);
      if (m) resolve(Number(m[1]));
    });
    child.on("exit", (code) => reject(new Error("chrome exited " + code)));
  });
  // The port is announced before the first tab is listed.
  for (let i = 0; i < 100; i++) {
    const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
    const page = targets.find((t) => t.type === "page");
    if (page) return { child, wsUrl: page.webSocketDebuggerUrl };
    await sleep(100);
  }
  throw new Error("chrome opened no page");
}

class Cdp {
  constructor(ws) {
    this.ws = ws; this.id = 0; this.pending = new Map(); this.listeners = [];
    ws.addEventListener("message", (ev) => {
      const msg = JSON.parse(ev.data);
      if (msg.id && this.pending.has(msg.id)) {
        const { resolve, reject } = this.pending.get(msg.id);
        this.pending.delete(msg.id);
        msg.error ? reject(new Error(msg.error.message)) : resolve(msg.result);
      } else if (msg.method) {
        for (const l of this.listeners) l(msg);
      }
    });
  }
  static open(url) {
    return new Promise((resolve, reject) => {
      const ws = new WebSocket(url);
      ws.addEventListener("open", () => resolve(new Cdp(ws)));
      ws.addEventListener("error", reject);
    });
  }
  send(method, params = {}) {
    const id = ++this.id;
    this.ws.send(JSON.stringify({ id, method, params }));
    return new Promise((resolve, reject) => this.pending.set(id, { resolve, reject }));
  }
  once(method, ms) {
    return new Promise((resolve, reject) => {
      const t = setTimeout(() => reject(new Error("timed out waiting for " + method)), ms);
      const l = (msg) => {
        if (msg.method === method) {
          clearTimeout(t); this.listeners.splice(this.listeners.indexOf(l), 1); resolve(msg.params);
        }
      };
      this.listeners.push(l);
    });
  }
  async eval(expression) {
    const r = await this.send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
    if (r.exceptionDetails) throw new Error("evaluate: " + thrown(r.exceptionDetails));
    return r.result.value;
  }
  /** Collect what the page throws and nothing catches, from now until
   *  `stop()`. `take()` gives those raised since it was last asked, so each
   *  is reported once, against whatever was being checked when it was raised. */
  uncaught() {
    const raised = [];
    const listener = (msg) => { if (msg.method === "Runtime.exceptionThrown") raised.push(thrown(msg.params.exceptionDetails)); };
    this.listeners.push(listener);
    return { take: () => raised.splice(0), stop: () => { this.listeners.splice(this.listeners.indexOf(listener), 1); } };
  }
}

/** An exception as the page raised it, on one line: its own message where it
 *  has one, since the protocol's text for it is often no more than "Uncaught". */
function thrown(details) {
  const said = (details.exception && (details.exception.description || details.exception.value)) || details.text;
  return String(said).split("\n")[0];
}

// An 8-bit RGB or RGBA PNG, as Chrome captures one, to raw pixels.
function decodePng(buf) {
  let pos = 8, width = 0, height = 0, bpp = 0;
  const idat = [];
  while (pos < buf.length) {
    const len = buf.readUInt32BE(pos), type = buf.toString("ascii", pos + 4, pos + 8);
    const data = buf.subarray(pos + 8, pos + 8 + len);
    if (type === "IHDR") {
      width = data.readUInt32BE(0); height = data.readUInt32BE(4);
      if (data[8] !== 8 || data[12] !== 0 || ![2, 6].includes(data[9])) throw new Error("unexpected PNG format");
      bpp = data[9] === 6 ? 4 : 3;
    } else if (type === "IDAT") idat.push(data);
    else if (type === "IEND") break;
    pos += 12 + len;
  }
  const raw = inflateSync(Buffer.concat(idat));
  const stride = width * bpp, px = Buffer.alloc(height * stride);
  for (let y = 0; y < height; y++) {
    const filter = raw[y * (stride + 1)], line = y * (stride + 1) + 1;
    for (let x = 0; x < stride; x++) {
      const a = x >= bpp ? px[y * stride + x - bpp] : 0;
      const b = y > 0 ? px[(y - 1) * stride + x] : 0;
      const c = x >= bpp && y > 0 ? px[(y - 1) * stride + x - bpp] : 0;
      let v = raw[line + x];
      if (filter === 1) v += a;
      else if (filter === 2) v += b;
      else if (filter === 3) v += (a + b) >> 1;
      else if (filter === 4) {
        const p = a + b - c, pa = Math.abs(p - a), pb = Math.abs(p - b), pc = Math.abs(p - c);
        v += pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
      }
      px[y * stride + x] = v & 255;
    }
  }
  return { width, height, bpp, px };
}

const lin = (c) => { c /= 255; return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4; };
const luminance = ([r, g, b]) => 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
const contrast = (a, b) => { const [x, y] = [luminance(a), luminance(b)].sort((p, q) => q - p); return (x + 0.05) / (y + 0.05); };

// Every visible text box the check can measure: its colour (with the
// opacity of its element and ancestors), size, weight and rectangle; and,
// on- or off-screen, every text on a glow that is not in a glow ink.
const TEXT_BOXES = `(() => {
  const out = [], glowFaults = [];
  const skipped = (el) => el.closest(".ac-card, .ac-zoom, i.ms, [hidden], :disabled, [aria-disabled='true']");
  const imgs = [...document.images].filter((i) => i.getClientRects().length).map((i) => i.getBoundingClientRect());
  const overImage = (r) => imgs.some((i) => r.left < i.right && r.right > i.left && r.top < i.bottom && r.bottom > i.top);
  const name = (el) => el.tagName.toLowerCase() + (el.id ? "#" + el.id : "") + [...el.classList].map((c) => "." + c).join("");
  // The nearest box that paints a background, and whether it is a glow.
  const onGlow = (el) => {
    for (let a = el; a; a = a.parentElement) {
      const cs = getComputedStyle(a);
      if (cs.backgroundImage !== "none") return cs.backgroundImage.includes("radial-gradient");
      if (cs.backgroundColor !== "rgba(0, 0, 0, 0)" && cs.backgroundColor !== "transparent") return false;
    }
    return false;
  };
  const probe = document.createElement("span");
  document.body.append(probe);
  const glowInks = ["--text", "--text-on-glow", "--link", "--link-hover"].map((t) => {
    probe.style.color = "var(" + t + ")";
    return getComputedStyle(probe).color;
  });
  probe.remove();
  const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  for (let n; (n = walker.nextNode());) {
    const el = n.parentElement;
    if (!el || !n.textContent.trim() || skipped(el)) continue;
    const cs = getComputedStyle(el);
    if (cs.visibility !== "visible" || !el.getClientRects().length) continue;
    if (onGlow(el) && !glowInks.includes(cs.color)) {
      glowFaults.push({ text: n.textContent.trim().slice(0, 40), el: name(el), color: cs.color });
    }
    let opacity = 1;
    for (let a = el; a; a = a.parentElement) opacity *= parseFloat(getComputedStyle(a).opacity);
    if (opacity < 0.05) continue;
    const range = document.createRange();
    range.selectNodeContents(n);
    for (const r of range.getClientRects()) {
      if (r.width < 3 || r.height < 6 || r.left < 0 || r.top < 0 || r.right > innerWidth || r.bottom > innerHeight) continue;
      if (overImage(r)) continue;
      const top = document.elementFromPoint((r.left + r.right) / 2, (r.top + r.bottom) / 2);
      if (!top || !(top === el || el.contains(top) || top.contains(el))) continue;
      out.push({ text: n.textContent.trim().slice(0, 40), el: name(el), color: cs.color, opacity,
        size: parseFloat(cs.fontSize), weight: parseInt(cs.fontWeight, 10), rect: [r.left, r.top, r.right, r.bottom] });
    }
  }
  return { boxes: out, glowFaults };
})()`;
const HIDE_TEXT = `(() => {
  const s = document.createElement("style");
  s.id = "check-hide-text";
  s.textContent = "*, *::before, *::after { color: transparent !important; -webkit-text-fill-color: transparent !important;" +
    " text-decoration-color: transparent !important; caret-color: transparent !important; transition: none !important; }";
  document.head.appendChild(s);
  return new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
})()`;

// Text against what is rendered behind it. Each box's pixels are sampled on
// a 2 px grid from a screenshot with the text hidden; the box holds if its
// tenth-percentile contrast does, so a stray border pixel does not fail it.
// The boxes are measured again once the screenshot is taken: a page whose
// data lands between the two (the hub's deck identity and opponents) has
// moved its text, and the old rectangles would sample whatever moved under
// them. Such a screenshot is discarded and the pair taken again.
const SETTLE_TRIES = 5;
const sameBoxes = (a, b) => a.length === b.length && a.every((x, i) => x.el === b[i].el && x.text === b[i].text &&
  x.rect.every((v, j) => Math.abs(v - b[i].rect[j]) <= 0.5));
async function renderedContrast(cdp, fail) {
  let boxes, glowFaults, data;
  for (let attempt = 1; ; attempt++) {
    ({ boxes, glowFaults } = await cdp.eval(TEXT_BOXES));
    await cdp.eval(HIDE_TEXT);
    ({ data } = await cdp.send("Page.captureScreenshot", { format: "png" }));
    const settled = sameBoxes(boxes, (await cdp.eval(TEXT_BOXES)).boxes);
    await cdp.eval(`document.getElementById("check-hide-text").remove()`);
    if (settled) break;
    if (attempt === SETTLE_TRIES) { fail(`the text was still moving after ${SETTLE_TRIES} screenshots`); return boxes.length; }
    await sleep(500);
  }
  for (const g of glowFaults) {
    fail(`text "${g.text}" (${g.el}) sits on a glow in ${g.color}, not --text, --text-on-glow or a link colour`);
  }
  const img = decodePng(Buffer.from(data, "base64"));
  const reported = new Set();
  for (const b of boxes) {
    // rgb()/rgba(), or color(srgb r g b / a) for a color-mix().
    const m = b.color.match(/[\d.]+/g).map(Number);
    const scale = b.color.startsWith("color(") ? 255 : 1;
    const ink = m.slice(0, 3).map((c) => c * scale), alpha = (m.length > 3 ? m[3] : 1) * b.opacity;
    const [l, t, r, btm] = b.rect.map(Math.round);
    // Inside the screenshot: a mobile layout viewport can be wider than it.
    if (r > img.width || btm > img.height) continue;
    const ratios = [];
    for (let y = t + 1; y < btm - 1; y += 2) for (let x = l + 1; x < r - 1; x += 2) {
      const i = (y * img.width + x) * img.bpp;
      const bg = [img.px[i], img.px[i + 1], img.px[i + 2]];
      ratios.push(contrast(ink.map((c, k) => c * alpha + bg[k] * (1 - alpha)), bg));
    }
    if (!ratios.length) continue;
    ratios.sort((p, q) => p - q);
    const ratio = ratios[Math.floor(ratios.length / 10)];
    const large = b.size >= 24 || (b.size >= 18.66 && b.weight >= 700);
    const floor = large ? 3 : 4.5;
    const key = b.el + " " + b.text;
    if (ratio < floor && !reported.has(key)) {
      reported.add(key);
      fail(`text "${b.text}" (${b.el}) is ${ratio.toFixed(2)}:1 on its rendered background, under ${floor}:1`);
    }
  }
  return boxes.length;
}

// Lethal poison, put on the opponent's side of the table and stepped through
// its pulse: the count stays opaque and the ring is what fades.
const LETHAL_STATE = `(() => {
  const who = document.querySelector(".who");
  if (!who) return { error: "no .who on the play screen" };
  const el = document.createElement("span");
  el.className = "poison tnum lethal";
  el.textContent = "9 of 10 poison";
  who.append(el);
  const ring = el.getAnimations({ subtree: true }).find((a) => a.animationName === "poison-pulse");
  if (!ring) { el.remove(); return { error: "lethal poison has no poison-pulse animation" }; }
  ring.pause();
  const duration = ring.effect.getComputedTiming().duration;
  const steps = [];
  for (let k = 0; k <= 12; k++) {
    ring.currentTime = duration * k / 12;
    let count = 1;
    for (let a = el; a; a = a.parentElement) count *= parseFloat(getComputedStyle(a).opacity);
    steps.push({ count, ring: parseFloat(getComputedStyle(el, "::after").opacity) });
  }
  const target = ring.effect.pseudoElement;
  el.remove();
  return { target, steps };
})()`;

async function lethalState(cdp, fail) {
  const r = await cdp.eval(LETHAL_STATE);
  if (r.error) return fail(r.error);
  if (r.target !== "::after") fail(`the lethal pulse animates ${r.target || "the count itself"}, not its ring`);
  const dim = r.steps.filter((s) => s.count < 1);
  if (dim.length) fail(`lethal poison text fades to opacity ${Math.min(...dim.map((s) => s.count))} during its pulse`);
  const rings = r.steps.map((s) => s.ring);
  if (!(Math.min(...rings) < 0.5 && Math.max(...rings) === 1)) fail(`the lethal ring does not pulse: ${rings.join(", ")}`);
}

// Marks the first element with its own text in each family, and the first
// mana symbol, so their platform fonts can be asked for.
const MARK_SAMPLES = `(() => {
  const own = (el) => [...el.childNodes].some((n) => n.nodeType === 3 && n.textContent.trim());
  const found = {};
  for (const el of document.querySelectorAll("body *")) {
    if (el.closest("[hidden]") || !el.getClientRects().length) continue;
    const fam = getComputedStyle(el).fontFamily;
    if (!found.serif && /^"?Spectral"?,/.test(fam) && own(el)) { el.dataset.checkFont = "serif"; found.serif = true; }
    if (!found.sans && /^"?Fira Sans"?,/.test(fam) && own(el)) { el.dataset.checkFont = "sans"; found.sans = true; }
    if (!found.mana && el.matches("i.ms")) { el.dataset.checkFont = "mana"; found.mana = true; }
  }
  return found;
})()`;

// Three decks through the page's own store: /import resolves the list, and
// Arcana.Decks writes it to this origin's localStorage and the server's store.
const SEED_DECKS = `(async () => {
  await Arcana.Decks.ready;
  const r = await fetch("/import", { method: "POST", headers: { "content-type": "application/json" },
    body: JSON.stringify({ text: "4 Lightning Bolt\\n4 Shock\\n4 Goblin Guide\\n4 Monastery Swiftspear\\n4 Lava Spike\\n20 Mountain" }) });
  const d = await r.json();
  const id = Arcana.Decks.create("Mono-Red Burn", d.main, d.sideboard || []);
  Arcana.Decks.fork(id, null, "variation");
  Arcana.Decks.fork(id, "Gruul Burn", "fork");
  return Arcana.Decks.list().length;
})()`;

const LINKS = [["Games", "/games"], ["Analysis", "/analysis"], ["Decks", "/decks"], ["Deckbuilder", "/deck"]];

// The shared top bar, as the page renders it.
async function topBar(cdp, path, fail) {
  const b = await cdp.eval(`(() => {
    const bars = document.querySelectorAll("header.topbar");
    const bar = bars[0];
    return { bars: bars.length,
      marks: bar ? bar.querySelectorAll('a.wordmark[href="/"]').length : 0,
      plays: bar ? [...bar.querySelectorAll("a.to-play")].map((a) => a.getAttribute("href")) : [],
      switches: document.querySelectorAll(".theme-switch").length,
      links: bar ? [...bar.querySelectorAll("nav.topnav a")].map((a) =>
        [a.textContent, a.getAttribute("href"), a.getAttribute("aria-current")]) : [] };
  })()`);
  if (b.bars !== 1) fail(`${b.bars} top bars`);
  if (b.marks !== 1) fail(`${b.marks} wordmarks linking to the hub in the top bar`);
  if (b.switches !== 1) fail(`${b.switches} theme switchers`);
  const at = path.split("?")[0];
  const want = at === "/" ? [] : LINKS.map(([text, href]) => [text, href, href === at ? "page" : null]);
  const play = at === "/" || at === "/duel" ? [] : ["/"];
  if (JSON.stringify(b.plays) !== JSON.stringify(play)) fail(`the top bar's Play is ${JSON.stringify(b.plays)}, want ${JSON.stringify(play)}`);
  if (JSON.stringify(b.links) !== JSON.stringify(want)) {
    fail(`top bar links ${JSON.stringify(b.links)}, want ${JSON.stringify(want)}`);
  }
}

async function press(cdp, key) {
  const k = { Escape: ["Escape", 27, ""], Enter: ["Enter", 13, "\r"], Tab: ["Tab", 9, ""],
    " ": ["Space", 32, " "], ArrowRight: ["ArrowRight", 39, ""], ArrowDown: ["ArrowDown", 40, ""] }[key];
  await cdp.send("Input.dispatchKeyEvent", { type: "keyDown", key, code: k[0], windowsVirtualKeyCode: k[1], text: k[2] });
  await cdp.send("Input.dispatchKeyEvent", { type: "keyUp", key, code: k[0], windowsVirtualKeyCode: k[1] });
  await sleep(50);
}

// Arcana.Dialog in place of confirm, prompt and alert (A5.2).
async function dialogCheck(cdp, fail) {
  await cdp.eval(`(() => {
    window.__leaks = 0;
    window.__leak = () => { window.__leaks++; };
    document.addEventListener("keydown", window.__leak);
    // The hub's bar has no links: its wordmark is the link there.
    window.__from = document.querySelector("nav.topnav a") || document.querySelector(".topbar a.wordmark");
    window.__from.focus();
    window.__r = "pending";
    Arcana.Dialog.confirm("Probe the dialog?").then((v) => { window.__r = v; });
  })()`);
  await sleep(50);
  const open = await cdp.eval(`(() => {
    const d = document.querySelector('[role="alertdialog"]');
    return { n: document.querySelectorAll('[role="alertdialog"]').length, modal: d && d.getAttribute("aria-modal"),
             focusOk: !!d && document.activeElement === d.querySelector("button.primary") };
  })()`);
  if (open.n !== 1 || open.modal !== "true") fail(`a confirm opened ${open.n} alertdialog(s), aria-modal ${open.modal}`);
  if (!open.focusOk) fail("a confirm did not focus its accept button");
  for (let i = 0; i < 3; i++) {
    await press(cdp, "Tab");
    if (!(await cdp.eval(`!!document.activeElement.closest('[role="alertdialog"]')`))) fail("Tab left the dialog");
  }
  await press(cdp, "Escape");
  const closed = await cdp.eval(`({ r: window.__r, n: document.querySelectorAll('[role="alertdialog"]').length,
    back: document.activeElement === window.__from })`);
  if (closed.r !== false || closed.n !== 0) fail(`Escape on a confirm: resolved ${closed.r}, ${closed.n} dialog(s) left`);
  if (!closed.back) fail("closing the dialog did not return focus");
  // Each opener returns nothing: an evaluated promise would wait on the answer.
  await cdp.eval(`(() => { Arcana.Dialog.prompt("Name it:", "abc").then((v) => { window.__r = v; }); })()`);
  await sleep(50);
  if (!(await cdp.eval(`document.activeElement && document.activeElement.classList.contains("dialog-input")`))) {
    fail("a prompt did not focus its field");
  }
  // The default is offered selected, as the browser's prompt does: Enter
  // accepts it, and typing replaces it.
  await press(cdp, "Enter");
  const kept = await cdp.eval(`window.__r`);
  if (kept !== "abc") fail(`Enter on a prompt resolved ${JSON.stringify(kept)}, not its default "abc"`);
  await cdp.eval(`(() => { Arcana.Dialog.prompt("Name it:", "abc").then((v) => { window.__r = v; }); })()`);
  await sleep(50);
  await cdp.send("Input.insertText", { text: "Zed" });
  await press(cdp, "Enter");
  const typed = await cdp.eval(`window.__r`);
  if (typed !== "Zed") fail(`a typed prompt resolved ${JSON.stringify(typed)}, not "Zed"`);
  await cdp.eval(`(() => { Arcana.Dialog.alert("Noted.").then(() => { window.__r = "dismissed"; }); })()`);
  await sleep(50);
  await press(cdp, "Enter");
  const alerted = await cdp.eval(`({ r: window.__r, n: document.querySelectorAll('[role="alertdialog"]').length })`);
  if (alerted.r !== "dismissed" || alerted.n !== 0) fail(`Enter on an alert: ${alerted.r}, ${alerted.n} dialog(s) left`);
  // Two requests at once: one dialog at a time, in order of asking.
  await cdp.eval(`(() => { window.__q = [];
    Arcana.Dialog.confirm("First?").then((v) => { window.__q.push(["first", v]); });
    Arcana.Dialog.confirm("Second?").then((v) => { window.__q.push(["second", v]); }); })()`);
  await sleep(50);
  const both = await cdp.eval(`document.querySelectorAll('[role="alertdialog"]').length`);
  if (both !== 1) fail(`two requests showed ${both} dialogs at once`);
  await press(cdp, "Escape");
  const first = await cdp.eval(`({ q: window.__q, n: document.querySelectorAll('[role="alertdialog"]').length,
    text: (document.querySelector('[role="alertdialog"] .dialog-message') || {}).textContent })`);
  if (JSON.stringify(first.q) !== '[["first",false]]' || first.n !== 1 || first.text !== "Second?") {
    fail(`Escape on the first of two dialogs: answers ${JSON.stringify(first.q)}, ${first.n} open, showing ${JSON.stringify(first.text)}`);
  }
  await press(cdp, "Enter");
  const second = await cdp.eval(`window.__q`);
  if (JSON.stringify(second) !== '[["first",false],["second",true]]') {
    fail(`the second dialog's own answer: ${JSON.stringify(second)}`);
  }
  const leaks = await cdp.eval(`(() => { document.removeEventListener("keydown", window.__leak);
    if (document.activeElement) document.activeElement.blur(); return window.__leaks; })()`);
  if (leaks !== 0) fail(`${leaks} keystroke(s) reached a document listener while a dialog was open`);
}

// The play screen says one thing at a time: what is closed stays closed, and
// the space bar is the main button.
async function tableCheck(cdp, fail) {
  const shown = await cdp.eval(`["log", "menu", "peek", "cards", "skip"].filter((id) => document.getElementById(id) && !document.getElementById(id).hidden)`);
  if (shown.length) fail(`open before anyone opened it: ${shown.join(", ")}`);
  if (await cdp.eval(`document.querySelectorAll(".pct").length`)) fail("a chance to win shows with coach mode off");
  const main = await cdp.eval(`document.querySelectorAll("#go").length`);
  if (main !== 1) fail(`${main} main buttons`);
  for (const [id, key] of [["lg", "log"], ["mn", "menu"]]) {
    await cdp.eval(`document.getElementById("${id}").click()`);
    if (await cdp.eval(`document.getElementById("${key}").hidden`)) fail(`${key} does not open`);
    await press(cdp, "Escape");
    if (!(await cdp.eval(`document.getElementById("${key}").hidden`))) fail(`Escape does not close ${key}`);
  }
  const at = `G.resp.view.turn + " " + G.resp.view.phase + " " + G.log.length`;
  const before = await cdp.eval(`(() => { document.activeElement.blur(); return ${at}; })()`);
  await cdp.send("Input.dispatchKeyEvent", { type: "keyDown", key: " ", code: "Space", text: " " });
  await cdp.send("Input.dispatchKeyEvent", { type: "keyUp", key: " ", code: "Space" });
  for (let i = 0; i < 100 && (await cdp.eval(`G.busy || ${at} === ${JSON.stringify(before)}`)); i++) await sleep(50);
  if ((await cdp.eval(at)) === before) fail("the space bar did not press the main button");
  await cdp.eval(`(() => { const c = document.getElementById("coach"); c.click(); })()`);
  for (let i = 0; i < 200 && (await cdp.eval(`G.busy || G.advice.loading`)); i++) await sleep(50);
  if (!(await cdp.eval(`document.querySelectorAll(".pct").length > 0 || G.resp.view.legal.length < 2`))) fail("coach mode writes no chance to win");
  await cdp.eval(`document.getElementById("coach").click()`);
}

// "Start games in full screen": Begin asks for it at the click, and the game
// opens inside the page that has it. Runs last: it starts another game.
async function fullScreen(cdp, base, fail) {
  const open = async (path) => {
    const loaded = cdp.once("Page.loadEventFired", 60000);
    await cdp.send("Page.navigate", { url: base + path });
    await loaded;
    await sleep(800);
  };
  await open("/");
  if (!(await cdp.eval(`Arcana.Full.possible()`))) return fail("this browser offers no full screen");
  await cdp.eval(`Arcana.Full.want(true)`);
  // A roster deck against the first rival, as a player would pick them.
  const ready = await cdp.eval(`(async () => {
    const until = async (f) => { for (let i = 0; i < 100 && !f(); i++) await new Promise((r) => setTimeout(r, 50)); };
    const sel = document.getElementById("your-deck");
    sel.selectedIndex = [...sel.options].findIndex((o) => o.value);
    sel.dispatchEvent(new Event("change"));
    // On a second visit the hub has its deck back before its opponents.
    await until(() => G.your && document.querySelector(".foe"));
    document.querySelector(".foe").click();
    await until(() => !document.getElementById("begin").disabled);
    return !document.getElementById("begin").disabled;
  })()`);
  if (!ready) return fail("could not pick a deck and a rival");
  await cdp.send("Runtime.evaluate", { expression: `document.getElementById("begin").click()`, userGesture: true });
  const state = `({ path: location.pathname, full: !!document.fullscreenElement,
    game: !!(document.querySelector("iframe") && document.querySelector("iframe").contentDocument.querySelector("#go, #dock .opts button")) })`;
  let now = null;
  for (let i = 0; i < 200; i++) { now = await cdp.eval(state); if (now.game) break; await sleep(50); }
  if (!now.game || !now.full || now.path !== "/duel") return fail(`Begin left ${JSON.stringify(now)}`);
  const button = await cdp.eval(`document.querySelector("iframe").contentDocument.getElementById("fs").textContent`);
  if (button !== "Leave full screen") fail(`in full screen the button says ${JSON.stringify(button)}`);
  const back = cdp.once("Page.loadEventFired", 60000);
  await cdp.eval(`history.back()`);
  await back;
  await sleep(300);
  now = await cdp.eval(state);
  if (now.game || now.path !== "/") fail(`Back left ${JSON.stringify(now)}`);
  await cdp.eval(`Arcana.Full.want(false)`);
}

// The play screen's Concede confirms first; the legal list may change while it is
// open, so the index sent is the current Concede's (A5.2 review, P1).
/** An X is chosen on a stepper: it starts at the most that can be paid
    for, steps down and up within what is offered, and plays the X shown.
    The ways are made up and the request is caught: no game casts them. */
async function xStepper(cdp, fail) {
  const seen = await cdp.eval(`(async () => {
    const card = [...G.card.values()][0], real = Arcana.Api.play, was = G.pick, sent = [];
    Arcana.Api.play = (plan) => { sent.push(plan); return Promise.reject("stub"); };
    G.pick = { card, chosen: [], acts: [0, 1, 2, 3].map((x) => ({ index: x, label: "Cast " + card.name + " (X=" + x + ")", x, plan: ["x" + x] })) };
    draw();
    const at = (k) => document.querySelector('[data-k="' + k + '"]');
    const read = () => ({ value: (document.querySelector(".xstep output") || {}).textContent, go: (at("xgo0") || {}).textContent,
      less: !!(at("xless0") || {}).disabled, more: !!(at("xmore0") || {}).disabled });
    const out = { q: question(), name: card.name, loose: document.querySelectorAll("#dock .opts button").length, first: read() };
    if (at("xless0")) {
      at("xless0").click(); out.down = read();
      at("xless0").click(); at("xless0").click(); out.bottom = read();
      at("xmore0").click(); out.up = read();
      at("xgo0").click();
      await new Promise((r) => setTimeout(r, 300));
    }
    out.sent = sent;
    Arcana.Api.play = real; G.pick = was; G.hint = ""; draw();
    return out;
  })()`);
  const want = (x, less, more) => JSON.stringify({ value: "X = " + x, go: "Cast " + seen.name + " (X=" + x + ")", less, more });
  if (seen.q !== "pick" || seen.loose) return fail(`choosing an X shows ${JSON.stringify(seen)}`);
  if (JSON.stringify(seen.first) !== want(3, false, true)) fail(`the X stepper starts at ${JSON.stringify(seen.first)}`);
  if (JSON.stringify(seen.down) !== want(2, false, false)) fail(`one step down, the X stepper shows ${JSON.stringify(seen.down)}`);
  if (JSON.stringify(seen.bottom) !== want(0, true, false)) fail(`at the least X the stepper shows ${JSON.stringify(seen.bottom)}`);
  if (JSON.stringify(seen.up) !== want(1, false, false)) fail(`one step up, the X stepper shows ${JSON.stringify(seen.up)}`);
  if (JSON.stringify(seen.sent) !== '[["x1"]]') fail(`the X shown is not the one played: ${JSON.stringify(seen.sent)}`);
}

// What the X shown would tap is lit on the table and said under the play;
// the ends of the stepper jump to the least and the most; a lit land that is
// selected is kept untapped, the ways are asked for again without it, and
// selecting it again lets it pay. Three Forests and their mana are put on
// the table for it, beside whatever the game has there (`base` permanents
// that make mana), with a server that answers as the real one does.
async function payingLands(cdp, fail) {
  const seen = await cdp.eval(`(async () => {
    const quiet = () => ({ ...G.resp, ways: [], recent: [], seen: [], events: [], shown: false });
    const v = G.resp.view, me = v.players[v.perspective], card = [...G.card.values()][0], ids = [90001, 90002, 90003], asked = [];
    const top = Math.max(0, ...v.legal.map((a) => a.index)), base = new Set(v.legal.filter((a) => a.mana).map((a) => a.source)).size;
    me.battlefield.push(...ids.map((id) => ({ id, name: "Forest", is_land: true, type_line: "Basic Land — Forest", tapped: false })));
    v.legal.push(...ids.map((id, i) => ({ index: top + 1 + i, label: "Tap Forest for mana", source: id, mana: true })));
    adopt(quiet(), false);
    const ways = (keep) => { const free = ids.filter((id) => !keep.includes(id));
      return free.concat(0).map((_, x) => ({ index: x, label: "Cast " + card.name + " (X=" + x + ")", x, taps: free.slice(0, x), plan: ["x" + x] })); };
    const again = (keep) => { asked.push(keep); return Promise.resolve({ ...quiet(), ways: ways(keep) }); };
    G.pick = { card, chosen: [], keep: new Set(), whole: true, again, acts: ways([]) };
    draw();
    const at = (k) => document.querySelector('[data-k="' + k + '"]'), text = (q) => (document.querySelector(q) || {}).textContent;
    const lands = (cls) => [...document.querySelectorAll("#mine .land" + cls)].filter((b) => /Forest/.test(b.textContent)).map((b) => b.querySelectorAll("i").length + " " + b.textContent);
    const read = () => ({ x: text(".xstep output"), lit: lands(".pay"), kept: lands(".kept"), other: lands(":not(.pay):not(.kept)"), note: text(".xstep .foot") });
    const wait = () => new Promise((r) => setTimeout(r, 120));
    const out = { q: question(), base, say: text("#dock .say"), name: card.name, sub: text("#dock .sub"), first: read() };
    at("xless0").click(); out.down = read();
    at("xleast0").click(); out.least = read();
    at("xmost0").click(); out.most = read();
    document.querySelector("#mine .land.pay").click(); await wait(); out.keeping = read();
    document.querySelector("#mine .land.kept").click(); await wait(); out.released = read();
    for (let i = 0; i < 3; i++) { document.querySelector("#mine .land.pay").click(); await wait(); }
    out.none = { ...read(), say: text("#dock .say"), sub: text("#dock .sub"), buttons: [...document.querySelectorAll("#dock .opts button")].map((b) => b.textContent) };
    out.asked = asked;
    for (const list of [me.battlefield, v.legal]) list.splice(list.length - 3, 3);
    adopt(quiet(), false); G.hint = ""; draw();
    return out;
  })()`);
  const is = (got, want, what) => { if (JSON.stringify(got) !== JSON.stringify(want)) fail(`${what}: ${JSON.stringify(got)}`); };
  const note = (taps, left, kept) => !taps ? "Taps nothing." : !left ? "Taps everything you have."
    : "Taps " + taps + " and leaves " + left + " untapped" + (kept ? ", " + kept + " of them kept." : ".");
  if (seen.q !== "pick") return fail(`choosing an X with lands to pay asks ${seen.q}`);
  is(seen.say, "Choose X for " + seen.name, "with only an X to choose the question reads");
  is(seen.sub, "The lit lands pay for it. Select one to keep it untapped.", "the line under the question, with lands lit");
  is(seen.first, { x: "X = 3", lit: ["3 Forest"], kept: [], other: [], note: note(3, seen.base) }, "at the most X the table shows");
  is(seen.down, { x: "X = 2", lit: ["2 Forest"], kept: [], other: ["1 Forest"], note: note(2, seen.base + 1) }, "one step down the table shows");
  is(seen.least, { x: "X = 0", lit: [], kept: [], other: ["3 Forest"], note: "Taps nothing." }, "the stepper's first end gives");
  is(seen.most, seen.first, "the stepper's last end gives");
  is(seen.keeping, { x: "X = 2", lit: ["2 Forest"], kept: ["1 Forest, kept"], other: [], note: note(2, seen.base + 1, 1) }, "with a lit land selected the table shows");
  is(seen.released, seen.first, "with the kept land selected again the table shows");
  is(seen.none, { lit: [], kept: ["3 Forest, kept"], other: [], say: "Choose X for " + seen.name,
    sub: "Only X = 0 can be paid for. Select what you kept to let it pay again.", buttons: ["Cast " + seen.name + " (X=0)"] }, "with every land kept the table shows");
  is(seen.asked, [[90001], [], [90001], [90001, 90002], [90001, 90002, 90003]], "the ways were asked for again with");
}

// Dividing combat damage uses the same stepper: less and more for each
// blocker, no more than is left to give, and the main button only when it
// is all assigned.
async function dealSteppers(cdp, fail) {
  const seen = await cdp.eval(`(() => {
    const had = G.resp.combat, names = { 91001: "Attacker", 91002: "First", 91003: "Second" };
    for (const id in names) G.card.set(Number(id), { id: Number(id), name: names[id] });
    G.resp.combat = { kind: "assigndamage", damage: [{ attacker: 91001, power: 3, targets: [91002, 91003], auto: [3, 0], lethal: [2, 2], trample: false }] };
    G.damage.clear(); draw();
    const at = (k) => document.querySelector('[data-k="' + k + '"]');
    const read = () => ({ rows: [...document.querySelectorAll("#dock .deal")].map((r) => r.querySelector("span").textContent + " " + r.querySelector("output").textContent),
      off: ["d91001/91002-1", "d91001/91002" + "1", "d91001/91003-1", "d91001/91003" + "1"].map((k) => !at(k) || at(k).disabled),
      go: document.getElementById("go").disabled, left: [...document.querySelectorAll("#dock .opts .foot")].pop().textContent });
    const out = { q: question(), first: read() };
    at("d91001/91002-1").click(); out.less = read();
    at("d91001/91003" + "1").click(); out.moved = read();
    G.resp.combat = had; G.damage.clear(); for (const id in names) G.card.delete(Number(id)); draw();
    return out;
  })()`);
  const is = (got, want, what) => { if (JSON.stringify(got) !== JSON.stringify(want)) fail(`${what}: ${JSON.stringify(got)}`); };
  if (seen.q !== "assigndamage") return fail(`dividing damage asks ${seen.q}`);
  is(seen.first, { rows: ["First, dies 3", "Second 0"], off: [false, true, true, true], go: false, left: "All of it is assigned." }, "dividing 3 damage starts as");
  is(seen.less, { rows: ["First, dies 2", "Second 0"], off: [false, false, true, false], go: true, left: "1 left to assign." }, "with one taken back it shows");
  is(seen.moved, { rows: ["First, dies 2", "Second 1"], off: [false, true, false, true], go: false, left: "All of it is assigned." }, "with that one given to the other it shows");
}

async function staleConcede(cdp, fail) {
  const button = `document.getElementById("leave")`;
  // Conceding is not among the choices of a declaration or a mulligan.
  await cdp.eval(`(() => { const legal = G.resp.view.legal;
    if (!legal.some((a) => a.label === "Concede")) legal.push({ index: Math.max(...legal.map((a) => a.index)) + 1, label: "Concede" }); })()`);
  await cdp.eval(`(() => { window.__sent = [];
    Arcana.Api.action = (i) => { window.__sent.push(i); return Promise.reject("stub"); };
    ${button}.click(); })()`);
  await sleep(50);
  const moved = await cdp.eval(`(() => {
    const legal = G.resp.view.legal, c = legal.find((a) => a.label === "Concede");
    const other = legal.find((a) => a !== c), old = c.index;
    G.resp.view.legal = legal.map((a) => a === c ? { ...a, index: old + 1000 } : a === other ? { ...a, index: old } : a);
    return { old, now: old + 1000 };
  })()`);
  await press(cdp, "Enter");
  await sleep(50);
  const sent = await cdp.eval(`window.__sent`);
  if (JSON.stringify(sent) !== JSON.stringify([moved.now])) {
    fail(`Concede accepted after the legal list changed sent ${JSON.stringify(sent)}, not the current Concede ${moved.now}`);
  }
  await cdp.eval(`${button}.click()`);
  await sleep(50);
  await cdp.eval(`G.resp.view.legal = G.resp.view.legal.filter((a) => a.label !== "Concede")`);
  await press(cdp, "Enter");
  await sleep(50);
  const after = await cdp.eval(`window.__sent.length`);
  if (after !== 1) fail(`Concede accepted after it stopped being legal sent ${after - 1} action(s)`);
}

// A setting changed, or a concede confirmed, while a request is under way is
// sent once its answer is in (A1.5gr). Both were dropped: the box showed the
// setting and the server never heard of it.
async function waitsItsTurn(cdp, fail) {
  await cdp.eval(`(() => {
    window.__told = []; window.__sent = [];
    window.__api = { autoPass: Arcana.Api.autoPass, action: Arcana.Api.action };
    const quiet = () => ({ ...G.resp, events: [], seen: [], recent: [] });
    Arcana.Api.autoPass = (level) => { window.__told.push(level); return Promise.resolve(quiet()); };
    Arcana.Api.action = (i) => { window.__sent.push(i); return Promise.reject("stub"); };
    const legal = G.resp.view.legal;
    if (!legal.some((a) => a.label === "Concede")) legal.push({ index: Math.max(...legal.map((a) => a.index)) + 1, label: "Concede" });
    window.__concede = legal.find((a) => a.label === "Concede").index;
    window.__was = G.every;
    ask(() => new Promise((answer) => { window.__answer = () => answer(quiet()); }));
  })()`);
  // Three changes while the request runs: told once, as it stands at the end.
  for (let i = 0; i < 3; i++) { await cdp.eval(`document.getElementById("every").click()`); await sleep(30); }
  await cdp.eval(`document.getElementById("leave").click()`);
  await sleep(50);
  await press(cdp, "Enter");
  await sleep(50);
  const during = await cdp.eval(`({ busy: G.busy, told: window.__told, sent: window.__sent })`);
  if (!during.busy) fail("the held request did not hold the page busy");
  if (during.told.length || during.sent.length) fail(`sent while another request was under way: ${JSON.stringify(during)}`);
  await cdp.eval(`window.__answer()`);
  for (let i = 0; i < 40 && (await cdp.eval(`G.busy || !window.__sent.length`)); i++) await sleep(50);
  const after = await cdp.eval(`({ told: window.__told, sent: window.__sent, want: G.every ? "full_control" : "default",
    flipped: G.every !== window.__was, concede: window.__concede })`);
  if (!after.flipped) fail("three clicks left the setting where it was");
  if (JSON.stringify(after.told) !== JSON.stringify([after.want])) {
    fail(`a setting changed during a request: the server was told ${JSON.stringify(after.told)}, not ${after.want} once`);
  }
  if (JSON.stringify(after.sent) !== JSON.stringify([after.concede])) {
    fail(`a concede confirmed during a request sent ${JSON.stringify(after.sent)}, not Concede (${after.concede})`);
  }
  // As it was, for the cases that follow.
  await cdp.eval(`document.getElementById("every").click()`);
  for (let i = 0; i < 40 && (await cdp.eval(`G.busy || window.__told.length < 2`)); i++) await sleep(50);
  await cdp.eval(`(() => { Object.assign(Arcana.Api, window.__api); G.hint = ""; draw(); })()`);
}

// Small things the play screen got wrong, each made up on the page and put
// back (A1.5go, A1.5gt, A1.5gp, A1.5gq).
async function playSmalls(cdp, fail) {
  // Changing how long a shown spell waits logs nothing again (A1.5go).
  const again = await cdp.eval(`(() => {
    const box = document.getElementById("beat"), was = box.value, kept = G.resp.events;
    G.resp.events = ["Something happened."];
    const n = G.log.length;
    box.value = [...box.options].find((o) => o.value !== was).value; box.dispatchEvent(new Event("change"));
    const logged = G.log.length - n, set = String(G.beat) === box.value;
    box.value = was; box.dispatchEvent(new Event("change"));
    G.resp.events = kept;
    return { logged: G.log.length - n, set };
  })()`);
  if (!again.set) fail("the wait setting did not change");
  if (again.logged) fail(`changing the wait setting logged ${again.logged} line(s) again`);

  // A name is text, whatever is in it (A1.5gt).
  const name = "Ca$$h & $& $1";
  const lines = await cdp.eval(`(() => {
    const was = G.resp, quiet = { events: [], seen: [], recent: [] };
    adopt({ ...was, ...quiet, names: ["You", ${JSON.stringify(name)}], events: ["Opponent gains 1 life.", "It deals 2 damage to Opponent."] }, false);
    const said = G.log.slice(-2).map((l) => l.text);
    adopt({ ...was, ...quiet }, false);
    return said;
  })()`);
  const want = [name + " gains 1 life.", "It deals 2 damage to " + name + "."];
  if (JSON.stringify(lines) !== JSON.stringify(want)) fail(`a name with $ in it was logged as ${JSON.stringify(lines)}`);

  // A search drawn again keeps the player's place in it (A1.5gp).
  const place = await cdp.eval(`(() => {
    const was = G.resp, quiet = { events: [], seen: [], recent: [] };
    const cards = was.view.players.flatMap((p) => [...p.hand, ...p.battlefield]).filter((c) => c.name).slice(0, 3);
    if (cards.length < 2) return { short: cards.length };
    const choice = { prompt: "Search your library for a card", pool: cards, decline: 9001,
      options: cards.slice(0, 2).map((c, i) => ({ card: c, action: 9002 + i })) };
    adopt({ ...was, ...quiet, combat: null, bottom: null, view: { ...was.view, game_over: null, choice } }, false);
    const open = cardsOpen, first = document.activeElement.id;
    const face = document.querySelectorAll("#cards-body .faces > *")[1];
    face.focus(); face.__mine = true;
    draw();
    const kept = document.activeElement.__mine === true, at = document.activeElement.id || document.activeElement.className;
    adopt({ ...was, ...quiet }, false);
    return { open, first, kept, at, closed: cardsOpen == null };
  })()`);
  if (place.short != null) fail(`only ${place.short} named card(s) in sight to make a search of`);
  else {
    if (place.open !== "search") fail(`a pending search opened ${JSON.stringify(place.open)}`);
    if (!place.kept) fail(`drawing the table again moved the keyboard from a card in the search to ${JSON.stringify(place.at)}`);
    if (!place.closed) fail("the search stayed open after its question went");
  }

  // One Escape closes the enlarged card, the next one the pile under it (A1.5gq).
  const piled = await cdp.eval(`(() => {
    const cards = G.resp.view.players.flatMap((p) => [...p.hand, ...p.battlefield]).filter((c) => c.name).slice(0, 2);
    if (!cards.length) return false;
    openPile("A pile", cards); Arcana.Zoom.show(cards[0]);
    return true;
  })()`);
  if (!piled) fail("no named card in sight to make a pile of");
  else {
    const layers = `({ zoom: !!document.querySelector(".ac-zoom.show"), pile: cardsOpen })`;
    await press(cdp, "Escape");
    const one = await cdp.eval(layers);
    if (one.zoom || one.pile !== "pile") fail(`one Escape over an enlarged card left ${JSON.stringify(one)}`);
    await press(cdp, "Escape");
    const two = await cdp.eval(layers);
    if (two.zoom || two.pile != null) fail(`a second Escape left ${JSON.stringify(two)}`);
  }
}

// A deck change the browser would not keep is said and is not a save
// (A1.5gm): nothing comes back as saved and nothing is pushed to the server.
async function fullStore(cdp, fail) {
  await sleep(1000);   // a push already on its way goes first
  const r = await cdp.eval(`(async () => {
    const id = Arcana.Decks.list()[0].id, before = JSON.stringify(Arcana.Decks.all());
    const set = Storage.prototype.setItem, get = window.fetch;
    let puts = 0;
    window.fetch = (u, o) => { if (o && o.method === "PUT" && String(u).includes("/decks/store")) puts++; return get(u, o); };
    Storage.prototype.setItem = function (k, v) {
      if (k === Arcana.Decks.KEY) throw new DOMException("no room", "QuotaExceededError");
      return set.call(this, k, v);
    };
    const saved = Arcana.Decks.save(id, [], [], "edit"), made = Arcana.Decks.create("No room", [], []);
    await new Promise((r) => setTimeout(r, 1200));   // a push waits 800 ms
    Storage.prototype.setItem = set; window.fetch = get;
    const said = [...document.querySelectorAll('[role="alertdialog"]')].map((d) => d.textContent);
    return { saved, made, puts, same: JSON.stringify(Arcana.Decks.all()) === before, said };
  })()`);
  if (r.saved != null || r.made != null) fail(`with no room left, save answered ${JSON.stringify(r.saved)} and create ${JSON.stringify(r.made)}`);
  if (!r.same) fail("with no room left, the decks read back changed");
  if (r.puts) fail(`with no room left, the store was pushed to the server ${r.puts} time(s)`);
  if (r.said.length !== 1 || !/not kept/.test(r.said[0])) fail(`with no room left, the player was told ${JSON.stringify(r.said)}`);
  await press(cdp, "Enter");
  await sleep(100);
  const left = await cdp.eval(`document.querySelectorAll('[role="alertdialog"]').length`);
  if (left) fail(`two changes at once left ${left} more dialog(s) after the first`);
}

// The deck store is parsed once for as long as it stays the same (audit
// L10-10), a change is read back wherever it was made, and one that was not
// kept is not read back.
async function deckReads(cdp, fail) {
  await cdp.eval(`Arcana.Decks.ready`);
  const r = await cdp.eval(`(() => {
    const D = Arcana.Decks, was = localStorage.getItem(D.KEY), parse = JSON.parse, set = Storage.prototype.setItem;
    let parsed = 0;
    JSON.parse = function (text, ...rest) { if (text === localStorage.getItem(D.KEY)) parsed++; return parse.call(this, text, ...rest); };
    const count = (f) => { parsed = 0; f(); return parsed; };
    const out = {};
    try {
      const id = D.create("Read me", [{ count: 4, info: { id: 1, name: "One" } }], []);
      const readAll = () => { D.all(); D.list(); D.get(id); D.content(id); D.ids(id); D.history(id); D.family(id); };
      out.reads = count(readAll);
      out.again = count(readAll);
      D.rename(id, "Renamed");
      out.renamed = D.get(id).name;
      out.afterChange = count(readAll);
      // As another tab would: the store is written and this page is not told.
      const other = parse(localStorage.getItem(D.KEY));
      other.decks[id].name = "From another tab";
      localStorage.setItem(D.KEY, JSON.stringify(other));
      out.other = D.get(id).name;
      // The deckbuilder's save, in a browser with no room for it.
      Storage.prototype.setItem = function (k, v) { if (k === D.KEY) throw new DOMException("no room", "QuotaExceededError"); return set.call(this, k, v); };
      D.rename(id, "Not kept"); D.save(id, [], [], "edit"); D.remove(id);
      Storage.prototype.setItem = set;
      out.refused = [D.get(id).name, D.history(id).length, D.ids(id).main.length];
      // The store as it was before it had versions.
      localStorage.setItem(D.KEY, JSON.stringify({ Old: { main: [{ count: 2, info: { id: 2, name: "Two" } }], side: [] } }));
      out.old = D.list().map((d) => [d.name, D.ids(d.id).main.length]);
      out.oldIsKept = D.list()[0].id === D.list()[0].id;
    } finally {
      JSON.parse = parse; Storage.prototype.setItem = set;
      if (was === null) localStorage.removeItem(D.KEY); else localStorage.setItem(D.KEY, was);
    }
    return out;
  })()`);
  if (r.reads > 1 || r.again !== 0) fail(`seven reads parsed the store ${r.reads} time(s), and seven more ${r.again}`);
  if (r.afterChange > 1) fail(`seven reads after a change parsed the store ${r.afterChange} times`);
  if (r.renamed !== "Renamed") fail(`a renamed deck is read back as ${JSON.stringify(r.renamed)}`);
  if (r.other !== "From another tab") fail(`another tab's change is read as ${JSON.stringify(r.other)}`);
  if (JSON.stringify(r.refused) !== `["From another tab",1,4]`) fail(`changes that were not kept are read back: ${JSON.stringify(r.refused)}`);
  if (JSON.stringify(r.old) !== `[["Old",2]]` || !r.oldIsKept) fail(`a store of the old kind is read as ${JSON.stringify(r.old)}`);
  await sleep(100);
  await press(cdp, "Enter");   // the one dialog that said so
}

// A duel between this script (the guest) and the page (the host), in which the
// host goes first: who does is a coin flip, so duels are begun until it is.
async function hostDuel(base) {
  const post = async (path, body) => {
    const r = await fetch(base + path, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body) });
    if (!r.ok) throw new Error(`${path}: HTTP ${r.status} ${await r.text()}`);
    return r.json();
  };
  const deck = await (await fetch(base + "/sample-deck")).json();
  const at = (c) => `?code=${encodeURIComponent(c.code)}&seat=${c.seat}&token=${encodeURIComponent(c.token)}`;
  let host, guest;
  for (let n = 0; ; n++) {
    host = await post("/lobby/create", { deck });
    guest = await post("/lobby/join", { deck, code: host.code });
    if ((await (await fetch(base + "/m/state" + at(guest))).json()).view.active_player === host.seat) break;
    await fetch(base + "/m/leave" + at(host), { method: "POST" });
    if (n > 40) throw new Error("the host never goes first");
  }
  // The guest has no socket: it says it is there, as a page without one does.
  const here = setInterval(() => fetch(base + "/m/alive" + at(guest)).catch(() => {}), 5000);
  const leave = async () => { clearInterval(here); await fetch(base + "/m/leave" + at(host), { method: "POST" }).catch(() => {}); };
  return { host, guest, at, leave };
}

// A solo game begun on the hub is the game the play screen shows, though a
// duel is still remembered and still going (A1.5gs).
async function stageForgetsDuel(cdp, base, fail) {
  const duel = await hostDuel(base);
  try {
    const loaded = cdp.once("Page.loadEventFired", 60000);
    await cdp.send("Page.navigate", { url: base + "/" });
    await loaded;
    await sleep(800);
    const ready = await cdp.eval(`(async () => {
      localStorage.setItem("arcana.match", ${JSON.stringify(JSON.stringify(duel.host))});
      Arcana.Full.want(false);
      const until = async (f) => { for (let i = 0; i < 100 && !f(); i++) await new Promise((r) => setTimeout(r, 50)); };
      const sel = document.getElementById("your-deck");
      sel.selectedIndex = [...sel.options].findIndex((o) => o.value);
      sel.dispatchEvent(new Event("change"));
      await until(() => G.your && document.querySelector(".foe"));
      document.querySelector(".foe").click();
      await until(() => !document.getElementById("begin").disabled);
      return !document.getElementById("begin").disabled;
    })()`);
    if (!ready) return fail("could not pick a deck and a rival");
    const opened = cdp.once("Page.loadEventFired", 60000);
    await cdp.eval(`document.getElementById("begin").click()`);
    await opened;
    let now = null;
    for (let i = 0; i < 100; i++) {
      now = await cdp.eval(`({ path: location.pathname, up: typeof G !== "undefined" && !!G.resp,
        duel: typeof Arcana !== "undefined" && Arcana.Match.active(), kept: localStorage.getItem("arcana.match") })`);
      if (now.up) break;
      await sleep(100);
    }
    if (!now.up || now.path !== "/duel") return fail(`Begin left ${JSON.stringify(now)}`);
    if (now.duel || now.kept != null) fail(`a solo game begun on the hub opened on the remembered duel: ${JSON.stringify(now)}`);
  } finally { await duel.leave(); }
}

// The hub offers the solo game begun there while it is still going, under the
// decks it was begun with; a deck or an opponent chosen by hand is for a new
// game (D58).
async function hubResumes(cdp, base, fail) {
  const open = async () => {
    const loaded = cdp.once("Page.loadEventFired", 60000);
    await cdp.send("Page.navigate", { url: base + "/" });
    await loaded;
    // Set up, and past the answer about a game to go back to.
    for (let i = 0; i < 100; i++) {
      if (await cdp.eval(`typeof G !== "undefined" && !G.loading`)) return;
      await sleep(100);
    }
    throw new Error("the hub did not finish loading");
  };
  const shown = `({ play: document.getElementById("begin").textContent, off: document.getElementById("begin").disabled,
    hint: document.getElementById("hint").textContent, foe: document.getElementById("foe-name").textContent,
    instead: !document.getElementById("new-instead").hidden })`;
  const pick = (n) => cdp.eval(`(() => { document.getElementById("change-foe").click();
    const open = document.getElementById("foe-dialog").open;
    document.querySelectorAll(".foe:not(.custom)")[${n}].click();
    return { open, closed: !document.getElementById("foe-dialog").open }; })()`);
  try {
    await cdp.eval(`(() => { localStorage.removeItem("arcana.solo"); localStorage.removeItem("arcana.match"); Arcana.Full.want(false); })()`);
    await open();
    const sheet = await pick(1);
    if (!sheet.open || !sheet.closed) fail(`Change opponent ${JSON.stringify(sheet)}: it should open the chooser, and a choice close it`);
    const before = await cdp.eval(shown);
    if (before.play !== "Play" || before.off || before.instead) return fail(`before a game the hub offers ${JSON.stringify(before)}`);
    const opened = cdp.once("Page.loadEventFired", 60000);
    await cdp.eval(`document.getElementById("begin").click()`);
    await opened;
    await open();
    const back = await cdp.eval(shown);
    if (back.play !== "Resume your game" || !/^Turn \d+$/.test(back.hint) || !back.instead || back.foe !== before.foe) {
      fail(`with its game going the hub offers ${JSON.stringify(back)}, begun against ${before.foe}`);
    }
    // Another opponent is a new game; the page opened again still has the
    // game, under the opponent it was begun against.
    await pick(2);
    const other = await cdp.eval(shown);
    if (other.play !== "Play" || other.instead || other.foe === before.foe) fail(`after choosing another opponent the hub offers ${JSON.stringify(other)}`);
    await open();
    const again = await cdp.eval(shown);
    if (again.play !== "Resume your game" || again.foe !== before.foe) fail(`opened again the hub offers ${JSON.stringify(again)}, begun against ${before.foe}`);
    const there = cdp.once("Page.loadEventFired", 60000);
    await cdp.eval(`document.getElementById("begin").click()`);
    await there;
    let at = null;
    for (let i = 0; i < 100; i++) {
      at = await cdp.eval(`({ path: location.pathname, up: typeof G !== "undefined" && !!G.resp, names: typeof G !== "undefined" && G.resp ? G.resp.names : null })`);
      if (at.up) break;
      await sleep(100);
    }
    if (!at.up || at.path !== "/duel" || !at.names || at.names[1] !== before.foe) fail(`Resume opened ${JSON.stringify(at)}`);
  } finally {
    await cdp.eval(`localStorage.removeItem("arcana.solo")`);
  }
}

// The play screen says how its player wants to be stopped each time it
// opens (A1.5gr). A change made once a game is over is kept by the page and
// sent to nobody, and the server keeps the level of the last game: the next
// game was played at the old one, with the box showing the new.
async function openingTells(cdp, base, fail) {
  const { identifier } = await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: `
    try { localStorage.setItem("arcana.fullcontrol", "0"); localStorage.removeItem("arcana.stops"); localStorage.removeItem("arcana.match"); } catch (e) {}
    window.__posts = [];
    { const get = window.fetch; window.fetch = (u, o) => { if (o && o.method === "POST") window.__posts.push([String(u), o.body]); return get(u, o); }; }` });
  try {
    const loaded = cdp.once("Page.loadEventFired", 60000);
    await cdp.send("Page.navigate", { url: base + "/duel" });
    await loaded;
    for (let i = 0; i < 100 && !(await cdp.eval(`typeof G !== "undefined" && !!G.resp`)); i++) await sleep(100);
    const told = (await cdp.eval(`window.__posts`)).filter(([u]) => u.endsWith("/autopass")).map(([, body]) => JSON.parse(body));
    if (told.length !== 1 || told[0].level !== "default" || told[0].stops != null) {
      fail(`opening a solo game with no stops of its own told the server ${JSON.stringify(told)}, not the default level once`);
    }
  } finally { await cdp.send("Page.removeScriptToEvaluateOnNewDocument", { identifier }); }
}

// A duel's socket is opened again when it is lost, and a seat with no socket
// says it is still there while its player thinks (A1.5gn).
async function duelSocket(cdp, base, fail) {
  const duel = await hostDuel(base);
  try {
    const loaded = cdp.once("Page.loadEventFired", 60000);
    await cdp.send("Page.navigate", { url: base + "/duel" + duel.at(duel.host) });
    await loaded;
    const until = async (what, ms) => { for (let t = 0; t < ms; t += 100) { if (await cdp.eval(what)) return true; await sleep(100); } return false; };
    if (!(await until(`typeof socketUp !== "undefined" && socketUp && !!G.resp`, 10000))) return fail("the duel's socket never came up");
    if (!(await cdp.eval(`question() !== "wait"`))) return fail("the host has nothing to decide as the duel opens");

    await cdp.eval(`(() => { window.__first = Arcana.Match.ws; window.__first.close(); })()`);
    if (!(await until(`socketUp && !!Arcana.Match.ws && Arcana.Match.ws !== window.__first && Arcana.Match.ws.readyState === 1`, 6000))) {
      return fail("a socket that dropped was not opened again");
    }

    // No socket to be had: the seat speaks by request, and the match goes on.
    await cdp.eval(`(() => {
      window.__alive = 0; window.__socket = window.WebSocket;
      const real = Arcana.Api.matchAlive;
      Arcana.Api.matchAlive = () => { window.__alive++; return real(); };
      aliveEvery = 300;
      window.WebSocket = function () { throw new Error("no sockets here"); };
      Arcana.Match.ws.close();
    })()`);
    await sleep(2000);
    const quiet = await cdp.eval(`({ alive: window.__alive, up: socketUp, over: matchOver, mine: question() !== "wait" })`);
    if (quiet.up) fail("the socket is up with no socket to be had");
    if (quiet.over) fail(`with no socket the match ended: ${quiet.over}`);
    if (quiet.mine && quiet.alive < 3) fail(`with no socket and its player thinking, the seat said it was there ${quiet.alive} time(s) in 2 s at 300 ms`);

    await cdp.eval(`window.WebSocket = window.__socket`);
    if (!(await until(`socketUp && !!Arcana.Match.ws && Arcana.Match.ws.readyState === 1`, 17000))) fail("the socket did not come back once one could be had");
  } finally { await duel.leave(); }
}

// What the other player does in a duel is in the log, each move once: here
// the script, as the guest, keeps its hand and plays a land.
async function duelLog(cdp, base, fail) {
  const duel = await hostDuel(base);
  const guest = async (path, body) => (await fetch(base + path + duel.at(duel.guest), body === undefined ? {}
    : { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body) })).json();
  try {
    const loaded = cdp.once("Page.loadEventFired", 60000);
    await cdp.send("Page.navigate", { url: base + "/duel" + duel.at(duel.host) });
    await loaded;
    const pick = `((legal, first) => legal.find((a) => a.label.startsWith(first)) || legal.find((a) => a.label.startsWith("Keep"))
      || legal.find((a) => a.label === "Pass") || legal.find((a) => a.label !== "Concede"))`;
    const choose = eval(pick);
    let land = null;
    for (let n = 0; n < 200 && !land; n++) {
      const s = await guest("/m/state");
      if (s.view.legal.length) {
        const a = choose(s.view.legal, "Play ");
        await guest("/m/action", { index: a.index });
        if (a.label.startsWith("Play ")) land = a.label;
      } else {
        await cdp.eval(`(() => { if (typeof G !== "undefined" && G.resp && !G.busy && legal().length) send(${pick}(legal(), "Keep")); })()`);
        await sleep(100);
      }
    }
    if (!land) return fail("the guest never played a land");
    await sleep(500);
    const said = await cdp.eval(`G.log.filter((l) => l.cls === "theirs").map((l) => l.text)`);
    const first = await cdp.eval(`G.log.filter((l) => /go(es)? first$/.test(l.text)).map((l) => l.text)`);
    if (String(first) !== "You go first") fail(`who goes first is told as ${JSON.stringify(first)}`);
    const kept = await cdp.eval(`G.log.filter((l) => l.text.endsWith(" keeps their hand")).length`);
    if (kept !== 1) fail(`the guest keeping their hand is in the log ${kept} time(s)`);
    const played = said.filter((t) => t.endsWith(": " + land)).length;
    if (played !== 1) fail(`the guest's "${land}" is in the log ${played} time(s): ${JSON.stringify(said)}`);
  } finally { await duel.leave(); }
}

// A page that asks again and again asks less in a hidden tab, or not at all,
// and at once when the tab is shown: a duel with no socket, and the hub's
// lobby. Chrome's own tab is never hidden here, so the page is told it is.
async function hiddenTab(cdp, base, fail) {
  const { identifier } = await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: `
    window.__hidden = false; window.__asked = [];
    Object.defineProperty(Document.prototype, "hidden", { configurable: true, get: () => window.__hidden });
    window.__hide = (yes) => { window.__hidden = yes; document.dispatchEvent(new Event("visibilitychange")); };
    { const get = window.fetch; window.fetch = (u, o) => { window.__asked.push(String(u).split("?")[0]); return get(u, o); }; }
    window.WebSocket = function () { throw new Error("no sockets here"); };` });
  const open = async (path) => {
    const loaded = cdp.once("Page.loadEventFired", 60000);
    await cdp.send("Page.navigate", { url: base + path });
    await loaded;
  };
  const until = async (what, ms) => { for (let t = 0; t < ms; t += 50) { if (await cdp.eval(what)) return true; await sleep(50); } return false; };
  // How often `path` is asked for in `ms`, with whatever was on its way let in first.
  const asked = async (path, ms) => {
    await sleep(200);
    await cdp.eval(`window.__asked = []`);
    await sleep(ms);
    return cdp.eval(`window.__asked.filter((u) => u.startsWith(${JSON.stringify(path)})).length`);
  };
  const check = async (what, path) => {
    const shown = await asked(path, 3500);
    await cdp.eval(`window.__hide(true)`);
    const hidden = await asked(path, 3500);
    await cdp.eval(`window.__asked = []; window.__hide(false)`);
    if (!(await until(`window.__asked.some((u) => u.startsWith(${JSON.stringify(path)}))`, 700))) fail(what + " did not ask at once when its tab was shown");
    const after = await asked(path, 3500);
    if (shown < 2 || after < 2) fail(`${what} asked ${shown} and then ${after} time(s) in 3.5 s while shown`);
    if (hidden) fail(`${what} asked ${hidden} time(s) in 3.5 s while hidden`);
  };
  const duel = await hostDuel(base);
  try {
    // The guest's side waits while the host decides whether to keep.
    await open("/duel" + duel.at(duel.guest));
    if (!(await until(`typeof G !== "undefined" && !!G.resp && question() === "wait"`, 10000))) return fail("the guest is not waiting as the duel opens");
    await check("a duel without its socket", "/m/state");

    // What nobody waits on (a review, an art download) is not asked for at all.
    const ran = await cdp.eval(`(async () => {
      const out = [], wait = (ms) => new Promise((r) => setTimeout(r, ms));
      window.__hide(true);
      Arcana.later(() => out.push("paused"), 50, Infinity);
      Arcana.later(() => out.push("called off"), 50, 50)();
      await wait(300); const hidden = out.join();
      window.__hide(false);
      await wait(20); return [hidden, out.join()];
    })()`);
    if (String(ran) !== ",paused") fail(`Arcana.later ran ${JSON.stringify(ran)}`);

    await cdp.eval(`localStorage.removeItem("arcana.match")`);
    await open("/");
    if (!(await until(`typeof Arcana !== "undefined" && !!document.getElementById("host-btn")`, 10000))) return fail("the hub has no way to host");
    // A deck to host with, chosen as a player chooses one.
    await cdp.eval(`(async () => {
      const sel = document.getElementById("your-deck");
      for (let i = 0; i < 100 && ![...sel.options].some((o) => o.value); i++) await new Promise((r) => setTimeout(r, 50));
      sel.selectedIndex = [...sel.options].findIndex((o) => o.value);
      sel.dispatchEvent(new Event("change"));
      await new Promise((r) => setTimeout(r, 500));
      document.getElementById("host-btn").click();
    })()`);
    if (!(await until(`!!document.querySelector(".code-pill")`, 5000))) return fail("the hub opened no lobby: " + await cdp.eval(`document.getElementById("friend-hint").textContent`));
    await check("the hub's lobby", "/lobby/info");
  } finally {
    await cdp.send("Page.removeScriptToEvaluateOnNewDocument", { identifier });
    await cdp.eval(`localStorage.removeItem("arcana.match")`);
    await duel.leave();
  }
}

// The deckbuilder's search is one line read as Scryfall reads it, with the
// color buttons and the land button beside it: filters narrow what is found,
// the land button finds lands by the mana they make, and a line that cannot
// be read says why and leaves what was found.
async function cardSearch(cdp, fail) {
  const r = await cdp.eval(`(async () => {
    const until = async (f) => { for (let i = 0; i < 100 && !f(); i++) await new Promise((r) => setTimeout(r, 50)); return !!f(); };
    const meta = () => document.getElementById("results-meta").textContent, said = () => document.getElementById("q-said").textContent;
    const ask = async (line) => {
      const before = window._lastResults;
      document.getElementById("q-name").value = line;
      document.getElementById("q-said").textContent = "";
      document.getElementById("search").requestSubmit();
      await until(() => window._lastResults !== before || said());
      return { names: (window._lastResults || []).map((c) => c.name), drawn: document.querySelectorAll("#results > *").length, meta: meta(), said: said() };
    };
    const press = async (sel) => { const before = window._lastResults; document.querySelector(sel).click(); await until(() => window._lastResults !== before); };
    const out = { old: ["q-type", "q-kw", "q-cmin", "q-cmax"].filter((id) => document.getElementById(id)),
      buttons: [...document.querySelectorAll("#colorpips button")].map((b) => b.getAttribute("aria-label")),
      open: document.getElementById("q-how").open };
    out.goblins = await ask("t:goblin r:rare mv<=2 c:r");
    out.every = out.goblins.names.length && (window._lastResults || []).every((c) => c.type_line.includes("Goblin") && c.mana_value <= 2 && c.colors.includes("R"));
    out.bad = await ask("o:flying");
    out.capped = await ask("t:creature");
    await ask("");
    await press("#q-land");
    out.lands = { all: (window._lastResults || []).every((c) => c.is_land), n: window._lastResults.length, pressed: document.getElementById("q-land").getAttribute("aria-pressed") };
    await press('#colorpips [data-color="R"]');
    const red = (window._lastResults || []).map((c) => c.name);
    out.red = { all: (window._lastResults || []).every((c) => c.is_land), mountain: red.includes("Mountain"), island: red.includes("Island"), meta: meta() };
    await press("#q-land");
    out.cards = { lands: (window._lastResults || []).some((c) => c.name === "Mountain"), red: (window._lastResults || []).every((c) => c.colors.includes("R")),
      other: (window._lastResults || []).some((c) => !c.is_land) };
    await press('#colorpips [data-color="R"]');
    return out;
  })()`);
  if (r.old.length || String(r.buttons) !== "White,Blue,Black,Red,Green,Colorless,Lands" || r.open) {
    fail(`the search area has ${JSON.stringify([r.old, r.buttons, r.open])}`);
  }
  if (!r.every || !r.goblins.names.includes("Goblin Guide") || r.goblins.drawn !== r.goblins.names.length || !/^\d+ cards?$/.test(r.goblins.meta) || r.goblins.said) {
    fail(`"t:goblin r:rare mv<=2 c:r" found ${JSON.stringify(r.goblins).slice(0, 300)}`);
  }
  if (!/no filter .o./.test(r.bad.said) || String(r.bad.names) !== String(r.goblins.names)) fail(`a line that cannot be read: ${JSON.stringify([r.bad.said, r.bad.names.length])}`);
  if (r.capped.said || r.capped.names.length !== 120 || !/^120 of [\d,]+ shown$/.test(r.capped.meta)) fail(`a capped search says ${JSON.stringify([r.capped.said, r.capped.names.length, r.capped.meta])}`);
  if (!r.lands.all || !r.lands.n || r.lands.pressed !== "true") fail(`the land button found ${JSON.stringify(r.lands)}`);
  if (!r.red.all || !r.red.mountain || r.red.island) fail(`the land button with red found ${JSON.stringify(r.red)}`);
  if (r.cards.lands || !r.cards.red || !r.cards.other) fail(`red without the land button found ${JSON.stringify(r.cards)}`);
}

// The cards a search finds, from the keyboard alone: one stop for Tab, the
// arrows between them, Enter and the space bar to add one, with the keyboard
// left on it; and a name and a count for a screen reader, as the browser
// itself works them out.
async function tileKeys(cdp, base, fail) {
  const loaded = cdp.once("Page.loadEventFired", 60000);
  await cdp.send("Page.navigate", { url: base + "/deck" });
  await loaded;
  const until = async (what, ms) => { for (let t = 0; t < ms; t += 50) { if (await cdp.eval(what)) return true; await sleep(50); } return false; };
  if (!(await until(`document.querySelectorAll("#results .ac-card").length > 20`, 10000))) return fail("the deckbuilder found no cards");
  const at = `(() => { const tiles = [...document.querySelectorAll("#results .ac-card")], e = document.activeElement, i = tiles.indexOf(e);
    return { i, id: i < 0 ? null : Number(e.dataset.cardId), stops: tiles.filter((t) => t.tabIndex === 0).length, ring: i >= 0 && getComputedStyle(e).outlineStyle !== "none",
      across: tiles.filter((t) => t.offsetTop === tiles[0].offsetTop).length, shown: document.getElementById("pv").textContent,
      name: i < 0 ? "" : window._lastResults[i].name, has: i < 0 ? 0 : (main.get(window._lastResults[i].id) || { count: 0 }).count }; })()`;
  await cdp.eval(`document.getElementById("cacheall").disabled = false; document.getElementById("cacheall").focus()`);
  await press(cdp, "Tab");
  const first = await cdp.eval(at);
  if (first.i !== 0 || first.stops !== 1 || !first.ring) return fail(`Tab into the results reached ${JSON.stringify(first)}`);
  if (!first.shown.includes(first.name)) fail(`the preview of a card reached by Tab says ${JSON.stringify(first.shown.slice(0, 80))}`);
  await press(cdp, "ArrowRight");
  await press(cdp, "ArrowDown");
  const moved = await cdp.eval(at);
  if (moved.i !== 1 + moved.across || moved.stops !== 1) fail(`right and down from the first of ${moved.across} across reached ${JSON.stringify(moved)}`);
  // A card added changes its own tile and no other: every tile is the element it was.
  const tiles = `[...document.querySelectorAll("#results .ac-card")]`;
  const badge = `(() => { const b = document.activeElement.querySelector(".ac-count"); return b ? b.textContent : null; })()`;
  await cdp.eval(`(() => { window.__tiles = ${tiles}; window.__words = window.__tiles.map((t) => t.getAttribute("aria-label")); })()`);
  await press(cdp, "Enter");
  await press(cdp, " ");
  const added = await cdp.eval(at);
  if (added.has !== 2 || added.id !== moved.id) fail(`Enter and the space bar on ${moved.name} left ${JSON.stringify(added)}`);
  const kept = await cdp.eval(`(() => { const now = ${tiles};
    return { same: now.length === window.__tiles.length && now.every((t, i) => t === window.__tiles[i]),
      reworded: now.filter((t, i) => t.getAttribute("aria-label") !== window.__words[i]).length, badge: ${badge},
      badges: document.querySelectorAll("#results .ac-count").length }; })()`);
  if (!kept.same || kept.reworded !== 1 || kept.badge !== "2" || kept.badges !== 1) fail(`adding a card twice left the cards found ${JSON.stringify(kept)}`);
  const { nodes } = await cdp.send("Accessibility.getFullAXTree");
  const read = nodes.filter((n) => n.role && n.role.value === "button" && n.name && n.name.value.startsWith(added.name + ", "));
  if (read.length !== 1 || !read[0].name.value.endsWith("2 in the deck")) fail(`a screen reader is told ${JSON.stringify(read.map((n) => n.name.value))} of ${added.name}`);
  // Taken out again in the deck list, the tile says so, and is still the one the keyboard is on.
  const out = await cdp.eval(`(() => { const minus = () => document.querySelector("#decklist .row button");
    minus().click(); const one = ${badge}; minus().click();
    const now = ${tiles}, e = document.activeElement;
    return { one, none: ${badge}, words: e.getAttribute("aria-label"), same: now.every((t, i) => t === window.__tiles[i]), at: now.indexOf(e), total: mapTotal(main) }; })()`);
  if (out.one !== "1" || out.none !== null || !out.words.endsWith("0 in the deck") || !out.same || out.at !== added.i || out.total !== 0) {
    fail(`taking ${added.name} out again left ${JSON.stringify(out)}`);
  }
  await press(cdp, "Tab");
  const left = await cdp.eval(at);
  if (left.i >= 0) fail(`Tab out of the results stayed on ${JSON.stringify(left)}`);
}

// The deckbuilder's stat meters, on a seeded deck (A5.2 review, P2): each
// fill is drawn, in proportion to the share it was given.
async function deckMeters(cdp, base, fail) {
  const id = await cdp.eval(`Arcana.Decks.list()[0].id`);
  const loaded = cdp.once("Page.loadEventFired", 60000);
  await cdp.send("Page.navigate", { url: base + "/deck?deck=" + encodeURIComponent(id) });
  await loaded;
  await cdp.eval("document.fonts.ready.then(() => new Promise((r) => setTimeout(r, 800)))");
  const fills = await cdp.eval(`[...document.querySelectorAll("#deckstats .meter-fill")].map((f) => {
    const r = f.getBoundingClientRect();
    return { w: r.width, h: r.height, track: f.parentElement.clientWidth, share: parseFloat(f.style.width) };
  })`);
  if (shots) {
    const { data } = await cdp.send("Page.captureScreenshot", { format: "png" });
    writeFileSync(join(shots, "deckbuilder-dark-1000-deck.png"), Buffer.from(data, "base64"));
  }
  if (fills.length < 3) { fail(`only ${fills.length} deck stat meters drawn`); return; }
  for (const f of fills) {
    const want = f.track * f.share / 100;
    if (f.h <= 0 || Math.abs(f.w - want) > 1.5) {
      fail(`a deck stat meter's fill is ${f.w.toFixed(1)}x${f.h.toFixed(1)} px for ${f.share}% of ${f.track} px`);
    }
  }
}

// A short solo game: lands, creatures and attacks for a while, then Concede.
// The id it was saved under.
const SEED_GAME = `(async () => {
  const post = async (url, body) => (await fetch(url, { method: "POST",
    headers: { "content-type": "application/json" }, body: JSON.stringify(body) })).json();
  const play = async (until) => {
  let st = await post("/new", { seed: 5 });
  for (let n = 0; n < 400 && !st.view.game_over && !until(st); n++) {
    const legal = st.view.legal, starts = (s) => legal.find((a) => a.label.startsWith(s));
    const card = st.view.players[0].hand.find((c) => c.playable && !c.is_land);
    if (card && starts("Pass") && !starts("Play ") && !starts("Cast ")) {
      const next = await post("/autotap", { object_id: card.id });
      if (next.view) { st = next; continue; }
    }
    const a = (st.view.turn > 8 && starts("Concede")) || starts("Keep") || starts("Play ") ||
      legal.find((a) => a.label.startsWith("Attack with") && a.label !== "Attack with nothing") ||
      starts("Cast ") || starts("Pass") || legal.find((a) => a.label !== "Concede");
    st = await post("/action", { index: a.index });
  }
  return st;
  };
  const st = await play(() => false);
  // The play screen is checked on a game under way, at a step with creatures
  // on the table and a Pass to make.
  await play((s) => s.view.turn >= 6 && s.view.players.every((p) => p.battlefield.some((c) => c.power != null)) &&
    s.view.legal.some((a) => a.label.startsWith("Pass")));
  return st.saved && st.saved.id;
})()`;

/** Games: the kept games in a table, counted on the chips that filter them,
    with no prose above it (D58). */
async function gamesList(cdp, fail) {
  const seen = await cdp.eval(`(async () => {
    for (let i = 0; i < 80 && !document.querySelector("table.games tbody tr"); i++) await new Promise((r) => setTimeout(r, 50));
    const rows = () => document.querySelectorAll("table.games tbody tr").length, row = document.querySelector("table.games tbody tr");
    const chips = () => [...document.querySelectorAll(".headline .chip")];
    const out = { heads: [...document.querySelectorAll("table.games thead th")].map((t) => t.textContent).join(","), rows: rows(),
      res: row && row.querySelector(".res").textContent, href: row && row.querySelector("th a").getAttribute("href"),
      chips: chips().map((c) => c.textContent).join(","), prose: document.querySelectorAll("main p").length, main: document.getElementById("main").className };
    const none = chips().find((c) => /0$/.test(c.textContent));
    if (none) { none.click(); out.none = [rows(), (document.querySelector("main .empty") || {}).textContent]; chips()[0].click(); out.back = rows(); }
    return out;
  })()`);
  if (seen.heads !== "Result,Against,You played,They played,Turns,Ended by,When," || seen.rows !== 1 || seen.prose || seen.main !== "list") {
    fail(`the games table: ${JSON.stringify([seen.heads, seen.rows, seen.prose, seen.main])}`);
  }
  if (!/^(Won|Lost)$/.test(seen.res) || !/^\/games\?game=/.test(seen.href || "")) fail(`a game's row shows ${JSON.stringify([seen.res, seen.href])}`);
  const want = seen.res === "Won" ? "All1,Won1,Lost0" : "All1,Won0,Lost1";
  if (seen.chips !== want) fail(`the chips count ${seen.chips}, for one game ${seen.res}`);
  if (!seen.none || seen.none[0] !== 0 || seen.none[1] !== "No games like that." || seen.back !== 1) fail(`a filter with no games: ${JSON.stringify([seen.none, seen.back])}`);
}

// The saved game's page. It deletes the game, so it runs after the others.
async function gameViewer(cdp, fail) {
  const look = () => cdp.eval(`({ at: V.at, n: V.entries.length, now: V.now.textContent,
    current: [...document.querySelectorAll('.moves button')].findIndex((b) => b.getAttribute("aria-current") === "true"),
    backs: document.querySelectorAll(".table .back").length,
    theirs: positionOf(V.entries[V.at]).seats[1].hand.length })`);
  const key = async (k) => {
    await cdp.send("Input.dispatchKeyEvent", { type: "keyDown", key: k, code: k });
    await cdp.send("Input.dispatchKeyEvent", { type: "keyUp", key: k, code: k });
    await sleep(50);
  };
  const start = await look();
  if (start.n < 10) fail(`only ${start.n} steps in the saved game`);
  if (start.at !== 0 || start.current !== 0) fail(`opened at step ${start.at}, the list at ${start.current}`);
  if (!start.theirs || start.backs !== start.theirs) fail(`${start.backs} card backs for a hand of ${start.theirs}`);
  await key("ArrowRight"); await key("ArrowRight"); await key("ArrowLeft");
  const moved = await look();
  if (moved.at !== 1 || moved.current !== 1 || moved.now === start.now) fail(`right, right, left went to step ${moved.at}`);
  await key("End");
  const end = await look();
  if (end.at !== end.n - 1 || !end.now.includes("conceded")) fail(`End went to step ${end.at} of ${end.n}: ${end.now}`);
  await cdp.eval(`document.querySelectorAll(".moves button")[0].click()`);
  if ((await look()).at !== 0) fail("selecting the first move did not go to it");
  await cdp.eval(`[...document.querySelectorAll(".steps label")].forEach((l) => l.querySelector("input").click())`);
  const open = await look();
  if (open.backs !== 0) fail(`their hand still shows ${open.backs} backs when asked for`);
  if (open.n <= start.n) fail(`"Every step" shows ${open.n} steps, no more than ${start.n}`);
  await cdp.eval(`(() => { document.querySelector(".headline button.danger").click(); })()`);
  await sleep(50);
  const loaded = cdp.once("Page.loadEventFired", 60000);
  await press(cdp, "Enter");
  await loaded;
  await sleep(500);
  const left = await cdp.eval(`({ path: location.pathname + location.search, rows: document.querySelectorAll("table.games tbody tr").length })`);
  if (left.path !== "/games" || left.rows !== 0) fail(`after Delete: ${left.path} with ${left.rows} game(s)`);
}

/** Wait for the saved game's review, which the server makes after the game. */
const REVIEWED = `(async () => {
  for (let n = 0; n < 600 && !(V.look && (V.look.state === "ready" || V.look.state === "failed")); n++) {
    await new Promise((r) => setTimeout(r, 200));
  }
  return V.look && V.look.state === "ready" && !V.look.review.cannot ? null
    : JSON.stringify(V.look && (V.look.why || V.look.review && V.look.review.cannot || V.look.state));
})()`;
/** Step to your first move with more than one scored option, or the other
    seat's; false if none. */
const toAChoice = (theirs) => `(() => {
  const k = V.entries.findIndex((n) => V.pointAt.get(n) && V.pointAt.get(n).options.length > 1 && !!V.pointAt.get(n).theirs === ${theirs});
  if (k >= 0) go(k);
  return k >= 0;
})()`;
const TO_A_CHOICE = toAChoice(false);
/** What the page shows of the other seat's review. */
const THEIRS = `({ button: [...document.querySelectorAll(".review .theirs button")].map((b) => b.textContent).join("|"),
  say: [...document.querySelectorAll(".review .theirs p")].map((p) => p.textContent).join("|"),
  state: V.lookO && V.lookO.state, points: V.o ? V.o.points.length : null,
  listed: [...V.pointAt.values()].filter((p) => p.theirs).length })`;

/** The other seat's moves are checked when that is asked for, and not before:
    a button, then what was found, with their choices scored from your side. */
async function theirReview(cdp, fail) {
  const before = await cdp.eval(`(async () => {
    for (let n = 0; n < 50 && !V.lookO; n++) await new Promise((r) => setTimeout(r, 100));
    return ${THEIRS};
  })()`);
  if (before.state !== "unasked" || !/^Check .+'s moves too$/.test(before.button) || before.listed) {
    return fail(`before asking, the other seat's review: ${JSON.stringify(before)}`);
  }
  const after = await cdp.eval(`(async () => {
    document.querySelector(".review .theirs button").click();
    let bar = 0;
    for (let n = 0; n < 1200 && !(V.lookO && (V.lookO.state === "ready" || V.lookO.state === "failed")); n++) {
      bar = Math.max(bar, document.querySelectorAll(".review .theirs [role=progressbar]").length);
      await new Promise((r) => setTimeout(r, 50));
    }
    await new Promise((r) => setTimeout(r, 100));
    return { bar, ...${THEIRS} };
  })()`);
  if (after.state !== "ready" || !/: .* in \d+ choices? checked\./.test(after.say) || after.button || !after.listed) {
    return fail(`after asking, the other seat's review: ${JSON.stringify(after)}`);
  }
  if (!await cdp.eval(toAChoice(true))) return fail("no choice of theirs with two scored options");
  const seen = await cdp.eval(`({ rows: document.querySelectorAll(".scores tbody tr").length,
    made: [...document.querySelectorAll(".scores .yours")].map((e) => e.textContent).join("|"),
    told: document.querySelector(".options").textContent.includes("your chance of winning") })`);
  if (seen.rows < 2 || seen.made !== "theirs" || !seen.told) fail(`a choice of theirs shows ${JSON.stringify(seen)}`);
}

/** The review of the saved game: its sentence, its graph, a choice's scores,
    and the game taken up again from that choice. Leaves the page on /duel. */
async function review(cdp, fail, base) {
  const why = await cdp.eval(REVIEWED);
  if (why) return fail("no review: " + why);
  if (!await cdp.eval(TO_A_CHOICE)) return fail("no choice with two scored options");
  const seen = await cdp.eval(`({ say: document.querySelector(".review .say p").textContent,
    curve: document.querySelectorAll(".review svg polyline.curve").length,
    here: document.querySelector(".review svg .here").getAttribute("x1"),
    rows: document.querySelectorAll(".scores tbody tr").length, yours: document.querySelectorAll(".scores .yours").length,
    notes: document.querySelector(".notes").textContent.length, closed: !document.querySelector(".notes details").open,
    facts: [...document.querySelectorAll(".headline .facts .k")].map((k) => k.textContent).join(","), prose: document.querySelectorAll("main p.lead, main p.hint").length,
    turn: positionOf(V.entries[V.at]).turn, life: positionOf(V.entries[V.at]).seats.map((s) => s.life) })`);
  if (!/ in \d+ choices? checked\./.test(seen.say)) fail(`the review says: ${seen.say}`);
  if (seen.curve !== 1 || !(seen.here > 0)) fail(`${seen.curve} curve(s), the place marked at ${seen.here}`);
  if (seen.rows < 2 || seen.yours !== 1) fail(`${seen.rows} scored options, ${seen.yours} marked as the move made`);
  if (seen.notes < 100) fail("the review does not say what its percentages are");
  if (!seen.closed || seen.prose || seen.facts !== "You,Against,Ended") fail(`the saved game's page: readings closed ${seen.closed}, ${seen.prose} paragraph(s) of prose, facts ${seen.facts}`);
  await theirReview(cdp, fail);
  if (!await cdp.eval(TO_A_CHOICE)) return fail("no choice of yours after theirs were checked");
  // A duel still remembered, and still going, is not what opens (A1.5gs).
  const duel = await hostDuel(base);
  try {
    await cdp.eval(`localStorage.setItem("arcana.match", ${JSON.stringify(JSON.stringify(duel.host))})`);
    await cdp.eval(`[...document.querySelectorAll(".options button")].find((b) => b.textContent === "Play on from here").click()`);
    await sleep(50);
    const loaded = cdp.once("Page.loadEventFired", 60000);
    await press(cdp, "Enter");
    await loaded;
    const on = await cdp.eval(`(async () => {
      for (let n = 0; n < 100 && !(typeof G !== "undefined" && G.resp && !G.busy); n++) await new Promise((r) => setTimeout(r, 100));
      return { path: location.pathname, turn: G.resp && G.resp.view.turn, over: G.resp && G.resp.view.game_over,
               life: G.resp && G.resp.view.players.map((p) => p.life), duel: Arcana.Match.active() };
    })()`);
    if (on.path !== "/duel" || on.duel || on.turn !== seen.turn || on.over || String(on.life) !== String(seen.life)) {
      fail(`played on from turn ${seen.turn} at ${seen.life}: ${JSON.stringify(on)}`);
    }
  } finally { await duel.leave(); }
}

/** Three lists for the deck library: two that can be played, in two
    formats, and one with a card no build has. */
let seededLibrary = false;
function seedLibrary(dir) {
  seededLibrary = true;
  const lists = {
    "PI/burn.txt": "About\nName Library Burn\n\nDeck\n20 Mountain\n4 Shock\n4 Goblin Guide\n4 Lava Spike\n",
    "MO/elves.txt": "About\nName Library Elves\n\nDeck\n20 Forest\n4 Llanowar Elves\n4 Elvish Mystic\n",
    "MO/short.txt": "About\nName Library Short\n\nDeck\n20 Island\n4 Opt\n3 No Such Card At All\n",
  };
  for (const [path, text] of Object.entries(lists)) {
    mkdirSync(join(dir, path.split("/")[0]), { recursive: true });
    writeFileSync(join(dir, path), text);
  }
  return dir;
}

/** The deck library: only lists that can be played are shown until the rest
    are asked for; a list opens to its cards; "Play against" and, from the
    hub, "Choose from the library" set the two sides there, each kept while
    the other is chosen. Leaves the page on the hub. */
async function libraryCheck(cdp, fail) {
  const rows = `[...document.querySelectorAll(".lists .name button")].map((b) => b.textContent)`;
  const settle = async (want, what) => {
    const got = await cdp.eval(`(async () => {
      for (let n = 0; n < 60; n++) { if (${want}) return true; await new Promise((r) => setTimeout(r, 100)); }
      return false;
    })()`);
    if (!got) fail(what);
    return got;
  };
  if (!await settle(`document.querySelectorAll(".lists > li").length === 2`, "the library does not list its two ready lists")) return;
  const first = await cdp.eval(`({ names: ${rows}, lead: document.querySelector(".lead").textContent,
    acts: [...document.querySelectorAll(".lists > li")[0].querySelectorAll(".acts a, .acts button")].map((e) => e.textContent) })`);
  if (String(first.names) !== "Library Burn,Library Elves" || !/^2 lists ready to play, of 3 /.test(first.lead)
      || String(first.acts) !== "Play,Play against,Add to yours") fail(`the library shows ${JSON.stringify(first)}`);
  await cdp.eval(`document.querySelector(".filters input[type=checkbox]").click()`);
  await settle(`document.querySelectorAll(".lists > li").length === 3`, "the list with a missing card is not shown when asked for");
  const short = await cdp.eval(`(() => {
    const li = [...document.querySelectorAll(".lists > li")].find((l) => l.textContent.includes("Library Short"));
    return li && { said: (li.querySelector(".what .short") || {}).textContent, acts: [...li.querySelectorAll(".acts a")].length };
  })()`);
  if (!short || !/^3 cards missing/.test(short.said || "") || short.acts) fail(`the short list shows ${JSON.stringify(short)}`);
  await cdp.eval(`document.querySelector(".lists .name button").click()`);
  await settle(`!!document.querySelector(".lists .cards")`, "a list does not open to its cards");
  const cards = await cdp.eval(`document.querySelector(".lists .cards").textContent`);
  if (!cards.includes("Goblin Guide") || !cards.includes("Lands (20)")) fail(`the opened list shows: ${cards.slice(0, 120)}`);

  // Against a list: the hub has it as the opponent.
  let loaded = cdp.once("Page.loadEventFired", 60000);
  await cdp.eval(`[...document.querySelectorAll(".lists > li")].find((l) => l.textContent.includes("Library Elves"))
    .querySelector('.acts a[href^="/?foe="]').click()`);
  await loaded;
  await settle(`!document.getElementById("begin").disabled && !!document.querySelector(".foe.custom.sel")`, "Play against did not choose the opponent on the hub");
  const foe = await cdp.eval(`document.querySelector(".foe.custom select").selectedOptions[0].textContent`);
  if (foe !== "Library Elves (library)") fail(`the rival's deck is ${foe}`);
  // And mine from the library, with the rival kept.
  loaded = cdp.once("Page.loadEventFired", 60000);
  await cdp.eval(`(() => { const s = document.getElementById("your-deck"); s.value = "__library"; s.dispatchEvent(new Event("change")); })()`);
  await loaded;
  if (!await settle(`!!document.querySelector(".picking:not([hidden])") && getComputedStyle(document.getElementById("which")).display === "none" && document.querySelectorAll(".lists.library > li").length === 2`, "the library did not open to choose a deck")) return;
  const pick = await cdp.eval(`[...document.querySelectorAll(".lists > li")[0].querySelectorAll(".acts a, .acts button")].map((e) => e.textContent)`);
  if (String(pick) !== "Choose") fail(`choosing a deck offers ${pick}`);
  loaded = cdp.once("Page.loadEventFired", 60000);
  await cdp.eval(`document.querySelector(".lists .acts a").click()`);
  await loaded;
  await settle(`!document.getElementById("begin").disabled && !!document.querySelector(".foe.custom.sel")`, "the chosen deck and the kept rival are not both set");
  const both = await cdp.eval(`({ you: document.getElementById("your-deck").selectedOptions[0].textContent,
    foe: document.querySelector(".foe.custom select").selectedOptions[0].textContent,
    names: [document.getElementById("your-name").textContent, document.getElementById("foe-name").textContent],
    play: document.getElementById("begin").textContent, path: location.pathname + location.search })`);
  if (both.you !== "Library Burn (library)" || both.foe !== "Library Elves (library)" || both.names[1] !== "Library Elves"
      || !both.names[0] || both.play !== "Play" || both.path !== "/") {
    fail(`after choosing both decks the hub shows ${JSON.stringify(both)}`);
  }
}

// The record of the list the player lost the seeded game with.
const RECORD_PATH = `(async () => {
  const got = await (await fetch("/records/store")).json();
  const me = got.rows.find((r) => r.human);
  return "/analysis?deck=" + me.deck + "&pilot=you";
})()`;

/** Analysis lists each list under each pilot, and a line opens that record. */
async function recordsList(cdp, fail) {
  const seen = await cdp.eval(`(async () => {
    const rows = (await (await fetch("/records/store")).json()).rows;
    const lines = [...document.querySelectorAll("table.decks tbody tr")];
    return { rows: rows.length, heads: [...document.querySelectorAll("main h2")].map((e) => e.textContent),
      lines: lines.map((tr) => [tr.querySelector("th a").textContent, tr.querySelector(".score").textContent, tr.querySelector("th a").getAttribute("href")]),
      prose: document.querySelectorAll("main > p").length, how: [...document.querySelectorAll("details.how")].map((d) => d.open),
      want: rows.map((r) => [r.deck_name, r.won ? "1 of 1" : "0 of 1",
        "/analysis?deck=" + r.deck + "&pilot=" + encodeURIComponent(r.human ? "you" : "bot:" + r.difficulty.toLowerCase())]) };
  })()`);
  if (seen.rows !== 2 || JSON.stringify(seen.lines) !== JSON.stringify(seen.want)
      || String(seen.heads) !== "Lists you played,Lists the bot played") fail(`the list of records shows ${JSON.stringify(seen)}`);
  // Tables, and what they mean closed until asked for (D58).
  if (seen.prose) fail(`the lists come with ${seen.prose} paragraph(s)`);
  if (String(seen.how) !== "false") fail(`the lists' reading is open: ${JSON.stringify(seen.how)}`);
}

/** A list's record says what its one game's row says: the result, the lands
    at the end of each turn against the list's odds, and the game itself. */
async function recordCheck(cdp, fail) {
  const seen = await cdp.eval(`(async () => {
    const rows = (await (await fetch("/records/store")).json()).rows;
    const me = rows.find((r) => r.human), bot = rows.find((r) => !r.human);
    const odds = await (await fetch("/records/store/deck?key=" + me.deck)).json();
    const text = (sel) => [...document.querySelectorAll(sel)].map((e) => e.textContent.replace(/\\s+/g, " ").trim());
    const lands = [...document.querySelectorAll("main table")].find((t) => t.textContent.includes("Land drop"));
    // What the row says of each drop, worked out apart from the page.
    const pct = (p) => p >= 0.995 && p < 1 ? "over 99%" : p > 0 && p < 0.005 ? "under 1%" : Math.round(p * 100) + "%";
    const want = [2, 3, 4, 5].map((n) => {
      const t = me.turns[n - 1];
      if (!t || !t.finished) return null;
      const p = (me.on_play ? odds.land_by_turn[n - 2].on_play : odds.land_by_turn[n - 2].on_draw);
      return [t.eot_lands_in_play >= n ? "100% 1 of 1" : "0% 0 of 1", pct(p), pct(me.land_odds[n - 2])];
    });
    const got = [...lands.querySelectorAll("tbody tr")].map((tr) => {
      const td = [...tr.querySelectorAll("td")].map((c) => c.textContent.trim());
      return td[0] === "no game reached it" ? null : [td[0], td[2], td[3]];
    });
    const game = document.querySelector("table.played tbody tr");
    const facts = [...document.querySelectorAll(".record li")].map((li) => [...li.children].map((e) => e.textContent).join(" | "));
    return { h1: document.querySelector("h1").textContent, name: me.deck_name, facts, heads: text("main h2"),
      want, got, played: document.querySelectorAll("table.played tbody tr").length, res: game.querySelector(".res").textContent,
      open: game.querySelector("a").getAttribute("href"), id: me.game, play: me.on_play,
      hand: game.querySelector(".kept").textContent === (7 - me.num_mulligans) + " with " + me.opening_hand_lands + (me.opening_hand_lands === 1 ? " land" : " lands"),
      // One line under each table, and what the columns mean closed until asked for (D58).
      verdicts: document.querySelectorAll("main > p.verdict").length, prose: document.querySelectorAll("main > p:not(.verdict)").length,
      how: [...document.querySelectorAll("details.how")].map((d) => d.open),
      chips: text(".whose .chip"), current: text('.whose [aria-current="true"]'), same: me.deck === bot.deck,
      spells: document.querySelectorAll("main table .cost").length, listed: odds.spells.length,
      mana: document.querySelectorAll("main table .cost i.ms, main table .cost .ms").length,
      bot: [...document.querySelectorAll(".whose a.chip")].map((a) => a.getAttribute("href"))[1] || null };
  })()`);
  const where = seen.play ? "On the play" : "On the draw";
  if (seen.h1 !== seen.name || seen.facts[0] !== "Overall | 0% | 0 of 1" || !seen.facts.includes(where + " | 0% | 0 of 1")
      || String(seen.heads) !== "Lands on time,Colors,Games") fail(`the record's head shows ${JSON.stringify(seen)}`);
  if (seen.verdicts !== 2 || seen.prose) fail(`the tables come with ${seen.verdicts} verdict line(s) and ${seen.prose} other paragraph(s)`);
  if (String(seen.how) !== "false,false") fail(`the tables' reading is open: ${JSON.stringify(seen.how)}`);
  if (JSON.stringify(seen.got) !== JSON.stringify(seen.want) || !seen.want.some(Boolean)) {
    fail(`the land drops show ${JSON.stringify(seen.got)}, and the row says ${JSON.stringify(seen.want)}`);
  }
  if (seen.played !== 1 || seen.res !== "Lost" || seen.open !== "/games?game=" + seen.id || !seen.hand) {
    fail(`the record's game shows ${JSON.stringify(seen)}`);
  }
  if (!seen.spells || seen.spells !== Math.min(8, seen.listed) || !seen.mana) fail(`the spells' table has ${seen.spells} of ${seen.listed} rows and ${seen.mana} mana symbols`);
  // Both seats played the one list: the bot's games with it are a page apart.
  if (seen.same) {
    if (seen.chips.length !== 2 || String(seen.current) !== "You 1" || !seen.bot) return fail(`the pilots show ${JSON.stringify(seen.chips)}`);
    const loaded = cdp.once("Page.loadEventFired", 60000);
    await cdp.send("Page.navigate", { url: new URL(seen.bot, await cdp.eval("location.href")).href });
    await loaded;
    const theirs = await cdp.eval(`(async () => {
      for (let n = 0; n < 50 && !document.querySelector(".record"); n++) await new Promise((r) => setTimeout(r, 100));
      return { fact: [...document.querySelector(".record li").children].map((e) => e.textContent).join(" | "), res: document.querySelector(".played .res").textContent,
               said: document.querySelector("main .sub").textContent.includes("by the bot"),
               current: document.querySelector('.whose [aria-current="true"]').textContent };
    })()`);
    if (theirs.fact !== "Overall | 100% | 1 of 1" || theirs.res !== "Won" || !theirs.said || !theirs.current.startsWith("The bot")) {
      fail(`the bot's record with the list shows ${JSON.stringify(theirs)}`);
    }
  } else if (seen.chips.length) fail(`one pilot, and the page offers ${JSON.stringify(seen.chips)}`);
}

/** Decks: the player's lists and the library's behind one switch, one search
    over both, a row that opens to its cards and the deck's own fields, and a
    deck's record read from the kept games by the key the server gives it (D58). */
async function decksCheck(cdp, fail) {
  const wait = `const until = async (f) => { for (let i = 0; i < 80 && !f(); i++) await new Promise((r) => setTimeout(r, 50)); return !!f(); };`;
  const type = `const type = (text) => { const b = document.getElementById("search"); b.value = text; b.dispatchEvent(new Event("input")); };`;
  const yours = `[...document.querySelectorAll(".lists.yours > li")].map((li) => [li.className, li.querySelector(".name button").textContent])`;
  const seen = await cdp.eval(`(async () => {
    ${wait} ${type}
    await until(() => document.querySelectorAll(".lists.yours > li").length === 3);
    const out = { rows: ${yours}, n: document.getElementById("n-yours").textContent, pressed: document.getElementById("see-yours").getAttribute("aria-pressed"),
      banner: getComputedStyle(document.getElementById("picking")).display };
    type("gruul"); out.byName = ${yours}.map((r) => r[1]);
    type("lava spike"); out.byCard = ${yours}.length;
    type("no such thing"); out.none = [document.querySelectorAll(".lists.yours > li").length, (document.querySelector("#view .empty") || {}).textContent];
    type("");
    // A row opens to its cards and the deck's own fields; its name in a game is kept on the deck.
    const id = Arcana.Decks.list().find((d) => d.name === "Mono-Red Burn").id;
    const row = () => document.querySelector('.lists.yours > li[data-id="' + id + '"]');
    row().querySelector(".name button").click();
    out.cards = (row().querySelector(".cards") || {}).textContent || "";
    out.does = [...row().querySelectorAll(".does a, .does button")].map((e) => e.textContent);
    const name = row().querySelector(".about input");
    name.value = "Red Deck Wins"; name.dispatchEvent(new Event("change"));
    await until(() => row() && row().querySelector(".name button").textContent === "Red Deck Wins");
    out.named = [row().querySelector(".name button").textContent, (Arcana.Decks.get(id).identity || {}).name, !!row().querySelector(".detail")];
    Arcana.Decks.setIdentity(id, null);
    row().querySelector(".name button").click();
    // The list the seeded game was played with, kept as a deck: its row has that game.
    const rows = (await (await fetch("/records/store")).json()).rows, me = rows.find((r) => r.human);
    const count = new Map();
    for (const c of await Arcana.Api.sampleDeck()) count.set(c, (count.get(c) || 0) + 1);
    const copy = Arcana.Decks.create("The seeded list", [...count].map(([c, n]) => ({ count: n, info: { id: c, name: "Card " + c } })), []);
    await refresh(); await loadRecords(); paintYours();
    const mine = document.querySelector('.lists.yours > li[data-id="' + copy + '"]');
    out.record = mine && [mine.querySelector(".record").textContent, (mine.querySelector('.acts a[href^="/analysis"]') || { getAttribute: () => null }).getAttribute("href"),
      "/analysis?deck=" + me.deck + "&pilot=you", me.won];
    out.without = [...document.querySelectorAll(".lists.yours > li .record")].map((e) => e.textContent).filter((t) => t === "No games yet").length;
    Arcana.Decks.remove(copy); await refresh();
    // The library is the other side of the switch, and what is typed searches the side shown.
    document.getElementById("see-library").click();
    await until(() => document.querySelectorAll(".lists.library > li").length === 2);
    out.library = [document.querySelectorAll(".lists.library > li").length, document.getElementById("n-library").textContent, location.pathname + location.search,
      document.getElementById("see-library").getAttribute("aria-pressed")];
    type("elves");
    await until(() => document.querySelectorAll(".lists.library > li").length === 1);
    out.found = [...document.querySelectorAll(".lists.library .name button")].map((b) => b.textContent);
    document.getElementById("see-yours").click();
    out.back = [document.querySelectorAll(".lists.yours > li").length, document.getElementById("search").value, location.pathname + location.search];
    type("");
    out.all = document.querySelectorAll(".lists.yours > li").length;
    return out;
  })()`);
  const kinds = seen.rows.map((r) => r[0]).join(",");
  if (seen.rows.length !== 3 || kinds !== ",child,child" || seen.rows[0][1] !== "Mono-Red Burn" || seen.n !== "3" || seen.pressed !== "true") {
    fail(`the player's decks show ${JSON.stringify(seen.rows)}, counted ${seen.n}`);
  }
  if (seen.banner !== "none") fail(`with nothing to choose for the hub, its banner is drawn (${seen.banner})`);
  if (String(seen.byName) !== "Mono-Red Burn,Gruul Burn" || seen.byCard !== 3 || seen.none[0] !== 0 || !seen.none[1]) {
    fail(`the search finds ${JSON.stringify([seen.byName, seen.byCard, seen.none])}`);
  }
  if (!seen.cards.includes("Lava Spike") || !seen.cards.includes("Lands (20)") || seen.does[0] !== "Open in the deckbuilder" || !seen.does.includes("Delete")) {
    fail(`an opened deck shows ${JSON.stringify([seen.cards.slice(0, 80), seen.does])}`);
  }
  if (String(seen.named) !== "Red Deck Wins,Red Deck Wins,true") fail(`a deck named for its games shows ${JSON.stringify(seen.named)}`);
  if (!seen.record || seen.record[0] !== (seen.record[3] ? "1 won, 0 lost" : "0 won, 1 lost") || seen.record[1] !== seen.record[2] || seen.without !== 3) {
    fail(`the deck the seeded game was played with shows ${JSON.stringify(seen.record)}, and ${seen.without} others have no games`);
  }
  if (String(seen.library) !== "2,2,/decks?view=library,true" || String(seen.found) !== "Library Elves") fail(`the library behind the switch shows ${JSON.stringify([seen.library, seen.found])}`);
  if (String(seen.back) !== "0,elves,/decks" || seen.all !== 3) fail(`back on the player's decks: ${JSON.stringify([seen.back, seen.all])}`);
}

/** My Decks' import says what it found before it keeps a list that is short. */
async function importCheck(cdp, fail) {
  const seen = await cdp.eval(`(async () => {
    const before = Arcana.Decks.list().length;
    document.getElementById("import").click();
    const t = document.getElementById("imp-text");
    t.value = "Deck\\n4 Shock\\n3 No Such Card At All\\n20 Mountain\\n\\nSideboard\\n2 Nor This One\\n";
    t.dispatchEvent(new Event("input"));
    document.getElementById("imp-do").click();
    for (let n = 0; n < 50 && !document.getElementById("imp-report").textContent; n++) await new Promise((r) => setTimeout(r, 100));
    const out = { report: document.getElementById("imp-report").textContent, button: document.getElementById("imp-do").textContent,
                  open: !document.getElementById("imp").hidden, kept: Arcana.Decks.list().length - before };
    document.getElementById("imp-close").click();
    return out;
  })()`);
  if (!seen.open || seen.kept !== 0 || seen.button !== "Save it 3 short"
      || !seen.report.includes("24 of 27 main-deck cards found") || !seen.report.includes("3 No Such Card At All")
      || !seen.report.includes("from the sideboard: 2 Nor This One")) fail(`an import with missing cards shows ${JSON.stringify(seen)}`);
}

/** My Decks' export is the deck's name, main deck and sideboard, and imports again as them. */
async function exportCheck(cdp, fail) {
  const seen = await cdp.eval(`(async () => {
    const until = async (ok) => { for (let n = 0; n < 50 && !ok(); n++) await new Promise((r) => setTimeout(r, 100)); };
    const cards = (await Arcana.Api.import("4 Shock\\n20 Mountain\\n\\nSideboard\\n3 Lightning Bolt")), name = "Export — a list (v2)";
    const id = Arcana.Decks.create(name, cards.main, cards.sideboard);
    await refresh();
    const row = () => document.querySelector('.lists.yours > li[data-id="' + id + '"]');
    if (!row().querySelector(".detail")) row().querySelector(".name button").click();
    const out = { file: null, text: null };
    const made = URL.createObjectURL, click = HTMLAnchorElement.prototype.click;
    let blob = null;
    URL.createObjectURL = (b) => { blob = b; return "blob:check"; };
    HTMLAnchorElement.prototype.click = function () { out.file = this.download; };
    try {
      [...row().querySelectorAll(".does button")].find((b) => b.textContent === "Export").click();
      await until(() => out.file != null);
    } finally { URL.createObjectURL = made; HTMLAnchorElement.prototype.click = click; }
    if (blob) {
      out.text = await blob.text();
      const back = await Arcana.Api.import(out.text);
      const part = (entries) => entries.map((e) => e.count + " " + e.info.name).join(", ");
      out.back = [back.name, part(back.main), part(back.sideboard), back.unresolved.length + back.skipped.length];
    }
    Arcana.Decks.remove(id); await refresh();
    return out;
  })()`);
  if (String(seen.back) !== "Export — a list (v2),4 Shock, 20 Mountain,3 Lightning Bolt,0" || !/\.txt$/.test(seen.file || "")) {
    fail(`an exported deck is ${JSON.stringify([seen.file, seen.text])} and imports as ${JSON.stringify(seen.back)}`);
  }
}

async function seed(cdp, base) {
  const loaded = cdp.once("Page.loadEventFired", 60000);
  await cdp.send("Page.navigate", { url: base + "/decks" });
  await loaded;
  const n = await cdp.eval(SEED_DECKS);
  if (n !== 3) throw new Error("seeding left " + n + " decks");
  const game = await cdp.eval(SEED_GAME);
  if (!game) throw new Error("the seeded game was not saved");
  return game;
}

async function checkCase(cdp, base, [pageName, path], theme, [w, h], failures, notes, tally) {
  const label = `${pageName} ${theme} ${w}px`;
  const fail = (what) => failures.push(`${label}: ${what}`);
  await cdp.send("Emulation.setDeviceMetricsOverride", { width: w, height: h, deviceScaleFactor: 1, mobile: w < 800 });
  const { identifier } = await cdp.send("Page.addScriptToEvaluateOnNewDocument", {
    source: `try { localStorage.setItem("arcana.theme", ${JSON.stringify(theme)}); } catch (e) {}` });
  const uncaught = cdp.uncaught();
  const requests = new Map();
  const failedAssets = [];
  const firstParty = (url) => url.startsWith(base) && /\/(assets\/|theme\.css|app\.js)/.test(url);
  const listener = (msg) => {
    if (msg.method === "Network.requestWillBeSent") {
      requests.set(msg.params.requestId, msg.params.request.url);
    } else if (msg.method === "Network.responseReceived") {
      const { url, status } = msg.params.response;
      if (firstParty(url) && status >= 400) failedAssets.push(`${url} ${status}`);
    } else if (msg.method === "Network.loadingFailed") {
      const url = requests.get(msg.params.requestId) || "?";
      if (firstParty(url)) failedAssets.push(`${url} ${msg.params.errorText}`);
    }
  };
  cdp.listeners.push(listener);
  try {
    const loaded = cdp.once("Page.loadEventFired", 60000);
    await cdp.send("Page.navigate", { url: base + path });
    await loaded;
    await cdp.eval("document.fonts.ready.then(() => new Promise((r) => setTimeout(r, 800)))");
    // The saved game is measured with its review up and a choice's scores shown.
    if (pageName === "game") {
      const why = await cdp.eval(REVIEWED);
      if (why) fail("no review: " + why);
      else if (!await cdp.eval(TO_A_CHOICE)) fail("no choice with two scored options");
    }
    // Content width against the emulated width, not innerWidth: a mobile
    // layout viewport widens to fit content that overflows it.
    const m = await cdp.eval(`({ sw: Math.max(document.documentElement.scrollWidth, document.body.scrollWidth),
      theme: document.documentElement.dataset.theme,
      faces: [...document.fonts].map((f) => [f.family, f.weight, f.style, f.status]) })`);
    if (m.theme !== theme) fail(`<html data-theme> is ${m.theme}`);
    for (const [family, weight, style, status] of m.faces) {
      if (status === "error") fail(`@font-face ${family} ${weight} ${style} failed to load`);
    }
    if (m.sw > w) {
      const what = `overflows sideways: ${m.sw}px of content in ${w}px`;
      if (w >= 1000 || requireNarrow || pageName !== "deckbuilder") fail(what); else notes.push(`${label}: ${what}`);
    }
    const found = await cdp.eval(MARK_SAMPLES);
    const { root } = await cdp.send("DOM.getDocument", { depth: 0 });
    for (const kind of ["serif", "sans", "mana"]) {
      if (!found[kind]) {
        if (kind !== "mana") fail(`no visible ${kind} text found to check`);
        continue;
      }
      const { nodeId } = await cdp.send("DOM.querySelector", { nodeId: root.nodeId, selector: `[data-check-font="${kind}"]` });
      const { fonts } = await cdp.send("CSS.getPlatformFontsForNode", { nodeId });
      const web = fonts.filter((f) => f.isCustomFont).map((f) => f.familyName);
      if (!web.some((name) => WEB_FAMILIES[kind].some((f) => name.startsWith(f)))) {
        fail(`${kind} text drawn from ${fonts.map((f) => f.familyName + (f.isCustomFont ? " (web)" : " (installed)")).join(", ")}`);
      }
    }
    const measured = await renderedContrast(cdp, fail);
    tally.boxes += measured;
    if (measured < 5) fail(`only ${measured} text boxes measured`);
    if (pageName === "play") await lethalState(cdp, fail);
    await topBar(cdp, path, fail);
    for (const e of uncaught.take()) fail("exception: " + e);
    // A behavior check that throws (a page left broken) fails its case, not the
    // run, and so does one during which the page threw: the checks below drive
    // the page after the exceptions above were listed, and what it raised then
    // was collected and never read.
    const guard = async (what, run) => {
      try { await run(); } catch (e) { fail(`${what}: ${e.message.split("\n")[0]}`); }
      for (const e of uncaught.take()) fail(`${what}: exception: ${e}`);
    };
    if (theme === "dark" && w === 1000) await guard("dialog check", () => dialogCheck(cdp, fail));
    for (const a of failedAssets) fail("request failed: " + a);
    if (shots) {
      const { data } = await cdp.send("Page.captureScreenshot", { format: "png" });
      writeFileSync(join(shots, `${pageName}-${theme}-${w}.png`), Buffer.from(data, "base64"));
      // The same page with a dialog open, for review (A5.2).
      await cdp.eval(`(() => { Arcana.Dialog.confirm("Delete this deck? Its forks and variations are kept.",
        { title: "Delete deck", ok: "Delete", danger: true }); })()`);
      await sleep(100);
      const shot = await cdp.send("Page.captureScreenshot", { format: "png" });
      writeFileSync(join(shots, `${pageName}-${theme}-${w}-dialog.png`), Buffer.from(shot.data, "base64"));
      await press(cdp, "Escape");
    }
    // These change the page (a move, a stubbed action, another URL): last.
    if (pageName === "play" && theme === "dark" && w === 1000) {
      await guard("X stepper", () => xStepper(cdp, fail));
      await guard("lands that pay", () => payingLands(cdp, fail));
      await guard("damage steppers", () => dealSteppers(cdp, fail));
      await guard("table check", () => tableCheck(cdp, fail));
      await guard("small repairs", () => playSmalls(cdp, fail));
      await guard("requests that wait", () => waitsItsTurn(cdp, fail));
      await guard("Concede check", () => staleConcede(cdp, fail));
    }
    if (pageName === "deckbuilder" && theme === "dark" && w === 1000) await guard("card search", () => cardSearch(cdp, fail));
    if (pageName === "deckbuilder" && theme === "dark" && w === 1000) await guard("card tiles", () => tileKeys(cdp, base, fail));
    if (pageName === "games" && theme === "dark" && w === 1000 && seededLibrary) await guard("games list", () => gamesList(cdp, fail));
    if (pageName === "deckbuilder" && theme === "dark" && w === 1000) await guard("deck meters", () => deckMeters(cdp, base, fail));
    if (pageName === "decks" && theme === "dark" && w === 1000) {
      if (seededLibrary) await guard("decks", () => decksCheck(cdp, fail));
      await guard("import", () => importCheck(cdp, fail));
      await guard("export", () => exportCheck(cdp, fail));
      await guard("a full store", () => fullStore(cdp, fail));
      await guard("deck reads", () => deckReads(cdp, fail));
    }
    // Only against the one game this script played.
    if (pageName === "analysis" && theme === "dark" && w === 1000 && seededLibrary) await guard("records", () => recordsList(cdp, fail));
    if (pageName === "record" && theme === "dark" && w === 1000) await guard("record", () => recordCheck(cdp, fail));
    // Only against the library this script seeded.
    if (pageName === "library" && theme === "dark" && w === 1000 && seededLibrary) await guard("library", () => libraryCheck(cdp, fail));
  } finally {
    // Raised after the last check was read, or under the screenshots.
    for (const e of uncaught.take()) fail("exception: " + e);
    uncaught.stop();
    cdp.listeners.splice(cdp.listeners.indexOf(listener), 1);
    await cdp.send("Page.removeScriptToEvaluateOnNewDocument", { identifier });
  }
}

async function main() {
  const scratch = mkdtempSync(join(tmpdir(), "arcana-browser-check-"));
  let server = null, chrome = null;
  try {
    let base = opt("--base");
    if (!base) {
      const bin = opt("--server");
      if (!bin) throw new Error("pass --server <arcana-web binary> or --base <url>");
      server = await startServer(bin, scratch);
      base = server.base;
    }
    if (shots) mkdirSync(shots, { recursive: true });
    chrome = await startChrome(chromePath(), scratch);
    const cdp = await Cdp.open(chrome.wsUrl);
    for (const domain of ["Page", "Runtime", "Network", "DOM", "CSS"]) await cdp.send(domain + ".enable");
    const pages = PAGES.slice();
    if (server) {
      // The saved game's page stays last: its checks delete the game.
      const game = await seed(cdp, base);
      pages.push(["record", await cdp.eval(RECORD_PATH)], ["game", "/games?game=" + game]);
    }
    const failures = [], notes = [], tally = { boxes: 0 };
    let cases = 0;
    for (const page of pages) for (const theme of THEMES) for (const size of WIDTHS) {
      await checkCase(cdp, base, page, theme, size, failures, notes, tally);
      cases++;
    }
    if (server) {
      const fail = (what) => failures.push("saved game: " + what);
      // These checks open their own pages, outside any case: what a page
      // throws during one fails that one.
      const uncaught = cdp.uncaught();
      await cdp.send("Emulation.setDeviceMetricsOverride", { width: 1000, height: 800, deviceScaleFactor: 1, mobile: false });
      const loaded = cdp.once("Page.loadEventFired", 60000);
      await cdp.send("Page.navigate", { url: base + pages[pages.length - 1][1] });
      await loaded;
      await sleep(800);
      try {
        await review(cdp, fail, base);
        const again = cdp.once("Page.loadEventFired", 60000);
        await cdp.send("Page.navigate", { url: base + pages[pages.length - 1][1] });
        await again;
        await sleep(800);
        const why = await cdp.eval(REVIEWED);
        if (why) fail("no review: " + why);
        // Asked for once, the other seat's review is there on the next visit.
        const kept = await cdp.eval(`(async () => {
          for (let n = 0; n < 50 && !(V.lookO && V.lookO.state === "ready"); n++) await new Promise((r) => setTimeout(r, 100));
          return ${THEIRS};
        })()`);
        if (kept.state !== "ready" || !kept.say || kept.button) fail(`on a second visit, the other seat's review: ${JSON.stringify(kept)}`);
        await gameViewer(cdp, fail);
      } catch (e) { fail(e.message.split("\n")[0]); }
      for (const e of uncaught.take()) fail("exception: " + e);
      for (const [what, run] of [["a duel remembered", stageForgetsDuel], ["the hub's game", hubResumes], ["a duel's socket", duelSocket], ["a duel's log", duelLog], ["a hidden tab", hiddenTab], ["opening the play screen", openingTells]]) {
        const said = (text) => failures.push(what + ": " + text);
        try { await run(cdp, base, said); } catch (e) { said(e.message.split("\n")[0]); }
        for (const e of uncaught.take()) said("exception: " + e);
      }
      const full = (what) => failures.push("full screen: " + what);
      try { await fullScreen(cdp, base, full); } catch (e) { full(e.message.split("\n")[0]); }
      for (const e of uncaught.take()) full("exception: " + e);
      uncaught.stop();
    }
    for (const n of notes) console.log("note: " + n);
    if (failures.length) {
      for (const f of failures) console.log("FAIL " + f);
      console.log(`${failures.length} failure(s) in ${cases} cases`);
      process.exitCode = 1;
    } else {
      console.log(`ok: ${cases} cases, ${tally.boxes} text boxes measured, ${notes.length} note(s)`);
    }
  } finally {
    if (chrome) chrome.child.kill("SIGTERM");
    if (server) server.child.kill("SIGTERM");
    await sleep(300);
    rmSync(scratch, { recursive: true, force: true });
  }
}

main().catch((e) => { console.error(e); process.exit(2); });
