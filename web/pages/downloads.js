import {
  Ago, Button, Card, Dialog, Facts, Icon, Loaded, Notice, Page, Pager, SearchInput, Select, Table,
  api, attempt, fmt, html, query, setParams, useDebounced, useEffect, useLoad, useState,
} from '../kit.js';
import { ERRORS, ExternalLink, LinkRow, SITES, StateBadge, jobTitle, siteName, userLabel } from '../common.js';

const STATES = [
  { value: '', label: 'Any result' },
  { value: 'done', label: 'Done' },
  { value: 'failed', label: 'Failed' },
  { value: 'cancelled', label: 'Cancelled' },
];

export function Downloads({ params }) {
  const [search, setSearch] = useState(params.search ?? '');
  const settled = useDebounced(search);
  const { state = '', provider = '', user_id: userId = '', job: open } = params;
  const page = Number(params.page) || 1;
  const list = useLoad(
    () => api.get(`/jobs${query({ search: settled, state, provider, user_id: userId, page })}`),
    [settled, state, provider, userId, page],
    { every: 5000 },
  );

  useEffect(() => {
    if ((params.search ?? '') !== settled) setParams({ search: settled, page: '' });
  }, [settled]);

  return html`<${Page} title="Downloads">
    <div class="filters">
      <${SearchInput} value=${search} onInput=${setSearch} placeholder="Search links, titles, users, errors" />
      <${Select} aria-label="Result" value=${state} options=${STATES} onChange=${(value) => setParams({ state: value, page: '' })} />
      <${Select} aria-label="Site" value=${provider} onChange=${(value) => setParams({ provider: value, page: '' })}
        options=${[{ value: '', label: 'Any site' }, ...Object.entries(SITES).map(([value, label]) => ({ value, label }))]} />
      ${userId &&
      html`<${Button} icon="x" onClick=${() => setParams({ user_id: '', page: '' })}>
        ${list.data?.rows[0]?.user_name ?? `User ${userId}`} only
      <//>`}
    </div>
    <${Loaded} from=${list}>
      ${({ rows, total, size }) => html`<${Card} flush foot=${html`<${Pager} page=${page} size=${size} total=${total} onPage=${(value) => setParams({ page: value })} />`}>
        <${Table} rows=${rows} rowKey=${(job) => job.id} onRow=${(job) => setParams({ job: job.id })}
          empty=${settled || state || provider || userId ? 'Nothing matches these filters' : 'No downloads yet'}
          columns=${[
            {
              key: 'what', label: 'Download', main: true, fill: true,
              render: (job) => html`<span class="clip strong" title=${jobTitle(job)}>${jobTitle(job)}</span>
                <span class="clip muted small">${job.state === 'failed' ? ERRORS[job.error_kind] ?? ERRORS.other : siteName(job.provider)}</span>`,
            },
            { key: 'user', label: 'From', render: (job) => html`<span class="clip" style=${{ maxWidth: '170px' }}>${userLabel(job)}</span>` },
            { key: 'state', label: 'Result', render: (job) => html`<${StateBadge} job=${job} />` },
            { key: 'bytes', label: 'Size', num: true, render: (job) => job.bytes > 0 && fmt.bytes(job.bytes) },
            { key: 'time', label: 'When', nowrap: true, render: (job) => html`<${Ago} time=${job.created_at} />` },
          ]} />
      <//>`}
    <//>
    ${open && html`<${Detail} key=${open} id=${open} onClose=${() => setParams({ job: '' })} onChange=${list.reload} />`}
  <//>`;
}

function Detail({ id, onClose, onChange }) {
  const detail = useLoad(() => api.get(`/jobs/${id}`), [id], { every: 3000 });
  const act = async (path, message) => {
    if ((await attempt(() => api.post(`/jobs/${id}/${path}`), message)) === undefined) return;
    detail.reload();
    onChange();
  };
  const { job, links, on_disk: onDisk } = detail.data ?? {};
  const actions =
    job &&
    html`${['failed', 'cancelled'].includes(job.state) &&
      html`<${Button} icon="refresh" onClick=${() => act('retry', 'Trying again')}>Try again<//>`}
      ${['new', 'queued', 'running'].includes(job.state) &&
      html`<${Button} icon="x" onClick=${() => act('cancel', 'Cancelled')}>Cancel download<//>`}
      ${job.state === 'done' && onDisk && html`<${Button} icon="link" onClick=${() => act('links', 'New link created')}>New link<//>`}
      <${Button} kind="primary" onClick=${onClose}>Close<//>`;

  return html`<${Dialog} title=${job ? jobTitle(job) : 'Download'} wide onClose=${onClose} actions=${actions}>
    <${Loaded} from=${detail}>
      ${() => html`
        ${job.error_kind &&
        html`<${Notice} tone=${job.state === 'done' ? 'warn' : 'bad'}>
          <div class="strong">${ERRORS[job.error_kind] ?? ERRORS.other}</div>
          <div class="break small">${job.error_detail}</div>
          ${['blocked', 'login'].includes(job.error_kind) &&
          html`<div class="small">Cookies or a proxy for this site can help: <a href="#/settings?tab=sites">Settings, Sites</a>.</div>`}
        <//>`}
        <${Facts} items=${[
          ['Result', html`<${StateBadge} job=${job} />`],
          ['Link', html`<${ExternalLink} url=${job.url}>${job.url} <${Icon} small name="external" /><//>`],
          ['Site', siteName(job.provider)],
          ['From', job.user_id ? html`<a href=${`#/users${query({ user: job.user_id })}`}>${userLabel(job)}</a>` : userLabel(job)],
          job.file_count > 0 && ['Files', `${job.file_count} (${fmt.bytes(job.bytes)})${job.from_disk ? ', already on disk' : ''}`],
          ['Requested', fmt.dateTime(job.created_at)],
          job.finished_at && ['Took', fmt.duration(job.finished_at - (job.started_at ?? job.created_at))],
          job.attempts > 1 && ['Attempts', job.attempts],
        ]} />
        ${links.length > 0 &&
        html`<div class="stack" style=${{ '--gap': '10px' }}>
          <h3 class="card-title">Direct links</h3>
          ${links.map((link) => html`<${LinkRow} key=${link.id} link=${link} onChange=${detail.reload} />`)}
        </div>`}`}
    <//>
  <//>`;
}
