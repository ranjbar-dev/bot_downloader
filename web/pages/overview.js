import {
  Badge, Button, Card, ChartCard, Field, Grid, Loaded, Meter, Notice, Page, Progress, Segments, StatTile, Stats, TextInput,
  api, fmt, html, plural, query, useEffect, useLoad, useState,
} from '../kit.js';
import { ERRORS, LinkRow, siteName, timeOffset, useLive } from '../common.js';

const RANGES = [
  { value: 7, label: '7 days' },
  { value: 30, label: '30 days' },
  { value: 90, label: '90 days' },
];

export function Overview() {
  const [days, setDays] = useState(30);
  const data = useLoad(() => api.get(`/overview${query({ days, offset: timeOffset() })}`), [days], { every: 30000 });
  const live = useLive();
  const health = live.health ?? data.data?.health;
  return html`<${Page} title="Overview" actions=${html`<${Segments} label="Period" options=${RANGES} value=${days} onChange=${setDays} />`}>
    ${health && html`<${Health} health=${health} />`}
    <${NewLink} />
    <${Loaded} from=${data}>${(overview) => html`<${Numbers} overview=${overview} days=${days} />`}<//>
  <//>`;
}

/** Problems get a line that says what to do; otherwise a quiet summary. */
function Health({ health }) {
  const { bot, server, ytdlp } = health;
  const problems = [];
  if (bot.state === 'no_token') problems.push('The bot has no token yet. Set one in Settings, under Telegram.');
  if (bot.state === 'problem') problems.push(`The bot isn't connected: ${bot.problem}`);
  if (!server.up) problems.push("The Telegram Bot API server doesn't answer.");
  if (!ytdlp.version && !ytdlp.updating) problems.push('yt-dlp is missing, so nothing can be downloaded. Update it in Settings, under yt-dlp.');
  return html`<div class="stack" style=${{ '--gap': '8px' }}>
    ${problems.map((problem) => html`<${Notice} tone="bad" key=${problem}>${problem}<//>`)}
    <div class="row">
      <${Badge} tone=${bot.state === 'running' ? 'good' : bot.state === 'starting' ? 'info' : 'bad'}>
        ${bot.state === 'running' ? `Bot @${bot.username}` : bot.state === 'starting' ? 'Bot is connecting' : 'Bot is offline'}
      <//>
      <${Badge} tone=${server.up ? 'good' : 'bad'}>${server.local ? 'Own Bot API server' : 'Public Bot API server'}<//>
      ${ytdlp.version && html`<${Badge} tone="good">yt-dlp ${ytdlp.version}<//>`}
      <span class="muted small">Running for ${fmt.duration(Date.now() / 1000 - health.started_at)}</span>
    </div>
  </div>`;
}

/** Paste a link, get a direct link, without Telegram. */
function NewLink() {
  const [url, setUrl] = useState('');
  const [error, setError] = useState(null);
  const [jobId, setJobId] = useState(null);

  const submit = async (event) => {
    event.preventDefault();
    setError(null);
    try {
      const job = await api.post('/jobs', { url });
      setJobId(job.id);
      setUrl('');
    } catch (problem) {
      setError(problem.message);
    }
  };

  return html`<${Card} title="New link" sub="Paste any video link and get a direct download link. Nothing is sent to Telegram.">
    <form class="stack" onSubmit=${submit}>
      <div class="row is-tight" style=${{ alignItems: 'flex-end' }}>
        <div class="grow">
          <${Field} label="Link" error=${error}>
            <${TextInput} value=${url} onInput=${setUrl} type="url" inputmode="url" placeholder="https://" required />
          <//>
        </div>
        ${!error && html`<${Button} kind="primary" type="submit" icon="download">Get link<//>`}
      </div>
      ${error && html`<div class="row is-end"><${Button} kind="primary" type="submit" icon="download">Get link<//></div>`}
      ${jobId && html`<${Result} key=${jobId} id=${jobId} />`}
    </form>
  <//>`;
}

function Result({ id }) {
  const { queue } = useLive();
  const job = queue.find((item) => item.id === id);
  const detail = useLoad(() => api.get(`/jobs/${id}`), [id]);
  const state = detail.data?.job.state;
  const open = Boolean(job) || !state || ['new', 'queued', 'running'].includes(state);

  /* The job left the queue, or it was too quick to ever show up there. */
  useEffect(() => {
    if (job) return undefined;
    detail.reload();
    if (!open) return undefined;
    const timer = setInterval(detail.reload, 1500);
    return () => clearInterval(timer);
  }, [Boolean(job), open]);

  if (open) {
    const percent = job?.progress?.phase === 'downloading' ? job.progress.percent : undefined;
    return html`<div class="stack" style=${{ '--gap': '6px' }}>
      <span class="muted small">${job?.progress ? 'Downloading…' : 'Waiting for its turn…'}</span>
      <${Progress} percent=${percent || undefined} label="Download" />
    </div>`;
  }
  if (state === 'done') {
    return html`${detail.data.links.map((link) => html`<${LinkRow} key=${link.id} link=${link} onChange=${detail.reload} />`)}`;
  }
  if (state === 'cancelled') return html`<${Notice}>This download was cancelled.<//>`;
  const { error_kind: kind, error_detail: reason } = detail.data.job;
  return html`<${Notice} tone="bad"><span class="strong">${ERRORS[kind] ?? ERRORS.other}.</span> <span class="break">${reason}</span><//>`;
}

/** Change against an earlier period, e.g. "+12%". */
function change(now, before) {
  if (!before) return undefined;
  const percent = Math.round(((now - before) / before) * 100);
  return { text: `${percent > 0 ? '+' : ''}${percent}%`, good: percent === 0 ? undefined : percent > 0 };
}

const share = ({ done, failed }) => (done + failed ? (done / (done + failed)) * 100 : null);

function Numbers({ overview, days }) {
  const { today, yesterday, period, before, storage } = overview;
  const rate = share(period);
  const rateBefore = share(before);
  const difference = rate !== null && rateBefore !== null ? Math.round(rate - rateBefore) : 0;
  const sub = `Last ${days} days`;
  return html`<${Stats}>
      <${StatTile} label="Downloads today" value=${fmt.compact(today.done)}
        hint=${`${fmt.number(yesterday.done)} yesterday`} />
      <${StatTile} label=${`Downloads, ${days} days`} value=${fmt.compact(period.done)}
        delta=${change(period.done, before.done)} hint=${before.done ? 'vs the time before' : fmt.bytes(period.bytes)} />
      <${StatTile} label="Success rate" value=${rate === null ? '–' : `${Math.round(rate)}%`}
        delta=${difference ? { text: `${difference > 0 ? '+' : ''}${plural(difference, 'point')}`, good: difference > 0 } : undefined}
        hint=${`${fmt.number(period.failed)} failed`} />
      <${StatTile} label="Active users" value=${fmt.compact(period.people)} hint=${`${fmt.number(overview.users)} in total`} />
      <${StatTile} label="Sent through links" value=${fmt.bytes(period.link_bytes)} hint=${sub.toLowerCase()} />
    <//>
    <${ChartCard} title="Downloads per day" sub=${sub} type="columns" xLabel="Day" data=${fillDays(overview.per_day, days)}
      series=${[{ key: 'done', label: 'Done', slot: 1 }, { key: 'failed', label: 'Failed', slot: 2 }]} />
    <${Grid} min=${320}>
      <${ChartCard} title="By site" sub=${sub} type="bars" xLabel="Site" empty="No downloads yet"
        data=${overview.per_site.map((site) => ({
          label: siteName(site.name),
          note: site.failed ? `${plural(site.failed, 'download')} failed` : 'none failed',
          values: { count: site.count },
        }))}
        series=${[{ key: 'count', label: 'Downloads', slot: 1 }]} />
      <${ChartCard} title="Why downloads failed" sub=${sub} type="bars" xLabel="Reason" empty="Nothing failed"
        data=${overview.errors.map((error) => ({ label: ERRORS[error.name] ?? error.name, values: { count: error.count } }))}
        series=${[{ key: 'count', label: 'Failed', slot: 1 }]} />
      <${Card} title="Disk">
        <div class="stack">
          <${Meter} label=${`Downloads (${fmt.number(storage.count)})`} value=${storage.downloads} max=${storage.limit}
            text=${`${fmt.bytes(storage.downloads)} of ${fmt.bytes(storage.limit)}`} />
          ${storage.total &&
          html`<${Meter} label="Whole disk" value=${storage.total - storage.free} max=${storage.total}
            text=${`${fmt.bytes(storage.free)} free`} badAt=${Math.max(0.5, 1 - storage.min_free / storage.total)} />`}
          <p class="muted small">New downloads pause below ${fmt.bytes(storage.min_free)} of free space.</p>
        </div>
      <//>
    <//>`;
}

/** Adds the days on which nothing happened. */
function fillDays(rows, days) {
  const known = new Map(rows.map((row) => [row.day, row]));
  const today = Date.now() + timeOffset() * 1000;
  return Array.from({ length: days }, (_, index) => {
    const day = new Date(today - (days - 1 - index) * 86400000).toISOString().slice(0, 10);
    const row = known.get(day);
    return { label: fmt.day(day), values: { done: row?.done ?? 0, failed: row?.failed ?? 0 } };
  });
}
