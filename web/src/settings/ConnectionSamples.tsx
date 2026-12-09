import { useId, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { CopyButton } from './CopyButton'
import { buildHttpConfig, buildStdioConfig } from './settingsLogic'

export function ConnectionSamples({
  origin,
  isInviteMode,
}: {
  origin: string
  isInviteMode: boolean
}) {
  const { t } = useTranslation()
  const headingId = useId()
  const [kind, setKind] = useState<'http' | 'stdio'>('http')
  const value = kind === 'http' ? buildHttpConfig(origin, isInviteMode) : buildStdioConfig()

  return (
    <section aria-labelledby={headingId} className="space-y-4 py-6">
      <h2 id={headingId} className="text-base font-semibold text-ink">
        {t('settings.mcp.title')}
      </h2>
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="rf-segments" role="group" aria-label={t('settings.mcp.kind')}>
          {(['http', 'stdio'] as const).map((option) => (
            <button
              key={option}
              type="button"
              aria-pressed={kind === option}
              onClick={() => setKind(option)}
            >
              {t(option === 'http' ? 'settings.mcp.httpTitle' : 'settings.mcp.stdioTitle')}
            </button>
          ))}
        </div>
        <CopyButton value={value} label={t('settings.copy.copy')} />
      </div>
      <p className="max-w-[65ch] text-sm text-ink-muted">
        {kind === 'stdio'
          ? t('settings.mcp.stdioHint')
          : isInviteMode
            ? t('settings.mcp.httpHintInvite')
            : t('settings.mcp.httpHintSingle')}
      </p>
      <pre className="max-h-72 overflow-auto rounded-block bg-canvas p-4 font-mono text-xs leading-relaxed text-ink">
        <code>{value}</code>
      </pre>
    </section>
  )
}
