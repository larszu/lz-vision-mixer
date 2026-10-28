import { useState } from 'react'
import { send } from '../client'
import { keyOutputSpec, type KeySignalKind, type KeyTarget } from '../helpers'
import { needLabel, t } from '../i18n'
import type { State } from '../types'
import { Segmented } from './ui'

/** Builds key/fill and screen outputs, so nobody has to type the spec. */
export function KeyOutputs({ state }: { state: State }) {
  const caps = state.capabilities
  const [what, setWhat] = useState<'programme' | 'multiview' | KeySignalKind>('fill')
  const [color, setColor] = useState('#00ff00')
  const [target, setTarget] = useState<KeyTarget>('display')
  const [arg, setArg] = useState('hdmi1')
  const isKey = what !== 'programme' && what !== 'multiview'
  const spec = keyOutputSpec({ what, color, target, arg })
  const blocked = (target === 'decklink' && !caps.decklink) || (target === 'ndi' && !caps.ndi)
  const screenTaken = target === 'display' && state.displays.includes(arg.trim())
  return (
    <div className="key-outs">
      <h3 className="section-title">{t('Key and screen outputs')}</h3>
      <p className="hint">
        {t('Overlays and graphics as a signal another mixer can key on, or any picture on a screen — also one behind a DisplayLink adapter.')}
      </p>
      <label className="field">
        <span>{t('Signal')}</span>
        <select value={what} onChange={(e) => setWhat(e.target.value as typeof what)}>
          <optgroup label={t('Key bus (overlays and graphics)')}>
            <option value="fill">{t('Fill (picture over black)')}</option>
            <option value="key">{t('Key (white = picture)')}</option>
            <option value="luma">{t('Luma key over black (one cable)')}</option>
            <option value="chroma">{t('Chroma key over a colour (one cable)')}</option>
          </optgroup>
          <optgroup label={t('Pictures')}>
            <option value="programme">{t('Program')}</option>
            <option value="multiview">{t('Multiview')}</option>
          </optgroup>
        </select>
      </label>
      {what === 'chroma' && (
        <label className="field field-sm">
          <span>{t('Key colour')}</span>
          <input type="color" value={color} onChange={(e) => setColor(e.target.value)} />
        </label>
      )}
      <div className="row">
        <Segmented<KeyTarget>
          label={t('Target')}
          value={target}
          onChange={(v) => {
            setTarget(v)
            setArg(v === 'decklink' ? '0' : v === 'ndi' ? 'LZ Vision Mixer Key' : 'hdmi1')
          }}
          options={[
            { value: 'display', label: t('Screen') },
            { value: 'decklink', label: 'DeckLink' },
            { value: 'ndi', label: 'NDI' },
          ]}
        />
        <label className="field field-sm">
          <span>{target === 'decklink' ? t('Device number') : t('Name')}</span>
          <input value={arg} onChange={(e) => setArg(e.target.value)} spellCheck={false} />
        </label>
        <button type="button" className="btn btn-primary" disabled={!spec || blocked || screenTaken} onClick={() => spec && send({ cmd: 'addOutput', spec })}>
          {t('Add output')}
        </button>
      </div>
      {spec && <p className="hint mono">{spec}</p>}
      {blocked && <p className="hint hint-warn">{needLabel(target === 'ndi' ? 'ndi' : 'decklink')}</p>}
      {screenTaken && <p className="hint hint-warn">{t('A screen output with this name exists already.')}</p>}
      {isKey && (
        <div className="presets" role="group" aria-label={t('Presets')}>
          <button type="button" className="chip" disabled={!caps.decklink} title={caps.decklink ? 'decklink-key:0' : needLabel('decklink')} onClick={() => send({ cmd: 'addOutput', spec: 'decklink-key:0' })}>
            {t('DeckLink fill + key (two connectors)')}
          </button>
          <button type="button" className="chip" disabled={!caps.ndi} title={caps.ndi ? 'ndi-alpha:LZ Vision Mixer Key' : needLabel('ndi')} onClick={() => send({ cmd: 'addOutput', spec: 'ndi-alpha:LZ Vision Mixer Key' })}>
            {t('NDI with alpha')}
          </button>
        </div>
      )}
      {state.displays.length > 0 && (
        <>
          <h3 className="section-title">{t('Screens')}</h3>
          <p className="hint">{t('Open on the target screen and double-click for full screen.')}</p>
          <ul className="macro-list">
            {state.displays.map((d) => (
              <li key={d}>
                <span className="macro-name">{d}</span>
                <a className="btn btn-sm" href={`display/${d}`} target={`lzvm-display-${d}`} rel="noopener">
                  {t('Open window')}
                </a>
              </li>
            ))}
          </ul>
        </>
      )}
    </div>
  )
}
