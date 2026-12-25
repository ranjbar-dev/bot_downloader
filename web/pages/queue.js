import { Badge, Button, Card, Empty, Page, Progress, api, attempt, fmt, html, plural } from '../kit.js';
import { ExternalLink, jobTitle, siteName, useLive, userLabel } from '../common.js';

const PHASES = {
  queued: 'Starting',
  downloading: 'Downloading',
  processing: 'Preparing the file',
  uploading: 'Sending to Telegram',
};

export function Queue() {
  const { queue, health } = useLive();
  const running = queue.filter((job) => job.state === 'running');
  const waiting = queue.filter((job) => job.state !== 'running');
  const sub = health && `Up to ${plural(health.workers, 'download')} at the same time`;
  return html`<${Page} title="Queue" sub=${sub}>
    ${queue.length === 0 && html`<${Card}><${Empty} icon="check" title="Nothing to do">New requests show up here right away.<//><//>`}
    ${running.map((job) => html`<${Running} key=${job.id} job=${job} />`)}
    ${waiting.length > 0 &&
    html`<${Card} title=${`Waiting (${waiting.length})`}>
      <ol class="stack" style=${{ '--gap': '14px' }}>
        ${waiting.map(
          (job, index) => html`<li class="row is-between is-tight" key=${job.id}>
            <span class="muted num">${index + 1}.</span>
            <${What} job=${job} />
            <${Cancel} job=${job} />
          </li>`,
        )}
      </ol>
    <//>`}
  <//>`;
}

function Running({ job }) {
  const { phase, percent, done, total, speed, eta } = job.progress ?? { phase: 'queued' };
  const facts = [
    done && (total ? `${fmt.bytes(done)} of ${fmt.bytes(total)}` : fmt.bytes(done)),
    speed && `${fmt.bytes(speed)}/s`,
    eta && `${fmt.duration(eta)} left`,
  ].filter(Boolean);
  return html`<${Card}>
    <div class="stack" style=${{ '--gap': '10px' }}>
      <div class="row is-between is-tight"><${What} job=${job} /><${Cancel} job=${job} /></div>
      <${Progress} percent=${percent && phase !== 'processing' ? percent : undefined} label=${PHASES[phase]} />
      <div class="row is-between muted small num">
        <span>${PHASES[phase]}${percent && phase === 'downloading' ? ` ${percent}%` : ''}</span>
        <span>${facts.join(' · ')}</span>
      </div>
    </div>
  <//>`;
}

function What({ job }) {
  return html`<div class="grow">
    <span class="clip strong">${jobTitle(job)}</span>
    <span class="muted small break">
      ${siteName(job.provider)} · ${userLabel(job)} · <${ExternalLink} url=${job.url}>original<//>
      ${job.attempts > 1 && html` <${Badge} tone="warn">Attempt ${job.attempts}<//>`}
    </span>
  </div>`;
}

function Cancel({ job }) {
  const cancel = () => attempt(() => api.post(`/jobs/${job.id}/cancel`), 'Cancelled');
  return html`<${Button} small icon="x" onClick=${cancel}>Cancel<//>`;
}
