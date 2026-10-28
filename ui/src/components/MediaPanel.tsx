import { useState } from 'react'
import { send } from '../client'
import { t } from '../i18n'
import type { MediaFile, State } from '../types'
import { PlayerSettings } from './PlayerSettings'
import { Icon, Panel } from './ui'

/** Puts a store file on an input: an existing one or a new one. */
function UseOn({ state, spec, label }: { state: State; spec: string; label: string }) {
  return (
    <label className="field field-sm">
      <span className="sr-only">
        {label}: {t('Put on input')}
      </span>
      <select
        value=""
        onChange={(e) => {
          const v = e.target.value
          if (v === 'new') send({ cmd: 'addInput', spec })
          else if (v) send({ cmd: 'setInput', slot: Number(v), spec })
        }}
      >
        <option value="">{t('Put on input…')}</option>
        {state.slots.map((s) => (
          <option key={s.slot} value={s.slot}>
            {s.slot} {s.name}
          </option>
        ))}
        <option value="new">{t('New input')}</option>
      </select>
    </label>
  )
}

function StillCard({ f, state }: { f: MediaFile; state: State }) {
  return (
    <li className="still">
      <img src={`media/stills/${encodeURIComponent(f.name)}?m=${f.modified}`} alt="" loading="lazy" />
      <span className="still-name" title={f.name}>
        {f.name}
      </span>
      <div className="still-actions">
        <UseOn state={state} spec={`still:${f.name}`} label={f.name} />
        <button type="button" className="btn btn-icon btn-ghost btn-sm" aria-label={`${t('Delete')} ${f.name}`} onClick={() => send({ cmd: 'deleteStill', name: f.name })}>
          <Icon name="trash" size={14} />
        </button>
      </div>
    </li>
  )
}

export function MediaPanel({ state }: { state: State }) {
  const [name, setName] = useState('')
  const capture = (source: number | 'program' | 'preview') => {
    send({ cmd: 'captureStill', source, name: name.trim() || undefined })
    setName('')
  }
  const running = state.slots.filter((s) => s.status === 'running')
  return (
    <Panel title={t('Media')} className="media-panel">
      <h3 className="section-title section-first">{t('Capture a still')}</h3>
      <p className="hint">{t('One frame into the stills store, as PNG.')}</p>
      <div className="row">
        <label className="field field-wide">
          <span>{t('Name (optional)')}</span>
          <input value={name} onChange={(e) => setName(e.target.value)} placeholder={t('e.g. Wide shot')} />
        </label>
      </div>
      <div className="presets" role="group" aria-label={t('Capture a still')}>
        <button type="button" className="chip chip-strong" onClick={() => capture('program')}>
          {t('Program')}
        </button>
        <button type="button" className="chip" disabled={state.preview == null} onClick={() => capture('preview')}>
          {t('Preview')}
        </button>
        {running.map((s) => (
          <button key={s.slot} type="button" className="chip" onClick={() => capture(s.slot)}>
            {s.slot} {s.name}
          </button>
        ))}
      </div>

      <h3 className="section-title">
        {t('Stills')} <span className="meta">({state.stills.length})</span>
      </h3>
      <p className="hint">
        {t('Files dropped into this folder show up here:')} <code className="path">{state.media.stills}</code>
      </p>
      {state.stills.length === 0 ? (
        <p className="empty">{t('No stills yet.')}</p>
      ) : (
        <ul className="still-grid">
          {state.stills.map((f) => (
            <StillCard key={f.name} f={f} state={state} />
          ))}
        </ul>
      )}

      <PlayerSettings state={state} />

      <h3 className="section-title">
        {t('Clips')} <span className="meta">({state.clips.length})</span>
      </h3>
      <p className="hint">
        {t('Video files in this folder play in a loop on an input:')} <code className="path">{state.media.clips}</code>
      </p>
      {state.clips.length === 0 ? (
        <p className="empty">{t('No clips yet.')}</p>
      ) : (
        <ul className="macro-list">
          {state.clips.map((f) => (
            <li key={f.name}>
              <span className="macro-name">
                {f.name}
                <small>{(f.size / 1_048_576).toFixed(1)} MB</small>
              </span>
              <UseOn state={state} spec={`clip:${f.name}`} label={f.name} />
            </li>
          ))}
        </ul>
      )}
    </Panel>
  )
}
