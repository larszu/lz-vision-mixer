import { useState } from 'react'
import { send } from '../client'
import { t } from '../i18n'
import type { AuxBus, AuxSource, State } from '../types'
import { Switch } from './ui'

const key = (s: AuxSource) => (s.kind === 'input' ? `input:${s.slot}` : s.kind === 'still' ? `still:${s.name}` : s.kind)
function parse(v: string): AuxSource {
  if (v.startsWith('input:')) return { kind: 'input', slot: Number(v.slice(6)) }
  if (v.startsWith('still:')) return { kind: 'still', name: v.slice(6) }
  return { kind: v as 'program' | 'clean' | 'black' }
}

function AuxRow({ a, state }: { a: AuxBus; state: State }) {
  const [pause, setPause] = useState(state.stills[0]?.name ?? '')
  const blanked = a.resume != null
  return (
    <li className={`aux-row ${blanked ? 'blanked' : ''}`}>
      <span className="snap-num">Aux {a.index}</span>
      <label className="field field-sm">
        <span className="sr-only">{t('Source')}</span>
        <select value={key(a.source)} disabled={blanked} onChange={(e) => send({ cmd: 'setAux', index: a.index, source: parse(e.target.value) })}>
          <option value="program">{t('Program')}</option>
          <option value="clean">{t('Clean feed (no overlays, no graphics)')}</option>
          {state.slots.map((s) => (
            <option key={s.slot} value={`input:${s.slot}`}>
              {s.slot} {s.name}
            </option>
          ))}
          {state.stills.map((f) => (
            <option key={f.name} value={`still:${f.name}`}>
              {t('Still')}: {f.name}
            </option>
          ))}
          <option value="black">{t('Black')}</option>
        </select>
      </label>
      <Switch on={!a.muted} onChange={(on) => send({ cmd: 'setAux', index: a.index, muted: !on })} label={t('Sound')} />
      {blanked ? (
        <button type="button" className="btn btn-sm btn-primary" onClick={() => send({ cmd: 'auxBlank', index: a.index, on: false })}>
          {t('Back on air')}
        </button>
      ) : (
        <>
          <label className="field field-sm">
            <span className="sr-only">{t('Pause picture')}</span>
            <select value={pause} onChange={(e) => setPause(e.target.value)}>
              <option value="">{t('Black')}</option>
              {state.stills.map((f) => (
                <option key={f.name} value={f.name}>
                  {f.name}
                </option>
              ))}
            </select>
          </label>
          <button type="button" className="btn btn-sm" onClick={() => send({ cmd: 'auxBlank', index: a.index, on: true, still: pause || undefined })} title={t('Pause picture and no sound on this bus; the programme goes on')}>
            {t('Pause')}
          </button>
        </>
      )}
    </li>
  )
}

/** Aux buses and the stream blanker. */
export function AuxBuses({ state }: { state: State }) {
  return (
    <div className="key-outs">
      <h3 className="section-title">{t('Aux buses')}</h3>
      <p className="hint">{t('A picture of its own for outputs that should not send the programme, e.g. the stream with a pause picture while the room goes on.')}</p>
      <ul className="trigger-list">
        {state.aux.map((a) => (
          <AuxRow key={a.index} a={a} state={state} />
        ))}
      </ul>
    </div>
  )
}
