/* The igsave dashboard: sign-in, navigation and live data. Each page has its
 * own file in pages/, everything visual comes from kit.js. */

import { AppShell, LoginScreen, Notice, Overlays, api, configureApi, html, render, useEffect, useEvents, useRoute, useState } from './kit.js';
import { Live } from './common.js';
import { Overview } from './pages/overview.js';
import { Queue } from './pages/queue.js';
import { Downloads } from './pages/downloads.js';
import { Files } from './pages/files.js';
import { Users } from './pages/users.js';
import { Broadcast } from './pages/broadcast.js';
import { Settings } from './pages/settings.js';
import { Logs } from './pages/logs.js';

configureApi({ base: '/api/admin', headers: { 'X-Requested-With': 'igsave' } });

const PAGES = {
  '/': Overview,
  '/queue': Queue,
  '/downloads': Downloads,
  '/files': Files,
  '/users': Users,
  '/broadcast': Broadcast,
  '/settings': Settings,
  '/logs': Logs,
};

const LOG_LINES = 2000;

function Panel({ user, onSignOut }) {
  const { path, params } = useRoute();
  const [live, setLive] = useState({ queue: [], health: null, broadcasts: [], log: [] });
  const update = (name) => (data) => setLive((old) => ({ ...old, [name]: data }));
  const connection = useEvents(path === '/logs' ? '/events?logs=0' : '/events', {
    queue: update('queue'),
    health: update('health'),
    broadcasts: update('broadcasts'),
    log: (lines) =>
      setLive((old) => {
        /* After a reconnect the server starts from the beginning again. */
        const last = old.log.at(-1)?.id ?? 0;
        const fresh = lines[0].id === 1 || lines[0].id > last + 1 ? lines : [...old.log, ...lines.filter((line) => line.id > last)];
        return { ...old, log: fresh.slice(-LOG_LINES) };
      }),
  });

  const problem = live.health && live.health.bot.state !== 'running' && live.health.bot.state !== 'starting';
  const nav = [
    { path: '/', label: 'Overview', icon: 'home', count: problem ? 1 : 0, tone: 'bad' },
    { path: '/queue', label: 'Queue', icon: 'layers', count: live.queue.length },
    { path: '/downloads', label: 'Downloads', icon: 'download' },
    { path: '/files', label: 'Files on disk', icon: 'folder' },
    { path: '/users', label: 'Users', icon: 'users' },
    { path: '/broadcast', label: 'Broadcast', icon: 'send' },
    { heading: 'System' },
    { path: '/settings', label: 'Settings', icon: 'sliders' },
    { path: '/logs', label: 'Logs', icon: 'terminal' },
  ];
  const Current = PAGES[path] ?? Overview;

  return html`<${Live.Provider} value=${{ ...live, connection, user, onSignOut }}>
    <${AppShell} name="igsave" icon="download" nav=${nav} path=${path} user=${user} onLogout=${onSignOut}>
      ${connection === 'offline' &&
      html`<div class="page stack"><${Notice} tone="warn">No live connection to the server. Trying again…<//></div><br />`}
      <${Current} key=${path} params=${params} />
    <//>
  <//>`;
}

function App() {
  /* undefined: not known yet, null: signed out */
  const [user, setUser] = useState(undefined);
  const [problem, setProblem] = useState(null);

  const load = async () => {
    setProblem(null);
    try {
      const me = await api.get('/me', { anonymous: true });
      setUser(me.username);
    } catch (error) {
      if (error.status === 401) setUser(null);
      else setProblem(error.message);
    }
  };

  useEffect(() => {
    configureApi({ onUnauthorized: () => setUser(null) });
    load();
  }, []);

  const signIn = async (username, password) => {
    await api.post('/login', { username, password }, { anonymous: true });
    await load();
  };
  const signOut = async () => {
    try {
      await api.post('/logout', {});
    } finally {
      setUser(null);
    }
  };

  let content = null;
  if (problem) content = html`<main class="login"><${Notice} tone="bad">${problem}<//></main>`;
  else if (user === null) content = html`<${LoginScreen} name="igsave" icon="download" onSubmit=${signIn} />`;
  else if (user) content = html`<${Panel} user=${user} onSignOut=${signOut} />`;
  return html`${content}<${Overlays} />`;
}

document.body.replaceChildren();
render(html`<${App} />`, document.body);
