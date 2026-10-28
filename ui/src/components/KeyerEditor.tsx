import { send } from '../client'
import { hexToRgb, rgbToHex } from '../helpers'
import { t } from '../i18n'
import type { KeyMode, Keyer, Overlay, State } from '../types'
import { RangeField, Segmented, Switch } from './ui'

const pct = (v: number) => `${Math.round(v * 100)} %`

/** Live picture of one input, cut out of the multiview stream; a click picks the key colour there. */
function SourcePicker({ state, o }: { state: State; o: Overlay }) {
  const mv = state.multiview
  const tile = mv.tiles.find((x) => x.slot === o.slot)
  if (!tile) return null
  // Scale the whole multiview so that the tile fills the box.
  const sx = mv.width / tile.w
  const sy = mv.height / tile.h
  return (
    <button
      type="button"
      className="key-picker"
      title={t('Click the key colour in the picture')}
      aria-label={t('Click the key colour in the picture')}
      onClick={(e) => {
        const r = e.currentTarget.getBoundingClientRect()
        const x = (e.clientX - r.left) / r.width
        const y = (e.clientY - r.top) / r.height
        send({ cmd: 'pickKeyColor', index: o.index, x, y })
      }}
    >
      <img
        src="mjpeg/multiview"
        alt=""
        draggable={false}
        style={{
          width: `${sx * 100}%`,
          height: `${sy * 100}%`,
          left: `${(-tile.x / tile.w) * 100}%`,
          top: `${(-tile.y / tile.h) * 100}%`,
        }}
      />
    </button>
  )
}

export function KeyerEditor({ o, state }: { o: Overlay; state: State }) {
  const k = o.keyer
  const set = (patch: Partial<Keyer>) => send({ cmd: 'overlay', index: o.index, keyer: { ...k, ...patch } })
  return (
    <div className="keyer">
      <div className="keyer-head">
        <h3 className="section-title">{t('Key')}</h3>
        <Segmented<KeyMode>
          label={t('Key')}
          value={k.mode}
          onChange={(mode) => set({ mode })}
          options={[
            { value: 'none', label: t('Off') },
            { value: 'chroma', label: t('Chroma') },
            { value: 'luma', label: t('Luma') },
          ]}
        />
      </div>
      {k.mode === 'chroma' && (
        <div className="keyer-body">
          <div className="keyer-color">
            {o.slot != null && <SourcePicker state={state} o={o} />}
            <label className="field">
              <span>{t('Key colour')}</span>
              <input type="color" value={rgbToHex(k.color)} onChange={(e) => set({ color: hexToRgb(e.target.value) })} />
            </label>
          </div>
          <RangeField label={t('Tolerance')} value={k.tolerance} min={0} max={0.6} step={0.005} format={pct} onChange={(tolerance) => set({ tolerance })} />
          <RangeField label={t('Softness')} value={k.softness} min={0} max={0.4} step={0.005} format={pct} onChange={(softness) => set({ softness })} />
          <RangeField label={t('Spill')} value={k.spill} min={0} max={1} step={0.01} format={pct} onChange={(spill) => set({ spill })} />
        </div>
      )}
      {k.mode === 'luma' && (
        <div className="keyer-body">
          <RangeField label={t('Clip')} value={k.clip} min={0} max={1} step={0.005} format={pct} onChange={(clip) => set({ clip })} />
          <RangeField label={t('Gain')} value={k.gain} min={0} max={0.5} step={0.005} format={pct} onChange={(gain) => set({ gain })} />
          <Switch on={k.invert} onChange={(invert) => set({ invert })} label={t('Invert (cut out bright parts)')} />
        </div>
      )}
    </div>
  )
}
