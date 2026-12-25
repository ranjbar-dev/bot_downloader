/* kit.js - building blocks for small admin panels: app shell, forms, tables,
 * dialogs, toasts, charts, an API client and live updates.
 *
 * Nothing in here knows about a particular product. A panel imports what it
 * needs, describes its pages with these components and brings no CSS of its
 * own. There is no build step: this is a plain ES module on top of the vendored
 * preact+htm bundle.
 *
 * Setup in a panel's index.html:
 *   <script src="/assets/kit-theme.js"></script>          (blocking, in <head>)
 *   <link rel="stylesheet" href="/assets/kit.css">
 *   <script type="module" src="/assets/app.js"></script>
 *
 * Works under a strict policy: script-src 'self'; style-src 'self'.
 * Text always goes through preact, so data from users can't inject HTML.
 *
 * Charts: series colours come from a colour-blind-checked set. Give series
 * their slot in order (1, 2, 3...), never more than eight, and keep the slot
 * tied to the series, not to its current rank.
 */

import {
  html,
  render,
  createContext,
  useState,
  useReducer,
  useEffect,
  useLayoutEffect,
  useRef,
  useMemo,
  useCallback,
  useContext,
} from './vendor/preact-htm.js';

export {
  html,
  render,
  createContext,
  useState,
  useReducer,
  useEffect,
  useLayoutEffect,
  useRef,
  useMemo,
  useCallback,
  useContext,
};

/** Joins class names, skipping empty ones. */
export const cls = (...names) => names.filter(Boolean).join(' ');

/* ------------------------------------------------------------------ */
/* Text formatting. Times are unix seconds, sizes are bytes.           */
/* ------------------------------------------------------------------ */

const LOCALE = 'en-GB';
const plainNumber = new Intl.NumberFormat('en-US');
const compactNumber = new Intl.NumberFormat('en-US', { notation: 'compact', maximumFractionDigits: 1 });

export const fmt = {
  number: (value) => plainNumber.format(value ?? 0),

  compact: (value) => (Math.abs(value ?? 0) < 10000 ? plainNumber.format(value ?? 0) : compactNumber.format(value)),

  percent: (part, whole) => (whole > 0 ? `${Math.round((part / whole) * 100)}%` : '–'),

  bytes(value) {
    if (value === null || value === undefined) return '–';
    const units = ['B', 'KB', 'MB', 'GB', 'TB', 'PB'];
    let size = Math.abs(value);
    let unit = 0;
    while (size >= 1024 && unit < units.length - 1) {
      size /= 1024;
      unit += 1;
    }
    const digits = unit === 0 || size >= 100 ? 0 : size >= 10 ? 1 : 2;
    return `${value < 0 ? '-' : ''}${Number(size.toFixed(digits))} ${units[unit]}`;
  },

  duration(seconds) {
    if (seconds === null || seconds === undefined) return '–';
    const total = Math.max(0, Math.round(seconds));
    const days = Math.floor(total / 86400);
    const hours = Math.floor((total % 86400) / 3600);
    const minutes = Math.floor((total % 3600) / 60);
    if (days) return hours ? `${days}d ${hours}h` : `${days}d`;
    if (hours) return minutes ? `${hours}h ${minutes}m` : `${hours}h`;
    if (minutes) return total % 60 && minutes < 10 ? `${minutes}m ${total % 60}s` : `${minutes}m`;
    return `${total}s`;
  },

  ago(time) {
    if (!time) return 'never';
    const seconds = Date.now() / 1000 - time;
    if (seconds < 45) return 'just now';
    if (seconds < 3600) return `${Math.max(1, Math.round(seconds / 60))} min ago`;
    if (seconds < 86400) return `${Math.round(seconds / 3600)} h ago`;
    if (seconds < 86400 * 14) {
      const days = Math.round(seconds / 86400);
      return `${days} day${days === 1 ? '' : 's'} ago`;
    }
    return fmt.date(time);
  },

  /** Time left until a moment, or null once it has passed. */
  until(time) {
    const seconds = time - Date.now() / 1000;
    return seconds > 0 ? fmt.duration(seconds) : null;
  },

  date: (time) =>
    new Date(time * 1000).toLocaleDateString(LOCALE, { day: 'numeric', month: 'short', year: 'numeric' }),

  dateTime: (time) =>
    time
      ? new Date(time * 1000).toLocaleString(LOCALE, {
          day: 'numeric',
          month: 'short',
          year: 'numeric',
          hour: '2-digit',
          minute: '2-digit',
        })
      : '–',

  clock: (time) =>
    new Date(time * 1000).toLocaleTimeString(LOCALE, { hour: '2-digit', minute: '2-digit', second: '2-digit' }),

  /** "2026-12-25" -> "25 Dec", without shifting the day between time zones. */
  day: (iso) =>
    new Date(`${iso}T00:00:00Z`).toLocaleDateString(LOCALE, { day: 'numeric', month: 'short', timeZone: 'UTC' }),
};

/** "1 file", "3 files". */
export const plural = (count, one, many = `${one}s`) => `${fmt.number(count)} ${count === 1 ? one : many}`;

/* ------------------------------------------------------------------ */
/* API client                                                          */
/* ------------------------------------------------------------------ */

const apiConfig = { base: '', headers: {}, onUnauthorized: null };

/** base: path prefix, headers: sent with every call, onUnauthorized: run on 401. */
export function configureApi(options) {
  Object.assign(apiConfig, options);
}

export class ApiError extends Error {
  constructor(status, message, data) {
    super(message);
    this.name = 'ApiError';
    this.status = status;
    this.data = data;
  }
}

async function request(method, path, body, { anonymous = false } = {}) {
  const headers = { Accept: 'application/json', ...apiConfig.headers };
  let payload;
  if (body !== undefined) {
    headers['Content-Type'] = 'application/json';
    payload = JSON.stringify(body);
  }

  let response;
  try {
    response = await fetch(apiConfig.base + path, {
      method,
      headers,
      body: payload,
      credentials: 'same-origin',
      cache: 'no-store',
    });
  } catch {
    throw new ApiError(0, "Can't reach the server. Check your connection and try again.");
  }

  let data = null;
  try {
    const text = await response.text();
    data = text ? JSON.parse(text) : null;
  } catch {
    /* Not JSON, for example an error page from the reverse proxy. */
  }
  if (response.ok) return data;
  if (response.status === 401 && !anonymous) apiConfig.onUnauthorized?.();
  throw new ApiError(response.status, data?.error || `The server answered with error ${response.status}.`, data);
}

export const api = {
  get: (path, options) => request('GET', path, undefined, options),
  post: (path, body = {}, options) => request('POST', path, body, options),
  put: (path, body = {}, options) => request('PUT', path, body, options),
  patch: (path, body = {}, options) => request('PATCH', path, body, options),
  del: (path, options) => request('DELETE', path, undefined, options),
};

/** Builds "?a=1&b=2", leaving out empty values. */
export function query(params) {
  const search = new URLSearchParams();
  for (const [key, value] of Object.entries(params)) {
    if (value !== undefined && value !== null && value !== '' && value !== false) search.set(key, value);
  }
  const text = search.toString();
  return text ? `?${text}` : '';
}

/**
 * Loads data for a component and keeps the old data on screen while new data
 * is on its way. `every` (ms) refreshes in the background while the tab is visible.
 */
export function useLoad(load, deps = [], { every = 0 } = {}) {
  const [state, setState] = useState({ data: undefined, error: null, loading: true });
  const latest = useRef(0);

  const run = useCallback(async (quiet) => {
    latest.current += 1;
    const mine = latest.current;
    if (!quiet) setState((old) => ({ ...old, loading: true }));
    try {
      const data = await load();
      if (mine === latest.current) setState({ data, error: null, loading: false });
    } catch (error) {
      if (mine === latest.current) setState((old) => ({ ...old, error, loading: false }));
    }
  }, deps);

  useEffect(() => {
    run(false);
    if (!every) return undefined;
    const timer = setInterval(() => {
      if (!document.hidden) run(true);
    }, every);
    return () => clearInterval(timer);
  }, [run, every]);

  /* Answers that arrive after the component is gone are ignored. */
  useEffect(
    () => () => {
      latest.current += 1;
    },
    [],
  );

  const reload = useCallback(() => run(true), [run]);
  return { ...state, reload };
}

/**
 * Subscribes to server-sent events. `handlers` maps event names to functions
 * that get the parsed data. Reconnects by itself; returns 'connecting', 'live'
 * or 'offline'.
 */
export function useEvents(path, handlers) {
  const [state, setState] = useState('connecting');
  const current = useRef(handlers);
  current.current = handlers;

  useEffect(() => {
    if (!path) return undefined;
    let source;
    let timer;
    let delay = 1000;
    let stopped = false;

    const open = () => {
      source = new EventSource(apiConfig.base + path);
      source.onopen = () => {
        delay = 1000;
        setState('live');
      };
      source.onerror = () => {
        source.close();
        setState('offline');
        if (stopped) return;
        timer = setTimeout(open, delay);
        delay = Math.min(delay * 2, 30000);
      };
      for (const name of Object.keys(current.current)) {
        source.addEventListener(name, (event) => current.current[name]?.(JSON.parse(event.data)));
      }
    };

    open();
    return () => {
      stopped = true;
      clearTimeout(timer);
      source.close();
    };
  }, [path]);

  return state;
}

/** Re-renders the component every `ms`, for countdowns and "2 min ago". */
export function useTick(ms = 1000) {
  const [, bump] = useReducer((count) => count + 1, 0);
  useEffect(() => {
    const timer = setInterval(() => {
      if (!document.hidden) bump();
    }, ms);
    return () => clearInterval(timer);
  }, [ms]);
}

/** Waits until `value` has been stable for `ms`; for search boxes. */
export function useDebounced(value, ms = 300) {
  const [settled, setSettled] = useState(value);
  useEffect(() => {
    const timer = setTimeout(() => setSettled(value), ms);
    return () => clearTimeout(timer);
  }, [value, ms]);
  return settled;
}

/* ------------------------------------------------------------------ */
/* Routing: "#/users?page=2"                                           */
/* ------------------------------------------------------------------ */

function readRoute() {
  const hash = location.hash.replace(/^#/, '') || '/';
  const [path, search = ''] = hash.split('?');
  return { path: path.startsWith('/') ? path : `/${path}`, params: Object.fromEntries(new URLSearchParams(search)) };
}

export function navigate(path, params = {}) {
  location.hash = `#${path}${query(params)}`;
}

/** Changes query parameters of the current page without adding a history entry. */
export function setParams(changes) {
  const { path, params } = readRoute();
  history.replaceState(null, '', `#${path}${query({ ...params, ...changes })}`);
  dispatchEvent(new HashChangeEvent('hashchange'));
}

export function useRoute() {
  const [route, setRoute] = useState(readRoute);
  useEffect(() => {
    const update = () => setRoute(readRoute());
    addEventListener('hashchange', update);
    return () => removeEventListener('hashchange', update);
  }, []);
  return route;
}

/* ------------------------------------------------------------------ */
/* Icons: 24x24 line icons, drawn after Feather (MIT licence)          */
/* ------------------------------------------------------------------ */

const RING = 'M22 12a10 10 0 1 1-20 0 10 10 0 0 1 20 0z';

const icons = {
  activity: 'M22 12h-4l-3 9L9 3l-3 9H2',
  alert:
    'M10.29 3.86L1.82 18a2 2 0 0 0 1.71 3h16.94a2 2 0 0 0 1.71-3L13.71 3.86a2 2 0 0 0-3.42 0zM12 9v4M12 17h.01',
  ban: `${RING}M4.93 4.93l14.14 14.14`,
  chart: 'M18 20V10M12 20V4M6 20v-6',
  check: 'M20 6L9 17l-5-5',
  'chevron-down': 'M6 9l6 6 6-6',
  'chevron-left': 'M15 18l-6-6 6-6',
  'chevron-right': 'M9 18l6-6-6-6',
  clock: `${RING}M12 6v6l4 2`,
  copy: 'M20 9h-9a2 2 0 0 0-2 2v9a2 2 0 0 0 2 2h9a2 2 0 0 0 2-2v-9a2 2 0 0 0-2-2zM5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1',
  disk: 'M22 12H2M5.45 5.11L2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11zM6 16h.01M10 16h.01',
  download: 'M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4M7 10l5 5 5-5M12 15V3',
  edit: 'M11 4H4a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7M18.5 2.5a2.121 2.121 0 0 1 3 3L12 15l-4 1 1-4 9.5-9.5z',
  external: 'M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6M15 3h6v6M10 14L21 3',
  eye: 'M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8zM15 12a3 3 0 1 1-6 0 3 3 0 0 1 6 0z',
  file: 'M13 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9zM13 2v7h7',
  folder: 'M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z',
  globe: `${RING}M2 12h20M12 2a15.3 15.3 0 0 1 4 10 15.3 15.3 0 0 1-4 10 15.3 15.3 0 0 1-4-10 15.3 15.3 0 0 1 4-10z`,
  home: 'M3 9l9-7 9 7v11a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2zM9 22V12h6v10',
  info: `${RING}M12 16v-4M12 8h.01`,
  key: 'M21 2l-2 2m-7.61 7.61a5.5 5.5 0 1 1-7.778 7.778 5.5 5.5 0 0 1 7.777-7.777zm0 0L15.5 7.5m0 0l3 3L22 7l-3-3m-3.5 3.5L19 4',
  layers: 'M12 2L2 7l10 5 10-5-10-5zM2 17l10 5 10-5M2 12l10 5 10-5',
  link: 'M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71',
  list: 'M8 6h13M8 12h13M8 18h13M3 6h.01M3 12h.01M3 18h.01',
  logout: 'M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4M16 17l5-5-5-5M21 12H9',
  menu: 'M3 12h18M3 6h18M3 18h18',
  message: 'M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z',
  monitor: 'M20 3H4a2 2 0 0 0-2 2v10a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2V5a2 2 0 0 0-2-2zM8 21h8M12 17v4',
  moon: 'M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z',
  pause: 'M6 4h4v16H6zM14 4h4v16h-4z',
  phone: 'M17 2H7a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V4a2 2 0 0 0-2-2zM12 18h.01',
  play: 'M5 3l14 9-14 9V3z',
  plus: 'M12 5v14M5 12h14',
  qr: 'M3 3h7v7H3zM14 3h7v7h-7zM3 14h7v7H3zM14 14h3v3h-3zM20.5 14v.01M14 20.5v.01M20.5 20.5v.01M20.5 17.5h.01',
  refresh: 'M23 4v6h-6M1 20v-6h6M3.51 9a9 9 0 0 1 14.85-3.36L23 10M1 14l4.64 4.36A9 9 0 0 0 20.49 15',
  search: 'M19 11a8 8 0 1 1-16 0 8 8 0 0 1 16 0zM21 21l-4.35-4.35',
  send: 'M22 2L11 13M22 2l-7 20-4-9-9-4 20-7z',
  server:
    'M20 2H4a2 2 0 0 0-2 2v4a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2V4a2 2 0 0 0-2-2zM20 14H4a2 2 0 0 0-2 2v4a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-4a2 2 0 0 0-2-2zM6 6h.01M6 18h.01',
  shield: 'M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z',
  sliders: 'M4 21v-7M4 10V3M12 21v-9M12 8V3M20 21v-5M20 12V3M1 14h6M9 8h6M17 16h6',
  stop: 'M6 6h12v12H6z',
  sun: 'M17 12a5 5 0 1 1-10 0 5 5 0 0 1 10 0zM12 1v2M12 21v2M4.22 4.22l1.42 1.42M18.36 18.36l1.42 1.42M1 12h2M21 12h2M4.22 19.78l1.42-1.42M18.36 5.64l1.42-1.42',
  table: 'M3 3h18v18H3zM3 9h18M3 15h18M12 3v18',
  terminal: 'M4 17l6-6-6-6M12 19h8',
  trash: 'M3 6h18M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2M10 11v6M14 11v6',
  upload: 'M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4M17 8l-5-5-5 5M12 3v12',
  user: 'M20 21v-2a4 4 0 0 0-4-4H8a4 4 0 0 0-4 4v2M16 7a4 4 0 1 1-8 0 4 4 0 0 1 8 0z',
  users:
    'M17 21v-2a4 4 0 0 0-4-4H5a4 4 0 0 0-4 4v2M23 21v-2a4 4 0 0 0-3-3.87M16 3.13a4 4 0 0 1 0 7.75M13 7a4 4 0 1 1-8 0 4 4 0 0 1 8 0z',
  wifi: 'M5 12.55a11 11 0 0 1 14.08 0M1.42 9a16 16 0 0 1 21.16 0M8.53 16.11a6 6 0 0 1 6.95 0M12 20h.01',
  x: 'M18 6L6 18M6 6l12 12',
  zap: 'M13 2L3 14h9l-1 8 10-12h-9l1-8z',
};

/** Adds panel-specific icons: { name: 'svg path data' }. */
export function registerIcons(more) {
  Object.assign(icons, more);
}

export function Icon({ name, small }) {
  return html`<svg class=${cls('icon', small && 'is-small')} viewBox="0 0 24 24" aria-hidden="true">
    <path d=${icons[name] || icons.info} />
  </svg>`;
}

/* ------------------------------------------------------------------ */
/* Buttons                                                             */
/* ------------------------------------------------------------------ */

/**
 * kind: 'primary' | 'danger' | 'danger-solid' | 'quiet'. If onClick returns a
 * promise, the button shows it's busy and can't be pressed twice.
 */
export function Button({ kind, small, wide, icon, busy, href, onClick, children, class: extra, disabled, type, ...rest }) {
  const [working, setWorking] = useState(false);
  const alive = useRef(true);
  useEffect(() => () => {
    alive.current = false;
  }, []);

  const press = async (event) => {
    const result = onClick?.(event);
    if (!result?.then) return;
    setWorking(true);
    try {
      await result;
    } finally {
      if (alive.current) setWorking(false);
    }
  };

  const showBusy = busy || working;
  const className = cls('btn', kind && `is-${kind}`, small && 'is-small', wide && 'is-wide', extra);
  const content = html`${showBusy ? html`<span class="spin"></span>` : icon && html`<${Icon} name=${icon} small=${small} />`}${children}`;
  if (href) return html`<a class=${className} href=${href} ...${rest}>${content}</a>`;
  return html`<button
    class=${className}
    type=${type || 'button'}
    disabled=${disabled || showBusy}
    aria-busy=${showBusy ? 'true' : undefined}
    onClick=${press}
    ...${rest}
  >
    ${content}
  </button>`;
}

/** A button that is only an icon; `label` is what screen readers and the tooltip say. */
export function IconButton({ icon, label, kind = 'quiet', small, ...rest }) {
  return html`<${Button} kind=${kind} small=${small} class="is-icon" icon=${icon} aria-label=${label} title=${label} ...${rest} />`;
}

export async function copyText(text) {
  try {
    await navigator.clipboard.writeText(text);
  } catch {
    /* Older browsers, or a page that isn't served over HTTPS. */
    const area = document.createElement('textarea');
    area.value = text;
    area.setAttribute('readonly', '');
    area.className = 'visually-hidden';
    (document.querySelector('dialog[open]') || document.body).append(area);
    area.select();
    document.execCommand('copy');
    area.remove();
  }
}

export function CopyButton({ text, label = 'Copy', children, ...rest }) {
  const [done, setDone] = useState(false);
  useEffect(() => {
    if (!done) return undefined;
    const timer = setTimeout(() => setDone(false), 1600);
    return () => clearTimeout(timer);
  }, [done]);
  const copy = async () => {
    await copyText(typeof text === 'function' ? text() : text);
    setDone(true);
  };
  const icon = done ? 'check' : 'copy';
  if (!children) return html`<${IconButton} small icon=${icon} label=${done ? 'Copied' : label} onClick=${copy} ...${rest} />`;
  return html`<${Button} icon=${icon} onClick=${copy} ...${rest}>${done ? 'Copied' : children}<//>`;
}

/* ------------------------------------------------------------------ */
/* Small display pieces                                                */
/* ------------------------------------------------------------------ */

const TONE_ICONS = { good: 'check', warn: 'alert', bad: 'x', info: 'info' };

/** tone: 'good' | 'warn' | 'bad' | 'info' or nothing for neutral. */
export function Badge({ tone, icon, children }) {
  const name = icon === false ? null : icon || TONE_ICONS[tone];
  return html`<span class=${cls('badge', tone && `is-${tone}`)}>${name && html`<${Icon} name=${name} />`}${children}</span>`;
}

export function Notice({ tone, icon, children }) {
  return html`<div class=${cls('notice', tone && `is-${tone}`)} role=${tone === 'bad' ? 'alert' : undefined}>
    <${Icon} name=${icon || (tone === 'bad' ? 'alert' : TONE_ICONS[tone]) || 'info'} />
    <div class="grow">${children}</div>
  </div>`;
}

export function Facts({ items }) {
  return html`<dl class="facts">
    ${items.filter(Boolean).map(([name, value]) => html`<dt key=${name}>${name}</dt><dd>${value}</dd>`)}
  </dl>`;
}

/** A moment in time: "3 min ago", with the exact time on hover. */
export function Ago({ time }) {
  useTick(30000);
  return html`<time title=${fmt.dateTime(time)}>${fmt.ago(time)}</time>`;
}

/** Counts down to a moment, then shows `after`. */
export function Countdown({ time, after = 'expired' }) {
  useTick(1000);
  return html`<time class="num" title=${fmt.dateTime(time)}>${fmt.until(time) ?? after}</time>`;
}

export function Empty({ icon = 'folder', title, children }) {
  return html`<div class="empty">
    <${Icon} name=${icon} />
    <div class="strong">${title}</div>
    ${children && html`<div>${children}</div>`}
  </div>`;
}

/** Bar for a value against a limit. Turns yellow, then red, near the limit. */
export function Meter({ label, value, max, text, warnAt = 0.8, badAt = 0.95 }) {
  const share = max > 0 ? Math.min(1, Math.max(0, value / max)) : 0;
  const tone = share >= badAt ? 'is-bad' : share >= warnAt ? 'is-warn' : '';
  return html`<div
    class=${cls('meter', tone)}
    role="meter"
    aria-label=${label}
    aria-valuemin="0"
    aria-valuemax=${max}
    aria-valuenow=${value}
    aria-valuetext=${text}
  >
    <div class="meter-head"><span>${label}</span><span class="muted num">${text}</span></div>
    <div class="meter-track"><div class="meter-fill" style=${{ width: `${share * 100}%` }}></div></div>
  </div>`;
}

/** Progress of a running task; without `percent` it just shows that it's alive. */
export function Progress({ percent, label }) {
  const known = typeof percent === 'number';
  return html`<div
    class="meter-track"
    role="progressbar"
    aria-label=${label || 'Progress'}
    aria-valuemin="0"
    aria-valuemax="100"
    aria-valuenow=${known ? percent : undefined}
  >
    <div class=${cls('meter-fill', !known && 'is-unknown')} style=${known ? { width: `${percent}%` } : {}}></div>
  </div>`;
}

/* ------------------------------------------------------------------ */
/* Page structure                                                      */
/* ------------------------------------------------------------------ */

const THEMES = [
  { value: 'auto', label: 'System colours', icon: 'monitor' },
  { value: 'light', label: 'Light', icon: 'sun' },
  { value: 'dark', label: 'Dark', icon: 'moon' },
];

function readTheme() {
  return document.documentElement.getAttribute('data-theme') || 'auto';
}

export function ThemeButton() {
  const [theme, setTheme] = useState(readTheme);
  const at = THEMES.findIndex((item) => item.value === theme);
  const next = THEMES[(at + 1) % THEMES.length];
  const change = () => {
    try {
      if (next.value === 'auto') localStorage.removeItem('kit-theme');
      else localStorage.setItem('kit-theme', next.value);
    } catch {
      /* Without storage the choice lasts until the page is closed. */
    }
    if (next.value === 'auto') document.documentElement.removeAttribute('data-theme');
    else document.documentElement.setAttribute('data-theme', next.value);
    setTheme(next.value);
  };
  return html`<${IconButton}
    icon=${THEMES[at].icon}
    label=${`Colours: ${THEMES[at].label}. Switch to ${next.label}.`}
    onClick=${change}
  />`;
}

function Brand({ name, icon }) {
  return html`<div class="brand"><span class="brand-mark"><${Icon} name=${icon} /></span>${name}</div>`;
}

/**
 * The frame around every page. nav: [{ path, label, icon, count, tone }] or
 * [{ heading: 'Text' }]. On a phone the sidebar becomes a drawer.
 */
export function AppShell({ name, icon, nav, path, user, onLogout, extra, children }) {
  const [open, setOpen] = useState(false);
  const main = useRef(null);
  const isCurrent = (item) => item.path === path || (item.path !== '/' && path.startsWith(`${item.path}/`));
  const current = nav.find((item) => item.path && isCurrent(item));

  useEffect(() => {
    setOpen(false);
    scrollTo(0, 0);
    document.title = current ? `${current.label} · ${name}` : name;
  }, [path]);

  useEffect(() => {
    if (!open) return undefined;
    const close = (event) => event.key === 'Escape' && setOpen(false);
    addEventListener('keydown', close);
    return () => removeEventListener('keydown', close);
  }, [open]);

  return html`<div class="shell">
    <${Button} class="skip" onClick=${() => main.current.focus()}>Skip to content<//>
    <header class="topbar">
      <${IconButton} icon="menu" label="Open menu" aria-expanded=${String(open)} onClick=${() => setOpen(true)} />
      <h1 class="topbar-title">${current?.label ?? name}</h1>
      ${extra}
    </header>
    ${open && html`<div class="scrim" onClick=${() => setOpen(false)}></div>`}
    <aside class=${cls('side', open && 'is-open')}>
      <${Brand} name=${name} icon=${icon} />
      <nav class="nav" aria-label="Pages">
        ${nav.map((item) =>
          item.heading
            ? html`<div class="nav-head" key=${item.heading}>${item.heading}</div>`
            : html`<a
                class="nav-item"
                key=${item.path}
                href=${`#${item.path}`}
                aria-current=${isCurrent(item) ? 'page' : undefined}
                onClick=${() => setOpen(false)}
              >
                <${Icon} name=${item.icon} />${item.label}
                ${item.count > 0 &&
                html`<span class=${cls('nav-count', item.tone && `is-${item.tone}`)}>${fmt.compact(item.count)}</span>`}
              </a>`,
        )}
      </nav>
      <div class="side-foot">
        ${extra && html`<div class="row side-extra">${extra}</div>`}
        <div class="side-user">
          <span class="grow clip">${user}</span>
          <${ThemeButton} />
          <${IconButton} icon="logout" label="Sign out" onClick=${onLogout} />
        </div>
      </div>
    </aside>
    <main class="main" ref=${main} tabindex="-1">${children}</main>
  </div>`;
}

export function Page({ title, sub, actions, children }) {
  return html`<div class="page stack">
    <div class="page-head">
      <div>
        <h1 class="page-title">${title}</h1>
        ${sub && html`<p class="page-sub">${sub}</p>`}
      </div>
      ${actions && html`<div class="page-actions row">${actions}</div>`}
    </div>
    ${children}
  </div>`;
}

export function Card({ title, sub, actions, foot, flush, children }) {
  return html`<section class="card">
    ${(title || actions) &&
    html`<header class="card-head">
      <div class="grow">
        ${title && html`<h2 class="card-title">${title}</h2>`}
        ${sub && html`<p class="card-sub">${sub}</p>`}
      </div>
      ${actions && html`<div class="row">${actions}</div>`}
    </header>`}
    <div class=${cls('card-body', flush && 'is-flush')}>${children}</div>
    ${foot && html`<footer class="card-foot">${foot}</footer>`}
  </section>`;
}

/** Equal columns that wrap by themselves; `min` is the narrowest column. */
export function Grid({ min = 280, children }) {
  return html`<div class="grid" style=${{ '--min': `${min}px` }}>${children}</div>`;
}

/** A row of StatTiles; two next to each other on a phone. */
export function Stats({ children }) {
  return html`<div class="stats">${children}</div>`;
}

/**
 * One headline number. delta: { text, good } where good is true, false or
 * undefined; trend: numbers for a small sparkline.
 */
export function StatTile({ label, value, hint, delta, trend }) {
  return html`<div class="card stat">
    <div class="stat-label">${label}</div>
    <div class="stat-value">${value}</div>
    ${(delta || hint) &&
    html`<div class="stat-hint">
      ${delta &&
      html`<span class=${cls('stat-delta', delta.good === true && 'is-good', delta.good === false && 'is-bad')}
        >${delta.text}</span
      >`}
      ${delta && hint && ' '}${hint}
    </div>`}
    ${trend && html`<${Sparkline} values=${trend} />`}
  </div>`;
}

export function Tabs({ tabs, value, onChange }) {
  return html`<div class="tabs" role="tablist">
    ${tabs.map(
      (tab) => html`<button
        class="tab"
        type="button"
        role="tab"
        key=${tab.value}
        aria-selected=${String(tab.value === value)}
        onClick=${() => onChange(tab.value)}
      >
        ${tab.label}
      </button>`,
    )}
  </div>`;
}

/** Compact either/or choice, e.g. a time range. */
export function Segments({ options, value, onChange, label }) {
  return html`<div class="segments" role="group" aria-label=${label}>
    ${options.map(
      (option) => html`<button
        class="segment"
        type="button"
        key=${option.value}
        aria-pressed=${String(option.value === value)}
        onClick=${() => onChange(option.value)}
      >
        ${option.label}
      </button>`,
    )}
  </div>`;
}

/**
 * Shows data from useLoad: a spinner the first time, the error if there is one,
 * otherwise `children(data)`. Old data stays visible while new data loads.
 */
export function Loaded({ from, children }) {
  if (from.data === undefined) {
    if (from.error) {
      return html`<${Notice} tone="bad">
        <div class="row is-between">
          <span>${from.error.message}</span>
          <${Button} small onClick=${from.reload}>Try again<//>
        </div>
      <//>`;
    }
    return html`<div class="empty" role="status"><span class="spin"></span><span>Loading…</span></div>`;
  }
  return html`<div class=${cls('stack', from.loading && 'is-stale')}>
    ${from.error && html`<${Notice} tone="warn">Couldn't refresh: ${from.error.message}<//>`}
    ${children(from.data)}
  </div>`;
}

/* ------------------------------------------------------------------ */
/* Tables                                                              */
/* ------------------------------------------------------------------ */

/**
 * columns: [{ key, label, render(row), num, nowrap, fill, main }]
 *   num     right-aligned figures
 *   fill    takes the leftover width and cuts long text short
 *   main    becomes the heading when rows turn into cards on a phone
 *   label   '' for a column of buttons
 */
export function Table({ columns, rows, rowKey, onRow, empty, cards = true }) {
  if (!rows.length) return typeof empty === 'string' || !empty ? html`<${Empty} title=${empty || 'Nothing here yet'} />` : empty;
  /* Buttons and links inside a row keep their own job. */
  const open = (row) => (event) => {
    if (!event.target.closest('a, button, input, select')) onRow(row);
  };
  const openByKey = (row) => (event) => {
    if (event.key === 'Enter' && event.target === event.currentTarget) onRow(row);
  };
  return html`<div class="table-wrap">
    <table class=${cls('table', cards && 'is-cards')}>
      <thead>
        <tr>
          ${columns.map(
            (column) => html`<th key=${column.key} scope="col" class=${cls(column.num && 'is-num')}>
              ${column.label || html`<span class="visually-hidden">Actions</span>`}
            </th>`,
          )}
        </tr>
      </thead>
      <tbody>
        ${rows.map(
          (row) => html`<tr
            key=${rowKey(row)}
            class=${cls(onRow && 'is-link')}
            tabindex=${onRow ? 0 : undefined}
            onClick=${onRow && open(row)}
            onKeyDown=${onRow && openByKey(row)}
          >
            ${columns.map((column) => {
              const content = column.render ? column.render(row) : row[column.key];
              const blank = content === null || content === undefined || content === '' || content === false;
              return html`<td
                key=${column.key}
                data-label=${column.label}
                class=${cls(
                  column.num && 'is-num',
                  column.nowrap && 'is-nowrap',
                  column.fill && 'is-fill',
                  column.main && 'is-main',
                  blank && 'is-blank',
                )}
              >
                ${blank ? '' : content}
              </td>`;
            })}
          </tr>`,
        )}
      </tbody>
    </table>
  </div>`;
}

/** page starts at 1. */
export function Pager({ page, size, total, onPage }) {
  const pages = Math.max(1, Math.ceil(total / size));
  if (total <= size && page === 1) return html`<span class="muted small">${fmt.number(total)} in total</span>`;
  return html`<div class="pager">
    <span class="muted small num">
      ${fmt.number((page - 1) * size + 1)}–${fmt.number(Math.min(total, page * size))} of ${fmt.number(total)}
    </span>
    <div class="row is-tight">
      <${IconButton} small icon="chevron-left" label="Previous page" disabled=${page <= 1} onClick=${() => onPage(page - 1)} />
      <${IconButton} small icon="chevron-right" label="Next page" disabled=${page >= pages} onClick=${() => onPage(page + 1)} />
    </div>
  </div>`;
}

/* ------------------------------------------------------------------ */
/* Forms                                                               */
/* ------------------------------------------------------------------ */

let nextId = 0;
const useId = () => useMemo(() => `kit-${(nextId += 1)}`, []);
const FieldContext = createContext(null);

/** Label, optional hint and error around one control. */
export function Field({ label, hint, error, children }) {
  const id = useId();
  const described = [hint && `${id}-hint`, error && `${id}-error`].filter(Boolean).join(' ') || undefined;
  return html`<div class="field">
    <label class="field-label" for=${id}>${label}</label>
    <${FieldContext.Provider} value=${{ id, described, invalid: Boolean(error) }}>${children}<//>
    ${error && html`<div class="field-error" id=${`${id}-error`}>${error}</div>`}
    ${hint && html`<div class="field-hint" id=${`${id}-hint`}>${hint}</div>`}
  </div>`;
}

function useField() {
  const field = useContext(FieldContext);
  if (!field) return {};
  return { id: field.id, 'aria-describedby': field.described, 'aria-invalid': field.invalid ? 'true' : undefined };
}

export function TextInput({ value, onInput, mono, class: extra, ...rest }) {
  return html`<input
    class=${cls('input', mono && 'mono', extra)}
    value=${value ?? ''}
    onInput=${(event) => onInput(event.currentTarget.value)}
    ...${useField()}
    ...${rest}
  />`;
}

export function TextArea({ value, onInput, mono, rows = 4, ...rest }) {
  return html`<textarea
    class=${cls('input', mono && 'mono')}
    rows=${rows}
    value=${value ?? ''}
    onInput=${(event) => onInput(event.currentTarget.value)}
    ...${useField()}
    ...${rest}
  ></textarea>`;
}

/** Calls onInput with a number, or null while the box is empty. */
export function NumberInput({ value, onInput, unit, ...rest }) {
  return html`<div class="with-unit" style=${{ '--unit': (unit || '').length }}>
    <input
      class="input num"
      type="number"
      inputmode="numeric"
      value=${value ?? ''}
      onInput=${(event) => onInput(event.currentTarget.value === '' ? null : Number(event.currentTarget.value))}
      ...${useField()}
      ...${rest}
    />
    ${unit && html`<span class="unit">${unit}</span>`}
  </div>`;
}

/** options: [{ value, label }] or plain strings. */
export function Select({ value, onChange, options, ...rest }) {
  return html`<select class="select" value=${value} onChange=${(event) => onChange(event.currentTarget.value)} ...${useField()} ...${rest}>
    ${options.map((option) => {
      const item = typeof option === 'string' ? { value: option, label: option } : option;
      return html`<option key=${item.value} value=${item.value} selected=${String(item.value) === String(value)}>${item.label}</option>`;
    })}
  </select>`;
}

export function Toggle({ label, hint, checked, onChange, disabled, bare }) {
  const id = useId();
  const control = html`<button
    class="switch"
    type="button"
    role="switch"
    aria-checked=${String(Boolean(checked))}
    aria-labelledby=${bare ? undefined : id}
    aria-label=${bare ? label : undefined}
    disabled=${disabled}
    onClick=${() => onChange(!checked)}
  >
    <span></span>
  </button>`;
  if (bare) return control;
  return html`<div class="switch-row">
    <div>
      <div class="field-label" id=${id}>${label}</div>
      ${hint && html`<div class="field-hint">${hint}</div>`}
    </div>
    ${control}
  </div>`;
}

export function SearchInput({ value, onInput, placeholder }) {
  return html`<div class="search">
    <${Icon} name="search" />
    <input
      class="input"
      type="search"
      value=${value}
      placeholder=${placeholder}
      aria-label=${placeholder}
      onInput=${(event) => onInput(event.currentTarget.value)}
    />
  </div>`;
}

/** Opens a file picker and hands over the file's text. */
export function FileTextButton({ accept, maxBytes = 1024 * 1024, onText, children, ...rest }) {
  const input = useRef(null);
  const pick = async (event) => {
    const file = event.currentTarget.files[0];
    event.currentTarget.value = '';
    if (!file) return;
    if (file.size > maxBytes) {
      toast(`That file is too large (limit ${fmt.bytes(maxBytes)}).`, 'bad');
      return;
    }
    await onText(await file.text(), file.name);
  };
  return html`<${Button} icon="upload" onClick=${() => input.current.click()} ...${rest}>${children}<//>
    <input class="visually-hidden" type="file" ref=${input} accept=${accept} tabindex="-1" aria-hidden="true" onChange=${pick} />`;
}

/* ------------------------------------------------------------------ */
/* Toasts and dialogs                                                  */
/* ------------------------------------------------------------------ */

function createStore(initial) {
  let state = initial;
  const listeners = new Set();
  return {
    get: () => state,
    set(change) {
      state = typeof change === 'function' ? change(state) : change;
      listeners.forEach((listener) => listener(state));
    },
    use() {
      const [value, setValue] = useState(state);
      useEffect(() => {
        listeners.add(setValue);
        setValue(state);
        return () => listeners.delete(setValue);
      }, []);
      return value;
    },
  };
}

const toasts = createStore([]);

/** Short message at the bottom of the screen. */
export function toast(message, tone) {
  nextId += 1;
  const id = nextId;
  toasts.set((list) => [...list.slice(-2), { id, message, tone }]);
  setTimeout(() => dismissToast(id), tone === 'bad' ? 8000 : 4000);
}

function dismissToast(id) {
  toasts.set((list) => list.filter((item) => item.id !== id));
}

/** Runs an action and reports how it went; returns undefined if it failed. */
export async function attempt(action, success) {
  try {
    const result = await action();
    if (success) toast(success, 'good');
    return result ?? null;
  } catch (error) {
    toast(error.message, 'bad');
    return undefined;
  }
}

function ToastHost() {
  const list = toasts.use();
  const host = useRef(null);
  useLayoutEffect(() => {
    /* A popover sits above open dialogs; reopening moves it to the front. */
    const element = host.current;
    if (!element?.showPopover) return;
    if (element.matches(':popover-open')) element.hidePopover();
    if (list.length) element.showPopover();
  }, [list]);
  return html`<div class="toasts" ref=${host} popover="manual" role="status" aria-live="polite">
    ${list.map(
      (item) => html`<div class="toast" key=${item.id}>
        ${item.tone && html`<${Icon} name=${item.tone === 'bad' ? 'alert' : 'check'} />`}
        <span class="grow">${item.message}</span>
        <${IconButton} small icon="x" label="Dismiss" onClick=${() => dismissToast(item.id)} />
      </div>`,
    )}
  </div>`;
}

/** Modal dialog. Render it only while it's open; onClose also runs on Escape. */
export function Dialog({ title, onClose, actions, wide, children }) {
  const element = useRef(null);
  const close = useRef(onClose);
  close.current = onClose;

  useLayoutEffect(() => {
    const dialog = element.current;
    dialog.showModal();
    const cancel = (event) => {
      event.preventDefault();
      close.current();
    };
    /* Browsers may close a dialog without asking, e.g. on a second Escape. */
    const closed = () => close.current();
    dialog.addEventListener('cancel', cancel);
    dialog.addEventListener('close', closed);
    return () => {
      dialog.removeEventListener('cancel', cancel);
      dialog.removeEventListener('close', closed);
      dialog.close();
    };
  }, []);

  const clickOutside = (event) => {
    if (event.target !== element.current) return;
    const box = element.current.getBoundingClientRect();
    const inside =
      event.clientX >= box.left && event.clientX <= box.right && event.clientY >= box.top && event.clientY <= box.bottom;
    if (!inside) close.current();
  };

  return html`<dialog class=${cls('dialog', wide && 'is-wide')} ref=${element} aria-label=${title} onMouseDown=${clickOutside}>
    <div class="dialog-head">
      <h2 class="dialog-title">${title}</h2>
      <${IconButton} small icon="x" label="Close" onClick=${() => close.current()} />
    </div>
    <div class="dialog-body">${children}</div>
    ${actions && html`<div class="dialog-foot">${actions}</div>`}
  </dialog>`;
}

const question = createStore(null);

/** Asks before something that can't be undone. Resolves to true or false. */
export function confirmDialog({ title, body, confirm = 'Continue', danger = false }) {
  return new Promise((resolve) => {
    question.set({
      title,
      body,
      confirm,
      danger,
      answer(value) {
        question.set(null);
        resolve(value);
      },
    });
  });
}

function QuestionHost() {
  const item = question.use();
  if (!item) return null;
  return html`<${Dialog}
    title=${item.title}
    onClose=${() => item.answer(false)}
    actions=${html`<${Button} onClick=${() => item.answer(false)}>Cancel<//>
      <${Button} kind=${item.danger ? 'danger-solid' : 'primary'} onClick=${() => item.answer(true)}>${item.confirm}<//>`}
  >
    ${item.body}
  <//>`;
}

/** Put one of these at the root of the app; toasts and questions appear in it. */
export function Overlays() {
  return html`<${QuestionHost} /><${ToastHost} />`;
}

/* ------------------------------------------------------------------ */
/* Sign-in                                                             */
/* ------------------------------------------------------------------ */

/** onSubmit(username, password) should throw with a readable message on failure. */
export function LoginScreen({ name, icon, onSubmit, note }) {
  const [username, setUsername] = useState('');
  const [password, setPassword] = useState('');
  const [error, setError] = useState(null);
  const [busy, setBusy] = useState(false);

  const submit = async (event) => {
    event.preventDefault();
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      await onSubmit(username.trim(), password);
    } catch (problem) {
      setError(problem.message);
      setPassword('');
      setBusy(false);
    }
  };

  return html`<main class="login">
    <div class="login-card">
      <${Brand} name=${name} icon=${icon} />
      <form class="card card-body stack" onSubmit=${submit}>
        ${note && html`<${Notice} tone="info">${note}<//>`} ${error && html`<${Notice} tone="bad">${error}<//>`}
        <${Field} label="Username">
          <${TextInput}
            value=${username}
            onInput=${setUsername}
            name="username"
            autocomplete="username"
            autocapitalize="none"
            spellcheck="false"
            required
            autofocus
          />
        <//>
        <${Field} label="Password">
          <${TextInput}
            value=${password}
            onInput=${setPassword}
            type="password"
            name="password"
            autocomplete="current-password"
            required
          />
        <//>
        <${Button} kind="primary" type="submit" wide busy=${busy}>Sign in<//>
      </form>
    </div>
  </main>`;
}

/* ------------------------------------------------------------------ */
/* Charts                                                              */
/* ------------------------------------------------------------------ */

function useWidth() {
  const ref = useRef(null);
  const [width, setWidth] = useState(0);
  useLayoutEffect(() => {
    const element = ref.current;
    setWidth(element.clientWidth);
    const observer = new ResizeObserver(() => setWidth(element.clientWidth));
    observer.observe(element);
    return () => observer.disconnect();
  }, []);
  return [ref, width];
}

/** Round axis steps: 0 / 50 / 100, never 0 / 37 / 74. Base 1024 for bytes. */
function axisTicks(max, base = 10, count = 4) {
  if (max <= 0) return [0, 1];
  const rough = max / count;
  const unit = base ** Math.floor(Math.log(rough) / Math.log(base));
  const steps = base === 1024 ? [1, 2, 4, 8, 16, 32, 64, 128, 256, 512, 1024] : [1, 2, 5, 10];
  const step = Math.max(1, steps.find((factor) => factor * unit >= rough) * unit);
  const ticks = [];
  for (let value = 0; value < max + step; value += step) ticks.push(value);
  return ticks;
}

const axisText = (format) => (value) => (value === 0 ? '0' : format(value));

/** Every n-th label, so neighbours never touch. */
function labelStride(count, plotWidth, labelWidth) {
  return Math.max(1, Math.ceil((labelWidth * count) / Math.max(1, plotWidth)));
}

function roundedTop(x, y, width, height, radius) {
  const r = Math.min(radius, width / 2, height);
  return `M${x} ${y + height}V${y + r}Q${x} ${y} ${x + r} ${y}H${x + width - r}Q${x + width} ${y} ${x + width} ${y + r}V${y + height}Z`;
}

function ChartTip({ x, width, title, rows }) {
  const tip = useRef(null);
  useLayoutEffect(() => {
    const size = tip.current.offsetWidth;
    const left = Math.min(Math.max(0, x - size / 2), Math.max(0, width - size));
    tip.current.style.transform = `translate(${left}px, calc(-100% - 6px))`;
  });
  return html`<div class="chart-tip" ref=${tip} role="status">
    <div class="chart-tip-title">${title}</div>
    ${rows.map(
      (row) => html`<div class="chart-tip-row" key=${row.label}>
        ${row.slot && html`<i class=${`key-line bg-c c${row.slot}`}></i>`}<b>${row.value}</b><span>${row.label}</span>
      </div>`,
    )}
  </div>`;
}

/** Pointer and arrow-key selection shared by the charts along an x axis. */
function useCursor(count) {
  const [active, setActive] = useState(null);
  const keys = (event) => {
    const moves = { ArrowLeft: -1, ArrowRight: 1 };
    if (event.key === 'Escape') setActive(null);
    if (!(event.key in moves)) return;
    event.preventDefault();
    setActive((at) => (at === null ? count - 1 : Math.min(count - 1, Math.max(0, at + moves[event.key]))));
  };
  /* After a tap the readout stays until the reader taps somewhere else. */
  const leave = (event) => event.pointerType === 'mouse' && setActive(null);
  return {
    active: active !== null && active < count ? active : null,
    setActive,
    props: { tabindex: 0, onKeyDown: keys, onPointerLeave: leave, onBlur: () => setActive(null) },
  };
}

const MARGIN = { top: 10, right: 4, bottom: 24 };

function Axes({ ticks, y, left, width, format }) {
  return ticks.map(
    (tick) => html`<g key=${tick}>
      <line class=${tick === 0 ? 'chart-axis' : 'chart-grid'} x1=${left} x2=${width - MARGIN.right} y1=${y(tick)} y2=${y(tick)} />
      <text x=${left - 8} y=${y(tick)} dy="0.32em" text-anchor="end">${axisText(format)(tick)}</text>
    </g>`,
  );
}

/* Rough width of 12px figures; the axis needs it before anything is drawn. */
const textWidth = (text) => String(text).length * 6.8;

/**
 * Stacked columns over time or other ordered steps.
 * data: [{ label, title, values: { key: number } }], series: [{ key, label, slot }]
 */
function ColumnPlot({ data, series, format, height, base, label }) {
  const [box, width] = useWidth();
  const cursor = useCursor(data.length);
  const totals = data.map((item) => series.reduce((sum, { key }) => sum + (item.values[key] || 0), 0));
  const ticks = axisTicks(Math.max(0, ...totals), base);
  const top = ticks[ticks.length - 1];
  const left = Math.max(...ticks.map((tick) => textWidth(axisText(format)(tick)))) + 12;
  const plotWidth = Math.max(0, width - left - MARGIN.right);
  const plotHeight = height - MARGIN.top - MARGIN.bottom;
  const y = (value) => MARGIN.top + plotHeight * (1 - value / top);
  const band = plotWidth / Math.max(1, data.length);
  const bar = Math.min(24, Math.max(1, band - 2 > 8 ? band * 0.7 : band - 1));
  const stride = labelStride(data.length, plotWidth, Math.max(...data.map((item) => textWidth(item.label)), 10) + 14);
  const at = cursor.active;
  /* Labels near the right edge end at the edge instead of running past it. */
  const xLabelAt = (text, center) => {
    const outside = center + textWidth(text) / 2 > width;
    return html`<text x=${outside ? width : center} y=${height - 6} text-anchor=${outside ? 'end' : 'middle'}>${text}</text>`;
  };

  return html`<div class="chart" ref=${box} role="group" aria-label=${label} ...${cursor.props}>
    ${width > 0 &&
    html`<svg height=${height} aria-hidden="true">
      <${Axes} ticks=${ticks} y=${y} left=${left} width=${width} format=${format} />
      ${data.map((item, index) => {
        const x = left + band * index + (band - bar) / 2;
        let sum = 0;
        const parts = series.filter(({ key }) => item.values[key] > 0);
        return html`<g key=${index} class=${cls('chart-bar', at !== null && at !== index && 'is-dim')}>
          ${parts.map(({ key, slot }, order) => {
            const bottomY = y(sum) - (order > 0 ? 2 : 0);
            sum += item.values[key];
            const size = Math.max(1, bottomY - y(sum));
            const last = order === parts.length - 1;
            return html`<path key=${key} class=${`fill-c c${slot}`} d=${roundedTop(x, bottomY - size, bar, size, last ? 4 : 0)} />`;
          })}
          ${(data.length - 1 - index) % stride === 0 && xLabelAt(item.label, left + band * (index + 0.5))}
          <rect
            x=${left + band * index}
            y=${MARGIN.top}
            width=${band}
            height=${plotHeight}
            fill="transparent"
            onPointerEnter=${() => cursor.setActive(index)}
            onPointerDown=${() => cursor.setActive(index)}
          />
        </g>`;
      })}
    </svg>`}
    ${at !== null &&
    html`<${ChartTip}
      x=${left + band * (at + 0.5)}
      width=${width}
      title=${data[at].title || data[at].label}
      rows=${series.map(({ key, label: name, slot }) => ({
        label: name,
        value: format(data[at].values[key] || 0),
        slot: series.length > 1 && slot,
      }))}
    />`}
  </div>`;
}

/** Lines over time, with a crosshair that reads out every series. */
function LinePlot({ data, series, format, height, base, label }) {
  const [box, width] = useWidth();
  const cursor = useCursor(data.length);
  const max = Math.max(0, ...data.flatMap((item) => series.map(({ key }) => item.values[key] || 0)));
  const ticks = axisTicks(max, base);
  const top = ticks[ticks.length - 1];
  const left = Math.max(...ticks.map((tick) => textWidth(axisText(format)(tick)))) + 12;
  const plotWidth = Math.max(0, width - left - MARGIN.right - 6);
  const plotHeight = height - MARGIN.top - MARGIN.bottom;
  const x = (index) => left + (data.length > 1 ? (plotWidth * index) / (data.length - 1) : plotWidth / 2);
  const y = (value) => MARGIN.top + plotHeight * (1 - value / top);
  const stride = labelStride(data.length, plotWidth, Math.max(...data.map((item) => textWidth(item.label)), 10) + 18);
  const at = cursor.active;

  const move = (event) => {
    const offset = event.clientX - box.current.getBoundingClientRect().left - left;
    const index = Math.round((offset / Math.max(1, plotWidth)) * (data.length - 1));
    cursor.setActive(Math.min(data.length - 1, Math.max(0, index)));
  };

  return html`<div
    class="chart"
    ref=${box}
    role="group"
    aria-label=${label}
    ...${cursor.props}
    onPointerMove=${move}
    onPointerDown=${move}
  >
    ${width > 0 &&
    html`<svg height=${height} aria-hidden="true">
      <${Axes} ticks=${ticks} y=${y} left=${left} width=${width} format=${format} />
      ${data.map(
        (item, index) =>
          (data.length - 1 - index) % stride === 0 &&
          html`<text
            key=${index}
            x=${x(index)}
            y=${height - 6}
            text-anchor=${index === data.length - 1 ? 'end' : index === 0 ? 'start' : 'middle'}
            >${item.label}</text
          >`,
      )}
      ${at !== null && html`<line class="chart-cross" x1=${x(at)} x2=${x(at)} y1=${MARGIN.top} y2=${y(0)} />`}
      ${series.map(({ key, slot }) => {
        const points = data.map((item, index) => `${x(index)} ${y(item.values[key] || 0)}`);
        const end = at ?? data.length - 1;
        return html`<g key=${key} class=${`c${slot}`}>
          ${series.length === 1 &&
          html`<path class="chart-area fill-c" d=${`M${x(0)} ${y(0)}L${points.join('L')}L${x(data.length - 1)} ${y(0)}Z`} />`}
          <path class="chart-line stroke-c" d=${`M${points.join('L')}`} />
          <circle class="chart-dot fill-c" cx=${x(end)} cy=${y(data[end].values[key] || 0)} r="5" />
        </g>`;
      })}
    </svg>`}
    ${at !== null &&
    html`<${ChartTip}
      x=${x(at)}
      width=${width}
      title=${data[at].title || data[at].label}
      rows=${series.map(({ key, label: name, slot }) => ({
        label: name,
        value: format(data[at].values[key] || 0),
        slot: series.length > 1 && slot,
      }))}
    />`}
  </div>`;
}

/** Ranked horizontal bars: data [{ label, values: { [key]: number }, note }]. */
function BarPlot({ data, series, format, label }) {
  const { key } = series[0];
  const max = Math.max(1, ...data.map((item) => item.values[key] || 0));
  return html`<ul class="barlist" aria-label=${label}>
    ${data.map(
      (item) => html`<li key=${item.label} title=${item.note ? `${item.label}: ${item.note}` : item.label}>
        <span class="barlist-name">${item.label}</span>
        <span class="barlist-bar" style=${{ width: `${Math.max(0.5, ((item.values[key] || 0) / max) * 100)}%` }}></span>
        <span class="barlist-value">${format(item.values[key] || 0)}</span>
      </li>`,
    )}
  </ul>`;
}

/**
 * A chart in a card, with a legend (two or more series) and a button that
 * shows the same numbers as a table.
 *
 * type: 'columns' | 'lines' | 'bars'
 * data: [{ label, title?, note?, values: { key: number } }]
 * series: [{ key, label, slot }], slot 1-8 in order
 * base: 1024 when the values are bytes, so the axis lands on round sizes
 */
export function ChartCard({ title, sub, type, data, series, format = fmt.number, height = 220, base = 10, xLabel = '', empty, actions }) {
  const [asTable, setAsTable] = useState(false);
  const Plot = { columns: ColumnPlot, lines: LinePlot, bars: BarPlot }[type];
  const hasData = data.some((item) => series.some(({ key }) => item.values[key] > 0));
  const table = () => html`<${Table}
    cards=${false}
    rowKey=${(row) => row.label}
    rows=${type === 'bars' ? data : [...data].reverse()}
    columns=${[
      { key: 'label', label: xLabel, render: (row) => row.title || row.label },
      ...series.map(({ key, label }) => ({ key, label, num: true, render: (row) => format(row.values[key] || 0) })),
    ]}
  />`;
  return html`<${Card}
    title=${title}
    sub=${sub}
    actions=${html`${actions}${hasData &&
    html`<${IconButton}
      small
      icon=${asTable ? 'chart' : 'table'}
      label=${asTable ? 'Show as a chart' : 'Show as a table'}
      onClick=${() => setAsTable(!asTable)}
    />`}`}
  >
    ${!hasData
      ? html`<${Empty} icon="chart" title=${empty || 'No data for this period yet'} />`
      : asTable
        ? html`<div class="chart-table">${table()}</div>`
        : html`${series.length > 1 &&
            html`<ul class="legend">
              ${series.map(
                ({ key, label, slot }) => html`<li key=${key}><i class=${`swatch bg-c c${slot}`}></i>${label}</li>`,
              )}
            </ul>`}
            <${Plot} data=${data} series=${series} format=${format} height=${height} base=${base} label=${title} />`}
  <//>`;
}

/** Tiny trend line for a stat tile; the last point carries the accent. */
export function Sparkline({ values, height = 28 }) {
  const [box, width] = useWidth();
  const max = Math.max(1, ...values);
  const x = (index) => 4 + ((width - 8) * index) / Math.max(1, values.length - 1);
  const y = (value) => height - 4 - (height - 8) * (value / max);
  return html`<div class="chart spark" ref=${box} aria-hidden="true">
    ${width > 0 &&
    html`<svg height=${height}>
      <path class="chart-line" stroke="var(--c-rest)" d=${`M${values.map((value, index) => `${x(index)} ${y(value)}`).join('L')}`} />
      <circle class="chart-dot fill-c c1" cx=${x(values.length - 1)} cy=${y(values[values.length - 1])} r="4" />
    </svg>`}
  </div>`;
}
