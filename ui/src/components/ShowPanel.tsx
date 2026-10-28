import { useState } from 'react'
import { send } from '../client'
import { firstFree, parseCountdown } from '../helpers'
import { t } from '../i18n'
import type { Macro, MacroStep, State, Trigger, TriggerEvent } from '../types'
import { ConfirmDialog, Icon, Panel, Switch } from './ui'

/** Snapshots: numbered memories of the mixer state, like a hardware panel. */
function Snapshots({ state }: { state: State }) {
  const [auto, setAuto] = useState(false)
  const [storing, setStoring] = useState(false)
  const next = firstFree(state.snapshots.map((s) => s.number))
  return (
    <section className="show-block">
      <div className="show-head">
        <h3 className="section-title">{t('Snapshots')}</h3>
        <Switch on={auto} onChange={setAuto} label={t('With transition')} className="push-end" />
        <button type="button" className={`btn btn-sm ${storing ? 'btn-primary' : ''}`} aria-pressed={storing} onClick={() => setStoring(!storing)}>
          {storing ? t('Choose a number…') : t('Store')}
        </button>
      </div>
      <p className="hint">{storing ? t('Click a number to store the current state there.') : t('Click to bring a snapshot back.')}</p>
      <div className="snap-grid">
        {[...state.snapshots, ...(storing ? [{ number: next, name: t('New') }] : [])].map((s) => (
          <div key={s.number} className="snap">
            <button
              type="button"
              className={`snap-btn ${storing ? 'storing' : ''}`}
              onClick={() => {
                if (storing) {
                  send({ cmd: 'saveSnapshot', number: s.number, name: s.name === t('New') ? undefined : s.name })
                  setStoring(false)
                } else send({ cmd: 'recallSnapshot', number: s.number, take: auto ? 'auto' : 'cut' })
              }}
              title={storing ? t('Store here') : t('Recall')}
            >
              <span className="snap-num">{s.number}</span>
              <span className="snap-name">{s.name}</span>
            </button>
            {!storing && (
              <button type="button" className="btn btn-icon btn-ghost btn-sm" aria-label={`${t('Delete')} ${s.name}`} onClick={() => send({ cmd: 'deleteSnapshot', number: s.number })}>
                <Icon name="x" size={14} />
              </button>
            )}
          </div>
        ))}
        {state.snapshots.length === 0 && !storing && <p className="empty">{t('No snapshots yet. Set up a look and press Store.')}</p>}
      </div>
    </section>
  )
}

function MacroEditor({ m, onClose }: { m: Macro; onClose: () => void }) {
  const [name, setName] = useState(m.name)
  const [text, setText] = useState(() => JSON.stringify(m.steps, null, 2))
  const [error, setError] = useState<string | null>(null)
  const save = () => {
    let steps: MacroStep[]
    try {
      steps = JSON.parse(text)
      if (!Array.isArray(steps)) throw new Error()
    } catch {
      setError(t('The steps are not valid JSON (a list of {"delayMs", "command"}).'))
      return
    }
    send({ cmd: 'setMacro', number: m.number, name, steps })
    onClose()
  }
  return (
    <div className="macro-edit">
      <label className="field">
        <span>{t('Name')}</span>
        <input value={name} onChange={(e) => setName(e.target.value)} />
      </label>
      <label className="field field-wide">
        <span>{t('Steps')}</span>
        <textarea rows={10} spellCheck={false} value={text} onChange={(e) => setText(e.target.value)} className="mono" />
      </label>
      {error && <p className="hint hint-warn">{error}</p>}
      <div className="row-end">
        <button type="button" className="btn btn-ghost" onClick={onClose}>
          {t('Cancel')}
        </button>
        <button type="button" className="btn btn-primary" onClick={save}>
          {t('Save')}
        </button>
      </div>
    </div>
  )
}

/** Macros: recorded command sequences on one button. */
function Macros({ state }: { state: State }) {
  const [editing, setEditing] = useState<number | null>(null)
  const rec = state.recording
  const run = state.runningMacro
  const next = firstFree(state.macros.map((m) => m.number))
  return (
    <section className="show-block">
      <div className="show-head">
        <h3 className="section-title">{t('Macros')}</h3>
        {rec ? (
          <button type="button" className="btn btn-sm btn-rec push-end" onClick={() => send({ cmd: 'stopRecording' })}>
            <i className="rec-dot" aria-hidden="true" />
            {t('Stop recording')} ({rec.step})
          </button>
        ) : (
          <button type="button" className="btn btn-sm push-end" disabled={!!run} onClick={() => send({ cmd: 'recordMacro', number: next })}>
            <i className="rec-dot" aria-hidden="true" />
            {t('Record new')}
          </button>
        )}
      </div>
      <p className="hint">{rec ? t('Recording: everything you do now becomes a step, with its pause.') : t('Record what you do, then play it back with one click.')}</p>
      {state.macros.length === 0 && !rec && <p className="empty">{t('No macros yet.')}</p>}
      <ul className="macro-list">
        {state.macros.map((m) => {
          const running = run?.number === m.number
          return (
            <li key={m.number} className={running ? 'running' : ''}>
              <span className="snap-num">{m.number}</span>
              <span className="macro-name">
                {m.name}
                <small>
                  {running ? `${t('Step')} ${run.step} / ${m.steps.length}` : `${m.steps.length} ${t('steps')}`}
                </small>
              </span>
              {running ? (
                <button type="button" className="btn btn-sm" onClick={() => send({ cmd: 'stopMacro' })}>
                  {t('Stop')}
                </button>
              ) : (
                <button type="button" className="btn btn-sm btn-primary" disabled={!!rec} onClick={() => send({ cmd: 'runMacro', number: m.number })}>
                  {t('Run')}
                </button>
              )}
              <button type="button" className="btn btn-sm btn-ghost" onClick={() => setEditing(editing === m.number ? null : m.number)}>
                {t('Edit')}
              </button>
              <button type="button" className="btn btn-icon btn-ghost btn-sm" aria-label={`${t('Delete')} ${m.name}`} onClick={() => send({ cmd: 'deleteMacro', number: m.number })}>
                <Icon name="x" size={14} />
              </button>
              {editing === m.number && <MacroEditor m={m} onClose={() => setEditing(null)} />}
            </li>
          )
        })}
      </ul>
    </section>
  )
}

const EVENTS: { value: TriggerEvent; label: string; needs: 'input' | 'overlay' | null }[] = [
  { value: 'program', label: 'Input goes on air', needs: 'input' },
  { value: 'programOff', label: 'Input leaves the programme', needs: 'input' },
  { value: 'preview', label: 'Input goes to preview', needs: 'input' },
  { value: 'clipEnd', label: 'Clip ends', needs: 'input' },
  { value: 'overlayOn', label: 'Overlay comes in', needs: 'overlay' },
  { value: 'overlayOff', label: 'Overlay goes out', needs: 'overlay' },
  { value: 'fadeToBlack', label: 'Fade to black', needs: null },
  { value: 'fadeUp', label: 'Fade up from black', needs: null },
  { value: 'timerZero', label: 'Countdown reaches zero', needs: null },
]

/** Triggers: when this happens, run that macro. */
function Triggers({ state }: { state: State }) {
  const list = state.triggers
  const save = (triggers: Trigger[]) => send({ cmd: 'setTriggers', triggers })
  const edit = (i: number, patch: Partial<Trigger>) => save(list.map((x, j) => (j === i ? { ...x, ...patch } : x)))
  const firstMacro = state.macros[0]?.number
  return (
    <section className="show-block">
      <div className="show-head">
        <h3 className="section-title">{t('Triggers')}</h3>
        <button
          type="button"
          className="btn btn-sm push-end"
          disabled={firstMacro == null}
          title={firstMacro == null ? t('Record a macro first') : undefined}
          onClick={() => firstMacro != null && save([...list, { event: 'program', input: null, macro: firstMacro, enabled: true }])}
        >
          <Icon name="plus" size={14} />
          {t('Add trigger')}
        </button>
      </div>
      <p className="hint">{t('When this happens, that macro runs.')}</p>
      {list.length === 0 && <p className="empty">{t('No triggers yet.')}</p>}
      <ul className="trigger-list">
        {list.map((tr, i) => {
          const ev = EVENTS.find((e) => e.value === tr.event)
          return (
            <li key={i}>
              <Switch on={tr.enabled} onChange={(enabled) => edit(i, { enabled })} label={<span className="sr-only">{t('On')}</span>} />
              <label className="field field-sm">
                <span className="sr-only">{t('When')}</span>
                <select value={tr.event} onChange={(e) => edit(i, { event: e.target.value as TriggerEvent, input: null })}>
                  {EVENTS.map((e) => (
                    <option key={e.value} value={e.value}>
                      {t(e.label)}
                    </option>
                  ))}
                </select>
              </label>
              {ev?.needs && (
                <label className="field field-sm">
                  <span className="sr-only">{ev.needs === 'overlay' ? t('Overlay') : t('Input')}</span>
                  <select value={tr.input ?? ''} onChange={(e) => edit(i, { input: e.target.value === '' ? null : Number(e.target.value) })}>
                    <option value="">{t('any')}</option>
                    {ev.needs === 'overlay'
                      ? state.overlays.map((o) => (
                          <option key={o.index} value={o.index}>
                            {t('Overlay')} {o.index}
                          </option>
                        ))
                      : state.slots.map((s) => (
                          <option key={s.slot} value={s.slot}>
                            {s.slot} {s.name}
                          </option>
                        ))}
                  </select>
                </label>
              )}
              <span className="meta">→</span>
              <label className="field field-sm">
                <span className="sr-only">{t('Macro')}</span>
                <select value={tr.macro} onChange={(e) => edit(i, { macro: Number(e.target.value) })}>
                  {state.macros.map((m) => (
                    <option key={m.number} value={m.number}>
                      {m.number} {m.name}
                    </option>
                  ))}
                  {!state.macros.some((m) => m.number === tr.macro) && <option value={tr.macro}>{tr.macro} ({t('missing')})</option>}
                </select>
              </label>
              <button type="button" className="btn btn-icon btn-ghost btn-sm" aria-label={t('Remove')} onClick={() => save(list.filter((_, j) => j !== i))}>
                <Icon name="x" size={14} />
              </button>
            </li>
          )
        })}
      </ul>
    </section>
  )
}

function TimerBlock({ state }: { state: State }) {
  const tm = state.timer
  const [cd, setCd] = useState(tm.countdownMs != null ? String(Math.round(tm.countdownMs / 60000)) : '')
  return (
    <section className="show-block">
      <div className="show-head">
        <h3 className="section-title">{t('Timer')}</h3>
        <output className="timer-text tabular push-end">{tm.text}</output>
      </div>
      <p className="hint">{t('Shown on the multiview output under the clock.')}</p>
      <div className="row">
        <button type="button" className={`btn ${tm.running ? '' : 'btn-primary'}`} onClick={() => send({ cmd: 'timer', action: 'toggle' })}>
          {tm.running ? t('Stop') : t('Start')}
        </button>
        <button type="button" className="btn btn-ghost" onClick={() => send({ cmd: 'timer', action: 'reset' })}>
          {t('Reset')}
        </button>
        <label className="field field-sm">
          <span>{t('Countdown (min)')}</span>
          <input
            inputMode="decimal"
            value={cd}
            placeholder="—"
            onChange={(e) => setCd(e.target.value)}
            onBlur={() => send({ cmd: 'timer', countdownMs: parseCountdown(cd) })}
          />
        </label>
      </div>
    </section>
  )
}

function Shows({ state }: { state: State }) {
  const [name, setName] = useState('')
  const [loading, setLoading] = useState<string | null>(null)
  return (
    <section className="show-block">
      <h3 className="section-title">{t('Shows')}</h3>
      <p className="hint">{t('A show keeps inputs, mics, snapshots, macros and settings in one file.')}</p>
      <form
        className="row"
        onSubmit={(e) => {
          e.preventDefault()
          if (name.trim()) send({ cmd: 'saveShow', name: name.trim() })
          setName('')
        }}
      >
        <label className="field field-wide">
          <span>{t('Save as')}</span>
          <input value={name} onChange={(e) => setName(e.target.value)} placeholder={t('e.g. Sunday service')} />
        </label>
        <button type="submit" className="btn" disabled={!name.trim()}>
          {t('Save show')}
        </button>
      </form>
      <ul className="macro-list">
        {state.shows.map((s) => (
          <li key={s}>
            <span className="macro-name">{s}</span>
            <button type="button" className="btn btn-sm" onClick={() => setLoading(s)}>
              {t('Load')}
            </button>
            <button type="button" className="btn btn-sm btn-ghost" onClick={() => send({ cmd: 'saveShow', name: s })} title={t('Overwrite with the current state')}>
              {t('Update')}
            </button>
            <button type="button" className="btn btn-icon btn-ghost btn-sm" aria-label={`${t('Delete')} ${s}`} onClick={() => send({ cmd: 'deleteShow', name: s })}>
              <Icon name="x" size={14} />
            </button>
          </li>
        ))}
      </ul>
      {loading && (
        <ConfirmDialog
          title={t('Load show')}
          confirmLabel={t('Load')}
          onConfirm={() => {
            send({ cmd: 'loadShow', name: loading })
            setLoading(null)
          }}
          onClose={() => setLoading(null)}
        >
          {t('All inputs, mics, snapshots and macros are replaced by the show. Outputs keep running.')}
        </ConfirmDialog>
      )}
    </section>
  )
}

function Failsafe({ state }: { state: State }) {
  return (
    <section className="show-block">
      <h3 className="section-title">{t('Fail-safe')}</h3>
      <p className="hint">{t('If the programme source fails or freezes for two seconds, this input goes on air by itself.')}</p>
      <label className="field">
        <span>{t('Fail-safe input')}</span>
        <select value={state.failsafe ?? ''} onChange={(e) => send({ cmd: 'setFailsafe', slot: e.target.value === '' ? null : Number(e.target.value) })}>
          <option value="">{t('None')}</option>
          {state.slots.map((s) => (
            <option key={s.slot} value={s.slot}>
              {s.slot} {s.name}
            </option>
          ))}
        </select>
      </label>
    </section>
  )
}

export function ShowPanel({ state }: { state: State }) {
  return (
    <Panel title={t('Show')} className="show-panel">
      <Snapshots state={state} />
      <Macros state={state} />
      <Triggers state={state} />
      <TimerBlock state={state} />
      <Failsafe state={state} />
      <Shows state={state} />
    </Panel>
  )
}
