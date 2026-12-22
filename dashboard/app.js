// Renders /api/snapshot. Missing values show as a dash and are never filled in.
const REFRESH_MS = 15000;
const SVG = 'http://www.w3.org/2000/svg';
const TONES = {
  VERIFIED: 'is-pass', PASS: 'is-pass',
  ACTIVE: 'is-quiet', RUNNING: 'is-quiet', IN_USE: 'is-quiet',
  STALE: 'is-watch', PENDING: 'is-watch', PAUSED: 'is-watch',
  FAIL: 'is-alarm',
};
const PANELS = ['frontier', 'compute', 'ledger-body', 'channels', 'gate', 'sources'];

export const number = (value) => (value === null ? '—' : value.toLocaleString('en-US', { maximumFractionDigits: 7 }));
export const ratio = (used, cap) => `${number(used)} / ${number(cap)}`;

export function age(iso, now) {
  const minutes = Math.max(0, Math.floor((now - Date.parse(iso)) / 60000));
  if (minutes < 1) return 'just now';
  if (minutes < 60) return `${minutes}m ago`;
  if (minutes < 2880) return `${Math.floor(minutes / 60)}h ${minutes % 60}m ago`;
  return `${Math.floor(minutes / 1440)}d ago`;
}

export function badge(snapshot, now) {
  if (!snapshot) return ['UNAVAILABLE', 'is-alarm-solid'];
  const { source_mode: mode, generated_at_utc: made, stale_after_sec: limit } = snapshot.meta;
  if (mode === 'demo') return ['DEMO FIXTURE', 'is-watch'];
  if (now - Date.parse(made) > limit * 1000) return [`STALE (>${Math.round(limit / 60)}m)`, 'is-watch'];
  return ['LIVE', 'is-pass'];
}

function fill(node, attrs, kids) {
  for (const [name, value] of Object.entries(attrs)) node.setAttribute(name, value);
  node.append(...kids.flat().filter((kid) => kid !== null));
  return node;
}
const h = (tag, attrs = {}, ...kids) => fill(document.createElement(tag), attrs, kids);
const s = (tag, attrs = {}, ...kids) => fill(document.createElementNS(SVG, tag), attrs, kids);
const get = (id) => document.getElementById(id);
const tag = (text) => h('span', { class: `tag ${TONES[text] ?? 'is-neutral'}` }, text.replace('_', ' '));
const empty = (text) => h('p', { class: 'empty' }, text);
const when = (iso) => (iso === null ? 'time unknown' : h('time', { datetime: iso, title: iso, 'data-age': '' }, age(iso, Date.now())));

function meter(used, cap) {
  if (used === null || !cap) return null;
  const share = used / cap;
  const tone = share > 1 ? 'is-alarm' : share >= 0.9 ? 'is-watch' : '';
  return s('svg', { class: 'meter', viewBox: '0 0 100 4', preserveAspectRatio: 'none', 'aria-hidden': 'true' },
    s('rect', { class: 'meter__track', width: 100, height: 4 }),
    s('rect', { class: `meter__fill ${tone}`, width: Math.min(100, share * 100), height: 4 }));
}

// Every row shares one scale: baseline at 0, target at TARGET_PCT. Only a value past the target sits right of it.
export const TARGET_PCT = 70;
export const position = (value, baseline, target) => ((value - baseline) / (target - baseline)) * TARGET_PCT;

function spread({ baseline, current_verified: current, target_threshold: target, status }) {
  if (baseline === null || target === null || baseline === target) return null;
  const tick = (at, name) => s('line', { class: name, x1: `${at}%`, x2: `${at}%`, y1: 4, y2: 20 });
  const at = current === null ? null : position(current, baseline, target);
  const shown = at === null ? null : Math.min(100, Math.max(0, at));
  return h('div', { class: 'spread' },
    s('svg', { 'aria-hidden': 'true' },
      s('line', { class: 'axis', x1: 0, x2: '100%', y1: 12, y2: 12 }),
      tick(0, 'ln-base'), tick(TARGET_PCT, 'ln-target'),
      at === null ? null : s('svg', { x: `${shown}%`, class: 'marker' },
        s('path', { class: status === 'VERIFIED' ? 'mk-pass' : 'mk-neutral', d: 'M0 6l6 6-6 6-6-6z' }))),
    // A clamped marker is no longer to scale, so say so.
    at === shown ? null : h('span', { class: 'muted' }, 'Off scale'));
}

const pair = (name, value) => [h('dt', {}, name), h('dd', {}, value)];

const frontier = (rows) => rows.map((row) => h('article', { class: 'bound' },
  h('div', { class: 'bound__head' }, h('h3', {}, row.target), h('span', { class: 'muted' }, row.metric_unit), tag(row.status)),
  spread(row),
  h('dl', { class: 'bound__values' },
    ...[['Baseline', number(row.baseline)], ['Current', number(row.current_verified)],
      ['Target', number(row.target_threshold)], ['Artifact', row.artifact_tag ?? '—']].map(([k, v]) => h('div', {}, ...pair(k, v))))));

const compute = (rows) => rows.map((row) => h('article', { class: 'node' },
  h('div', { class: 'node__head' }, h('h3', { class: 'node__name' }, row.provider), tag(row.power_state)),
  h('div', {}, row.role),
  h('dl', { class: 'node__kv' },
    ...pair('Shape', row.instance_shape ?? '—'),
    ...pair('Slots', number(row.active_slots)),
    ...pair('Budget', `${ratio(row.budget_used, row.budget_cap)} ${row.budget_unit}`),
    ...pair('Burn', row.burn_rate === null ? '—' : `${number(row.burn_rate)} ${row.budget_unit}/h`),
    ...pair('Seen', when(row.updated_at_utc))),
  meter(row.budget_used, row.budget_cap)));

function ledger(rows) {
  const newest = [...rows].sort((a, b) => (b.started_at_utc ?? '').localeCompare(a.started_at_utc ?? ''));
  const heads = ['Started (UTC)', 'Round', 'Lane', 'Edits', 'Requests', 'Outcome', 'Receipt'];
  return h('table', { class: 'ledger' },
    h('thead', {}, h('tr', {}, ...heads.map((text) =>
      h('th', { scope: 'col', class: ['Edits', 'Requests'].includes(text) ? 'num' : '' }, text)))),
    h('tbody', {}, ...newest.map((row) => h('tr', {},
      h('td', {}, row.started_at_utc?.slice(0, 16).replace('T', ' ') ?? '—'),
      h('td', { class: 'c-round', title: row.round }, row.round),
      h('td', {}, row.lane),
      h('td', { class: 'num' }, ratio(row.edits_used, row.edits_cap)),
      h('td', { class: 'num' }, ratio(row.requests_used, row.requests_cap)),
      h('td', {}, tag(row.outcome)),
      h('td', {}, h('code', {}, row.receipt ?? '—'))))));
}

function channels({ upstream_queue: queue, registry_slot: slot, archived_releases: archive }) {
  const line = (name, value, ...body) => h('article', { class: 'chan' },
    h('h3', {}, name), h('div', { class: 'chan__value' }, value), h('div', { class: 'chan__main' }, ...body));
  return [
    line('Upstream pull requests', queue.wip_used === null ? tag('UNAVAILABLE') : ratio(queue.wip_used, queue.wip_cap),
      meter(queue.wip_used, queue.wip_cap),
      ...queue.items.map((item) => h('div', {}, h('b', {}, item.id), ` ${item.title} `, h('span', { class: 'muted' }, item.state)))),
    line('Registry slot', tag(slot.state), h('div', {}, slot.entry ?? ''), h('div', { class: 'muted' }, slot.detail ?? '')),
    line('Archived releases', archive === null ? tag('UNAVAILABLE') : number(archive.length),
      ...(archive ?? []).map((item) => h('div', {}, item.label, ' ', h('code', {}, item.doi ?? 'no DOI')))),
  ];
}

function copyButton(row) {
  const button = h('button', { type: 'button', class: 'btn btn--xs', 'aria-label': `Copy command for ${row.check_name}` }, 'Copy');
  button.addEventListener('click', async () => {
    let done = 'Copied';
    try { await navigator.clipboard.writeText(row.copyable_command); } catch { done = 'Copy failed'; }
    button.textContent = done;
    get('announce').textContent = done;
    setTimeout(() => { button.textContent = 'Copy'; }, 1500);
  });
  return button;
}

const gate = (rows) => rows.map((row) => h('article', { class: 'check' },
  h('h3', {}, row.check_name), tag(row.status),
  row.detail === null ? null : h('p', { class: 'muted' }, row.detail),
  row.copyable_command === null ? null
    : h('div', { class: 'check__command' }, h('code', {}, row.copyable_command), copyButton(row))));

const sources = (rows) => rows.map((row) => h('article', { class: 'check' },
  h('h3', {}, row.name), tag(row.status),
  h('p', { class: 'muted' }, row.detail ?? '', row.detail && row.updated_at_utc ? ' · ' : '', row.updated_at_utc ? when(row.updated_at_utc) : '')));

function render(snapshot) {
  const put = (id, rows, draw) => get(id).replaceChildren(...[rows.length ? draw(rows) : empty('Nothing recorded.')].flat());
  put('frontier', snapshot.frontier_spread, frontier);
  put('compute', snapshot.compute_topology, compute);
  put('ledger-body', snapshot.round_ledger, ledger);
  put('gate', snapshot.hotl_ship_gate, gate);
  put('sources', snapshot.sources, sources);
  get('channels').replaceChildren(...channels(snapshot.release_channels));
}

let snapshot = null;
let shown = null;
let busy = false;
let auto = true;

function tick() {
  const now = Date.now();
  const [text, tone] = badge(snapshot, now);
  const node = get('state-badge');
  // Writing the same text again would make screen readers repeat it.
  if (node.textContent !== text) node.textContent = text;
  node.className = `pill ${tone}`;
  const made = snapshot?.meta.generated_at_utc;
  get('snapshot-time').textContent = made ? `${made.slice(0, 16).replace('T', ' ')} UTC · ${age(made, now)}` : '—';
  get('sources-count').textContent = snapshot
    ? `${snapshot.sources.filter((row) => row.status === 'OK').length} of ${snapshot.sources.length} available` : '—';
  for (const time of document.querySelectorAll('time[data-age]')) time.textContent = age(time.dateTime, now);
}

async function refresh() {
  if (busy) return;
  busy = true;
  let failure = null;
  try {
    const response = await fetch('api/snapshot', { cache: 'no-store', signal: AbortSignal.timeout(10000) });
    const text = await response.text();
    if (response.ok) {
      // Redrawing only on change keeps keyboard focus and scroll position.
      if (text !== shown) {
        snapshot = JSON.parse(text);
        render(snapshot);
        shown = text;
      }
    } else {
      failure = JSON.parse(text).error;
    }
  } catch {
    failure = { code: 'SERVER_UNREACHABLE', message: 'no usable answer from the local server' };
  }
  if (failure) {
    snapshot = shown = null;
    for (const id of PANELS) get(id).replaceChildren(empty('Unavailable'));
  }
  const message = failure ? `${failure.code}: ${failure.message}` : '';
  const banner = get('error-banner');
  if (banner.textContent !== message) banner.textContent = message;
  banner.hidden = !failure;
  busy = false;
  tick();
}

function setTheme(theme) {
  document.documentElement.dataset.theme = theme;
  get('theme-btn').textContent = theme === 'paper' ? 'Dark theme' : 'Paper theme';
}

function start() {
  setTheme(localStorage.getItem('cockpit.theme') === 'paper' ? 'paper' : 'dark');
  get('theme-btn').addEventListener('click', () => {
    const next = document.documentElement.dataset.theme === 'paper' ? 'dark' : 'paper';
    localStorage.setItem('cockpit.theme', next);
    setTheme(next);
  });
  get('refresh-btn').addEventListener('click', refresh);
  get('auto-toggle').addEventListener('click', (event) => {
    auto = !auto;
    event.currentTarget.setAttribute('aria-pressed', String(auto));
    if (auto) refresh();
  });
  setInterval(() => { if (auto && !document.hidden) refresh(); }, REFRESH_MS);
  setInterval(tick, 1000);
  refresh();
}

if (globalThis.document) start();
