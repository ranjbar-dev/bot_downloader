import {
  Badge, Button, Card, Empty, Field, Loaded, Notice, Page, Progress, TextArea, Toggle,
  api, attempt, confirmDialog, fmt, html, plural, useLoad, useState,
} from '../kit.js';
import { useLive } from '../common.js';

const STATES = { running: { label: 'Sending', tone: 'info' }, done: { label: 'Sent', tone: 'good' }, stopped: { label: 'Stopped', tone: 'warn' } };

export function Broadcast() {
  const info = useLoad(() => api.get('/broadcasts'), [], { every: 30000 });
  const live = useLive();
  const rows = live.broadcasts.length ? live.broadcasts : info.data?.rows ?? [];
  const running = rows.some((row) => row.state === 'running');
  return html`<${Page} title="Broadcast">
    <${Loaded} from=${info}>
      ${({ audience }) => html`<${Compose} audience=${audience} running=${running} />
        <${Card} title="Earlier broadcasts">
          ${rows.length === 0
            ? html`<${Empty} icon="send" title="No broadcasts yet" />`
            : html`<ul class="stack">${rows.map((row) => html`<${Row} key=${row.id} row=${row} />`)}</ul>`}
        <//>`}
    <//>
  <//>`;
}

function Compose({ audience, running }) {
  const [text, setText] = useState('');
  const [htmlMode, setHtmlMode] = useState(false);
  const length = text.trim().length;

  const send = async () => {
    const sure = await confirmDialog({
      title: `Send to ${plural(audience, 'person', 'people')}?`,
      body: html`<div class="card card-body break" style=${{ whiteSpace: 'pre-wrap' }}>${text.trim()}</div>`,
      confirm: 'Send',
    });
    if (sure && (await attempt(() => api.post('/broadcasts', { text, html: htmlMode }), 'Broadcast started')) !== undefined) setText('');
  };

  return html`<${Card} title="New message" sub=${`Goes to ${plural(audience, 'person', 'people')} who used the bot`}>
    <div class="stack">
      ${running && html`<${Notice} tone="info">A broadcast is running. You can start the next one when it's done.<//>`}
      <${Field} label="Message" hint=${`${fmt.number(length)} of 4,096 characters`}>
        <${TextArea} value=${text} onInput=${setText} rows=${6} maxlength="4096" />
      <//>
      <${Toggle} label="Use HTML formatting" hint="For example <b>bold</b> and <a href=…>links</a>. A mistake in the HTML makes Telegram refuse the message."
        checked=${htmlMode} onChange=${setHtmlMode} />
      <div class="row is-end">
        <${Button} kind="primary" icon="send" disabled=${!length || running || !audience} onClick=${send}>Send to everyone<//>
      </div>
    </div>
  <//>`;
}

function Row({ row }) {
  const state = STATES[row.state];
  const handled = row.sent + row.failed;
  const stop = () => attempt(() => api.post(`/broadcasts/${row.id}/stop`), 'Stopped');
  return html`<li class="stack" style=${{ '--gap': '6px' }}>
    <div class="row is-between is-tight">
      <div class="grow">
        <span class="clip">${row.text}</span>
        <span class="muted small">${fmt.dateTime(row.created_at)} · ${fmt.number(row.sent)} sent${row.failed ? `, ${fmt.number(row.failed)} not delivered` : ''}</span>
      </div>
      <${Badge} tone=${state.tone}>${state.label}<//>
      ${row.state === 'running' && html`<${Button} small icon="stop" onClick=${stop}>Stop<//>`}
    </div>
    ${row.state === 'running' && html`<${Progress} percent=${row.total ? Math.min(100, Math.round((handled / row.total) * 100)) : undefined} label="Broadcast" />`}
  </li>`;
}
