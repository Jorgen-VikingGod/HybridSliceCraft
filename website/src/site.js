/* HybridSlicer website: theme, menus, screenshot tabs, the interactive plate,
   live release data from GitHub and the manual's search. No dependencies. */
(function () {
  "use strict";
  var root = document.documentElement;
  var $ = function (s, el) { return (el || document).querySelector(s); };
  var $$ = function (s, el) { return Array.prototype.slice.call((el || document).querySelectorAll(s)); };
  var store = {
    get: function (k) { try { return localStorage.getItem(k); } catch (e) { return null; } },
    set: function (k, v) { try { localStorage.setItem(k, v); } catch (e) {} }
  };

  /* ---------- light / dark, following the system like the app does ---------- */
  var media = window.matchMedia ? window.matchMedia("(prefers-color-scheme: dark)") : null;
  function applyTheme(t) { root.setAttribute("data-theme", t); }
  function toggleTheme() {
    var next = root.getAttribute("data-theme") === "dark" ? "light" : "dark";
    store.set("theme", next);
    applyTheme(next);
  }
  if (media && media.addEventListener) {
    media.addEventListener("change", function (e) { if (!store.get("theme")) applyTheme(e.matches ? "dark" : "light"); });
  }
  $$("[data-theme-toggle]").forEach(function (b) { b.addEventListener("click", toggleTheme); });

  /* ---------- language ---------- */
  $$("[data-lang-link]").forEach(function (a) {
    a.addEventListener("click", function () { store.set("lang", a.getAttribute("data-lang-link")); });
  });
  var langToggle = $(".lang-toggle"), langMenu = $(".lang-menu");
  if (langToggle && langMenu) {
    var openLang = function () { langMenu.hidden = false; langToggle.setAttribute("aria-expanded", "true"); };
    var closeLang = function () { langMenu.hidden = true; langToggle.setAttribute("aria-expanded", "false"); };
    langToggle.addEventListener("click", function (e) { e.stopPropagation(); langMenu.hidden ? openLang() : closeLang(); });
    document.addEventListener("click", function (e) { if (!langMenu.hidden && !langMenu.contains(e.target)) closeLang(); });
    document.addEventListener("keydown", function (e) { if (e.key === "Escape" && !langMenu.hidden) { closeLang(); langToggle.focus(); } });
  }

  /* ---------- phone menu ---------- */
  var menu = $(".mobile-menu"), menuBtn = $(".menu-btn"), closeBtn = $(".close-btn");
  if (menu && menuBtn) {
    var openMenu = function () { menu.classList.add("active"); menu.setAttribute("aria-hidden", "false"); menuBtn.setAttribute("aria-expanded", "true"); document.body.classList.add("menu-open"); if (closeBtn) closeBtn.focus(); };
    var closeMenu = function () { menu.classList.remove("active"); menu.setAttribute("aria-hidden", "true"); menuBtn.setAttribute("aria-expanded", "false"); document.body.classList.remove("menu-open"); };
    menuBtn.addEventListener("click", openMenu);
    if (closeBtn) closeBtn.addEventListener("click", function () { closeMenu(); menuBtn.focus(); });
    $$("a", menu).forEach(function (a) { a.addEventListener("click", closeMenu); });
    document.addEventListener("keydown", function (e) { if (e.key === "Escape" && menu.classList.contains("active")) { closeMenu(); menuBtn.focus(); } });
    window.addEventListener("resize", function () { if (window.innerWidth > 880) closeMenu(); });
  }

  /* ---------- screenshot tabs ---------- */
  var screens = $("[data-screens]");
  if (screens) {
    var tabs = $$(".screen-tab", screens), imgs = $$(".screen-img", screens);
    var title = $("[data-screen-title]", screens), count = $("[data-screen-count]", screens), caption = $("[data-screen-caption]", screens);
    var current = 0, userTouched = false, timer = null;
    var select = function (i, focus) {
      current = (i + tabs.length) % tabs.length;
      tabs.forEach(function (t, k) {
        var on = k === current;
        t.setAttribute("aria-selected", on ? "true" : "false");
        t.tabIndex = on ? 0 : -1;
        imgs[k].classList.toggle("is-active", on);
      });
      var t = tabs[current];
      title.textContent = t.getAttribute("data-frame-title");
      caption.textContent = t.getAttribute("data-caption");
      count.textContent = ("0" + (current + 1)).slice(-2) + " / " + ("0" + tabs.length).slice(-2);
      if (focus) t.focus();
      if (window.innerWidth <= 860) {
        var strip = t.parentNode;
        strip.scrollTo({ left: t.offsetLeft - (strip.clientWidth - t.offsetWidth) / 2, behavior: "smooth" });
      }
    };
    tabs.forEach(function (t, k) {
      t.addEventListener("click", function () { userTouched = true; select(k); });
      t.addEventListener("keydown", function (e) {
        var d = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 }[e.key];
        if (d) { e.preventDefault(); userTouched = true; select(current + d, true); }
        if (e.key === "Home") { e.preventDefault(); select(0, true); }
        if (e.key === "End") { e.preventDefault(); select(tabs.length - 1, true); }
      });
    });
    var reduce = window.matchMedia && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    if (!reduce && "IntersectionObserver" in window) {
      new IntersectionObserver(function (entries) {
        entries.forEach(function (en) {
          clearInterval(timer);
          if (en.isIntersecting) timer = setInterval(function () { if (!userTouched && !document.hidden) select(current + 1); }, 7000);
        });
      }, { threshold: 0.3 }).observe(screens);
    }
  }

  /* ---------- the plate: arrange, slice and scrub through layers ---------- */
  var stage = $("[data-plate]");
  if (stage) initPlate(stage);

  function initPlate(stage) {
    var S = JSON.parse($("#plate-strings").textContent);
    var viewport = $(".plate-viewport", stage), world = $(".plate-world", stage), scan = $(".plate-scan", stage);
    var panel = $(".plate-panel");
    var status = $("[data-plate-status]", panel), sliceBtn = $("[data-plate-slice]", panel), sliceLabel = $("[data-plate-slice-label]", panel);
    var arrangeBtn = $("[data-plate-arrange]", panel), progressRow = $("[data-plate-progress]", panel), progressFill = $(".plate-progress__fill", panel), progressVal = $("[data-plate-progress-val]", panel);
    var scrubRow = $("[data-plate-scrub]", panel), range = $(".plate-range", panel), layerVal = $("[data-plate-layer]", panel), zVal = $("[data-plate-z]", panel), playBtn = $("[data-plate-play]", panel), playLabel = $("[data-plate-play-label]", panel);
    var modeBtns = $$(".mode-switch button", panel), plateLabel = $(".plate-label", stage);

    var STEP = 6;           // plate units between two drawn layers
    var LAYER_MM = 0.2;     // what one drawn layer stands for, for the readout
    var objects = [
      { shape: "dome", r: 78, h: 96, color: "#2cbeb2", pos: [[-120, -70], [110, 90], [-60, 120]] },
      { shape: "box", r: 52, h: 120, color: "#f08a3c", pos: [[110, -100], [-120, -110], [130, 20]] },
      { shape: "vase", r: 48, h: 132, color: "#9aa57f", pos: [[-10, 120], [20, -40], [-150, 40]] },
      { shape: "tower", r: 20, h: 132, color: "#c9ced8", pos: [[170, 160], [-180, 170], [180, -170]] }
    ];
    var arrangement = 0, mode = "filament", state = "prepare", maxLayer = 0, u = 1;
    var rotZ = -28, rotX = 62;

    function radiusAt(o, z) {
      var t = z / o.h;
      if (o.shape === "dome") return Math.max(8, o.r * Math.sqrt(Math.max(0, 1 - t * t)));
      if (o.shape === "vase") return o.r * (0.78 + 0.26 * Math.sin(t * Math.PI * 1.35 + 0.3));
      return o.r;
    }
    function colourFor(o, z, H) {
      if (state === "preview") {
        var t = z / H, stops = [[0, [43, 95, 158]], [0.4, [44, 190, 178]], [0.75, [232, 186, 74]], [1, [240, 138, 60]]];
        for (var i = 1; i < stops.length; i++) {
          if (t <= stops[i][0]) {
            var a = stops[i - 1], b = stops[i], k = (t - a[0]) / (b[0] - a[0]);
            return "rgb(" + [0, 1, 2].map(function (c) { return Math.round(a[1][c] + (b[1][c] - a[1][c]) * k); }).join(",") + ")";
          }
        }
      }
      if (mode === "resin") return o.shape === "tower" ? "rgba(201,206,216,.35)" : "rgba(60,200,188,.55)";
      return o.color;
    }

    // Build every object as a stack of layers.
    objects.forEach(function (o, idx) {
      var el = document.createElement("div");
      el.className = "plate-obj";
      el.setAttribute("data-obj", idx);
      var shadow = document.createElement("div"); shadow.className = "plate-shadow"; el.appendChild(shadow);
      var ring = document.createElement("div"); ring.className = "plate-ring"; el.appendChild(ring);
      o.layers = [];
      for (var z = 0; z <= o.h; z += STEP) {
        var l = document.createElement("div");
        l.className = "plate-layer";
        l._z = z;
        el.appendChild(l);
        o.layers.push(l);
      }
      o.el = el;
      world.appendChild(el);
    });
    maxLayer = Math.max.apply(null, objects.map(function (o) { return o.layers.length; }));

    function layout() {
      var w = stage.clientWidth, h = stage.clientHeight;
      u = Math.max(0.42, Math.min(0.92, w < 700 ? w / 600 : w / 720, w < 700 ? h / 330 : h / 500));
      world.style.setProperty("--u", u + "px");
      world.style.transform = "rotateX(" + rotX + "deg) rotateZ(" + rotZ + "deg)";
      objects.forEach(function (o) {
        var p = o.pos[arrangement];
        o.el.style.transform = "translate3d(" + p[0] * u + "px," + p[1] * u + "px,0)";
        var sh = o.el.children[0], ring = o.el.children[1], d = (o.r * 2 + 26) * u;
        sh.style.width = sh.style.height = d + "px";
        ring.style.width = ring.style.height = (o.r * 2 + 18) * u + "px";
        o.layers.forEach(function (l) {
          var r = radiusAt(o, l._z) * u, size = 2 * r;
          l.style.width = size + "px"; l.style.height = size + "px";
          l.style.borderRadius = (o.shape === "box" || o.shape === "tower") ? 4 * u + "px" : "50%";
          l.style.transform = "translate(-50%,-50%) translateZ(" + l._z * u + "px)";
        });
      });
      paint();
    }
    function paint() {
      var H = Math.max.apply(null, objects.map(function (o) { return o.h; }));
      objects.forEach(function (o) {
        o.layers.forEach(function (l, i) {
          var c = colourFor(o, l._z, H);
          l.style.backgroundColor = c;
          var top = i === o.layers.length - 1;
          l.style.boxShadow = top ? "inset 0 0 0 " + Math.max(1, 1.5 * u) + "px rgba(255,255,255,.35)" : "inset 0 0 0 1px rgba(0,0,0,.28)";
        });
      });
    }
    function showLayers(n) {
      objects.forEach(function (o) { o.layers.forEach(function (l, i) { l.classList.toggle("is-hidden", i >= n); }); });
      layerVal.textContent = n + " / " + maxLayer;
      zVal.textContent = (n * LAYER_MM).toFixed(2) + " mm";
      range.setAttribute("aria-valuetext", S.layer + " " + n + " / " + maxLayer);
    }
    function setStatus(text, done) { status.textContent = text; if (done) status.setAttribute("data-status", "done"); else status.removeAttribute("data-status"); }

    function toPrepare() {
      state = "prepare"; stopPlay();
      progressRow.hidden = true; scrubRow.hidden = true; scan.classList.remove("is-on");
      sliceBtn.classList.add("is-idle"); sliceLabel.textContent = S.slice; sliceBtn.removeAttribute("aria-disabled");
      setStatus(S.ready.replace("{n}", objects.length));
      showLayers(maxLayer); paint();
      stage.setAttribute("data-mode", "prepare");
    }
    var slicing = null;
    function slice() {
      if (state === "slicing") return;
      if (state === "preview") { toPrepare(); return; }
      state = "slicing"; stage.setAttribute("data-mode", "slicing");
      sliceBtn.classList.remove("is-idle"); sliceBtn.setAttribute("aria-disabled", "true");
      progressRow.hidden = false; scrubRow.hidden = true; scan.classList.add("is-on");
      setStatus(S.generating);
      var start = performance.now(), dur = 2300;
      cancelAnimationFrame(slicing);
      (function step(now) {
        var t = Math.min(1, (now - start) / dur), pct = Math.round(t * 100);
        progressFill.style.width = pct + "%"; progressVal.textContent = pct + "%";
        sliceLabel.textContent = S.slicing + " " + pct + "%";
        var H = 140 * u;
        scan.style.transform = "translate(-50%,-50%) translateZ(" + (t * H) + "px)";
        if (t < 1) slicing = requestAnimationFrame(step); else done();
      })(start);
    }
    function done() {
      state = "preview"; stage.setAttribute("data-mode", "preview");
      scan.classList.remove("is-on"); progressRow.hidden = true; scrubRow.hidden = false;
      sliceBtn.removeAttribute("aria-disabled"); sliceLabel.textContent = S.reslice;
      setStatus(S.complete, true);
      range.max = maxLayer; range.value = maxLayer;
      paint(); showLayers(maxLayer);
    }
    var playing = null;
    function stopPlay() { if (playing) { clearInterval(playing); playing = null; } playLabel.textContent = S.play; }
    function play() {
      if (playing) { stopPlay(); return; }
      var n = +range.value >= maxLayer ? 0 : +range.value;
      playLabel.textContent = S.pause;
      playing = setInterval(function () {
        n++; range.value = n; showLayers(n);
        if (n >= maxLayer) stopPlay();
      }, 90);
    }

    sliceBtn.addEventListener("click", slice);
    playBtn.addEventListener("click", play);
    range.addEventListener("input", function () { stopPlay(); showLayers(+range.value); });
    arrangeBtn.addEventListener("click", function () {
      arrangement = (arrangement + 1) % objects[0].pos.length; layout();
    });
    modeBtns.forEach(function (b) {
      b.addEventListener("click", function () {
        mode = b.getAttribute("data-mode");
        modeBtns.forEach(function (x) { x.setAttribute("aria-pressed", x === b ? "true" : "false"); });
        plateLabel.textContent = mode === "resin" ? S.plateResin : S.plateFilament;
        LAYER_MM = mode === "resin" ? 0.05 : 0.2;
        if (state === "preview") showLayers(+range.value);
        paint();
      });
    });
    // Pick an object (it gets a dashed ring, as in the app).
    world.addEventListener("click", function (e) {
      if (moved) return;
      var obj = e.target.closest && e.target.closest(".plate-obj");
      objects.forEach(function (o) { o.el.classList.toggle("is-picked", !!obj && o.el === obj && !o.el.classList.contains("is-picked")); });
    });

    // Drag to turn the plate.
    var dragging = false, moved = false, sx = 0, sy = 0, startZ = 0, startX = 0;
    viewport.addEventListener("pointerdown", function (e) {
      dragging = true; moved = false; sx = e.clientX; sy = e.clientY; startZ = rotZ; startX = rotX;
      viewport.setPointerCapture(e.pointerId);
    });
    viewport.addEventListener("pointermove", function (e) {
      if (!dragging) return;
      var dx = e.clientX - sx, dy = e.clientY - sy;
      if (Math.abs(dx) + Math.abs(dy) > 4) { moved = true; viewport.classList.add("is-dragging"); }
      rotZ = startZ - dx * 0.35;
      rotX = Math.max(40, Math.min(72, startX - dy * 0.2));
      world.style.transform = "rotateX(" + rotX + "deg) rotateZ(" + rotZ + "deg)";
    });
    var end = function () { dragging = false; viewport.classList.remove("is-dragging"); setTimeout(function () { moved = false; }, 0); };
    viewport.addEventListener("pointerup", end);
    viewport.addEventListener("pointercancel", end);

    window.addEventListener("resize", layout);
    layout(); toPrepare();
  }

  /* ---------- live data from GitHub (version, stars, direct downloads) ---------- */
  var ghNodes = $$("[data-gh]"), tiles = $$("[data-asset]");
  if (ghNodes.length || tiles.length) {
    var REPO = "Jorgen-VikingGod/HybridSlicer";
    var cached = null;
    try { cached = JSON.parse(sessionStorage.getItem("gh-data") || "null"); } catch (e) {}
    var apply = function (d) {
      if (!d) return;
      ghNodes.forEach(function (n) {
        var k = n.getAttribute("data-gh");
        if (d[k] != null && d[k] !== "") n.textContent = k === "stars" ? Number(d[k]).toLocaleString("en-US") + " ★" : (k === "forks" ? Number(d[k]).toLocaleString("en-US") : d[k]);
      });
      tiles.forEach(function (t) {
        var re = new RegExp(t.getAttribute("data-asset"), "i");
        var hit = (d.assets || []).filter(function (a) { return re.test(a.name); })[0];
        if (hit) t.href = hit.url;
      });
    };
    if (cached) apply(cached);
    else if (window.fetch) {
      Promise.all([
        fetch("https://api.github.com/repos/" + REPO).then(function (r) { return r.ok ? r.json() : {}; }),
        fetch("https://api.github.com/repos/" + REPO + "/releases/latest").then(function (r) { return r.ok ? r.json() : {}; })
      ]).then(function (res) {
        var d = {
          stars: res[0].stargazers_count, forks: res[0].forks_count,
          version: res[1].tag_name || "",
          assets: (res[1].assets || []).map(function (a) { return { name: a.name, url: a.browser_download_url }; })
        };
        try { sessionStorage.setItem("gh-data", JSON.stringify(d)); } catch (e) {}
        apply(d);
      }).catch(function () {});
    }
  }

  /* ---------- manual: search, phone menu and the current section ---------- */
  var wikiNav = $(".wiki-nav");
  if (wikiNav) {
    var search = $(".wiki-search input"), links = $$("a", wikiNav);
    if (search) {
      search.addEventListener("input", function () {
        var q = search.value.trim().toLowerCase();
        links.forEach(function (a) {
          var li = a.parentNode;
          li.style.display = !q || a.textContent.toLowerCase().indexOf(q) > -1 || $$("a", li).some(function (x) { return x.textContent.toLowerCase().indexOf(q) > -1; }) ? "" : "none";
        });
        if (q && window.innerWidth <= 960) wikiNav.classList.add("is-open");
      });
      search.addEventListener("keydown", function (e) {
        if (e.key !== "Enter") return;
        var q = search.value.trim().toLowerCase();
        var hit = links.filter(function (a) { return a.textContent.toLowerCase().indexOf(q) > -1; })[0];
        if (hit) { location.hash = hit.getAttribute("href"); wikiNav.classList.remove("is-open"); }
        else {
          var heads = $$(".wiki-article p, .wiki-article li");
          var found = heads.filter(function (p) { return p.textContent.toLowerCase().indexOf(q) > -1; })[0];
          if (found) { found.classList.add("wiki-hl"); found.scrollIntoView({ block: "center" }); setTimeout(function () { found.classList.remove("wiki-hl"); }, 2500); }
        }
      });
    }
    var wm = $(".wiki-menu-btn");
    if (wm) wm.addEventListener("click", function () { wikiNav.classList.toggle("is-open"); });
    links.forEach(function (a) { a.addEventListener("click", function () { wikiNav.classList.remove("is-open"); }); });
    if ("IntersectionObserver" in window) {
      var byId = {};
      links.forEach(function (a) { byId[a.getAttribute("href").slice(1)] = a; });
      var io = new IntersectionObserver(function (entries) {
        entries.forEach(function (en) {
          if (en.isIntersecting && byId[en.target.id]) {
            links.forEach(function (a) { a.classList.remove("is-active"); });
            byId[en.target.id].classList.add("is-active");
          }
        });
      }, { rootMargin: "-50px 0px -70% 0px" });
      $$(".wiki-article h1[id], .wiki-article h2[id]").forEach(function (h) { io.observe(h); });
    }
  }
})();
