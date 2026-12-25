/* Words and small pieces that several pages of the igsave dashboard share. */

import { Badge, Button, CopyButton, IconButton, api, attempt, createContext, fmt, html, useContext } from './kit.js';

/** Live data from the server: queue, health, broadcasts, log. */
export const Live = createContext(null);
export const useLive = () => useContext(Live);

export const SITES = {
  instagram: 'Instagram',
  x: 'X (Twitter)',
  tiktok: 'TikTok',
  youtube: 'YouTube',
  facebook: 'Facebook',
  reddit: 'Reddit',
  pinterest: 'Pinterest',
  soundcloud: 'SoundCloud',
  pornhub: 'Pornhub',
  xhamster: 'xHamster',
  wow: 'wow.xxx',
  pornflip: 'PornFlip',
  pornzog: 'PornZog',
  xxbrits: 'XXBrits',
  foxtube: 'FoxTube',
  tube8: 'Tube8',
  inxxx: 'InXXX',
  fpo: 'FPO',
  xmoviesforyou: 'XMoviesForYou',
  spotify: 'Spotify',
  other: 'Other site',
};

export const siteName = (name) => SITES[name] ?? name;

export const ERRORS = {
  login: 'Needs a login',
  blocked: 'Blocked by the site',
  not_found: 'Removed or not found',
  region: 'Not available in this region',
  too_large: 'Too large',
  list: 'A whole list, not one post',
  unsupported: 'No media found',
  network: 'Connection problem',
  timeout: 'Took too long',
  disk: 'Disk was full',
  interrupted: 'Interrupted too often',
  person: "User can't be reached",
  telegram: 'Telegram refused the file',
  internal: 'Error in the bot',
  other: 'Other problem',
};

const STATES = {
  new: { label: 'Waiting', icon: 'clock' },
  queued: { label: 'Waiting', icon: 'clock' },
  running: { label: 'Running', tone: 'info', icon: 'activity' },
  done: { label: 'Done', tone: 'good' },
  failed: { label: 'Failed', tone: 'bad' },
  cancelled: { label: 'Cancelled', icon: 'ban' },
};

export function StateBadge({ job }) {
  /* The user got links, but Telegram didn't take the files. */
  if (job.state === 'done' && job.error_kind) return html`<${Badge} tone="warn">Link only<//>`;
  const state = STATES[job.state];
  return html`<${Badge} tone=${state.tone} icon=${state.icon}>${state.label}<//>`;
}

/** Address without the parts nobody needs to see. */
export const shortUrl = (url) => url.replace(/^https?:\/\/(www\.)?/, '').replace(/[?#].*$/, '');

export const jobTitle = (job) => job.title || shortUrl(job.url);

export function userLabel(job) {
  if (job.source === 'admin') return 'You (dashboard)';
  return job.user_name || `User ${job.user_id}`;
}

export function ExternalLink({ url, children }) {
  return html`<a href=${url} target="_blank" rel="noreferrer noopener">${children ?? shortUrl(url)}</a>`;
}

/** One direct link with its buttons. */
export function LinkRow({ link, onChange }) {
  const revoke = async () => {
    if ((await attempt(() => api.post(`/links/${link.id}/revoke`), 'Link switched off')) !== undefined) onChange();
  };
  return html`<div class="row is-between is-tight">
    <div class="grow">
      <span class="clip" title=${link.name}>${link.name}</span>
      <span class="muted small">
        ${fmt.bytes(link.bytes)} · ${link.hits === 1 ? '1 download' : `${fmt.number(link.hits)} downloads`}
        ${link.works ? ` · ${fmt.until(link.expires_at)} left` : ` · ${link.revoked_at ? 'switched off' : link.on_disk ? 'expired' : 'file is gone'}`}
      </span>
    </div>
    ${link.works &&
    html`<div class="row is-tight">
      <${CopyButton} text=${link.address} label="Copy link" />
      <${Button} small class="is-icon" kind="quiet" icon="download" href=${link.address} aria-label="Download" title="Download" />
      <${IconButton} small icon="ban" label="Switch off" onClick=${revoke} />
    </div>`}
  </div>`;
}

/** Seconds between local time and UTC, so that days start at midnight here. */
export const timeOffset = () => -new Date().getTimezoneOffset() * 60;
