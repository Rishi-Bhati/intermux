const SVG_NS = "http://www.w3.org/2000/svg";

const reducedMotion = () =>
  typeof window !== "undefined" &&
  window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;

function svgEl(tag, attrs = {}, text) {
  const node = document.createElementNS(SVG_NS, tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (v !== undefined && v !== null) node.setAttribute(k, String(v));
  }
  if (text !== undefined) node.textContent = String(text);
  return node;
}

function runTween(animate, onFrame, duration = 450) {
  if (!animate || reducedMotion()) {
    onFrame(1);
    return;
  }
  const start = performance.now();
  const step = (now) => {
    const t = Math.min(1, (now - start) / duration);
    onFrame(1 - Math.pow(1 - t, 3));
    if (t < 1) requestAnimationFrame(step);
  };
  requestAnimationFrame(step);
}

/** Count up a numeric figure once over ~450ms; renders immediately if reduced-motion is set. */
export function animateNumber(el, target, { animate = true } = {}) {
  if (target === null || target === undefined) {
    el.textContent = "—";
    return;
  }
  const finalVal = Number(target) || 0;
  if (!animate || reducedMotion() || finalVal === 0) {
    el.textContent = finalVal.toLocaleString("en-US");
    return;
  }
  runTween(true, (k) => {
    el.textContent = Math.round(finalVal * k).toLocaleString("en-US");
  });
}

/**
 * 30/60/90-day signups rendered as thin vertical ticks on a baseline
 * with a 3-level hairline grid, direct end labels, and hover/focus readout.
 */
export function renderSignupsChart(container, series, { animate = true } = {}) {
  container.replaceChildren();
  const data = Array.isArray(series) ? series : [];

  const totalInPeriod = data.reduce((sum, d) => sum + (d.n || 0), 0);
  const defaultReadout = `${totalInPeriod.toLocaleString("en-US")} signups in ${data.length}d · hover a tick for daily count`;
  const readout = document.createElement("div");
  readout.className = "chart-head-readout";
  readout.textContent = defaultReadout;
  container.appendChild(readout);

  if (!data.length) {
    const empty = document.createElement("div");
    empty.className = "prose-note";
    empty.textContent = "No series data.";
    container.appendChild(empty);
    return;
  }

  const width = 680, height = 148, padL = 8, padR = 36, padT = 14, padB = 24;
  const plotW = width - padL - padR, plotH = height - padT - padB, baseY = padT + plotH;
  const rawMax = Math.max(0, ...data.map((d) => d.n || 0));
  const niceMax = rawMax === 0 ? 2 : rawMax % 2 === 0 ? rawMax : rawMax + 1;

  const svg = svgEl("svg", {
    class: "chart-svg",
    viewBox: `0 0 ${width} ${height}`,
    role: "img",
    "aria-label": `Daily signups over ${data.length} days, total ${totalInPeriod}`,
  });

  for (const lvl of [0, niceMax / 2, niceMax]) {
    const y = Math.round(baseY - (lvl / niceMax) * plotH) + 0.5;
    svg.appendChild(svgEl("line", {
      x1: padL, y1: y, x2: padL + plotW, y2: y,
      stroke: lvl === 0 ? "#33363a" : "#1f2123",
      "stroke-width": 1,
      "shape-rendering": "crispEdges",
    }));
    svg.appendChild(svgEl("text", {
      x: padL + plotW + 8, y: y + 3, fill: "#868b91",
      "font-family": "JetBrains Mono, monospace", "font-size": 10,
    }, lvl));
  }

  const stepX = data.length > 1 ? plotW / (data.length - 1) : 0;
  const hitW = Math.max(6, data.length > 1 ? plotW / data.length : plotW);
  const ticks = [];

  data.forEach((pt, idx) => {
    const x = data.length > 1 ? padL + idx * stepX : padL + plotW / 2;
    const val = pt.n || 0;
    const targetH = val > 0 ? Math.max(3, (val / niceMax) * plotH) : 2;
    const targetY1 = baseY - targetH;
    const baseColor = val > 0 ? "#e9eaeb" : "#33363a";

    const line = svgEl("line", {
      x1: x, y1: baseY, x2: x, y2: baseY,
      stroke: baseColor, "stroke-width": val > 0 ? 1.5 : 1,
    });
    svg.appendChild(line);
    ticks.push({ line, targetY1 });

    const hit = svgEl("rect", {
      x: x - hitW / 2, y: padT, width: hitW, height: plotH + 6,
      fill: "transparent", tabindex: "0", "aria-label": `${pt.day}: ${val} signups`,
    });
    const on = () => {
      line.setAttribute("stroke", "#3a5aff");
      line.setAttribute("stroke-width", "2");
      readout.textContent = `${pt.day} — ${val} ${val === 1 ? "signup" : "signups"}`;
    };
    const off = () => {
      line.setAttribute("stroke", baseColor);
      line.setAttribute("stroke-width", val > 0 ? "1.5" : "1");
      readout.textContent = defaultReadout;
    };
    hit.addEventListener("pointerenter", on);
    hit.addEventListener("pointerleave", off);
    hit.addEventListener("focus", on);
    hit.addEventListener("blur", off);
    svg.appendChild(hit);
  });

  svg.appendChild(svgEl("text", {
    x: padL, y: height - 4, fill: "#868b91",
    "font-family": "JetBrains Mono, monospace", "font-size": 10,
  }, data[0].day));
  svg.appendChild(svgEl("text", {
    x: padL + plotW, y: height - 4, fill: "#868b91",
    "font-family": "JetBrains Mono, monospace", "font-size": 10, "text-anchor": "end",
  }, data[data.length - 1].day));

  container.appendChild(svg);
  runTween(animate, (k) => {
    for (const t of ticks) t.line.setAttribute("y1", (baseY - (baseY - t.targetY1) * k).toFixed(2));
  });
}

/** Prompt funnel as three stacked proportional segments with inline counts. */
export function renderFunnelChart(container, funnel, { animate = true } = {}) {
  container.replaceChildren();
  const shown = Number(funnel?.promptShown || 0);
  const skipped = Number(funnel?.deferredOrNever || 0);
  const sub = Number(funnel?.subscribedEvents || 0);
  const maxVal = Math.max(shown, skipped, sub, 1);

  const rows = [
    { label: "Prompt shown", count: shown, color: "#e9eaeb" },
    { label: "Deferred / never", count: skipped, color: "#ffb547" },
    { label: "Subscribed", count: sub, color: "#3fd69a" },
  ];

  const width = 560, rowH = 34, labelW = 148, countW = 64, barMaxW = width - labelW - countW - 8;
  const svg = svgEl("svg", {
    class: "chart-svg",
    viewBox: `0 0 ${width} ${rows.length * rowH}`,
    role: "img",
    "aria-label": `Prompt funnel: shown ${shown}, deferred or never ${skipped}, subscribed ${sub}`,
  });

  const bars = rows.map((row, idx) => {
    const yc = idx * rowH + rowH / 2;
    const targetW = row.count > 0 ? Math.max(3, (row.count / maxVal) * barMaxW) : 0;
    svg.appendChild(svgEl("text", {
      x: 0, y: yc + 4, fill: "#868b91",
      "font-family": "Schibsted Grotesk, sans-serif", "font-size": 12,
    }, row.label));
    svg.appendChild(svgEl("rect", {
      x: labelW, y: yc - 5, width: barMaxW, height: 10,
      fill: "none", stroke: "#1f2123", "stroke-width": 1, "shape-rendering": "crispEdges",
    }));
    const fill = svgEl("rect", { x: labelW, y: yc - 5, width: 0, height: 10, fill: row.color });
    svg.appendChild(fill);
    const pct = shown > 0 && idx > 0 ? ` (${Math.round((row.count / shown) * 100)}%)` : "";
    svg.appendChild(svgEl("text", {
      x: width, y: yc + 4, fill: "#e9eaeb",
      "font-family": "JetBrains Mono, monospace", "font-size": 12, "text-anchor": "end",
    }, `${row.count.toLocaleString("en-US")}${pct}`));
    return { fill, targetW };
  });

  container.appendChild(svg);
  runTween(animate, (k) => {
    for (const b of bars) b.fill.setAttribute("width", (b.targetW * k).toFixed(2));
  });
}

/** Beta preference vs stable-only as a two-segment ratio bar with direct end labels. */
export function renderBetaRatioChart(container, { beta = 0, stable = 0 }, { animate = true } = {}) {
  container.replaceChildren();
  const total = beta + stable;
  const betaPct = total > 0 ? Math.round((beta / total) * 100) : 0;
  const stablePct = total > 0 ? 100 - betaPct : 0;

  const width = 560, height = 44, barY = 20, barH = 10;
  const svg = svgEl("svg", {
    class: "chart-svg",
    viewBox: `0 0 ${width} ${height}`,
    role: "img",
    "aria-label": `Channel preference: ${beta} beta (${betaPct}%), ${stable} stable (${stablePct}%)`,
  });

  svg.appendChild(svgEl("text", {
    x: 0, y: 12, fill: "#a78bfa", "font-family": "JetBrains Mono, monospace", "font-size": 11,
  }, `beta · ${beta.toLocaleString("en-US")} (${betaPct}%)`));
  svg.appendChild(svgEl("text", {
    x: width, y: 12, fill: "#868b91", "font-family": "JetBrains Mono, monospace", "font-size": 11, "text-anchor": "end",
  }, `stable · ${stable.toLocaleString("en-US")} (${stablePct}%)`));

  svg.appendChild(svgEl("rect", {
    x: 0.5, y: barY + 0.5, width: width - 1, height: barH - 1,
    fill: "none", stroke: "#1f2123", "stroke-width": 1, "shape-rendering": "crispEdges",
  }));

  if (total > 0) {
    const targetBetaW = (beta / total) * width;
    svg.appendChild(svgEl("rect", { x: 0, y: barY, width, height: barH, fill: "#33363a" }));
    const betaRect = svgEl("rect", { x: 0, y: barY, width: 0, height: barH, fill: "#a78bfa" });
    svg.appendChild(betaRect);
    runTween(animate, (k) => betaRect.setAttribute("width", (targetBetaW * k).toFixed(2)));
  }

  container.appendChild(svg);
}
