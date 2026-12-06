// Layout checker shared by the app visual check (ui/scripts/visual-check.ts, run on the live page) and the board tool
// (.superpowers/tools/vqa/vqa.sh, injected into a temp copy of a Design board). Writes its findings into a hidden
// pre with id vqa. Plain ES5 so it runs as injected text anywhere.
(function () {
  function run() {
    var out = [];
    var root =
      document.querySelector("[data-vqa-root]") ||
      document.querySelector("x-dc > :not(helmet)") ||
      document.body.firstElementChild;
    var R = root.getBoundingClientRect();
    function vis(el) {
      var cs = getComputedStyle(el),
        r = el.getBoundingClientRect();
      return cs.display !== "none" && cs.visibility !== "hidden" && r.width > 1 && r.height > 1; // 1px boxes are visually-hidden labels
    }
    function name(el) {
      var s = el.tagName.toLowerCase();
      if (el.id) s += "#" + el.id;
      if (el.classList.length) s += "." + [].slice.call(el.classList).join(".");
      var role = el.getAttribute("role");
      if (role) s += "[role=" + role + "]";
      var t = (el.getAttribute("aria-label") || el.textContent || "").replace(/\s+/g, " ").trim();
      if (t) s += ' "' + t.slice(0, 50) + '"';
      return s;
    }
    function add(kind, el, msg) {
      var hole = /\{\{/.test(el.textContent || "") ? " [hole]" : "";
      out.push(kind + ": " + name(el) + (msg ? " — " + msg : "") + hole);
    }
    function lines(rects) {
      var tops = [];
      [].forEach.call(rects, function (r) {
        if (r.width < 1) return;
        var mid = (r.top + r.bottom) / 2;
        if (
          !tops.some(function (t) {
            return Math.abs(t - mid) < r.height / 2;
          })
        )
          tops.push(mid);
      });
      return tops.length;
    }
    function textNodes(el) {
      var w = document.createTreeWalker(el, NodeFilter.SHOW_TEXT),
        n,
        a = [];
      while ((n = w.nextNode())) if (n.nodeValue.trim()) a.push(n);
      return a;
    }
    var all = [].slice.call(root.querySelectorAll("*")).filter(vis);

    // 1. Wrapped labels
    var labelSel = "button,[role=tab],[role=button],th,kbd,[class*=badge],[class*=chip],[class*=pill],[class*=tag]";
    var labels = all.filter(function (el) {
      if (el.matches(labelSel)) return true;
      // inline-styled badges/chips: inline-block/inline-flex, bordered or filled, short text, no element children with text blocks
      var cs = getComputedStyle(el);
      if (!/^inline-(block|flex)$/.test(cs.display)) return false;
      var t = el.textContent.trim();
      if (!t || t.length > 40) return false;
      var boxed =
        parseFloat(cs.borderTopWidth) > 0 ||
        (cs.backgroundColor !== "rgba(0, 0, 0, 0)" && cs.backgroundColor !== "transparent");
      return boxed && parseFloat(cs.paddingLeft) > 0;
    });
    labels.forEach(function (el) {
      if (el.closest("pre") || getComputedStyle(el).whiteSpace.indexOf("pre") === 0) return;
      var tn = textNodes(el);
      if (!tn.length) return;
      var wrappedNode = tn.some(function (n) {
        var r = document.createRange();
        r.selectNodeContents(n);
        return lines(r.getClientRects()) > 1;
      });
      var r = document.createRange();
      r.selectNodeContents(el);
      var hasBlocks = [].some.call(el.querySelectorAll("*"), function (c) {
        var d = getComputedStyle(c).display;
        return c.tagName === "BR" || d === "block" || d === "flex" || d === "grid";
      });
      var whole =
        !hasBlocks &&
        lines(
          tn
            .map(function (n) {
              var q = document.createRange();
              q.selectNodeContents(n);
              return [].slice.call(q.getClientRects());
            })
            .reduce(function (a, b) {
              return a.concat(b);
            }, []),
        ) > 1;
      if (wrappedNode || whole)
        add("WRAP", el, "label spans more than one line (" + Math.round(el.getBoundingClientRect().width) + "px wide)");
    });

    // 1b. Short text (<= 24 chars, e.g. a code, a count, "18 s") that breaks over lines anywhere
    all.forEach(function (el) {
      if (el.closest("pre,textarea") || labels.indexOf(el) >= 0) return;
      if (getComputedStyle(el).whiteSpace.indexOf("pre") === 0) return;
      [].forEach.call(el.childNodes, function (n) {
        if (n.nodeType !== 3) return;
        var t = n.nodeValue.trim();
        if (!t || t.length > 24 || !/\s/.test(t)) return;
        var r = document.createRange();
        r.selectNodeContents(n);
        if (lines(r.getClientRects()) > 1) add("WRAP", el, 'short text "' + t + '" breaks over lines');
      });
    });

    // 2. Overflow without ellipsis (overflow visible)
    all.forEach(function (el) {
      var hasText = [].some.call(el.childNodes, function (n) {
        return n.nodeType === 3 && n.nodeValue.trim();
      });
      if (!hasText) return;
      var cs = getComputedStyle(el);
      if (cs.display === "inline" || el.tagName === "PRE" || el.tagName === "TEXTAREA") return;
      if (cs.overflowX === "visible" && el.scrollWidth > el.clientWidth + 1 && el.clientWidth > 0)
        add("OVERFLOW", el, "text " + el.scrollWidth + "px in a " + el.clientWidth + "px box, no ellipsis");
    });

    // 3. Overlapping interactive elements: siblings, and any two in the same title bar (rects clipped by overflow ancestors)
    function clipRect(el) {
      var r = el.getBoundingClientRect(),
        x1 = r.left,
        y1 = r.top,
        x2 = r.right,
        y2 = r.bottom;
      for (var p = el.parentElement; p && p !== document.body; p = p.parentElement) {
        var cs = getComputedStyle(p),
          q = p.getBoundingClientRect();
        if (cs.overflowX !== "visible") {
          x1 = Math.max(x1, q.left);
          x2 = Math.min(x2, q.right);
        }
        if (cs.overflowY !== "visible") {
          y1 = Math.max(y1, q.top);
          y2 = Math.min(y2, q.bottom);
        }
      }
      return { left: x1, top: y1, right: x2, bottom: y2 };
    }
    var inter = all.filter(function (el) {
      return el.matches(
        'button,a[href],input,select,textarea,[role=tab],[role=button],[role=switch],[role=checkbox],[tabindex]:not([tabindex="-1"])',
      );
    });
    var groups = new Map();
    function put(k, el) {
      if (!groups.has(k)) groups.set(k, []);
      groups.get(k).push(el);
    }
    inter.forEach(function (el) {
      put(el.parentElement, el);
      var bar = el.closest(".ht-bar, .titlebar");
      if (bar) put(bar, el);
    });
    var seen = new Set();
    groups.forEach(function (els) {
      for (var i = 0; i < els.length; i++)
        for (var j = i + 1; j < els.length; j++) {
          if (els[i].contains(els[j]) || els[j].contains(els[i])) continue;
          var a = clipRect(els[i]),
            b = clipRect(els[j]);
          var w = Math.min(a.right, b.right) - Math.max(a.left, b.left),
            h = Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top);
          var key = name(els[i]) + "|" + name(els[j]);
          // an absolutely placed control fully inside a row control is the overlay pattern (row button + corner x), not a clash
          var A = els[i].getBoundingClientRect(),
            B = els[j].getBoundingClientRect();
          function inside(p, q) {
            return p.left >= q.left && p.right <= q.right && p.top >= q.top && p.bottom <= q.bottom;
          }
          if (
            (getComputedStyle(els[i]).position === "absolute" && inside(A, B)) ||
            (getComputedStyle(els[j]).position === "absolute" && inside(B, A))
          )
            continue;
          if (w > 1 && h > 1 && !seen.has(key)) {
            seen.add(key);
            add("OVERLAP", els[i], "overlaps " + name(els[j]) + " by " + Math.round(w) + "x" + Math.round(h) + "px");
          }
        }
    });

    // 4. Outside the board (skip what a clipping ancestor below the root hides, and decorative aria-hidden layers)
    var pw = +document.documentElement.dataset.pw,
      ph = +document.documentElement.dataset.ph;
    if (pw && (Math.round(R.width) > pw + 1 || Math.round(R.height) > ph + 1))
      out.push(
        "OUTSIDE: board root is " + Math.round(R.width) + "x" + Math.round(R.height) + ", $preview is " + pw + "x" + ph,
      );
    var flagged = [];
    all.forEach(function (el) {
      if (el.closest("[aria-hidden=true]")) return;
      if (
        flagged.some(function (f) {
          return f.contains(el);
        })
      )
        return;
      for (var p = el.parentElement; p && p !== root; p = p.parentElement) {
        var c = getComputedStyle(p);
        if (c.overflowX !== "visible" || c.overflowY !== "visible") return;
      }
      var r = el.getBoundingClientRect();
      var dx = Math.max(r.right - R.right, R.left - r.left),
        dy = Math.max(r.bottom - R.bottom, R.top - r.top);
      if (dx > 1 || dy > 1) {
        flagged.push(el);
        add(
          "OUTSIDE",
          el,
          "extends " +
            Math.round(Math.max(dx, 0)) +
            "px x / " +
            Math.round(Math.max(dy, 0)) +
            "px y past the board" +
            (getComputedStyle(root).overflow !== "visible" ? " (clipped by root)" : ""),
        );
      }
    });

    // A position: fixed box escapes every ancestor's overflow up to its containing block: the viewport, unless an
    // ancestor has a transform, filter, perspective or paint/layout containment (full screen's over-the-window pane).
    function holdsFixed(cs) {
      return (
        cs.transform !== "none" ||
        cs.filter !== "none" ||
        cs.perspective !== "none" ||
        /paint|layout|strict|content/.test(cs.contain || "")
      );
    }
    /** Whether `p`, an ancestor of `el`, can cut `el` off: not when a fixed box between them escapes it. */
    function canClip(el, p) {
      for (var n = el; n && n !== p; n = n.parentElement) {
        if (getComputedStyle(n).position !== "fixed") continue;
        // Its containing block at or inside `p` keeps it within `p`'s clip; none up to `p` lets it escape.
        for (var a = n.parentElement; a; a = a.parentElement) {
          if (holdsFixed(getComputedStyle(a))) return true;
          if (a === p) return false;
        }
      }
      return true;
    }

    // 4b. Clipped by an overflow ancestor: a text or control box cut part-way by an ancestor with overflow hidden/clip
    // (a clipped active tab). Not: text an ellipsis cuts on purpose, scroll containers (auto/scroll), wholly hidden
    // boxes (collapsed or off-screen on purpose), xterm internals and aria-hidden decoration.
    var clipped = [];
    all.forEach(function (el) {
      if (el.closest("[aria-hidden=true],.xterm")) return;
      if (
        clipped.some(function (f) {
          return f.contains(el);
        })
      )
        return;
      var own = [].some.call(el.childNodes, function (n) {
        return n.nodeType === 3 && n.nodeValue.trim();
      });
      var own_cs = getComputedStyle(el);
      // scrollers count too: a list that scrolls but is itself cut off by its panel hides its last rows for good
      if (!own && !inter.includes(el) && !/auto|scroll/.test(own_cs.overflowX + own_cs.overflowY)) return;
      var r = el.getBoundingClientRect();
      for (var p = el.parentElement; p && p !== document.documentElement; p = p.parentElement) {
        var cs = getComputedStyle(p);
        if (cs.textOverflow === "ellipsis") return;
        // a scrolling axis moves its content rather than cutting it; past a scroller, positions depend on scrolling
        var sx = /auto|scroll/.test(cs.overflowX),
          sy = /auto|scroll/.test(cs.overflowY);
        var hx = /hidden|clip/.test(cs.overflowX),
          hy = /hidden|clip/.test(cs.overflowY);
        if (!hx && !hy) {
          if (sx || sy) return;
          continue;
        }
        if (!canClip(el, p)) continue;
        var q = p.getBoundingClientRect(),
          bl = parseFloat(cs.borderLeftWidth),
          bt = parseFloat(cs.borderTopWidth);
        var c = {
          left: q.left + bl,
          top: q.top + bt,
          right: q.left + bl + p.clientWidth,
          bottom: q.top + bt + p.clientHeight,
        };
        var cutX = hx ? Math.max(c.left - r.left, r.right - c.right, 0) : 0,
          cutY = hy ? Math.max(c.top - r.top, r.bottom - c.bottom, 0) : 0;
        var away = r.right <= c.left || r.left >= c.right || r.bottom <= c.top || r.top >= c.bottom;
        if (away) return; // wholly hidden is deliberate (collapsed, slid away)
        if (cutX > 1 || cutY > 1) {
          clipped.push(el);
          add("CLIP", el, "cut " + Math.round(cutX) + "px x / " + Math.round(cutY) + "px y by " + name(p).slice(0, 60));
          return;
        }
        if (sx || sy) return;
      }
    });
    // Text cut by its own box: overflow hidden/clip with no ellipsis (or line clamp) on the element itself.
    all.forEach(function (el) {
      if (el.closest("[aria-hidden=true],.xterm") || clipped.indexOf(el) >= 0) return;
      var own = [].some.call(el.childNodes, function (n) {
        return n.nodeType === 3 && n.nodeValue.trim();
      });
      var cs = getComputedStyle(el);
      if (
        !own ||
        cs.display === "inline" ||
        cs.textOverflow === "ellipsis" ||
        (cs.webkitLineClamp && cs.webkitLineClamp !== "none")
      )
        return;
      if (/^(INPUT|TEXTAREA|SELECT|PRE)$/.test(el.tagName)) return;
      var cx = /hidden|clip/.test(cs.overflowX) && el.scrollWidth > el.clientWidth + 1;
      var cy = /hidden|clip/.test(cs.overflowY) && el.scrollHeight > el.clientHeight + 1;
      if (cx || cy)
        add(
          "CLIP",
          el,
          "text " +
            el.scrollWidth +
            "x" +
            el.scrollHeight +
            "px cut by its own " +
            el.clientWidth +
            "x" +
            el.clientHeight +
            "px box, no ellipsis",
        );
    });
    // A scroller squeezed shut by its siblings (a file list a tall transfers block pushed to 0 px): it holds content
    // but shows less than one row.
    [].forEach.call(root.querySelectorAll("*"), function (el) {
      var cs = getComputedStyle(el),
        r = el.getBoundingClientRect();
      if (
        cs.display === "none" ||
        cs.visibility === "hidden" ||
        r.width < 2 ||
        el.closest("[aria-hidden=true],.xterm,[hidden]")
      )
        return;
      if (/auto|scroll/.test(cs.overflowY) && el.scrollHeight > 24 && el.clientHeight < 24)
        add("SQUEEZED", el, "a " + el.scrollHeight + "px list shown in " + el.clientHeight + "px");
    });
    // A vertical scroller that also scrolls sideways (a squeezed panel or flyover grows a horizontal scrollbar).
    all.forEach(function (el) {
      var cs = getComputedStyle(el);
      if (
        /auto|scroll/.test(cs.overflowY) &&
        cs.overflowX !== "hidden" &&
        cs.overflowX !== "clip" &&
        el.scrollWidth > el.clientWidth + 1 &&
        !el.closest(".xterm")
      )
        add("HSCROLL", el, "content " + el.scrollWidth + "px wide in a " + el.clientWidth + "px vertical scroller");
    });

    // 4b. The page itself scrolled (a scrollIntoView or focus() moved the whole document): everything is shifted and
    // the title bar can be off screen. A scene that scrolls on purpose sets data-vqa-scroll-ok on <html>.
    var se = document.scrollingElement || document.documentElement;
    var sx = Math.max(Math.abs(window.scrollX), Math.abs(se.scrollLeft), Math.abs(document.body.scrollLeft)),
      sy = Math.max(Math.abs(window.scrollY), Math.abs(se.scrollTop), Math.abs(document.body.scrollTop));
    if ((sx || sy) && !document.documentElement.hasAttribute("data-vqa-scroll-ok"))
      out.push(
        "VSCROLL: document — the page is scrolled by " + sx + "," + sy + " px; nothing should scroll the window",
      );

    // 4c. Fractional device pixels: a dialog, popover, menu, overlay or transformed box with text whose rendered
    // origin is off the device-pixel grid (centring with translate(-50%), a 0.5 px offset). WebKitGTK blurs its text.
    var dpr = window.devicePixelRatio || 1;
    var floaty =
      "[role=dialog],[role=alertdialog],[role=menu],[role=listbox],[role=tooltip],[popover],dialog,.dlg,.menu,.toast,.co-center";
    var fracSeen = [];
    all.forEach(function (el) {
      if (
        el.closest(".xterm,[aria-hidden=true]") ||
        fracSeen.some(function (f) {
          return f.contains(el);
        })
      )
        return;
      var cs = getComputedStyle(el);
      if (!el.matches(floaty) && (cs.transform === "none" || !/\S/.test(el.textContent || ""))) return;
      var r = el.getBoundingClientRect();
      var fx = Math.abs(r.left * dpr - Math.round(r.left * dpr)),
        fy = Math.abs(r.top * dpr - Math.round(r.top * dpr));
      if (fx > 0.01 || fy > 0.01) {
        fracSeen.push(el);
        add(
          "FRACTIONAL",
          el,
          "box at " +
            r.left.toFixed(2) +
            "," +
            r.top.toFixed(2) +
            " is off whole device pixels (dpr " +
            dpr +
            ")" +
            (cs.transform !== "none" ? ", transform " + cs.transform : ""),
        );
      }
    });

    // 4d. Field heights: text inputs and selects side by side in a row are one height (a native select is
    // otherwise taller than an input).
    var fields = all.filter(function (el) {
      return (
        el.matches("select, input:not([type=checkbox]):not([type=radio]):not([type=range]):not([type=color])") &&
        !el.closest(".xterm")
      );
    });
    fields.forEach(function (a, i) {
      var ra = a.getBoundingClientRect();
      fields.slice(i + 1).forEach(function (b) {
        var rb = b.getBoundingClientRect();
        var sameRow = Math.abs(ra.top + ra.height / 2 - (rb.top + rb.height / 2)) < 4;
        var apart = ra.right <= rb.left || rb.right <= ra.left;
        if (sameRow && apart && Math.abs(ra.height - rb.height) > 0.5)
          add("FIELDH", b, ra.height.toFixed(1) + "px " + name(a) + " beside " + rb.height.toFixed(1) + "px");
      });
    });

    // 4e. Unreachable controls: a button cut off by an ancestor that clips (overflow hidden or clip) with no scroller
    // between them, so it can be neither seen nor scrolled to (an overlay's actions in a short split pane).
    all
      .filter(function (el) {
        return el.matches("button,[role=button],a[href]") && !el.closest(".xterm");
      })
      .forEach(function (el) {
        var r = el.getBoundingClientRect();
        for (var p = el.parentElement; p && p !== document.body; p = p.parentElement) {
          var cs = getComputedStyle(p);
          var scrolls =
            (/auto|scroll/.test(cs.overflowY) && p.scrollHeight > p.clientHeight + 1) ||
            (/auto|scroll/.test(cs.overflowX) && p.scrollWidth > p.clientWidth + 1);
          if (scrolls) return;
          if (/hidden|clip/.test(cs.overflowY + cs.overflowX) && canClip(el, p)) {
            var b = p.getBoundingClientRect();
            if (r.bottom > b.bottom + 1 || r.top < b.top - 1 || r.right > b.right + 1 || r.left < b.left - 1)
              add("UNREACHABLE", el, "cut off by " + name(p).slice(0, 60) + " with nothing to scroll");
            return;
          }
        }
      });

    // 5. Title bar: vertical centres and class clashes
    [].forEach.call(root.querySelectorAll(".ht-bar"), function (bar) {
      function c(el) {
        var r = el.getBoundingClientRect();
        return (r.top + r.bottom) / 2;
      }
      function med(a) {
        a = a.slice().sort(function (x, y) {
          return x - y;
        });
        return a.length ? a[a.length >> 1] : null;
      }
      var tabs = [].filter.call(bar.querySelectorAll("[role=tab]"), vis);
      var acts = [].filter.call(bar.querySelectorAll(".ht-pill,.ht-acts > .ht-btn"), vis);
      var refs = [med(tabs.map(c)), med(acts.map(c))].filter(function (v) {
        return v !== null;
      });
      var th = med(
        tabs.map(function (t) {
          return t.getBoundingClientRect().height;
        }),
      );
      var items = [].slice
        .call(bar.children)
        .concat([].slice.call(bar.querySelectorAll(".ht-list > *, [role=tab], .ht-acts > *, .ht-wc-g > *")))
        .filter(vis);
      items.forEach(function (el) {
        if (el.classList.contains("ht-fill") || el.matches(".ht-list,.ht-acts,.ht-wc-g,.ht-wc-g > *")) return;
        var d = Math.min.apply(
          null,
          refs.map(function (v) {
            return Math.abs(c(el) - v);
          }),
        );
        if (d > 2) add("TITLEBAR", el, "vertical centre off by " + d.toFixed(1) + "px from the row");
      });
      tabs.forEach(function (t) {
        var h = t.getBoundingClientRect().height;
        if (Math.abs(h - th) > 1) add("TITLEBAR", t, "tab height " + h + "px, others " + th + "px");
      });
    });
    // 5b. The app's title bar: tabs, "+N" and New tab end 24 px before the actions (pill, buttons), and the strip
    // never cuts a tab off (the active one gives way with an ellipsis instead).
    [].forEach.call(root.querySelectorAll(".titlebar"), function (bar) {
      var acts = [].filter.call(bar.querySelectorAll(".bar-actions > *"), vis);
      var edge = Math.min.apply(
        null,
        acts.map(function (a) {
          return a.getBoundingClientRect().left;
        }),
      );
      // The active tab squeezed (its name cut, under its max-width) while a tab other than Hosts could have given way.
      var tabs = [].filter.call(bar.querySelectorAll("[role=tab]"), vis);
      tabs.forEach(function (t) {
        var nm = t.querySelector(".tab-name");
        var room = parseFloat(getComputedStyle(t).maxWidth) - t.getBoundingClientRect().width;
        var others = tabs.filter(function (o) {
          return o !== t && o.dataset.tab !== "hosts";
        });
        if (t.getAttribute("aria-selected") === "true" && nm && nm.scrollWidth > nm.clientWidth + 1 && room > 1)
          if (others.length)
            add("TABSTRIP", t, "active tab squeezed (name cut) while " + others.length + " other tabs show");
      });
      [].filter.call(bar.querySelectorAll("[role=tab], .tov-more, .new-tab"), vis).forEach(function (el) {
        var r = el.getBoundingClientRect(),
          c = clipRect(el);
        if (acts.length && r.right > edge - 24 + 0.5)
          add("TABSTRIP", el, "ends " + (edge - r.right).toFixed(1) + "px before the title-bar actions, 24 needed");
        if (c.right - c.left < r.width - 1)
          add("TABSTRIP", el, "cut off: " + Math.round(c.right - c.left) + " of " + Math.round(r.width) + "px shown");
      });
    });
    // class clash: a board rule without "ht-" in its selector that matches a title-bar element carrying an ht-* class
    var bars = [].slice.call(root.querySelectorAll(".ht-bar"));
    if (bars.length)
      [].forEach.call(document.styleSheets, function (ss) {
        var rules;
        try {
          rules = ss.cssRules;
        } catch {
          return;
        }
        [].forEach.call(rules || [], function (rule) {
          if (
            !rule.selectorText ||
            /ht-/.test(rule.selectorText) ||
            /^(\*|body|a|a:hover|button|::-webkit|html)/.test(rule.selectorText)
          )
            return;
          bars.forEach(function (b) {
            var hit;
            try {
              hit = [b].concat([].slice.call(b.querySelectorAll("*"))).filter(function (e) {
                return (
                  e.matches(rule.selectorText) &&
                  /(^|\s)ht-/.test(e.className.baseVal === undefined ? e.className : e.className.baseVal)
                );
              })[0];
            } catch {
              return;
            }
            if (hit) add("CLASH", hit, 'title-bar element matched by board rule "' + rule.selectorText + '"');
          });
        });
      });

    var pre = document.createElement("pre");
    pre.id = "vqa";
    pre.style.display = "none";
    pre.textContent = (document.documentElement.dataset.vqaRuntime || "not run") + "\n" + (out.join("\n") || "CLEAN");
    document.body.appendChild(pre);
  }
  function go() {
    (document.fonts ? document.fonts.ready : Promise.resolve()).then(function () {
      setTimeout(run, 50);
    });
  }
  if (document.readyState === "complete") go();
  else window.addEventListener("load", go);
})();
