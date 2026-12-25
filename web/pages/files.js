import {
  Button, Card, Countdown, IconButton, Loaded, Page, Table, api, attempt, confirmDialog, fmt, html, plural, useLoad,
} from '../kit.js';
import { siteName } from '../common.js';

export function Files() {
  const files = useLoad(() => api.get('/files'), [], { every: 10000 });
  const list = files.data ?? [];
  const total = list.reduce((sum, file) => sum + file.bytes, 0);

  const remove = async (file) => {
    const sure = await confirmDialog({
      title: 'Delete these files?',
      body: 'Direct links to them stop working right away.',
      confirm: 'Delete',
      danger: true,
    });
    if (sure && (await attempt(() => api.del(`/files/${file.key}`), 'Deleted')) !== undefined) files.reload();
  };
  const removeAll = async () => {
    const sure = await confirmDialog({
      title: `Delete all ${plural(list.length, 'download')}?`,
      body: 'All direct links stop working right away. Files that are being sent stay until they are done.',
      confirm: 'Delete all',
      danger: true,
    });
    if (!sure) return;
    const result = await attempt(() => api.del('/files'), 'Deleted');
    if (result?.busy) await attempt(async () => {}, `${plural(result.busy, 'download')} still in use`);
    files.reload();
  };

  return html`<${Page} title="Files on disk" sub=${files.data && `${plural(list.length, 'download')}, ${fmt.bytes(total)}`}
    actions=${list.length > 0 && html`<${Button} kind="danger" icon="trash" onClick=${removeAll}>Delete all<//>`}>
    <${Loaded} from=${files}>
      ${() => html`<${Card} flush>
        <${Table} rows=${list} rowKey=${(file) => file.key} empty="No files on disk"
          columns=${[
            {
              key: 'name', label: 'File', main: true, fill: true,
              render: (file) => html`<span class="clip strong" title=${file.items[0]?.name}>${file.items[0]?.name ?? file.title}</span>
                <span class="clip muted small">${siteName(file.provider)}${file.items.length > 1 ? ` · ${file.items.length} files` : ''}</span>`,
            },
            { key: 'bytes', label: 'Size', num: true, render: (file) => fmt.bytes(file.bytes) },
            { key: 'time', label: 'Deleted in', nowrap: true, render: (file) => html`<${Countdown} time=${file.expires_at} after="a moment" />` },
            {
              key: 'do', label: '',
              render: (file) => html`<div class="cell-actions"><${IconButton} small icon="trash" label="Delete" onClick=${() => remove(file)} /></div>`,
            },
          ]} />
      <//>`}
    <//>
  <//>`;
}
