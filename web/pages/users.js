import {
  Ago, Badge, Button, Card, Dialog, Facts, Field, Loaded, Notice, Page, Pager, SearchInput, Select, Table, TextArea, TextInput,
  api, attempt, fmt, html, query, setParams, useDebounced, useEffect, useLoad, useState,
} from '../kit.js';

const FILTERS = [
  { value: '', label: 'Everyone' },
  { value: 'members', label: 'In the channel' },
  { value: 'outside', label: 'Not in the channel' },
  { value: 'banned', label: 'Banned' },
  { value: 'unreachable', label: 'Blocked the bot' },
];

const isMember = (user) => ['member', 'administrator', 'creator'].includes(user.member);
const MEMBER = { member: 'Member', administrator: 'Admin', creator: 'Owner', left: 'Not a member', kicked: 'Removed', restricted: 'Restricted' };

function UserBadge({ user }) {
  if (user.banned_at) return html`<${Badge} tone="bad" icon="ban">Banned<//>`;
  if (user.unreachable) return html`<${Badge} tone="warn">Blocked the bot<//>`;
  if (isMember(user)) return html`<${Badge} tone="good">${MEMBER[user.member]}<//>`;
  return html`<${Badge}>${MEMBER[user.member] ?? 'Not checked yet'}<//>`;
}

export function Users({ params }) {
  const [search, setSearch] = useState(params.search ?? '');
  const settled = useDebounced(search);
  const filter = params.filter ?? '';
  const page = Number(params.page) || 1;
  const list = useLoad(() => api.get(`/users${query({ search: settled, filter, page })}`), [settled, filter, page], { every: 15000 });

  useEffect(() => {
    if ((params.search ?? '') !== settled) setParams({ search: settled, page: '' });
  }, [settled]);

  return html`<${Page} title="Users">
    <div class="filters">
      <${SearchInput} value=${search} onInput=${setSearch} placeholder="Search name, @username or id" />
      <${Select} aria-label="Filter" value=${filter} options=${FILTERS} onChange=${(value) => setParams({ filter: value, page: '' })} />
    </div>
    <${Loaded} from=${list}>
      ${({ rows, total, size }) => html`<${Card} flush foot=${html`<${Pager} page=${page} size=${size} total=${total} onPage=${(value) => setParams({ page: value })} />`}>
        <${Table} rows=${rows} rowKey=${(user) => user.id} onRow=${(user) => setParams({ user: user.id })}
          empty=${settled || filter ? 'Nobody matches' : 'Nobody has used the bot yet'}
          columns=${[
            {
              key: 'name', label: 'Name', main: true, fill: true,
              render: (user) => html`<span class="clip strong">${user.name || user.id}</span>
                <span class="clip muted small">${user.username ? `@${user.username}` : user.id}</span>`,
            },
            { key: 'state', label: 'Status', render: (user) => html`<${UserBadge} user=${user} />` },
            { key: 'done', label: 'Downloads', num: true, render: (user) => fmt.number(user.done) },
            { key: 'bytes', label: 'Size', num: true, render: (user) => user.bytes > 0 && fmt.bytes(user.bytes) },
            { key: 'seen', label: 'Last active', nowrap: true, render: (user) => html`<${Ago} time=${user.last_seen} />` },
          ]} />
      <//>`}
    <//>
    ${params.user && html`<${Person} key=${params.user} id=${params.user} onClose=${() => setParams({ user: '' })} onChange=${list.reload} />`}
  <//>`;
}

function Person({ id, onClose, onChange }) {
  const person = useLoad(() => api.get(`/users/${id}`), [id]);
  const [mode, setMode] = useState(null);
  const act = async (action, message) => {
    const result = await attempt(action, message);
    if (result === undefined) return;
    setMode(null);
    person.reload();
    onChange();
  };
  const user = person.data;
  const actions =
    user &&
    !mode &&
    html`<${Button} icon="message" onClick=${() => setMode('message')}>Write<//>
      ${user.banned_at
        ? html`<${Button} icon="check" onClick=${() => act(() => api.del(`/users/${id}/ban`), 'Ban lifted')}>Lift ban<//>`
        : html`<${Button} kind="danger" icon="ban" onClick=${() => setMode('ban')}>Ban<//>`}
      <${Button} kind="primary" onClick=${onClose}>Close<//>`;

  return html`<${Dialog} title=${user?.name || `User ${id}`} onClose=${onClose} actions=${actions}>
    <${Loaded} from=${person}>
      ${() => html`
        ${user.banned_at && html`<${Notice} tone="bad">Banned ${fmt.dateTime(user.banned_at)}${user.ban_reason && `: ${user.ban_reason}`}<//>`}
        ${mode === 'ban' && html`<${Ban} onCancel=${() => setMode(null)} onSubmit=${(reason) => act(() => api.post(`/users/${id}/ban`, { reason }), 'Banned')} />`}
        ${mode === 'message' &&
        html`<${Write} onCancel=${() => setMode(null)} onSubmit=${(text) => act(() => api.post(`/users/${id}/message`, { text }), 'Message sent')} />`}
        ${!mode &&
        html`<${Facts} items=${[
          ['Telegram id', html`<span class="mono">${user.id}</span>`],
          user.username && ['Username', html`<a href=${`https://t.me/${user.username}`} target="_blank" rel="noreferrer noopener">@${user.username}</a>`],
          user.language && ['Language', user.language],
          ['Channel', html`<span class="row">
            ${MEMBER[user.member] ?? 'Not checked yet'}
            <${Button} small kind="quiet" icon="refresh" onClick=${() => act(() => api.post(`/users/${id}/check`), 'Checked')}>Check now<//>
          </span>`],
          ['Downloads', html`<a href=${`#/downloads${query({ user_id: user.id })}`}>${fmt.number(user.done)} of ${fmt.number(user.requests)} requests</a>`],
          ['Size', fmt.bytes(user.bytes)],
          ['First seen', fmt.dateTime(user.first_seen)],
          ['Last active', fmt.dateTime(user.last_seen)],
        ]} />`}`}
    <//>
  <//>`;
}

function Ban({ onSubmit, onCancel }) {
  const [reason, setReason] = useState('');
  return html`<div class="stack">
    <${Field} label="Reason" hint="Only you can see this.">
      <${TextInput} value=${reason} onInput=${setReason} maxlength="200" />
    <//>
    <div class="row is-end">
      <${Button} onClick=${onCancel}>Back<//>
      <${Button} kind="danger-solid" onClick=${() => onSubmit(reason)}>Ban<//>
    </div>
  </div>`;
}

function Write({ onSubmit, onCancel }) {
  const [text, setText] = useState('');
  return html`<div class="stack">
    <${Field} label="Message from the bot">
      <${TextArea} value=${text} onInput=${setText} maxlength="4096" rows=${5} />
    <//>
    <div class="row is-end">
      <${Button} onClick=${onCancel}>Back<//>
      <${Button} kind="primary" icon="send" disabled=${!text.trim()} onClick=${() => onSubmit(text)}>Send<//>
    </div>
  </div>`;
}
