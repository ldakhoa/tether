// Tether landing page: reveals, the hero's tilt, the agent demo with its tethers, card glows.
// Everything here is progressive: without scripts the page shows its final state.
(() => {
  "use strict";

  const root = document.documentElement;
  const animated = root.classList.contains("js");
  const reduceMotion = window.matchMedia("(prefers-reduced-motion: reduce)");
  const motionOK = () => animated && !reduceMotion.matches;

  /* ---------- Navigation background once the page scrolls ---------- */

  const nav = document.getElementById("nav");
  const onScrollNav = () => nav && nav.classList.toggle("is-scrolled", window.scrollY > 24);
  onScrollNav();
  window.addEventListener("scroll", onScrollNav, { passive: true });

  /* ---------- Scroll reveals ---------- */

  const revealables = document.querySelectorAll(".reveal");
  if (animated && "IntersectionObserver" in window) {
    const io = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          if (entry.isIntersecting) {
            entry.target.classList.add("is-in");
            io.unobserve(entry.target);
          }
        }
      },
      { rootMargin: "0px 0px -6% 0px", threshold: 0 }
    );
    revealables.forEach((el) => io.observe(el));
  } else {
    revealables.forEach((el) => el.classList.add("is-in"));
  }

  /* ---------- Hero: perspective tilt that settles as you scroll ---------- */

  const stage = document.getElementById("stage");
  const stageInner = document.getElementById("stage-inner");
  if (stage && stageInner) {
    let ticking = false;
    const update = () => {
      ticking = false;
      if (!motionOK()) {
        stageInner.style.removeProperty("--tilt");
        stageInner.style.removeProperty("--tscale");
        return;
      }
      const vh = window.innerHeight;
      const top = stage.getBoundingClientRect().top;
      // 0 while the window sits low in the viewport, 1 once its top nears the upper fifth.
      const p = Math.min(1, Math.max(0, 1 - (top - vh * 0.16) / (vh * 0.62)));
      const eased = 1 - Math.pow(1 - p, 3);
      const maxTilt = window.innerWidth < 640 ? 10 : window.innerWidth < 1280 ? 16 : 22;
      stageInner.style.setProperty("--tilt", (maxTilt * (1 - eased)).toFixed(2) + "deg");
      stageInner.style.setProperty("--tscale", (0.93 + 0.07 * eased).toFixed(4));
    };
    const request = () => {
      if (!ticking) {
        ticking = true;
        requestAnimationFrame(update);
      }
    };
    update();
    window.addEventListener("scroll", request, { passive: true });
    window.addEventListener("resize", request);
    reduceMotion.addEventListener?.("change", request);
  }

  /* ---------- Hero: the agent demo and its tethers ---------- */

  const demo = document.getElementById("demo");
  if (demo && animated) runDemo(demo);

  function runDemo(demo) {
    const SVG_NS = "http://www.w3.org/2000/svg";
    const svg = demo.querySelector(".tethers");
    const layer = svg.querySelector(".tether-lines");
    const grad = svg.querySelector("#tether-grad");
    const screen = demo.querySelector(".phone-screen");
    const ripple = demo.querySelector(".ripple");
    const calls = Array.from(demo.querySelectorAll(".call"));
    const nodes = {};
    demo.querySelectorAll("[data-node]").forEach((n) => (nodes[n.dataset.node] = n));
    const values = Array.from(demo.querySelectorAll(".field-value"));

    // Steps that have drawn their tethers, so a resize can redraw them in place.
    const drawn = [];

    // Position of an element in the window's own, untransformed coordinates (the hero tilt
    // transforms the window, so getBoundingClientRect would be skewed).
    function local(el) {
      let x = 0;
      let y = 0;
      let e = el;
      while (e && e !== demo) {
        x += e.offsetLeft;
        y += e.offsetTop;
        e = e.offsetParent;
      }
      return { x, y, w: el.offsetWidth, h: el.offsetHeight };
    }

    function isVisible(node) {
      const app = node.closest(".app");
      if (!app) return true;
      const signedIn = screen.classList.contains("is-signed-in");
      return app.classList.contains("app-home") ? signedIn : !signedIn;
    }

    function stacked() {
      return demo.querySelector(".win-agent").offsetTop > demo.querySelector(".win-mirror").offsetTop + 20;
    }

    function pathFor(call, node) {
      const c = local(call);
      const t = local(node);
      if (stacked()) {
        // Agent panel below the phone: leave each call from its left edge, curve up through the
        // gutter and arrive at the element's left edge.
        const s = { x: c.x + 2, y: c.y + c.h / 2 };
        const isScreen = node === nodes.screen;
        const e = { x: t.x + (isScreen ? 0 : 6), y: t.y + (isScreen ? t.h * 0.28 : t.h / 2) };
        const bulge = Math.max(6, Math.min(s.x, e.x) - 34);
        return { d: `M${s.x},${s.y} C${bulge},${s.y} ${bulge},${e.y} ${e.x},${e.y}`, s, e };
      }
      const s = { x: c.x, y: c.y + c.h / 2 };
      const isScreen = node === nodes.screen;
      // Fields and buttons take the knot just inside their right edge; a line of text, just past it.
      const inset = isScreen ? 0 : node.classList.contains("app-title") ? -6 : 8;
      const e = { x: t.x + t.w - inset, y: t.y + (isScreen ? t.h * 0.3 : t.h / 2) };
      const dx = Math.max(60, (s.x - e.x) * 0.5);
      return { d: `M${s.x},${s.y} C${s.x - dx},${s.y} ${e.x + dx},${e.y} ${e.x},${e.y}`, s, e };
    }

    function sizeSvg() {
      const w = demo.offsetWidth;
      const h = demo.offsetHeight;
      svg.setAttribute("viewBox", `0 0 ${w} ${h}`);
      grad.setAttribute("x2", String(w));
    }

    function makeTether(call, node, animate) {
      const { d, s, e } = pathFor(call, node);
      const g = document.createElementNS(SVG_NS, "g");
      g.setAttribute("class", "tether");
      const path = document.createElementNS(SVG_NS, "path");
      path.setAttribute("class", "tether-path");
      path.setAttribute("d", d);
      const ring = document.createElementNS(SVG_NS, "circle");
      ring.setAttribute("class", "tether-ring");
      ring.setAttribute("cx", s.x);
      ring.setAttribute("cy", s.y);
      ring.setAttribute("r", 3.5);
      const knot = document.createElementNS(SVG_NS, "circle");
      knot.setAttribute("class", "tether-knot");
      knot.setAttribute("cx", e.x);
      knot.setAttribute("cy", e.y);
      knot.setAttribute("r", 3);
      g.append(path, ring, knot);
      layer.appendChild(g);
      if (animate && motionOK()) {
        const len = path.getTotalLength();
        path.style.strokeDasharray = `${len}`;
        path.style.strokeDashoffset = `${len}`;
        knot.style.opacity = "0";
        path.getBoundingClientRect();
        path.style.transition = "stroke-dashoffset 0.75s cubic-bezier(0.22, 1, 0.36, 1)";
        path.style.strokeDashoffset = "0";
        setTimeout(() => {
          knot.style.transition = "opacity 0.2s";
          knot.style.opacity = "";
        }, 600);
      }
      return g;
    }

    function redraw() {
      sizeSvg();
      layer.textContent = "";
      drawn.forEach((step, i) => {
        step.targets.forEach((name) => {
          const node = nodes[name];
          if (!node || !isVisible(node)) return;
          const g = makeTether(step.call, node, false);
          if (i < drawn.length - 1 || step.past) g.classList.add("is-past");
        });
      });
    }

    function drawStep(call, targets) {
      layer.querySelectorAll(".tether").forEach((g) => g.classList.add("is-past"));
      drawn.forEach((s) => (s.past = true));
      drawn.push({ call, targets, past: false });
      sizeSvg();
      targets.forEach((name) => {
        const node = nodes[name];
        if (node && isVisible(node)) makeTether(call, node, true);
      });
    }

    const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
    let visible = true;
    let wake = null;
    const whenVisible = () =>
      visible && !document.hidden ? Promise.resolve() : new Promise((r) => (wake = r));
    const nudge = () => {
      if (visible && !document.hidden && wake) {
        wake();
        wake = null;
      }
    };

    function tapAt(node) {
      const s = local(screen);
      const t = local(node);
      ripple.style.left = `${t.x - s.x + t.w / 2}px`;
      ripple.style.top = `${t.y - s.y + t.h / 2}px`;
      ripple.classList.remove("is-on");
      void ripple.offsetWidth;
      ripple.classList.add("is-on");
    }

    async function type(field, value, text, delay) {
      field.classList.add("is-focus");
      tapAt(field);
      for (let i = 1; i <= text.length; i++) {
        value.textContent = text.slice(0, i);
        await sleep(delay);
      }
      await sleep(180);
      field.classList.remove("is-focus");
    }

    const effects = {
      async scan() {
        screen.classList.remove("is-scanning");
        void screen.offsetWidth;
        screen.classList.add("is-scanning");
        await sleep(1250);
        screen.classList.remove("is-scanning");
      },
      async fill() {
        const [email, password] = values;
        await type(nodes.email, email, email.dataset.text, 38);
        await type(nodes.password, password, password.dataset.text, 45);
      },
      async tap() {
        tapAt(nodes.signin);
        nodes.signin.classList.add("is-pressed");
        await sleep(220);
        nodes.signin.classList.remove("is-pressed");
        await sleep(300);
      },
      async wait() {
        // The previous tethers point at the sign-in screen; let them go before it slides away.
        layer.querySelectorAll(".tether").forEach((g) => g.classList.add("is-gone"));
        await sleep(350);
        screen.classList.add("is-signed-in");
        await sleep(700);
        drawn.forEach((s) => (s.past = true));
        redraw();
      },
      async shot() {
        screen.classList.remove("is-flash");
        void screen.offsetWidth;
        screen.classList.add("is-flash");
        await sleep(650);
        screen.classList.remove("is-flash");
      },
    };

    function reset() {
      drawn.length = 0;
      layer.textContent = "";
      screen.classList.remove("is-signed-in", "is-scanning", "is-flash");
      values.forEach((v) => (v.textContent = ""));
      calls.forEach((c) => c.classList.remove("is-shown", "is-done", "is-active"));
    }

    function showFinal() {
      // Reduced motion: every call done, the filled-in sign-in screen, the tethers drawn still.
      demo.classList.remove("demo-live");
      drawn.length = 0;
      screen.classList.remove("is-signed-in");
      values.forEach((v) => (v.textContent = v.dataset.text));
      calls.forEach((c) => {
        c.classList.add("is-shown", "is-done");
        c.classList.remove("is-active");
        drawn.push({ call: c, targets: (c.dataset.target || "").split(" ").filter(Boolean), past: true });
      });
      redraw();
    }

    async function loop() {
      for (;;) {
        if (!motionOK()) {
          showFinal();
          await new Promise((r) => reduceMotion.addEventListener("change", r, { once: true }));
          continue;
        }
        demo.classList.add("demo-live");
        reset();
        await whenVisible();
        await sleep(900);
        for (const call of calls) {
          await whenVisible();
          const targets = (call.dataset.target || "").split(" ").filter(Boolean);
          const effect = call.dataset.effect;
          calls.forEach((c) => c.classList.remove("is-active"));
          call.classList.add("is-shown", "is-active");
          await sleep(420);
          if (effect === "wait") {
            await effects.wait();
            drawStep(call, targets);
            await sleep(500);
          } else {
            drawStep(call, targets);
            await sleep(380);
            if (effects[effect]) await effects[effect]();
          }
          call.classList.add("is-done");
          await sleep(650);
        }
        calls.forEach((c) => c.classList.remove("is-active"));
        layer.querySelectorAll(".tether").forEach((g) => g.classList.add("is-past"));
        await sleep(3600);
        // Fade out before starting over.
        calls.forEach((c) => c.classList.remove("is-shown"));
        layer.querySelectorAll(".tether").forEach((g) => g.classList.add("is-gone"));
        await sleep(600);
      }
    }

    if ("IntersectionObserver" in window) {
      new IntersectionObserver((entries) => {
        visible = entries[0].isIntersecting;
        nudge();
      }).observe(demo);
    }
    document.addEventListener("visibilitychange", nudge);

    let resizeFrame = 0;
    const onResize = () => {
      cancelAnimationFrame(resizeFrame);
      resizeFrame = requestAnimationFrame(redraw);
    };
    if ("ResizeObserver" in window) new ResizeObserver(onResize).observe(demo);
    else window.addEventListener("resize", onResize);

    loop();
  }

  /* ---------- Cards: a glow that follows the pointer ---------- */

  if (window.matchMedia("(hover: hover)").matches) {
    document.querySelectorAll(".card").forEach((card) => {
      card.addEventListener("pointermove", (e) => {
        const r = card.getBoundingClientRect();
        card.style.setProperty("--mx", `${e.clientX - r.left}px`);
        card.style.setProperty("--my", `${e.clientY - r.top}px`);
      });
    });
  }

  /* ---------- Copy buttons ---------- */

  document.querySelectorAll("[data-copy]").forEach((button) => {
    button.addEventListener("click", async () => {
      const source = document.getElementById(button.dataset.copy);
      const label = button.querySelector("span");
      if (!source || !navigator.clipboard) return;
      try {
        await navigator.clipboard.writeText(source.textContent.trim());
        button.classList.add("is-done");
        if (label) label.textContent = "Copied";
        setTimeout(() => {
          button.classList.remove("is-done");
          if (label) label.textContent = "Copy";
        }, 1800);
      } catch {
        /* The browser refused; the command stays visible to select by hand. */
      }
    });
  });
})();
