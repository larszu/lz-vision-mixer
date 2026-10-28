import { send } from '../client'
import { fmtTime, itemName } from '../helpers'
import { t } from '../i18n'
import type { Player, Slot, State } from '../types'
import { Icon, Switch } from './ui'

function PlayerCard({ s, p, state }: { s: Slot; p: Player; state: State }) {
  const set = (patch: Omit<Extract<Parameters<typeof send>[0], { cmd: 'setPlayer' }>, 'cmd' | 'slot'>) => send({ cmd: 'setPlayer', slot: s.slot, ...patch })
  const move = (i: number, d: -1 | 1) => {
    const items = [...p.items]
    const j = i + d
    if (j < 0 || j >= items.length) return
    ;[items[i], items[j]] = [items[j], items[i]]
    set({ items })
  }
  return (
    <div className="player-card">
      <h4 className="player-title">
        <span className="snap-num">{s.slot}</span> {s.name}
      </h4>
      <ol className="playlist">
        {p.items.map((it, i) => (
          <li key={`${i}-${it}`} className={i === p.index ? 'current' : ''}>
            <button
              type="button"
              className="playlist-name"
              title={i === p.index ? t('Play or pause') : t('Start this clip')}
              onClick={() => send(i === p.index ? { cmd: 'transport', slot: s.slot, action: 'toggle' } : { cmd: 'transport', slot: s.slot, action: 'item', index: i })}
            >
              {itemName(it)}
            </button>
            <button type="button" className="btn btn-icon btn-ghost btn-sm" aria-label={t('Move up')} disabled={i === 0} onClick={() => move(i, -1)}>
              <Icon name="up" size={14} />
            </button>
            <button type="button" className="btn btn-icon btn-ghost btn-sm" aria-label={t('Move down')} disabled={i === p.items.length - 1} onClick={() => move(i, 1)}>
              <Icon name="down" size={14} />
            </button>
            <button type="button" className="btn btn-icon btn-ghost btn-sm" aria-label={`${t('Remove')} ${itemName(it)}`} disabled={p.items.length === 1} onClick={() => set({ items: p.items.filter((_, j) => j !== i) })}>
              <Icon name="x" size={14} />
            </button>
          </li>
        ))}
      </ol>
      {state.clips.length > 0 && (
        <label className="field field-sm">
          <span className="sr-only">{t('Add a clip')}</span>
          <select value="" onChange={(e) => e.target.value && set({ items: [...p.items, `clip:${e.target.value}`] })}>
            <option value="">{t('Add a clip…')}</option>
            {state.clips.map((c) => (
              <option key={c.name} value={c.name}>
                {c.name}
              </option>
            ))}
          </select>
        </label>
      )}
      <div className="player-switches">
        <Switch on={p.loopClip} onChange={(v) => set({ loopClip: v })} label={t('Loop clip')} />
        <Switch on={p.loopList} onChange={(v) => set({ loopList: v })} label={t('Loop list')} />
        <Switch on={p.playOnProgram} onChange={(v) => set({ playOnProgram: v })} label={t('Play when on air')} title={t('Plays when the input goes on air, pauses and cues when it leaves')} />
      </div>
      <div className="row">
        <span className="meta tabular">
          {t('In point')} {fmtTime(p.inMs ?? 0)} · {t('Out point')} {p.outMs != null ? fmtTime(p.outMs) : t('End')}
        </span>
        <button type="button" className="btn btn-sm" onClick={() => set({ inMs: p.positionMs })} title={t('In point at the current position')}>
          {t('Set in')}
        </button>
        <button type="button" className="btn btn-sm" onClick={() => set({ outMs: p.positionMs })} title={t('Out point at the current position')}>
          {t('Set out')}
        </button>
        {(p.inMs != null || p.outMs != null) && (
          <button type="button" className="btn btn-sm btn-ghost" onClick={() => set({ inMs: null, outMs: null })}>
            {t('Clear')}
          </button>
        )}
      </div>
      <label className="field">
        <span>{t('At the end, cut to')}</span>
        <select value={p.endCutTo ?? ''} onChange={(e) => set({ endCutTo: e.target.value === '' ? null : Number(e.target.value) })}>
          <option value="">{t('Nothing (stand still)')}</option>
          {state.slots
            .filter((x) => x.slot !== s.slot)
            .map((x) => (
              <option key={x.slot} value={x.slot}>
                {x.slot} {x.name}
              </option>
            ))}
        </select>
      </label>
    </div>
  )
}

/** Players of all clip inputs. */
export function PlayerSettings({ state }: { state: State }) {
  const players = state.slots.filter((s) => s.player)
  return (
    <>
      <h3 className="section-title">{t('Players')}</h3>
      <p className="hint">{t('Every input that plays a clip has a player: playlist, loops, in and out point, and what happens at the end.')}</p>
      {players.length === 0 ? (
        <p className="empty">{t('No clip on any input yet. Put a clip on an input below.')}</p>
      ) : (
        players.map((s) => <PlayerCard key={s.slot} s={s} p={s.player!} state={state} />)
      )}
    </>
  )
}
