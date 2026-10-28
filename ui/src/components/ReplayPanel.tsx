import { useState } from 'react'
import { send } from '../client'
import { t } from '../i18n'
import type { State } from '../types'
import { NumberField, Panel, Segmented } from './ui'

const SPEEDS = [1, 0.75, 0.5, 0.25]

/** Instant replay: cameras into a ring, marks, play back at a speed, highlight reel. */
export function ReplayPanel({ state }: { state: State }) {
  const r = state.replay
  const [camera, setCamera] = useState<number | null>(null)
  const cam = camera != null && r.cameras.includes(camera) ? camera : (r.cameras[0] ?? null)
  const ago = (ms: number | null) => (ms == null ? '–' : `−${((r.nowMs - ms) / 1000).toFixed(1)} s`)
  const toggleCam = (n: number) => send({ cmd: 'setReplay', cameras: r.cameras.includes(n) ? r.cameras.filter((x) => x !== n) : [...r.cameras, n].sort((a, b) => a - b) })
  const ready = r.slot != null && cam != null
  return (
    <Panel title={t('Replay')} className="replay-panel">
      <section className="show-block">
        <h3 className="section-title">{t('Recorded inputs')}</h3>
        <div className="presets" role="group" aria-label={t('Recorded inputs')}>
          {state.slots
            .filter((s) => s.spec && s.spec !== 'replay')
            .map((s) => {
              const buf = r.bufferedS.find(([n]) => n === s.slot)?.[1]
              return (
                <button key={s.slot} type="button" className={`chip ${r.cameras.includes(s.slot) ? 'selected' : ''}`} aria-pressed={r.cameras.includes(s.slot)} onClick={() => toggleCam(s.slot)}>
                  {s.slot} {s.name}
                  {buf != null && <span className="chip-note">· {Math.round(buf)} s</span>}
                </button>
              )
            })}
        </div>
        <div className="row">
          <NumberField label={t('Buffer')} unit="s" min={5} max={600} step={5} value={r.bufferS} onCommit={(v) => send({ cmd: 'setReplay', bufferS: Math.round(v) })} />
          <label className="field">
            <span>{t('Replay plays on')}</span>
            <select value={r.slot ?? ''} onChange={(e) => send({ cmd: 'setReplay', slot: e.target.value === '' ? null : Number(e.target.value) })}>
              <option value="">{t('Choose an input…')}</option>
              {state.slots
                .filter((s) => !r.cameras.includes(s.slot))
                .map((s) => (
                  <option key={s.slot} value={s.slot}>
                    {s.slot} {s.name}
                  </option>
                ))}
            </select>
          </label>
        </div>
        {r.slot == null && <p className="hint">{t('Pick an empty input: it becomes the replay, and goes on air like any input.')}</p>}
      </section>
      <section className="show-block">
        <div className="show-head">
          <h3 className="section-title">{t('Play back')}</h3>
          {r.playing && <span className="tab-dot live push-end" aria-label={t('Playing')} />}
        </div>
        <div className="row">
          {r.cameras.length > 1 && (
            <label className="field field-sm">
              <span>{t('Camera')}</span>
              <select value={cam ?? ''} onChange={(e) => setCamera(Number(e.target.value))}>
                {r.cameras.map((n) => (
                  <option key={n} value={n}>
                    {n} {state.slots.find((s) => s.slot === n)?.name}
                  </option>
                ))}
              </select>
            </label>
          )}
          <Segmented
            label={t('Speed')}
            value={String(r.speed)}
            onChange={(v) => send({ cmd: 'setReplay', speed: Number(v) })}
            options={SPEEDS.map((v) => ({ value: String(v), label: `${v * 100} %` }))}
          />
        </div>
        <div className="replay-marks">
          <button type="button" className="btn" onClick={() => send({ cmd: 'replayMark', point: 'in' })}>
            {t('Mark in')}
          </button>
          <button type="button" className="btn" disabled={r.markIn == null} onClick={() => send({ cmd: 'replayMark', point: 'out' })}>
            {t('Mark out')}
          </button>
          <span className="meta tabular">
            {t('In point')} {ago(r.markIn)} · {t('Out point')} {r.markOut != null ? ago(r.markOut) : r.markIn != null ? t('now') : '–'}
          </span>
        </div>
        <div className="replay-play">
          <button type="button" className="btn btn-primary" disabled={!ready || r.markIn == null} onClick={() => cam != null && send({ cmd: 'replayPlay', camera: cam })}>
            {t('Play marked')}
          </button>
          {[5, 10, 20].map((sec) => (
            <button key={sec} type="button" className="btn" disabled={!ready} onClick={() => cam != null && send({ cmd: 'replayPlay', camera: cam, seconds: sec })}>
              {t('Last')} {sec} s
            </button>
          ))}
          <button type="button" className="btn btn-ghost" disabled={!r.playing} onClick={() => send({ cmd: 'replayStop' })}>
            {t('Stop')}
          </button>
        </div>
      </section>
      <section className="show-block">
        <div className="show-head">
          <h3 className="section-title">
            {t('Highlight reel')} <span className="meta">({r.clips.length})</span>
          </h3>
        </div>
        <div className="replay-play">
          <button type="button" className="btn" disabled={cam == null} onClick={() => cam != null && send({ cmd: 'replayAddClip', camera: cam, ...(r.markIn == null ? { seconds: 10 } : {}) })}>
            {r.markIn == null ? t('Keep the last 10 s') : t('Keep the marked scene')}
          </button>
          <button type="button" className="btn btn-primary" disabled={!r.clips.length || r.slot == null} onClick={() => send({ cmd: 'replayReel' })}>
            {t('Play reel')}
          </button>
          <button type="button" className="btn btn-ghost" disabled={!r.clips.length} onClick={() => send({ cmd: 'replayClearClips' })}>
            {t('Clear')}
          </button>
        </div>
        <p className="hint">{t('Scenes stay as long as they are in the buffer.')}</p>
      </section>
    </Panel>
  )
}
