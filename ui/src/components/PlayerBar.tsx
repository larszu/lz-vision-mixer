import { send } from '../client'
import { fmtTime, itemName } from '../helpers'
import { t } from '../i18n'
import type { Player } from '../types'
import { Icon } from './ui'

/** Compact transport for a clip input: position, play/pause, cue, previous/next. */
export function PlayerBar({ slot, p }: { slot: number; p: Player }) {
  const start = p.inMs ?? 0
  const end = p.outMs ?? p.durationMs ?? 0
  const span = Math.max(1, end - start)
  const frac = end ? Math.min(1, Math.max(0, (p.positionMs - start) / span)) : 0
  const list = p.items.length > 1
  const go = (action: 'toggle' | 'cue' | 'prev' | 'next') => send({ cmd: 'transport', slot, action })
  return (
    <div className="player-bar">
      <button
        type="button"
        className="player-progress"
        aria-label={t('Jump to position')}
        title={t('Jump to position')}
        onClick={(e) => {
          if (!end) return
          const r = e.currentTarget.getBoundingClientRect()
          const x = (e.clientX - r.left) / r.width
          send({ cmd: 'transport', slot, action: 'seek', positionMs: Math.round(start + x * span) })
        }}
      >
        <i style={{ width: `${frac * 100}%` }} className={p.playing ? 'playing' : ''} />
      </button>
      <div className="player-row">
        {list && (
          <button type="button" className="btn btn-icon btn-ghost btn-sm" aria-label={t('Previous clip')} onClick={() => go('prev')}>
            <Icon name="prev" size={14} />
          </button>
        )}
        <button type="button" className="btn btn-icon btn-ghost btn-sm" aria-label={t('Cue')} title={t('Cue (to the in point)')} onClick={() => go('cue')}>
          <Icon name="cue" size={14} />
        </button>
        <button type="button" className={`btn btn-icon btn-sm ${p.playing ? 'btn-primary' : ''}`} aria-label={p.playing ? t('Pause') : t('Play')} onClick={() => go('toggle')}>
          <Icon name={p.playing ? 'pause' : 'play'} size={14} />
        </button>
        {list && (
          <button type="button" className="btn btn-icon btn-ghost btn-sm" aria-label={t('Next clip')} onClick={() => go('next')}>
            <Icon name="next" size={14} />
          </button>
        )}
        <span className="player-time tabular" title={p.items[p.index] ? itemName(p.items[p.index]) : ''}>
          {p.ended ? t('End') : `−${fmtTime(Math.max(0, end - p.positionMs))}`}
          {list && <small> · {p.index + 1}/{p.items.length}</small>}
        </span>
      </div>
    </div>
  )
}
