import { Card, Empty, Page, SearchInput, Segments, cls, fmt, html, useLayoutEffect, useRef, useState } from '../kit.js';
import { useLive } from '../common.js';

const LEVELS = [
  { value: 'all', label: 'All' },
  { value: 'warn', label: 'Warnings' },
  { value: 'error', label: 'Errors' },
];
const SHOWN = { all: null, warn: ['WARN', 'ERROR'], error: ['ERROR'] };
const NAMES = { ERROR: 'error', WARN: 'warn', INFO: 'info', DEBUG: 'debug', TRACE: 'trace' };

export function Logs() {
  const { log } = useLive();
  const [level, setLevel] = useState('all');
  const [search, setSearch] = useState('');
  const box = useRef(null);
  const atEnd = useRef(true);

  const wanted = search.toLowerCase();
  const lines = log.filter(
    (line) => (!SHOWN[level] || SHOWN[level].includes(line.level)) && (!wanted || line.text.toLowerCase().includes(wanted)),
  );

  /* Follows new lines, unless the reader has scrolled up. */
  useLayoutEffect(() => {
    if (box.current && atEnd.current) box.current.scrollTop = box.current.scrollHeight;
  }, [log, level, search]);
  const scrolled = ({ currentTarget: element }) => {
    atEnd.current = element.scrollHeight - element.scrollTop - element.clientHeight < 40;
  };

  return html`<${Page} title="Logs" sub="The latest lines since the bot started. Tokens and passwords are left out.">
    <div class="filters">
      <${Segments} label="Level" options=${LEVELS} value=${level} onChange=${setLevel} />
      <${SearchInput} value=${search} onInput=${setSearch} placeholder="Search the log" />
    </div>
    <${Card} flush>
      ${lines.length === 0
        ? html`<${Empty} icon="terminal" title=${log.length ? 'Nothing matches' : 'No log lines yet'} />`
        : html`<div class="log" ref=${box} onScroll=${scrolled} tabindex="0">
            ${lines.map(
              (line) => html`<div class="log-line" key=${line.id}>
                <time class="log-time" title=${fmt.dateTime(line.time)}>${fmt.clock(line.time)}</time>
                <span class=${cls('log-level', line.level === 'ERROR' && 'is-bad', line.level === 'WARN' && 'is-warn')}>${NAMES[line.level]}</span>
                <span class="log-text">${line.text}</span>
              </div>`,
            )}
          </div>`}
    <//>
  <//>`;
}
