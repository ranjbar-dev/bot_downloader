/* Shows every component of the kit with made-up data. Serve the repository root
 * (python -m http.server) and open /docs/kit/demo.html. Not part of the binary. */
import {
  html, render, useState, useRoute, AppShell, Page, Card, Grid, Stats, StatTile, Meter, Progress, Badge, Notice, Facts, Table,
  Pager, Field, TextInput, TextArea, NumberInput, Select, Toggle, SearchInput, Button, IconButton, CopyButton, Tabs,
  Segments, Dialog, Overlays, ChartCard, LoginScreen, Empty, Countdown, Ago, confirmDialog, toast, fmt,
} from '../../web/kit.js';

const now = Math.floor(Date.now() / 1000);
const day = (back) => new Date(Date.now() - back * 86400000).toISOString().slice(0, 10);
const wave = (index, size) => Math.round(size * (1 + Math.sin(index * 1.7) * 0.5 + Math.cos(index * 0.6) * 0.4));

const perDay = Array.from({ length: 30 }, (_, index) => ({
  label: fmt.day(day(29 - index)),
  values: { done: wave(index, 40), failed: Math.round(wave(index + 3, 4)) },
}));
const traffic = Array.from({ length: 24 }, (_, hour) => ({
  label: `${String(hour).padStart(2, '0')}:00`,
  values: { down: wave(hour, 2.4e9), up: wave(hour + 5, 4e8) },
}));
const sites = ['Instagram', 'YouTube', 'X (Twitter)', 'TikTok', 'A site with quite a long name', 'Spotify'].map((label, index) => ({
  label, values: { count: Math.round(412 / (index + 1)) },
}));
const people = [
  { id: 1, name: 'Sara Ahmadi', state: 'good', bytes: 48.2e9, seen: now - 40 },
  { id: 2, name: 'A person with a really long display name that needs cutting', state: 'warn', bytes: 1.4e9, seen: now - 5400 },
  { id: 3, name: 'Ali', state: 'bad', bytes: 0, seen: now - 86400 * 40 },
];

function Overview() {
  return html`<${Page} title="Overview" sub="Made-up numbers" actions=${html`<${Button} icon="refresh">Refresh<//><${Button} kind="primary" icon="plus">New account<//>`}>
    <${Notice} tone="warn">The certificate expires in 9 days.<//>
    <${Stats}>
      <${StatTile} label="Downloads today" value="1,284" delta=${{ text: '+12%', good: true }} hint="vs yesterday" trend=${[4, 6, 5, 9, 12, 8, 14]} />
      <${StatTile} label="Success rate" value="96%" delta=${{ text: '-2 points', good: false }} hint="last 7 days" />
      <${StatTile} label="Traffic" value="1.2 TB" hint="this month" />
      <${StatTile} label="People" value="312" hint="18 new this week" />
    <//>
    <${ChartCard} title="Downloads per day" sub="Last 30 days" type="columns" data=${perDay} xLabel="Day"
      series=${[{ key: 'done', label: 'Completed', slot: 1 }, { key: 'failed', label: 'Failed', slot: 2 }]} />
    <${Grid} min=${340}>
      <${ChartCard} title="Traffic today" sub="Per hour" type="lines" data=${traffic} xLabel="Hour" format=${fmt.bytes} base=${1024}
        series=${[{ key: 'down', label: 'Download', slot: 1 }, { key: 'up', label: 'Upload', slot: 2 }]} />
      <${ChartCard} title="By site" sub="Last 30 days" type="bars" data=${sites} xLabel="Site" series=${[{ key: 'count', label: 'Downloads', slot: 1 }]} />
      <${Card} title="Disk"><div class="stack">
        <${Meter} label="Downloads" value=${12} max=${30} text="12 GB of 30 GB" />
        <${Meter} label="Whole disk" value=${62} max=${75} text="62 GB of 75 GB" />
        <${Meter} label="Memory" value=${7.4} max=${7.6} text="7.4 GB of 7.6 GB" />
      </div><//>
      <${ChartCard} title="Nothing here" type="columns" data=${[]} series=${[{ key: 'a', label: 'A', slot: 1 }]} />
    <//>
  <//>`;
}

function People() {
  const [search, setSearch] = useState('');
  const [open, setOpen] = useState(false);
  const remove = async (row) => {
    if (await confirmDialog({ title: `Delete ${row.name}?`, body: 'Their devices are disconnected right away.', confirm: 'Delete', danger: true })) toast('Deleted', 'good');
  };
  return html`<${Page} title="Users" actions=${html`<${Button} kind="primary" icon="plus" onClick=${() => setOpen(true)}>Add user<//>`}>
    <div class="filters"><${SearchInput} value=${search} onInput=${setSearch} placeholder="Search users" />
      <${Select} value="all" onChange=${() => {}} options=${[{ value: 'all', label: 'Everyone' }, 'Banned']} /></div>
    <${Card} flush foot=${html`<${Pager} page=${2} size=${3} total=${9} onPage=${() => {}} />`}>
      <${Table} rows=${people} rowKey=${(row) => row.id} onRow=${() => setOpen(true)} columns=${[
        { key: 'name', label: 'Name', main: true, fill: true, render: (row) => html`<span class="clip strong">${row.name}</span>` },
        { key: 'state', label: 'State', render: (row) => html`<${Badge} tone=${row.state}>${{ good: 'Active', warn: 'Expiring', bad: 'Blocked' }[row.state]}<//>` },
        { key: 'bytes', label: 'Traffic', num: true, render: (row) => fmt.bytes(row.bytes) },
        { key: 'seen', label: 'Last seen', nowrap: true, render: (row) => html`<${Ago} time=${row.seen} />` },
        { key: 'do', label: '', render: (row) => html`<div class="cell-actions"><${CopyButton} text=${row.name} label="Copy name" /><${IconButton} small icon="trash" label="Delete" onClick=${() => remove(row)} /></div>` },
      ]} />
    <//>
    ${open && html`<${Dialog} title="Sara Ahmadi" onClose=${() => setOpen(false)} actions=${html`<${Button} onClick=${() => setOpen(false)}>Cancel<//><${Button} kind="primary" onClick=${() => { setOpen(false); toast('Saved', 'good'); }}>Save<//>`}>
      <div class="stack"><${Facts} items=${[['Created', fmt.dateTime(now - 9e5)], ['Expires in', html`<${Countdown} time=${now + 7300} />`]]} />
      <${Field} label="Name"><${TextInput} value="Sara Ahmadi" onInput=${() => {}} /><//></div>
    <//>`}
  <//>`;
}

function Settings() {
  const [on, setOn] = useState(true);
  const [tab, setTab] = useState('a');
  const [range, setRange] = useState('30');
  return html`<${Page} title="Settings">
    <${Tabs} value=${tab} onChange=${setTab} tabs=${[{ value: 'a', label: 'General' }, { value: 'b', label: 'Limits' }, { value: 'c', label: 'Security' }]} />
    <${Grid} min=${320}>
      <${Card} title="Limits" sub="Apply to everyone" foot=${html`<div class="row is-end"><${Button}>Undo<//><${Button} kind="primary">Save<//></div>`}><div class="stack">
        <${Field} label="Largest file" hint="Bigger files are refused."><${NumberInput} value=${8} unit="GB" onInput=${() => {}} /><//>
        <${Field} label="Port" error="That port is already in use."><${NumberInput} value=${443} onInput=${() => {}} /><//>
        <${Toggle} label="Allow new accounts" hint="People can sign up themselves." checked=${on} onChange=${setOn} />
        <${Field} label="Message"><${TextArea} value="Hello there" onInput=${() => {}} /><//>
      </div><//>
      <${Card} title="States"><div class="stack">
        <div class="row"><${Badge} tone="good">Running<//><${Badge} tone="warn">Slow<//><${Badge} tone="bad">Stopped<//><${Badge} tone="info">New<//><${Badge}>Off<//></div>
        <${Notice} tone="bad">The bot can't reach Telegram.<//><${Notice} tone="info">Changes apply right away.<//><${Notice} tone="good">Everything works.<//>
        <${Progress} percent=${62} /><${Progress} />
        <div class="row"><${Button} kind="primary" busy>Saving<//><${Button} kind="danger" icon="trash">Delete<//><${Button} kind="danger-solid">Delete all<//><${Button} kind="quiet">Skip<//><${Button} disabled>Off<//></div>
        <${Segments} label="Range" value=${range} onChange=${setRange} options=${[{ value: '7', label: '7 days' }, { value: '30', label: '30 days' }, { value: '90', label: '90 days' }]} />
      </div><//>
      <${Card} title="Empty"><${Empty} title="No devices yet">Sign in on a phone and it appears here.<//><//>
    <//>
  <//>`;
}

function Demo() {
  const { path } = useRoute();
  if (path === '/login') return html`<${LoginScreen} name="Example" icon="shield" onSubmit=${async () => { throw new Error('Wrong username or password.'); }} /><${Overlays} />`;
  const pages = { '/': Overview, '/users': People, '/settings': Settings };
  const nav = [
    { path: '/', label: 'Overview', icon: 'home' }, { path: '/users', label: 'Users', icon: 'users', count: 312 },
    { heading: 'System' }, { path: '/settings', label: 'Settings', icon: 'sliders', count: 2, tone: 'bad' }, { path: '/login', label: 'Sign-in page', icon: 'key' },
  ];
  return html`<${AppShell} name="Example" icon="shield" nav=${nav} path=${path} user="admin" onLogout=${() => toast('Signed out')}>
    <${pages[path] || Overview} />
  <//><${Overlays} />`;
}

render(html`<${Demo} />`, document.body);
