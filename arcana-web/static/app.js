// SPDX-FileCopyrightText: 2026 Levi Neuwirth
// SPDX-License-Identifier: MIT
"use strict";
/* =============================================================================
   Arcana — shared frontend module.

   Exposes a single global `Arcana` namespace shared by the game page and the
   deckbuilder:

     Arcana.Theme            theme apply/persist + a mountable switcher
     Arcana.art(name)        Scryfall art URL helper
     Arcana.renderMana(cost) "{2}{R}" -> a fragment of mana symbols (Mana font)
     Arcana.renderCard(...)  the art-first card tile (board/hand/stack/deck/zoom)
     Arcana.Zoom             the right-click zoom overlay (+ keyword chips)
     Arcana.loadGlossary()   fetch + cache keyword reminder text
     Arcana.Api              thin data-transport client (one place to swap to WS)

   All network access goes through `Arcana.Api` so a future move to a remote /
   WebSocket game is a transport change, not a UI rewrite.
   ========================================================================== */
(function () {
  const Arcana = {};

  /* ---- Theme ------------------------------------------------------------- */
  const THEMES = ["dark", "light", "cappuccino"];
  const THEME_KEY = "arcana.theme";

  function currentTheme() {
    try { return localStorage.getItem(THEME_KEY) || "dark"; } catch (e) { return "dark"; }
  }
  function applyTheme(t) {
    if (THEMES.indexOf(t) < 0) t = "dark";
    document.documentElement.dataset.theme = t;
    try { localStorage.setItem(THEME_KEY, t); } catch (e) { /* ignore */ }
    // reflect the active state in any mounted switchers
    document.querySelectorAll(".theme-switch [data-theme-opt]").forEach((b) => {
      b.classList.toggle("active", b.dataset.themeOpt === t);
    });
  }
  // Apply ASAP so there is no flash (also mirrored by an inline <head> call).
  applyTheme(currentTheme());

  Arcana.Theme = { apply: applyTheme, current: currentTheme, list: THEMES.slice() };

  /** Build a small WB/light/cappuccino segmented switcher into `container`. */
  Arcana.mountThemeSwitcher = function (container) {
    const wrap = document.createElement("div");
    wrap.className = "theme-switch";
    wrap.title = "Theme";
    const LABELS = { dark: "Dark", light: "Light", cappuccino: "Cappuccino" };
    for (const t of THEMES) {
      const b = document.createElement("button");
      b.type = "button";
      b.dataset.themeOpt = t;
      b.textContent = LABELS[t];
      b.classList.toggle("active", t === currentTheme());
      b.onclick = () => applyTheme(t);
      wrap.appendChild(b);
    }
    container.appendChild(wrap);
    return wrap;
  };

  /* ---- Asking again later -------------------------------------------------- */
  /** Do `go` in `ms`, or in `hidden` ms while the tab is hidden (Infinity: not
      until it is shown), and at once when a hidden tab is shown. Returns what
      calls it off. */
  Arcana.later = function (go, ms, hidden) {
    const from = Date.now();
    let timer = 0, away = document.hidden;
    const stop = () => { clearTimeout(timer); document.removeEventListener("visibilitychange", turned); };
    const run = () => { stop(); go(); };
    const arm = () => {
      clearTimeout(timer);
      const wait = (away ? hidden : ms) - (Date.now() - from);
      if (wait !== Infinity) timer = setTimeout(run, Math.max(0, wait));
    };
    function turned() {
      if (away && !document.hidden) return run();
      away = document.hidden;
      arm();
    }
    document.addEventListener("visibilitychange", turned);
    arm();
    return stop;
  };

  /* ---- A deck's tile ------------------------------------------------------ */
  // Its colors, and over them the card that stands for it. The hub and Decks
  // draw a deck the same way; where the art cannot be had the colors stand alone.
  const MANA_VAR = { W: "--mana-w", U: "--mana-u", B: "--mana-b", R: "--mana-r", G: "--mana-g", C: "--mana-c" };
  Arcana.paintTile = function (box, letters, cardName) {
    const ls = (letters && letters.length) ? letters : ["C"];
    const vars = ls.map((c) => "var(" + (MANA_VAR[c] || "--mana-c") + ")");
    const step = 100 / vars.length;
    box.style.background = vars.length === 1 ? vars[0]
      : "linear-gradient(135deg, " + vars.map((v, i) => v + " " + (i * step) + "% " + ((i + 1) * step) + "%").join(", ") + ")";
    box.replaceChildren();
    if (!cardName) return;
    const img = document.createElement("img");
    img.alt = cardName; img.src = Arcana.art(cardName);
    img.onerror = () => img.remove();
    box.appendChild(img);
  };

  /* ---- How this is read --------------------------------------------------- */
  // What a table's columns mean, closed until it is asked for (D58): a list
  // of [term, meaning] pairs. Styled by `.how` in theme.css.
  Arcana.how = function (items) {
    const list = document.createElement("ul");
    for (const [term, text] of items) {
      const li = document.createElement("li"), b = document.createElement("b");
      b.textContent = term + ".";
      li.append(b, " " + text);
      list.append(li);
    }
    const summary = document.createElement("summary");
    summary.textContent = "How this is read";
    const box = document.createElement("details");
    box.className = "how";
    box.append(summary, list);
    return box;
  };

  /* ---- A table of figures -------------------------------------------------- */
  // Column heads, which of them hold numbers, and a <tbody>; styled by
  // `.ledger` in theme.css, in a block that scrolls where the page is narrow.
  Arcana.table = function (heads, numeric, body, cls) {
    const row = document.createElement("tr");
    heads.forEach((text, i) => {
      const th = document.createElement("th");
      th.scope = "col"; th.textContent = text;
      if (numeric[i]) th.className = "num";
      row.append(th);
    });
    const head = document.createElement("thead"), table = document.createElement("table"), box = document.createElement("div");
    head.append(row);
    table.className = "ledger" + (cls ? " " + cls : "");
    table.append(head, body);
    box.className = "scroll";
    box.append(table);
    return box;
  };

  /* ---- Card art ---------------------------------------------------------- */
  // Go through our own /art proxy, which caches images to disk and throttles the
  // Scryfall fetch — so browsing many cards doesn't hit Scryfall's rate limit.
  Arcana.art = function (name) {
    return "/art?name=" + encodeURIComponent(name);
  };
  // The illustration crop (no frame/title) — Scryfall art_crop, cached the same
  // way as the full card.
  Arcana.artCrop = function (name) {
    // A rebalanced card ("A-Akki Ronin") shares its picture with the original.
    return "/art?crop=art&name=" + encodeURIComponent(name.replace(/^A-/, ""));
  };

  /* ---- Mana symbols ------------------------------------------------------ */
  // Costs draw in the Mana font (/assets/mana.css, vendored): "{R}" is
  // <i class="ms ms-cost ms-r">, "{W/U}" ms-wu, "{2/W}" ms-2w, "{G/P}" ms-gp.
  // A symbol the font has no class for is written as its code.
  const MANA_SPECIAL = {
    T: "tap", Q: "untap", "\u221E": "infinity", "\u00BD": "1-2", "1/2": "1-2",
    TK: "tk", HW: "w ms-half", HR: "r ms-half", "C/P": "p",
  };
  const MANA_CLASS = /^(?:\d|1\d|20|100|1000000|[wubrgcxyzspelh]|tk|tap|untap|infinity|1-2|(?:wu|wb|ub|ur|br|bg|rw|rg|gw|gu)p?|2[wubrg]|c[wubrg]|[wubrg]p)(?: ms-half)?$/;
  /** The Mana class for one symbol ("{R}", "R" or "W/U"), or null. */
  Arcana.manaSymbolClass = function (code) {
    const c = String(code).replace(/[{}]/g, "").toUpperCase();
    const cls = MANA_SPECIAL[c] || c.replace(/\//g, "").toLowerCase();
    return MANA_CLASS.test(cls) ? "ms-" + cls : null;
  };
  function manaSymbolNode(code) {
    const tok = "{" + String(code).replace(/[{}]/g, "") + "}";
    const cls = Arcana.manaSymbolClass(tok);
    if (!cls) {
      const t = document.createElement("span");
      t.className = "ac-sym-text";
      t.textContent = tok;
      return t;
    }
    const i = document.createElement("i");
    i.className = "ms ms-cost ac-sym " + cls;
    i.setAttribute("role", "img");
    i.setAttribute("aria-label", tok);
    i.title = tok;
    return i;
  }
  /** A single inline mana symbol as an HTML string (for innerHTML contexts). */
  Arcana.manaSymbolHtml = function (code) {
    return manaSymbolNode(code).outerHTML;
  };
  /** Render a cost string ("{2}{R}{R}") as a fragment of mana symbols. */
  Arcana.renderMana = function (cost) {
    const frag = document.createDocumentFragment();
    const tokens = (cost || "").match(/\{[^}]+\}/g);
    if (!tokens) return frag;
    for (const tok of tokens) frag.appendChild(manaSymbolNode(tok));
    return frag;
  };

  /* ---- Card component ---------------------------------------------------- */
  const DEFAULT_COSMETIC = { artSource: Arcana.art, frameStyle: "default", foil: false };

  /**
   * The shared art-first card tile, used by the board, hand, stack, deckbuilder
   * grid and the zoom. The image is the primary interactive object: `opts.onClick`
   * fires on a click of the art. On-card text is minimal — a subtle cost pip and
   * a P/T overlay; the name shows on hover (and in the zoom).
   *
   * @param {object} data   a CardView or CardInfo (name, mana_cost, type_line,
   *                         power, toughness, keywords, is_land, tapped, ...)
   * @param {object} [opts]  { onClick, classes:[], badge, count, tapped, zoom,
   *                           interactive } display + interaction options
   * @param {object} [cosmetic] future-cosmetics profile { artSource, frameStyle,
   *                         foil } — defaulted; no selection UI is built here.
   */
  Arcana.renderCard = function (data, opts, cosmetic) {
    opts = opts || {};
    const cos = Object.assign({}, DEFAULT_COSMETIC, cosmetic || {});

    const tapped = opts.tapped != null ? opts.tapped : !!data.tapped;
    const card = document.createElement("div");
    card.className = "ac-card" + (tapped ? " tapped" : "");
    if (data.id != null) card.dataset.cardId = data.id; // for arrows / target lookup
    if (cos.foil) card.classList.add("foil");
    if (opts.classes) card.classList.add.apply(card.classList, opts.classes);
    if (opts.onClick) card.classList.add("clickable");

    const frame = document.createElement("div");
    frame.className = "ac-frame";

    const name = data.name && data.name.length ? data.name : "";
    if (name) {
      const img = document.createElement("img");
      img.className = "ac-art";
      img.loading = "lazy";
      img.alt = name;
      img.src = (cos.artSource || Arcana.art)(name);
      img.onerror = () => { img.remove(); frame.appendChild(fallback(name, data)); };
      frame.appendChild(img);
    } else {
      frame.appendChild(fallback("", data));
    }

    // (No on-card cost overlay: the full card image already prints the cost.)

    // P/T overlay (creatures only) — shows the LIVE computed P/T, which can differ
    // from the card image's printed value (counters/pumps), so it's not redundant.
    if (data.power !== null && data.power !== undefined) {
      const pt = document.createElement("div");
      pt.className = "ac-pt";
      pt.textContent = data.power + "/" + data.toughness;
      frame.appendChild(pt);
    }

    // Deckbuilder count.
    if (opts.count) {
      const c = document.createElement("div");
      c.className = "ac-count";
      c.textContent = opts.count;
      frame.appendChild(c);
    }

    // Status badge (combat etc.).
    if (opts.badge) {
      const b = document.createElement("div");
      b.className = "ac-badge";
      b.textContent = opts.badge;
      frame.appendChild(b);
    }

    // Hover name caption.
    if (name) {
      const nm = document.createElement("div");
      nm.className = "ac-name";
      nm.textContent = name;
      frame.appendChild(nm);
    }

    card.appendChild(frame);

    // Tooltip with the fuller detail (the art hides the text).
    const tip = [name || "(hidden card)"];
    if (data.mana_cost) tip.push(data.mana_cost);
    if (data.type_line) tip.push("\n" + data.type_line);
    card.title = tip.join("  ");

    if (opts.onClick) card.onclick = opts.onClick;
    if (opts.zoom !== false && name) {
      card.oncontextmenu = (e) => { e.preventDefault(); Arcana.Zoom.show(data, cos); };
    }
    return card;
  };

  /** Make a card that takes a click a button for the keyboard and a screen
      reader too, read as `label`. */
  Arcana.asButton = function (card, label) {
    card.tabIndex = 0;
    card.setAttribute("role", "button");
    card.setAttribute("aria-label", label);
    card.onkeydown = (e) => {
      if (e.key !== "Enter" && e.key !== " ") return;
      e.preventDefault(); e.stopPropagation();
      if (!e.repeat) card.click();
    };
    return card;
  };

  function fallback(name, data) {
    const fb = document.createElement("div");
    fb.className = "ac-fallback";
    const t = document.createElement("div");
    t.textContent = name || "(hidden)";
    fb.appendChild(t);
    if (data && data.type_line) {
      const tl = document.createElement("div");
      tl.style.fontSize = "9px";
      tl.style.opacity = ".7";
      tl.textContent = data.type_line;
      fb.appendChild(tl);
    }
    return fb;
  }

  /* ---- Zoom overlay ------------------------------------------------------ */
  let zoomEl = null;
  /**
   * Render a rich card preview into `container`: large card image, a
   * name·mana·type·P/T line, and EVERY keyword's reminder text (not just on
   * hover). Shared by the zoom modal and the deckbuilder's hover pane. Pass
   * `data = null` to show an empty-state hint.
   */
  Arcana.renderPreview = function (container, data, cosmetic) {
    container.innerHTML = "";
    if (!data) {
      container.classList.add("pv-empty");
      container.textContent = "Hover a card to preview it.";
      return;
    }
    container.classList.remove("pv-empty");
    const cos = Object.assign({}, DEFAULT_COSMETIC, cosmetic || {});

    const imgWrap = document.createElement("div");
    imgWrap.className = "pv-img";
    if (data.name) {
      const img = document.createElement("img");
      img.alt = data.name; img.loading = "lazy";
      img.src = (cos.artSource || Arcana.art)(data.name);
      img.onerror = () => { imgWrap.innerHTML = ""; imgWrap.appendChild(fallback(data.name, data)); };
      imgWrap.appendChild(img);
    } else {
      imgWrap.appendChild(fallback("(hidden card)", data));
    }
    container.appendChild(imgWrap);

    const info = document.createElement("div");
    info.className = "pv-info";
    if (data.name) {
      const nm = document.createElement("div"); nm.className = "pv-name"; nm.textContent = data.name;
      info.appendChild(nm);
    }
    const meta = document.createElement("div"); meta.className = "pv-meta";
    if (data.mana_cost) { const m = document.createElement("span"); m.appendChild(Arcana.renderMana(data.mana_cost)); meta.appendChild(m); }
    if (data.type_line) { const t = document.createElement("span"); t.className = "pv-type"; t.textContent = data.type_line; meta.appendChild(t); }
    if (data.power !== null && data.power !== undefined) {
      const pt = document.createElement("span"); pt.className = "pv-pt tnum"; pt.textContent = data.power + "/" + data.toughness; meta.appendChild(pt);
    }
    if (meta.childNodes.length) info.appendChild(meta);
    container.appendChild(info);

    const kws = data.keywords || [];
    if (kws.length) {
      const box = document.createElement("div"); box.className = "pv-kw";
      for (const kw of kws) {
        const row = document.createElement("div"); row.className = "pv-kw-row";
        const b = document.createElement("b"); b.textContent = kw; row.appendChild(b);
        row.appendChild(document.createTextNode(" — " + (Arcana.glossary[kw] || "(no reminder text)")));
        box.appendChild(row);
      }
      container.appendChild(box);
    }
  };

  function ensureZoom() {
    if (zoomEl) return zoomEl;
    zoomEl = document.createElement("div");
    zoomEl.className = "ac-zoom";
    zoomEl.innerHTML = '<div class="ac-zoom-box"></div>';
    zoomEl.onclick = hideZoom;
    zoomEl.oncontextmenu = (e) => { e.preventDefault(); hideZoom(); };
    document.body.appendChild(zoomEl);
    return zoomEl;
  }
  function showZoom(data, cosmetic) {
    const z = ensureZoom();
    Arcana.renderPreview(z.querySelector(".ac-zoom-box"), data, cosmetic);
    z.classList.add("show");
  }
  function hideZoom() { if (zoomEl) zoomEl.classList.remove("show"); }
  Arcana.Zoom = { show: showZoom, hide: hideZoom };
  // One Escape closes one thing. The enlarged card lies over whatever opened
  // it, so it hears the key first, on the way down, and keeps it from the
  // listeners under it: a page's own would close its pile as well.
  document.addEventListener("keydown", (e) => {
    if (e.key !== "Escape" || !zoomEl || !zoomEl.classList.contains("show")) return;
    hideZoom();
    e.stopImmediatePropagation();
  }, true);

  /* ---- Glossary ---------------------------------------------------------- */
  Arcana.glossary = {};
  Arcana.loadGlossary = async function () {
    try { Arcana.glossary = await Arcana.Api.glossary(); } catch (e) { /* chips still show */ }
    return Arcana.glossary;
  };

  /* ---- Api (thin transport client) -------------------------------------- */
  async function call(method, url, body) {
    const init = { method, headers: {} };
    if (body !== undefined) {
      init.headers["Content-Type"] = "application/json";
      init.body = JSON.stringify(body);
    }
    const r = await fetch(url, init);
    if (!r.ok) {
      let msg = r.statusText || ("HTTP " + r.status);
      try { const e = await r.json(); if (e && e.error) msg = e.error; } catch (x) { /* keep statusText */ }
      const err = new Error(msg);
      err.isApi = true;
      err.status = r.status;
      throw err;
    }
    return r.json();
  }

  /* ---- Networked-match context -------------------------------------------
     When the play screen is opened for a networked duel it carries (code, seat,
     token) in the URL; we hold them here so the game Api routes to the
     authenticated `/m/*` endpoints instead of the solo ones. A solo game leaves
     this null and everything uses the original routes unchanged. */
  Arcana.Match = {
    /// Where the play screen keeps the seat of a duel, so a reload finds it.
    KEY: "arcana.match",
    /// A page that starts a solo game says so here: the play screen, opened
    /// with no code, would otherwise enter the duel it still remembers.
    forget() { try { localStorage.removeItem(this.KEY); } catch (e) { /* nothing was kept */ } },
    ctx: null, // { code, seat, token } | null
    set(ctx) { this.ctx = ctx || null; },
    active() { return !!this.ctx; },
    seat() { return this.ctx ? this.ctx.seat : 0; },
    /// "?code=…&seat=…&token=…" (the /m/* routes take these as query params).
    qs() {
      const c = this.ctx; if (!c) return "";
      return "?code=" + encodeURIComponent(c.code) +
             "&seat=" + c.seat + "&token=" + encodeURIComponent(c.token);
    },
    /// Open the server-push socket for this seat. `onMessage(obj)` fires for each
    /// pushed StateResponse (or an `{ended,reason}` notice); `onClose()` fires if
    /// the socket drops. Returns the WebSocket, or null if it couldn't be made.
    openSocket(onMessage, onClose) {
      if (!this.ctx) return null;
      const proto = location.protocol === "https:" ? "wss:" : "ws:";
      let ws;
      try { ws = new WebSocket(proto + "//" + location.host + "/m/ws" + this.qs()); }
      catch (e) { return null; }
      ws.onmessage = (ev) => { let m; try { m = JSON.parse(ev.data); } catch (e) { return; } onMessage(m); };
      ws.onclose = () => { if (this.ws === ws) this.ws = null; onClose && onClose(); };
      ws.onerror = () => { /* onclose follows */ };
      this.ws = ws;
      return ws;
    },
    closeSocket() {
      if (this.ws) { try { this.ws.close(); } catch (e) {} this.ws = null; }
    },
  };
  const M = Arcana.Match;

  Arcana.Api = {
    // game — routed to the per-seat /m/* endpoints during a networked duel.
    state: () => M.active() ? call("GET", "/m/state" + M.qs()) : call("GET", "/state"),
    action: (index) => M.active() ? call("POST", "/m/action" + M.qs(), { index }) : call("POST", "/action", { index }),
    combat: (body) => M.active() ? call("POST", "/m/combat" + M.qs(), body) : call("POST", "/combat", body),
    // With `keep` (permanents to leave untapped) the answer only offers the ways.
    autotap: (objectId, keep, helpers) => call("POST", M.active() ? "/m/autotap" + M.qs() : "/autotap", { object_id: objectId, keep, with: helpers }),
    activate: (objectId, keep) => call("POST", M.active() ? "/m/activate" + M.qs() : "/activate", keep ? { object_id: objectId, keep } : { object_id: objectId }),
    // a suggested play (its taps, then its cast), applied in one request
    play: (plan) => M.active() ? call("POST", "/m/play" + M.qs(), { plan }) : call("POST", "/play", { plan }),
    // `stops`, when given, is the player's stops code (the play screen's strip).
    autoPass: (level, stops) => M.active()
      ? call("POST", "/m/autopass" + M.qs(), stops ? { level, stops } : { level })
      : call("POST", "/autopass", stops ? { level, stops } : { level }),
    passUntil: (until) => M.active()
      ? call("POST", "/m/pass-until" + M.qs(), { until })
      : call("POST", "/pass-until", { until }),
    warmArt: (names) => call("POST", "/art/warm", { names }),
    warmAll: () => call("POST", "/art/warm-all"),
    warmStatus: () => call("GET", "/art/warm-status"),
    bottom: (ids) => M.active() ? call("POST", "/m/bottom" + M.qs(), { ids }) : call("POST", "/bottom", { ids }),
    suggest: (deep) => M.active()
      ? call("GET", "/m/suggest" + M.qs() + (deep ? "&deep=true" : ""))
      : call("GET", "/suggest" + (deep ? "?deep=true" : "")),
    newGame: (body) => call("POST", "/new", body || {}),
    // networked lobby (host / join / poll / leave)
    lobbyCreate: (body) => call("POST", "/lobby/create", body),
    lobbyJoin: (body) => call("POST", "/lobby/join", body),
    lobbyInfo: (code) => call("GET", "/lobby/info?code=" + encodeURIComponent(code)),
    matchLeave: () => call("POST", "/m/leave" + M.qs()),
    // "This seat is still here": all a seat with no socket has to say while
    // its player thinks. It reads and changes nothing in the game.
    matchAlive: () => call("GET", "/m/alive" + M.qs()),
    // catalog / deckbuilder
    search: (query) => call("POST", "/search", query),
    formats: () => call("GET", "/formats"),
    import: (text) => call("POST", "/import", { text }),
    // A deck as the text `import` reads back with the same name and cards.
    // Every page's export is this: the server is the one writer of deck text.
    // `main` and `side` are entries `{ count, info }`, as the deck store keeps;
    // a card goes by the name it was kept with.
    exportText: async (name, main, side) => {
      const pairs = (entries) => (entries || []).map((e) => [e.info ? e.info.name : String(e.id), e.count]);
      return (await call("POST", "/export", { name: name || "", main: pairs(main), sideboard: pairs(side) })).text;
    },
    legality: (body) => call("POST", "/legality", body),
    sampleDeck: () => call("GET", "/sample-deck"),
    // The deck library: its lists (group, q, colors, all, offset, limit), one
    // in full, and one that is ready to play, of a group or of any.
    library: (query) => {
      const qs = new URLSearchParams();
      // The lists in no folder are the group with the empty name.
      for (const [k, v] of Object.entries(query || {})) if (v != null && v !== false && (v !== "" || k === "group")) qs.set(k, v);
      return call("GET", "/library/store" + (qs.size ? "?" + qs : ""));
    },
    libraryDeck: (id) => call("GET", "/library/store/deck?id=" + encodeURIComponent(id)),
    libraryRandom: (group) => call("GET", "/library/store/random" + (group == null ? "" : "?group=" + encodeURIComponent(group))),
    // What each kept game says of its two decks, and what one list entails.
    records: () => call("GET", "/records/store"),
    recordOdds: (key) => call("GET", "/records/store/deck?key=" + encodeURIComponent(key)),
    glossary: () => call("GET", "/glossary"),
    // The hub: derive a decklist's identity, and the named opponents.
    deckIdentity: (deck, name) => call("POST", "/deck-identity", { deck, name }),
    personalities: () => call("GET", "/personalities"),
  };

  /* ---- Decks: a versioned, lineage-aware deck store (localStorage) --------
     Shared by the deckbuilder, the Stage, and the My Decks page. Each deck has
     a stable id, a lineage (parent + relation: native|fork|variation), and a
     full version HISTORY — every save appends a commit you can diff/restore.
     Deck content is `[{info, count}]` per zone (full CardInfo, so any surface
     can render without a round-trip). One-time migration upgrades the old
     name-keyed map (and folds in arcana.identities overrides). */
  const DECKS_KEY = "arcana.decks";
  const genId = () =>
    (crypto.randomUUID && crypto.randomUUID()) ||
    (Date.now().toString(36) + Math.random().toString(36).slice(2));
  const nowTs = () => Date.now();

  /** The store last parsed for reading, and the text it was parsed from. */
  let read = { text: null, store: null };
  function storeText() {
    try { return localStorage.getItem(DECKS_KEY); } catch { return null; }
  }
  /** The store, for reading only: every reader is given the same one, parsed
      once for as long as its text stays the same. The text is looked at each
      time, so a change from another tab is seen. To change the store, take
      `storeToChange()`: a change made to this one would be read back without
      ever having been written. */
  function readStore() {
    const text = storeText();
    if (text !== null && text === read.text) return read.store;
    const store = parseStore(text);
    if (store) read = { text, store };
    return store || migrateStore(text);
  }
  /** A copy of the store that is the caller's own, to change and commit. */
  function storeToChange() {
    const text = storeText();
    return parseStore(text) || migrateStore(text);
  }
  /** The store in `text`, or null if there is none or it is of the old kind. */
  function parseStore(text) {
    try { const raw = JSON.parse(text || "{}"); return raw && raw.version === 2 ? raw : null; } catch { return null; }
  }
  function migrateStore(text) {
    let raw;
    try { raw = JSON.parse(text || "{}"); } catch { raw = {}; }
    // --- migrate the old `{ name: {main,side} }` (or `{name:[...]}`) map ---
    let overrides = {};
    try { overrides = JSON.parse(localStorage.getItem("arcana.identities") || "{}"); } catch {}
    const store = { version: 2, decks: {} };
    for (const [name, d] of Object.entries(raw || {})) {
      if (!d) continue;
      const main = Array.isArray(d) ? d : (d.main || []);
      const side = Array.isArray(d) ? [] : (d.side || d.sideboard || []);
      if (!Array.isArray(main)) continue;
      const id = genId(), vid = genId();
      store.decks[id] = {
        id, name: String(name), parent: null, relation: "native", created: nowTs(),
        identity: overrides[name] || null, head: vid,
        versions: [{ vid, ts: nowTs(), label: "imported", main, side }],
      };
    }
    writeStore(store);
    return store;
  }
  /** Whether the store was written. A browser refuses when its storage is
      full, and every version of every deck is kept with its cards in full,
      so a long history gets there. */
  function writeStore(store) {
    try { localStorage.setItem(DECKS_KEY, JSON.stringify(store)); return true; }
    catch { return false; }
  }
  let saidFull = null;
  /** Say that a change was not kept, once for the changes of one moment. */
  function sayNotKept() {
    if (saidFull) return;
    saidFull = Arcana.Dialog.alert("This browser has no room left for decks, so that change was not kept. Delete a deck you don't need, then try again.",
      { title: "Not saved" }).finally(() => { saidFull = null; });
  }
  /** Persist a MUTATION: bump the sync revision, stamp the time, and schedule
      a server push. (Adopting a server copy uses plain writeStore — adopting
      must never claim a newer revision than what it adopted.) False, and
      said to the player, if the browser did not keep it: nothing is pushed
      then, since the store that would be read back is the one before. */
  function commit(store) {
    store.rev = (store.rev || 0) + 1;
    store.updated = nowTs();
    if (!writeStore(store)) { sayNotKept(); return false; }
    scheduleSync();
    return true;
  }
  function headVersion(deck) {
    return (deck && deck.versions.find((v) => v.vid === deck.head)) ||
           (deck && deck.versions[deck.versions.length - 1]) || null;
  }
  // Normalize content to ids+counts (drops the CardInfo) — for the engine/Stage.
  function toIds(content) {
    const out = [];
    for (const e of content || []) {
      const id = e.info ? e.info.id : e.id;
      for (let i = 0; i < (e.count || 0); i++) out.push(id);
    }
    return out;
  }

  const Decks = {
    KEY: DECKS_KEY,
    all() { return readStore().decks; },
    list() { return Object.values(readStore().decks); },
    get(id) { return readStore().decks[id] || null; },
    /** Head version's `{ main, side }` content (full-info entries). */
    content(id) {
      const v = headVersion(this.get(id));
      return v ? { main: v.main || [], side: v.side || [] } : { main: [], side: [] };
    },
    /** Head content as engine ids `{ main:[id…], side:[id…] }`. */
    ids(id) { const c = this.content(id); return { main: toIds(c.main), side: toIds(c.side) }; },
    create(name, main, side, relation, parent) {
      const store = storeToChange();
      const id = genId(), vid = genId();
      store.decks[id] = {
        id, name: name || "New deck", parent: parent || null,
        relation: relation || "native", created: nowTs(), identity: null, head: vid,
        versions: [{ vid, ts: nowTs(), label: "created", main: main || [], side: side || [] }],
      };
      return commit(store) ? id : null;
    },
    /** Append a new version (a commit) and make it head. */
    save(id, main, side, label) {
      const store = storeToChange();
      const d = store.decks[id];
      if (!d) return null;
      const vid = genId();
      d.versions.push({ vid, ts: nowTs(), label: label || "edit", main: main || [], side: side || [] });
      d.head = vid;
      return commit(store) ? vid : null;
    },
    rename(id, name) {
      const store = storeToChange(); const d = store.decks[id];
      if (!d) return false;
      d.name = name;
      return commit(store);
    },
    setIdentity(id, identity) {
      const store = storeToChange(); const d = store.decks[id];
      if (!d) return false;
      d.identity = identity;
      return commit(store);
    },
    /** Fork (new line) / vary (clustered tweak): a child copying the head. */
    fork(id, name, relation) {
      const c = this.content(id);
      const src = this.get(id);
      const nm = name || ((src ? src.name : "Deck") + (relation === "variation" ? " (var)" : " (fork)"));
      return this.create(nm, c.main, c.side, relation || "fork", id);
    },
    /** Independent copy with NO lineage. */
    duplicate(id, name) {
      const c = this.content(id);
      const src = this.get(id);
      return this.create(name || ((src ? src.name : "Deck") + " copy"), c.main, c.side, "native", null);
    },
    remove(id) {
      const store = storeToChange();
      // Re-parent children to this deck's parent so a family isn't orphaned.
      const gone = store.decks[id];
      if (!gone) return;
      for (const d of Object.values(store.decks)) if (d.parent === id) d.parent = gone.parent;
      delete store.decks[id];
      return commit(store);
    },
    history(id) { const d = this.get(id); return d ? d.versions.slice() : []; },
    /** Restore an old version by appending a copy of it as the new head. */
    restore(id, vid) {
      const d = this.get(id);
      const v = d && d.versions.find((x) => x.vid === vid);
      if (!v) return null;
      return this.save(id, v.main, v.side, "restore");
    },
    /** A deck plus all its descendants (for family grouping on the page). */
    family(id) {
      const all = this.all(); const out = [];
      const walk = (pid) => { for (const d of Object.values(all)) if (d.parent === pid) { out.push(d); walk(d.id); } };
      const root = all[id]; if (root) { out.push(root); walk(id); }
      return out;
    },
    /** Delta from content A to content B (per the card id), for compare views. */
    diff(aContent, bContent) {
      const idx = (c) => { const m = new Map(); for (const e of c || []) { const id = e.info ? e.info.id : e.id; m.set(id, { info: e.info, count: (m.get(id)?.count || 0) + e.count }); } return m; };
      const A = idx(aContent), B = idx(bContent);
      const added = [], removed = [], changed = [];
      for (const [id, b] of B) { const a = A.get(id);
        if (!a) added.push({ info: b.info, count: b.count });
        else if (a.count !== b.count) changed.push({ info: b.info, from: a.count, to: b.count }); }
      for (const [id, a] of A) if (!B.has(id)) removed.push({ info: a.info, count: a.count });
      return { added, removed, changed };
    },
  };
  Arcana.Decks = Decks;

  /* ---- What an import found ----------------------------------------------
     `/import` answers with the cards the catalog has, the names it lacks,
     those of the sideboard apart, and the lines it could not read. This says
     so in words: `lines` to show, `found` and `missing` main-deck copies,
     `skipped` lines. */
  Arcana.importReport = function (d) {
    const total = (entries) => (entries || []).reduce((n, e) => n + e.count, 0);
    const side = new Map(d.unresolved_sideboard || []);
    const main = [], sb = [];
    let missing = 0;
    for (const [name, n] of d.unresolved || []) {
      const inSide = side.get(name) || 0;
      if (n > inSide) { main.push((n - inSide) + " " + name); missing += n - inSide; }
      if (inSide) sb.push(inSide + " " + name);
    }
    const found = total(d.main), foundSide = total(d.sideboard), lines = [];
    if (!found && !missing) lines.push("No cards were found in that text.");
    else if (!missing) lines.push("All " + found + " main-deck cards found" + (foundSide ? ", and " + foundSide + " in the sideboard." : "."));
    else lines.push(found + " of " + (found + missing) + " main-deck cards found. Arcana doesn't have these yet: " + main.join(", ") + ".");
    if (sb.length) lines.push("Not found, from the sideboard: " + sb.join(", ") + ".");
    const skipped = (d.skipped || []).length;
    if (skipped) lines.push((skipped === 1 ? "One line was not read: " : skipped + " lines were not read: ") + d.skipped.join(" | "));
    return { lines, found, missing, missingSide: sb.length, skipped };
  };

  /* ---- Deck sync (server mirror) ------------------------------------------
     The whole store round-trips to `/decks/store?profile=<id>` so decks roam
     across browsers/devices and survive a cleared profile. localStorage stays
     the fast cache + offline fallback. The envelope's `rev` (bumped on every
     local mutation) is the conflict guard: the server refuses a stale push
     with a 409 carrying its newer copy, which we adopt (last-write-wins — no
     merge). `arcana-decks-synced` fires after adopting a server copy so open
     pages can re-render; `Decks.ready` resolves after the initial pull. A
     failed sync is logged and fires `arcana-decks-sync-error` (detail:
     {status, message}) instead of failing silently.

     The sync id lives under `arcana.profile` and must pass the server's
     check (8-64 of [A-Za-z0-9-]); the Stage's player name lives under
     `arcana.playerName`. The Stage once wrote {"name":…} over the id, so a
     browser holding that shape has lost its id and orphaned whatever the
     server stored under it: it keeps the name and starts a new id. */
  const PROFILE_KEY = "arcana.profile";
  const NAME_KEY = "arcana.playerName";
  const PROFILE_ID_RE = /^[A-Za-z0-9-]{8,64}$/;
  function profileId() {
    let p = null;
    try { p = localStorage.getItem(PROFILE_KEY); } catch {}
    if (p && !PROFILE_ID_RE.test(p)) {
      let legacyName = "";
      try { legacyName = JSON.parse(p).name || ""; } catch {}
      try {
        if (legacyName && !localStorage.getItem(NAME_KEY)) localStorage.setItem(NAME_KEY, legacyName);
      } catch {}
      console.warn("arcana: the deck-sync profile id was overwritten (" + p + "); " +
        "the old id is lost and any decks the server stored under it are orphaned. " +
        "Starting a new id; this browser's decks will sync under it.");
      p = null;
    }
    if (!p) { p = genId(); try { localStorage.setItem(PROFILE_KEY, p); } catch {} }
    return p;
  }
  function playerName() {
    profileId(); // rescue a name left under the id key first
    try { return localStorage.getItem(NAME_KEY) || ""; } catch { return ""; }
  }
  function setPlayerName(name) {
    try { localStorage.setItem(NAME_KEY, name); } catch {}
  }
  Arcana.Profile = { id: profileId, name: playerName, setName: setPlayerName };
  let syncOff = false;    // server said 503 (sync disabled) — stop trying
  let syncTimer = null;
  const syncUrl = () => "/decks/store?profile=" + encodeURIComponent(profileId());

  function adoptServer(text) {
    try {
      const server = JSON.parse(text);
      const local = readStore();
      if ((server.rev || 0) > (local.rev || 0)) {
        if (!writeStore(server)) { sayNotKept(); return false; }
        window.dispatchEvent(new Event("arcana-decks-synced"));
        return true;
      }
    } catch {}
    return false;
  }
  async function pushStore() {
    if (syncOff) return;
    try {
      const r = await fetch(syncUrl(), {
        method: "PUT",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(readStore()),
      });
      if (r.status === 503) syncOff = true;
      else if (r.status === 409) adoptServer(await r.text());
      else if (!r.ok) await syncFailed("PUT", r);
    } catch {}
  }
  /** A refused sync is the server telling us something (a bad profile id,
      an oversized store): say so rather than dropping it. */
  async function syncFailed(method, r) {
    let message = "";
    try { message = (await r.text()).trim(); } catch {}
    console.error("arcana: deck sync " + method + " refused: HTTP " + r.status +
      (message ? " — " + message : ""));
    window.dispatchEvent(new CustomEvent("arcana-decks-sync-error",
      { detail: { status: r.status, message } }));
  }
  function scheduleSync() {
    if (syncOff) return;
    clearTimeout(syncTimer);
    syncTimer = setTimeout(pushStore, 800);
  }
  async function pullStore() {
    try {
      const r = await fetch(syncUrl());
      if (r.status === 503) { syncOff = true; return; }
      if (r.status === 204) {
        // Fresh server profile: seed it with whatever we have locally.
        if (Object.keys(readStore().decks).length) pushStore();
        return;
      }
      if (!r.ok) { await syncFailed("GET", r); return; }
      if (!adoptServer(await r.text())) {
        // Local is as new or newer (e.g. edits made while the server was
        // down) — reconcile by pushing.
        pushStore();
      }
    } catch {}
  }
  /** Resolves once the initial pull settles (never rejects). Pages that render
      deck lists await this so a newer server copy lands before first paint. */
  Decks.ready = pullStore();

  /* ---- Full screen -------------------------------------------------------- */
  // A browser leaves full screen when it loads another page, and only a click
  // or a key may enter it. So a game that should start in full screen opens
  // inside the page that started it, in a frame over everything, and the pages
  // in and around the frame share the outermost one's full screen and address.
  const FULL_KEY = "arcana.fullscreen";
  const outer = (() => { try { return window.top.document ? window.top : window; } catch (e) { return window; } })();
  const framed = outer !== window;
  if (framed) { const b = document.createElement("base"); b.target = "_top"; document.head.appendChild(b); }
  Arcana.Full = {
    possible: () => !!outer.document.fullscreenEnabled,
    on: () => !!outer.document.fullscreenElement,
    /** Whether games should start in full screen. */
    wanted() { try { return this.possible() && localStorage.getItem(FULL_KEY) === "1"; } catch (e) { return false; } },
    want(yes) { try { localStorage.setItem(FULL_KEY, yes ? "1" : "0"); } catch (e) { /* not kept */ } },
    async enter() {
      if (this.on()) return;
      await outer.document.documentElement.requestFullscreen();
      // Where the browser allows it (Chrome), Escape keeps closing menus and
      // has to be held to leave full screen.
      try { await outer.navigator.keyboard.lock(["Escape"]); } catch (e) { /* Escape leaves */ }
    },
    async exit() { if (this.on()) await outer.document.exitFullscreen(); },
    toggle() { return this.on() ? this.exit() : this.enter(); },
    onchange(f) { outer.document.addEventListener("fullscreenchange", () => f(this.on())); },
    /** Open a page as a link would, from inside a frame too. */
    go(url) { outer.location.href = url; },
    /** Open a page without leaving full screen, if that is where we are. */
    open(url) {
      if (!this.on() || framed) return this.go(url);
      const frame = document.createElement("iframe");
      frame.src = url; frame.title = "The game"; frame.allow = "fullscreen";
      frame.style.cssText = "position:fixed;inset:0;width:100%;height:100%;border:0;z-index:1000;background:var(--bg)";
      frame.onload = () => { document.title = frame.contentDocument.title; frame.contentWindow.focus(); };
      document.body.appendChild(frame);
      document.body.style.overflow = "hidden";
      history.pushState({ framed: true }, "", url);
      addEventListener("popstate", () => location.reload(), { once: true });
    },
  };

  /* ---- Top bar ----------------------------------------------------------- */
  // One bar on every page, built here: the wordmark, which is the way to the
  // hub, and the page's label (`data-label` on its <header class="topbar">),
  // the one link set, then the page's own tools (whatever the header held, in
  // order), a small Play, then the theme switcher. A page writes only its
  // tools. The hub lists the places itself (`data-links="none"`), and neither
  // it nor the table offers Play.
  const NAV = [["/games", "Games"], ["/analysis", "Analysis"], ["/decks", "Decks"], ["/deck", "Deckbuilder"]];
  Arcana.NAV = NAV.map((link) => link.slice());

  Arcana.mountTopbar = function (header) {
    header = header || document.querySelector("header.topbar");
    if (!header || header.dataset.mounted) return header;
    header.dataset.mounted = "1";
    const tools = Array.from(header.childNodes);
    const here = location.pathname.replace(/\/+$/, "") || "/";
    const wordmark = document.createElement("a");
    wordmark.className = "wordmark";
    wordmark.href = "/";
    wordmark.innerHTML = "Arc<b>ana</b>";
    if (here === "/") wordmark.setAttribute("aria-current", "page");
    const lead = [wordmark];
    if (header.dataset.label) {
      const sub = document.createElement("span");
      sub.className = "sub";
      sub.textContent = header.dataset.label;
      lead.push(sub);
    }
    const nav = document.createElement("nav");
    nav.className = "topnav";
    nav.setAttribute("aria-label", "Pages");
    for (const [href, text] of header.dataset.links === "none" ? [] : NAV) {
      const a = document.createElement("a");
      a.href = href;
      a.textContent = text;
      if (href === here) a.setAttribute("aria-current", "page");
      nav.appendChild(a);
    }
    const slot = document.createElement("span");
    slot.className = "theme-slot";
    if (here !== "/" && here !== "/duel") {
      const play = document.createElement("a");
      play.className = "btn sm to-play";
      play.href = "/";
      play.textContent = "Play";
      tools.push(play);
    }
    header.replaceChildren(...lead, nav, ...tools, slot);
    Arcana.mountThemeSwitcher(slot);
    return header;
  };
  // app.js loads at the end of each page's <body>, after its header: build the
  // bar now, before the page's own script runs.
  if (document.querySelector("header.topbar")) Arcana.mountTopbar();
  else document.addEventListener("DOMContentLoaded", () => Arcana.mountTopbar());

  /* ---- Dialog ------------------------------------------------------------ */
  // In place of window.confirm, prompt and alert: a modal on the shared .modal
  // shell with role="alertdialog". Focus moves to its field or its accept
  // button and stays inside (Tab cycles); Escape or a click on the backdrop
  // cancels; Enter in the field accepts, and Enter or Space on a button
  // presses it; focus returns where it was. While one is open no other key
  // handler sees a keystroke (the play screen's keys listen on document).
  // Each call returns a Promise; requests made together are shown one at a
  // time, in order.
  let dialogs = 0;  // numbers each dialog's element ids
  // One dialog at a time: a request made while another is open waits its turn
  // and is shown, with focus, once the one before it has its answer.
  let dialogQueue = Promise.resolve();
  function openDialog(options) {
    const shown = dialogQueue.then(() => showDialog(options));
    dialogQueue = shown.then(() => undefined, () => undefined);
    return shown;
  }
  function showDialog({ title, message, value, okText, cancelText, danger }) {
    return new Promise((resolve) => {
      const before = document.activeElement;
      const backdrop = document.createElement("div");
      backdrop.className = "modal dialog-backdrop";
      const card = document.createElement("div");
      card.className = "modal-card dialog";
      card.setAttribute("role", "alertdialog");
      card.setAttribute("aria-modal", "true");
      const id = "dialog-" + (++dialogs) + "-" + Date.now().toString(36);
      if (title) {
        const h = document.createElement("h2");
        h.className = "dialog-title";
        h.id = id + "-title";
        h.textContent = title;
        card.appendChild(h);
        card.setAttribute("aria-labelledby", h.id);
      }
      const text = document.createElement("p");
      text.className = "dialog-message";
      text.id = id + "-message";
      text.textContent = message;
      card.appendChild(text);
      card.setAttribute("aria-describedby", text.id);
      if (!title) card.setAttribute("aria-labelledby", text.id);
      let field = null;
      if (value !== undefined) {
        field = document.createElement("input");
        field.type = "text";
        field.className = "dialog-input";
        field.value = value;
        field.setAttribute("aria-labelledby", text.id);
        card.appendChild(field);
      }
      const foot = document.createElement("div");
      foot.className = "modal-foot";
      let cancel = null;
      if (cancelText) {
        cancel = document.createElement("button");
        cancel.type = "button";
        cancel.className = "ghost";
        cancel.textContent = cancelText;
        foot.appendChild(cancel);
      }
      const ok = document.createElement("button");
      ok.type = "button";
      ok.className = danger ? "danger" : "primary";
      ok.textContent = okText;
      foot.appendChild(ok);
      card.appendChild(foot);
      backdrop.appendChild(card);

      let settled = false;
      const finish = (result) => {
        if (settled) return;
        settled = true;
        document.removeEventListener("keydown", onKey, true);
        backdrop.remove();
        if (before && typeof before.focus === "function" && document.contains(before)) before.focus();
        resolve(result);
      };
      const accept = () => finish(field ? field.value : true);
      const decline = () => finish(field ? null : false);
      ok.onclick = accept;
      if (cancel) cancel.onclick = decline;
      backdrop.addEventListener("mousedown", (e) => { if (e.target === backdrop) decline(); });
      function onKey(e) {
        e.stopPropagation();
        if (e.key === "Escape") {
          e.preventDefault();
          decline();
        } else if (e.key === "Enter" && e.target === field) {
          e.preventDefault();
          accept();
        } else if (e.key === "Tab") {
          const stops = Array.from(card.querySelectorAll("input, button"));
          const at = stops.indexOf(document.activeElement);
          const next = at < 0 ? 0 : (at + (e.shiftKey ? -1 : 1) + stops.length) % stops.length;
          e.preventDefault();
          stops[next].focus();
        }
      }
      document.addEventListener("keydown", onKey, true);
      document.body.appendChild(backdrop);
      if (field) { field.focus(); field.select(); } else ok.focus();
    });
  }
  Arcana.Dialog = {
    /** Resolves true on accept, false on cancel. `o`: { title, ok, cancel, danger }. */
    confirm(message, o = {}) {
      return openDialog({ title: o.title, message, okText: o.ok || "OK",
                          cancelText: o.cancel || "Cancel", danger: !!o.danger });
    },
    /** Resolves the entered text on accept, null on cancel. */
    prompt(message, value = "", o = {}) {
      return openDialog({ title: o.title, message, value: String(value), okText: o.ok || "OK",
                          cancelText: o.cancel || "Cancel" });
    },
    /** Resolves once dismissed. */
    alert(message, o = {}) {
      return openDialog({ title: o.title, message, okText: o.ok || "OK" }).then(() => undefined);
    },
    /** Whether a dialog is open. */
    isOpen() { return document.querySelector(".dialog-backdrop") !== null; },
  };

  window.Arcana = Arcana;
})();
