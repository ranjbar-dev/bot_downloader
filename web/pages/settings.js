import {
  Ago, Badge, Button, Card, Dialog, Facts, Field, FileTextButton, Loaded, Notice, NumberInput, Page, Table, Tabs, TextArea,
  TextInput, Toggle, api, attempt, confirmDialog, fmt, html, setParams, toast, useLoad, useState,
} from '../kit.js';
import { siteName, useLive } from '../common.js';

const TABS = [
  { value: '', label: 'Downloads' },
  { value: 'telegram', label: 'Telegram' },
  { value: 'sites', label: 'Sites' },
  { value: 'ytdlp', label: 'yt-dlp' },
  { value: 'account', label: 'Account' },
];

export function Settings({ params }) {
  const data = useLoad(() => api.get('/settings'), []);
  const tab = params.tab ?? '';
  const Current = { '': Limits, telegram: Telegram, sites: Sites, ytdlp: YtDlp, account: Account }[tab] ?? Limits;
  return html`<${Page} title="Settings">
    <${Tabs} tabs=${TABS} value=${tab} onChange=${(value) => setParams({ tab: value })} />
    <${Loaded} from=${data}>${(all) => html`<${Current} key=${tab} all=${all} reload=${data.reload} />`}<//>
  <//>`;
}

/**
 * A draft of some settings. Only what was changed gets saved; if the server
 * refuses a value, the message appears at that field.
 */
function useDraft(settings, reload) {
  const [changes, setChanges] = useState({});
  const [errors, setErrors] = useState({});
  const [saving, setSaving] = useState(false);
  const changed = Object.keys(changes).length > 0;

  const save = async () => {
    setSaving(true);
    setErrors({});
    try {
      await api.put('/settings', changes);
      setChanges({});
      toast('Saved', 'good');
      await reload();
    } catch (error) {
      if (error.data?.field) setErrors({ [error.data.field]: error.message });
      else toast(error.message, 'bad');
    } finally {
      setSaving(false);
    }
  };

  return {
    value: (name) => (name in changes ? changes[name] : settings[name]),
    error: (name) => errors[name],
    set: (name) => (value) =>
      setChanges((old) => {
        const next = { ...old, [name]: value };
        if (JSON.stringify(value) === JSON.stringify(settings[name])) delete next[name];
        return next;
      }),
    foot: html`<div class="row is-end">
      ${changed && html`<${Button} onClick=${() => { setChanges({}); setErrors({}); }}>Undo<//>`}
      <${Button} kind="primary" disabled=${!changed} busy=${saving} onClick=${save}>Save<//>
    </div>`,
  };
}

function Amount({ draft, name, label, hint, unit, ...rest }) {
  return html`<${Field} label=${label} hint=${hint} error=${draft.error(name)}>
    <${NumberInput} value=${draft.value(name)} onInput=${draft.set(name)} unit=${unit} min="1" step="1" ...${rest} />
  <//>`;
}

/** The server counts in MB, people in GB. */
function Gigabytes({ draft, name, label, hint }) {
  const megabytes = draft.value(name);
  const shown = megabytes === null ? null : Math.round((megabytes / 1024) * 100) / 100;
  return html`<${Field} label=${label} hint=${hint} error=${draft.error(name)}>
    <${NumberInput} value=${shown} unit="GB" min="0.1" step="0.5"
      onInput=${(value) => draft.set(name)(value === null ? null : Math.round(value * 1024))} />
  <//>`;
}

function Limits({ all, reload }) {
  const { settings } = all;
  const links = useDraft(settings, reload);
  const sizes = useDraft(settings, reload);
  const queue = useDraft(settings, reload);
  const minutes = links.value('link_minutes');
  return html`<div class="grid" style=${{ '--min': '320px', alignItems: 'start' }}>
    <${Card} title="Direct links" foot=${links.foot}>
      <div class="stack">
        <${Amount} draft=${links} name="link_minutes" label="Links work for" unit="minutes"
          hint=${`That is ${fmt.duration((minutes ?? 0) * 60)}. The files are deleted when their last link ends.`} />
        <p class="muted small">New links start with ${all.public_url}/d/</p>
      </div>
    <//>
    <${Card} title="Sizes and disk" foot=${sizes.foot}>
      <div class="stack">
        <${Amount} draft=${sizes} name="telegram_max_mb" label="Largest file sent in Telegram" unit="MB"
          hint=${all.local_server ? 'Telegram takes up to 2000 MB. Bigger files get only a direct link.' : 'Without an own Bot API server, Telegram takes only 50 MB.'} />
        <${Gigabytes} draft=${sizes} name="max_file_mb" label="Largest download" hint="Bigger files are refused." />
        <${Gigabytes} draft=${sizes} name="cache_max_mb" label="Room for downloads" hint="When it's full, the oldest files go first." />
        <${Gigabytes} draft=${sizes} name="min_free_mb" label="Keep free on the disk" hint="New downloads are refused below this." />
      </div>
    <//>
    <${Card} title="Queue" foot=${queue.foot}>
      <div class="stack">
        <${Amount} draft=${queue} name="workers" label="Downloads at the same time" />
        <${Amount} draft=${queue} name="queue_limit" label="Waiting requests at most" hint="Beyond this, people are asked to try again later." />
        <${Amount} draft=${queue} name="job_timeout_minutes" label="Give up a download after" unit="minutes" />
        <${Amount} draft=${queue} name="rate_limit_count" label="Requests per person" />
        <${Amount} draft=${queue} name="rate_limit_minutes" label="… within" unit="minutes" />
        <${Amount} draft=${queue} name="history_days" label="Keep the history for" unit="days" />
      </div>
    <//>
  </div>`;
}

function Telegram({ all, reload }) {
  const { settings } = all;
  const live = useLive();
  const bot = live.health?.bot ?? all.bot;
  const gate = useDraft(settings, reload);
  const texts = useDraft(settings, reload);
  const [replacing, setReplacing] = useState(false);
  const channel = gate.value('gate_channel');
  return html`<div class="grid" style=${{ '--min': '320px', alignItems: 'start' }}>
    <${Card} title="Bot">
      <div class="stack">
        <${Facts} items=${[
          ['Status', html`<${Badge} tone=${bot.state === 'running' ? 'good' : 'bad'}>${bot.state === 'running' ? 'Connected' : 'Not connected'}<//>`],
          bot.username && ['Name', html`<a href=${`https://t.me/${bot.username}`} target="_blank" rel="noreferrer noopener">@${bot.username}</a>`],
          ['Bot id', html`<span class="mono">${all.bot_id ?? 'no token set'}</span>`],
          ['Server', all.local_server ? 'Own Bot API server' : 'Public Bot API server'],
        ]} />
        ${bot.problem && html`<${Notice} tone="bad">${bot.problem}<//>`}
        <div><${Button} icon="key" onClick=${() => setReplacing(true)}>${all.bot_id ? 'Replace token' : 'Set token'}<//></div>
      </div>
    <//>
    <${Card} title="Channel gate" foot=${gate.foot}>
      <div class="stack">
        <${Toggle} label="Only for channel members" hint="People have to join your channel before they can use the bot."
          checked=${gate.value('gate_enabled')} onChange=${gate.set('gate_enabled')} />
        <${Field} label="Channel id" error=${gate.error('gate_channel')} hint="Looks like -1001234567890. The bot has to be an admin of the channel.">
          <${TextInput} mono value=${channel ?? ''} inputmode="text"
            onInput=${(text) => gate.set('gate_channel')(/^-?\d+$/.test(text.trim()) ? Number(text.trim()) : text.trim() || null)} />
        <//>
        <${Field} label="Invite link" error=${gate.error('gate_invite_link')}>
          <${TextInput} value=${gate.value('gate_invite_link')} onInput=${gate.set('gate_invite_link')} placeholder="https://t.me/…" />
        <//>
      </div>
    <//>
    <${Card} title="Messages" foot=${texts.foot}>
      <div class="stack">
        <${Field} label="Start message" error=${texts.error('start_message')}
          hint=${settings.gate_enabled ? 'A sentence about the channel is added at the end.' : 'What people see when they open the bot.'}>
          <${TextArea} value=${texts.value('start_message')} onInput=${texts.set('start_message')} rows=${4} />
        <//>
        <${Amount} draft=${texts} name="broadcast_per_second" label="Broadcast speed" unit="messages per second" hint="Telegram allows about 30." />
      </div>
    <//>
    ${replacing && html`<${TokenDialog} onClose=${() => setReplacing(false)} onDone=${reload} />`}
  </div>`;
}

function TokenDialog({ onClose, onDone }) {
  const [token, setToken] = useState('');
  const [error, setError] = useState(null);
  const save = async () => {
    setError(null);
    try {
      const { username } = await api.put('/bot-token', { token });
      toast(`Connected to @${username}`, 'good');
      onClose();
      onDone();
    } catch (problem) {
      setError(problem.message);
    }
  };
  return html`<${Dialog} title="Bot token" onClose=${onClose}
    actions=${html`<${Button} onClick=${onClose}>Cancel<//><${Button} kind="primary" disabled=${!token.trim()} onClick=${save}>Check and save<//>`}>
    <div class="stack">
      <p>Get the token from @BotFather in Telegram. It's checked before it replaces the old one.</p>
      <${Field} label="Token" error=${error}>
        <${TextInput} mono value=${token} onInput=${setToken} autocomplete="off" spellcheck="false" placeholder="123456789:AAE…" />
      <//>
    </div>
  <//>`;
}

function Sites({ all, reload }) {
  const [editing, setEditing] = useState(null);
  const { settings } = all;
  const toggle = async (site) => {
    const off = new Set(settings.disabled_sites);
    if (site.enabled) off.add(site.name);
    else off.delete(site.name);
    await attempt(() => api.put('/settings', { disabled_sites: [...off] }), site.enabled ? `${site.label} is off` : `${site.label} is on`);
    await reload();
  };
  const current = all.sites.find((site) => site.name === editing);
  return html`<${Card} flush>
      <${Table} rows=${all.sites} rowKey=${(site) => site.name}
        columns=${[
          { key: 'label', label: 'Site', main: true, render: (site) => html`<span class="strong">${site.label}</span>` },
          {
            key: 'extra', label: 'Access',
            render: (site) => html`<span class="row">
              ${site.cookies_at && html`<${Badge} tone="info" icon="key">Cookies<//>`}
              ${site.proxy && html`<${Badge} tone="info" icon="shield">Proxy<//>`}
              ${site.access
                ? html`<span class="muted">Same as ${siteName(site.access)}</span>`
                : !site.cookies_at && !site.proxy && html`<span class="muted">Direct</span>`}
            </span>`,
          },
          { key: 'on', label: 'On', render: (site) => html`<${Toggle} bare label=${site.label} checked=${site.enabled} onChange=${() => toggle(site)} />` },
          {
            key: 'do', label: '',
            render: (site) =>
              !site.access &&
              html`<div class="cell-actions"><${Button} small icon="edit" onClick=${() => setEditing(site.name)}>Change<//></div>`,
          },
        ]} />
    <//>
    ${current && html`<${SiteDialog} key=${current.name} site=${current} proxies=${settings.site_proxies} onClose=${() => setEditing(null)} reload=${reload} />`}`;
}

/** Cookies and proxy: two ways around sites that turn the server away. */
function SiteDialog({ site, proxies, onClose, reload }) {
  const [proxy, setProxy] = useState(site.proxy);
  const [error, setError] = useState(null);
  const saveCookies = async (text) => {
    if ((await attempt(() => api.put(`/sites/${site.name}/cookies`, { text }), 'Cookies saved')) !== undefined) await reload();
  };
  const removeCookies = async () => {
    const sure = await confirmDialog({ title: `Remove the ${site.label} cookies?`, body: 'Posts that need a login stop working.', confirm: 'Remove', danger: true });
    if (sure && (await attempt(() => api.del(`/sites/${site.name}/cookies`), 'Cookies removed')) !== undefined) await reload();
  };
  const saveProxy = async () => {
    setError(null);
    try {
      await api.put('/settings', { site_proxies: { ...proxies, [site.name]: proxy.trim() } });
      toast('Saved', 'good');
      await reload();
    } catch (problem) {
      setError(problem.message);
    }
  };
  return html`<${Dialog} title=${site.label} onClose=${onClose} actions=${html`<${Button} kind="primary" onClick=${onClose}>Close<//>`}>
    <div class="stack" style=${{ '--gap': '22px' }}>
      <div class="stack" style=${{ '--gap': '10px' }}>
        <h3 class="card-title">Cookies</h3>
        <p class="muted">For posts that need a login, or when the site takes the server for a robot. Export a cookies.txt file from a
          browser that is signed in. Use a spare account: sites sometimes lock accounts used this way.</p>
        ${site.cookies_at && html`<${Badge} tone="good">Saved <${Ago} time=${site.cookies_at} /><//>`}
        <div class="row">
          <${FileTextButton} accept=".txt,text/plain" onText=${saveCookies}>${site.cookies_at ? 'Replace file' : 'Choose cookies.txt'}<//>
          ${site.cookies_at && html`<${Button} kind="danger" icon="trash" onClick=${removeCookies}>Remove<//>`}
        </div>
      </div>
      <div class="stack" style=${{ '--gap': '10px' }}>
        <h3 class="card-title">Proxy</h3>
        <${Field} label="Address" error=${error} hint="Sends all traffic for this site through another server. Leave empty for a direct connection.">
          <${TextInput} mono value=${proxy} onInput=${setProxy} placeholder="socks5h://user:password@host:1080" spellcheck="false" autocomplete="off" />
        <//>
        <div class="row is-end"><${Button} disabled=${proxy.trim() === site.proxy} onClick=${saveProxy}>Save proxy<//></div>
      </div>
    </div>
  <//>`;
}

function YtDlp({ all, reload }) {
  const live = useLive();
  const status = live.health?.ytdlp ?? all.ytdlp;
  const draft = useDraft(all.settings, reload);
  return html`<div class="grid" style=${{ '--min': '320px', alignItems: 'start' }}>
    <${Card} title="Version" sub="The program that does the downloading. When many downloads fail, update it first.">
      <div class="stack">
        <${Facts} items=${[
          ['Installed', status.version ?? 'not installed'],
          ['Last check', status.checked_at ? html`<${Ago} time=${status.checked_at} />` : 'not since the bot started'],
        ]} />
        ${status.result && !status.updating && html`<${Notice} tone=${status.failed ? 'bad' : 'good'}>${status.result}<//>`}
        <div><${Button} icon="refresh" busy=${status.updating} onClick=${() => attempt(() => api.post('/ytdlp/update'), 'Looking for a new version')}>
          ${status.updating ? 'Updating' : 'Update now'}
        <//></div>
      </div>
    <//>
    <${Card} title="Automatic updates" foot=${draft.foot}>
      <div class="stack">
        <${Toggle} label="Update every day" checked=${draft.value('ytdlp_auto_update')} onChange=${draft.set('ytdlp_auto_update')} />
        <${Toggle} label="Use nightly versions" hint="They fix broken sites sooner, but are tested less."
          checked=${draft.value('ytdlp_nightly')} onChange=${draft.set('ytdlp_nightly')} />
      </div>
    <//>
  </div>`;
}

function Account() {
  const { user, onSignOut } = useLive();
  const [current, setCurrent] = useState('');
  const [password, setPassword] = useState('');
  const [error, setError] = useState({});
  const change = async (event) => {
    event.preventDefault();
    setError({});
    try {
      await api.post('/password', { current, password });
      toast('Password changed. Please sign in again.', 'good');
      onSignOut();
    } catch (problem) {
      if (problem.data?.field) setError({ [problem.data.field]: problem.message });
      else toast(problem.message, 'bad');
    }
  };
  const everywhere = async () => {
    const sure = await confirmDialog({ title: 'Sign out everywhere?', body: 'Every browser has to sign in again, including this one.', confirm: 'Sign out' });
    if (sure && (await attempt(() => api.post('/logout', { everywhere: true }))) !== undefined) onSignOut();
  };
  return html`<div class="grid" style=${{ '--min': '320px', alignItems: 'start' }}>
    <${Card} title="Change password" sub=${`For ${user}`}>
      <form class="stack" onSubmit=${change}>
        <input class="visually-hidden" type="text" name="username" autocomplete="username" value=${user} readonly tabindex="-1" aria-hidden="true" />
        <${Field} label="Current password" error=${error.current}>
          <${TextInput} type="password" autocomplete="current-password" value=${current} onInput=${setCurrent} required />
        <//>
        <${Field} label="New password" error=${error.password} hint="At least 10 characters.">
          <${TextInput} type="password" autocomplete="new-password" value=${password} onInput=${setPassword} required minlength="10" />
        <//>
        <div class="row is-end"><${Button} kind="primary" type="submit">Change password<//></div>
      </form>
    <//>
    <${Card} title="Logins" sub="A login ends after 30 days, or after 7 days without use.">
      <${Button} icon="logout" onClick=${everywhere}>Sign out everywhere<//>
    <//>
  </div>`;
}
