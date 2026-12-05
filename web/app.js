// Netherwick page: loads the engine compiled to wasm32 and talks to it through
// linear memory (no binding generator). The engine returns one JSON document.
'use strict';

const $ = (id) => document.getElementById(id);
let wasm = null;
let result = null;
let step = 0;

async function load() {
  const resp = await fetch('netherwick.wasm');
  const { instance } = await WebAssembly.instantiate(await resp.arrayBuffer(), {});
  wasm = instance.exports;
}

function call(pattern, text) {
  const enc = new TextEncoder();
  const p = enc.encode(pattern);
  const t = enc.encode(text);
  const pp = wasm.alloc(p.length);
  const tp = wasm.alloc(t.length);
  new Uint8Array(wasm.memory.buffer, pp, p.length).set(p);
  new Uint8Array(wasm.memory.buffer, tp, t.length).set(t);
  const n = wasm.run(pp, p.length, tp, t.length);
  wasm.dealloc(pp, p.length);
  wasm.dealloc(tp, t.length);
  const bytes = new Uint8Array(wasm.memory.buffer, wasm.out_ptr(), n);
  return JSON.parse(new TextDecoder().decode(bytes));
}

function escapeHtml(s) {
  return s.replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c]);
}

function update() {
  const pattern = $('pattern').value;
  const text = $('text').value;
  result = call(pattern, text);
  const err = $('error');
  if (result.error) {
    const e = result.error;
    const caret = ' '.repeat(e.start) + '^'.repeat(Math.max(1, e.end - e.start));
    err.textContent = `${e.message}\n${pattern}\n${caret}`;
    err.hidden = false;
    $('pattern').setAttribute('aria-invalid', 'true');
    return;
  }
  err.hidden = true;
  $('pattern').removeAttribute('aria-invalid');
  $('count').textContent = `(${result.matches.length})`;
  $('strategy').textContent = result.strategy;
  $('hir').textContent = result.hir;
  const groups = $('groups');
  groups.innerHTML = '';
  result.matches.slice(0, 20).forEach((m) => {
    const li = document.createElement('li');
    const parts = [];
    for (let g = 0; g < m.length; g += 2) {
      parts.push(m[g] === null ? `${g / 2}: unset` : `${g / 2}: "${text.slice(m[g], m[g + 1])}" ${m[g]}..${m[g + 1]}`);
    }
    li.textContent = parts.join('   ');
    groups.appendChild(li);
  });
  const slider = $('step');
  slider.max = String(Math.max(0, result.trace.length - 1));
  step = Math.min(step, result.trace.length - 1);
  slider.value = String(step);
  layoutNfa();
  showStep();
}

function renderHighlight(caretAt) {
  const text = $('text').value;
  let html = '';
  let last = 0;
  for (const m of result.matches) {
    const [s, e] = m;
    html += piece(text, last, s, caretAt);
    html += `<mark>${s === e ? '&#8203;' : escapeHtml(text.slice(s, e))}</mark>`;
    last = e;
  }
  html += piece(text, last, text.length, caretAt);
  if (caretAt === text.length) html += '<span class="caret">&#8203;</span>';
  $('highlight').innerHTML = html;
}

function piece(text, a, b, caretAt) {
  if (caretAt >= a && caretAt < b) {
    return escapeHtml(text.slice(a, caretAt)) + '<span class="caret"></span>' + escapeHtml(text.slice(caretAt, b));
  }
  return escapeHtml(text.slice(a, b));
}

function showStep() {
  const row = result.trace[step];
  if (!row) return;
  const text = $('text').value;
  renderHighlight(row.at);
  const ch = row.at < text.length ? JSON.stringify(text[row.at]) : 'end of text';
  const m = row.matched ? `best match so far ${row.matched[0]}..${row.matched[1]}` : 'no match yet';
  $('stepinfo').textContent = `step ${step + 1}/${result.trace.length} · offset ${row.at} · next ${ch} · ${row.threads.length} threads · ${m}`;
  const box = $('threads');
  box.innerHTML = '';
  row.threads.forEach((id, i) => {
    const s = result.nfa[id];
    const d = document.createElement('span');
    d.className = 'thread' + (s.kind === 'match' ? ' m' : '');
    d.textContent = `${i + 1}. #${id} ${s.kind === 'match' ? 'MATCH' : s.label}`;
    box.appendChild(d);
  });
  drawNfa(new Set(row.threads));
}

// Layered layout: column = longest-path depth from the anchored start along
// forward edges, row = order of discovery within the column.
let layout = null;
function layoutNfa() {
  const nfa = result.nfa;
  const depth = new Map([[result.start, 0]]);
  const order = [result.start];
  for (let i = 0; i < order.length && order.length < 400; i++) {
    const id = order[i];
    for (const n of nfa[id].next) {
      if (n === result.unanchored) continue;
      if (!depth.has(n)) {
        depth.set(n, depth.get(id) + 1);
        order.push(n);
      }
    }
  }
  const cols = new Map();
  for (const id of order) {
    const c = depth.get(id);
    if (!cols.has(c)) cols.set(c, []);
    cols.get(c).push(id);
  }
  const ncols = cols.size;
  const maxRows = Math.max(...[...cols.values()].map((v) => v.length));
  const wrap = document.querySelector('.canvas-wrap');
  const avail = wrap.clientWidth || 340;
  const dx = Math.max(44, Math.min(96, (avail - 80) / Math.max(1, ncols - 1)));
  const dy = 58;
  const pos = new Map();
  for (const [c, ids] of cols) {
    ids.forEach((id, r) => pos.set(id, { x: 34 + c * dx, y: 34 + r * dy + (maxRows - ids.length) * dy / 2 }));
  }
  const width = Math.max(avail, 80 + (ncols - 1) * dx);
  const height = 34 + maxRows * dy;
  layout = { pos, order, width, height };
}

function drawNfa(live) {
  const canvas = $('nfa');
  const dpr = window.devicePixelRatio || 1;
  canvas.width = Math.round(layout.width * dpr);
  canvas.height = Math.round(layout.height * dpr);
  canvas.style.width = `${layout.width}px`;
  canvas.style.height = `${layout.height}px`;
  const g = canvas.getContext('2d');
  g.setTransform(dpr, 0, 0, dpr, 0, 0);
  g.fillStyle = '#fffdf8';
  g.fillRect(0, 0, layout.width, layout.height);
  const nfa = result.nfa;
  g.lineWidth = 1.2;
  for (const id of layout.order) {
    const a = layout.pos.get(id);
    nfa[id].next.forEach((n, k) => {
      const b = layout.pos.get(n);
      if (!b) return;
      g.strokeStyle = nfa[id].kind === 'union' && k > 0 ? '#b8b2a4' : '#7d786c';
      g.setLineDash(nfa[id].kind === 'union' && k > 0 ? [4, 3] : []);
      g.beginPath();
      const back = b.x <= a.x;
      const mx = (a.x + b.x) / 2;
      const my = back ? Math.max(a.y, b.y) + 30 : (a.y + b.y) / 2;
      g.moveTo(a.x, a.y);
      g.quadraticCurveTo(mx, my, b.x, b.y);
      g.stroke();
      const ang = Math.atan2(b.y - my, b.x - mx);
      const tx = b.x - Math.cos(ang) * 13;
      const ty = b.y - Math.sin(ang) * 13;
      g.setLineDash([]);
      g.beginPath();
      g.moveTo(tx, ty);
      g.lineTo(tx - Math.cos(ang - 0.4) * 7, ty - Math.sin(ang - 0.4) * 7);
      g.lineTo(tx - Math.cos(ang + 0.4) * 7, ty - Math.sin(ang + 0.4) * 7);
      g.closePath();
      g.fillStyle = g.strokeStyle;
      g.fill();
    });
  }
  g.textAlign = 'center';
  g.textBaseline = 'middle';
  for (const id of layout.order) {
    const p = layout.pos.get(id);
    const s = nfa[id];
    const isLive = live.has(id);
    g.beginPath();
    g.arc(p.x, p.y, 12, 0, Math.PI * 2);
    g.fillStyle = s.kind === 'match' ? (isLive ? '#2f6f4e' : '#d9eadf') : isLive ? '#b4441c' : '#efe9dc';
    g.fill();
    g.strokeStyle = '#6a675f';
    g.stroke();
    g.fillStyle = isLive ? '#fff' : '#1d1d1b';
    g.font = '10px ui-monospace, Menlo, monospace';
    g.fillText(String(id), p.x, p.y);
    let label = s.kind === 'match' ? 'MATCH' : s.label;
    if (label.length > 12) label = label.slice(0, 11) + '…';
    g.fillStyle = '#4a473f';
    g.fillText(label, p.x, p.y - 20);
  }
}

function setStep(v) {
  if (!result || result.error) return;
  step = Math.max(0, Math.min(result.trace.length - 1, v));
  $('step').value = String(step);
  showStep();
}

load().then(() => {
  $('pattern').addEventListener('input', () => { step = 0; update(); });
  $('text').addEventListener('input', () => { step = 0; update(); });
  $('step').addEventListener('input', (e) => setStep(Number(e.target.value)));
  $('prev').addEventListener('click', () => setStep(step - 1));
  $('next').addEventListener('click', () => setStep(step + 1));
  window.addEventListener('resize', () => { if (result && !result.error) { layoutNfa(); showStep(); } });
  update();
  document.body.dataset.ready = 'true';
});
