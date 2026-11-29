import { useId, useState, type SubmitEvent } from 'react'
import { useTranslation } from 'react-i18next'
import { useUpdatePlugin } from '../api/hooks/usePlugins'
import type { PluginLimits, PluginSummary } from '../api/types'
import { Switch } from '../components/Switch'
import { bytesToMiB, mibToBytes, parseLimit } from './permissions'

// The same bounds the server enforces on manifests.
const BOUNDS: Record<keyof PluginLimits, { min: number; max: number; integer: boolean }> = {
  timeout_secs: { min: 1, max: 3600, integer: true },
  max_output_bytes: { min: 1 / 1024, max: 64, integer: false },
  max_attempts: { min: 1, max: 5, integer: true },
}
const FIELDS = Object.keys(BOUNDS) as Array<keyof PluginLimits>

function shown(field: keyof PluginLimits, value: number): number {
  return field === 'max_output_bytes' ? bytesToMiB(value) : value
}

export function PluginRow({ plugin }: { plugin: PluginSummary }) {
  const { t } = useTranslation()
  const nameId = useId()
  const toggle = useUpdatePlugin()
  const [open, setOpen] = useState(false)

  return (
    <li className="py-5">
      <div className="flex items-start justify-between gap-4">
        <div className="min-w-0 space-y-1">
          <h3 id={nameId} className="text-sm font-semibold text-ink">
            {plugin.name}
          </h3>
          <p className="text-sm text-ink-muted">
            {plugin.capabilities.join(t('settings.tokens.separator'))}
          </p>
          <p className="text-sm text-ink-muted tabular-nums">
            {t('settings.plugins.limits', {
              timeout: plugin.timeout_secs,
              attempts: plugin.max_attempts,
            })}
          </p>
          {!plugin.command_available && (
            <p className="text-sm text-bad">
              {t('settings.plugins.commandMissing', { command: plugin.command })}
            </p>
          )}
        </div>
        <div className="flex shrink-0 items-center gap-2">
          <span className="text-sm text-ink-muted">
            {plugin.enabled ? t('settings.plugins.enabled') : t('settings.plugins.disabled')}
          </span>
          <Switch
            checked={plugin.enabled}
            disabled={toggle.isPending}
            labelledBy={nameId}
            onChange={(enabled) => toggle.mutate({ name: plugin.name, body: { enabled } })}
          />
        </div>
      </div>
      {toggle.isError && (
        <p role="alert" className="mt-2 text-sm text-bad">
          {t('settings.saveFailed', { message: toggle.error.message })}
        </p>
      )}
      <button
        type="button"
        aria-expanded={open}
        onClick={() => setOpen((value) => !value)}
        className="rf-btn rf-btn-quiet mt-3"
      >
        {open ? t('common.close') : t('settings.plugins.configure')}
      </button>
      {open && <PluginLimitsForm plugin={plugin} />}
    </li>
  )
}

function PluginLimitsForm({ plugin }: { plugin: PluginSummary }) {
  const { t } = useTranslation()
  const id = useId()
  const update = useUpdatePlugin()
  const initial = Object.fromEntries(
    FIELDS.map((field) => {
      const value = plugin.overrides[field]
      return [field, value === null ? '' : String(shown(field, value))]
    }),
  ) as Record<keyof PluginLimits, string>
  const [values, setValues] = useState(initial)
  const [invalid, setInvalid] = useState<keyof PluginLimits | null>(null)

  function submit(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault()
    const body: Partial<Record<keyof PluginLimits, number | null>> = {}
    for (const field of FIELDS) {
      const { min, max, integer } = BOUNDS[field]
      const parsed = parseLimit(values[field], min, max, integer)
      if (!parsed.ok) {
        setInvalid(field)
        return
      }
      body[field] =
        field === 'max_output_bytes' && parsed.value !== null
          ? mibToBytes(parsed.value)
          : parsed.value
    }
    setInvalid(null)
    update.mutate({ name: plugin.name, body })
  }

  return (
    <form onSubmit={submit} noValidate className="mt-3 space-y-4 rounded-xl bg-canvas p-5">
      <div className="grid gap-4 sm:grid-cols-3">
        {FIELDS.map((field) => (
          <div key={field} className="space-y-1.5">
            <label htmlFor={`${id}-${field}`} className="text-sm font-medium text-ink">
              {t(`settings.plugins.field.${field}`)}
            </label>
            <input
              id={`${id}-${field}`}
              inputMode="decimal"
              value={values[field]}
              placeholder={String(shown(field, plugin.defaults[field]))}
              aria-invalid={invalid === field || undefined}
              aria-describedby={`${id}-${field}-hint`}
              onChange={(event) =>
                setValues((prev) => ({ ...prev, [field]: event.target.value }))
              }
              className="rf-field tabular-nums"
            />
            <p
              id={`${id}-${field}-hint`}
              className={`text-sm ${invalid === field ? 'text-bad' : 'text-ink-muted'}`}
            >
              {invalid === field
                ? t('settings.plugins.outOfRange', {
                    min: field === 'max_output_bytes' ? 0.001 : BOUNDS[field].min,
                    max: BOUNDS[field].max,
                  })
                : t('settings.plugins.manifestValue', {
                    value: shown(field, plugin.defaults[field]),
                  })}
            </p>
          </div>
        ))}
      </div>
      <div>
        <p className="text-sm font-medium text-ink">{t('settings.plugins.command')}</p>
        <code className="mt-1 block font-mono text-xs break-all text-ink-muted">
          {[plugin.command, ...plugin.args].join(' ')}
        </code>
        <p className="mt-1 text-sm text-ink-muted">{t('settings.plugins.emptyBoundary')}</p>
      </div>
      <div className="flex flex-wrap items-center gap-3">
        <button type="submit" disabled={update.isPending} className="rf-btn rf-btn-primary">
          {update.isPending ? t('settings.saving') : t('settings.save')}
        </button>
        {update.isSuccess && (
          <span role="status" className="text-sm text-ok">
            {t('settings.saved')}
          </span>
        )}
        {update.isError && (
          <span role="alert" className="text-sm text-bad">
            {t('settings.saveFailed', { message: update.error.message })}
          </span>
        )}
      </div>
    </form>
  )
}
