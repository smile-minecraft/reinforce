import { useId, useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Check } from 'lucide-react'
import { useCreateAgentToken } from '../api/hooks/useAgentTokens'
import type { CapabilityId, CreatedAgentToken } from '../api/types'
import { AI_APPS, buildAppConfig, configCarriesKey, mcpUrl, suggestedConnectionName, type AiApp } from './aiAppConfig'
import { CopyButton } from './CopyButton'
import { CAPABILITY_LABEL_KEYS, TokenPermissionFields } from './TokenPermissionFields'
import { constrainPermissions, effectiveCapabilities, type AgentPermission } from './permissions'
import { resolvePlanPermissions, type PermissionPlanId } from './permissionPlans'

const PLAN_ORDER: PermissionPlanId[] = ['readonly', 'propose', 'full', 'custom']

const PLAN_LABEL_KEYS: Record<PermissionPlanId, string> = {
  readonly: 'agents.planReadonly',
  propose: 'agents.planPropose',
  full: 'agents.planFull',
  custom: 'agents.planCustom',
}

const PLAN_HINT_KEYS: Record<PermissionPlanId, string> = {
  readonly: 'agents.planReadonlyHint',
  propose: 'agents.planProposeHint',
  full: 'agents.planFullHint',
  custom: 'agents.planCustomHint',
}

function planLabelKey(plan: PermissionPlanId): string {
  return PLAN_LABEL_KEYS[plan]
}

export function ConnectAiAssistant({
  origin,
  isInviteMode,
  caps,
}: {
  origin: string
  isInviteMode: boolean
  caps: readonly CapabilityId[] | undefined
}) {
  const { t } = useTranslation()
  const titleId = useId()
  const create = useCreateAgentToken()
  const [appId, setAppId] = useState(AI_APPS[0].id)
  const [plan, setPlan] = useState<PermissionPlanId>('propose')
  const [customPermissions, setCustomPermissions] = useState<AgentPermission[]>([])
  const [created, setCreated] = useState<CreatedAgentToken | null>(null)
  const [generated, setGenerated] = useState(false)

  const app: AiApp = AI_APPS.find((item) => item.id === appId) ?? AI_APPS[0]
  const permissions = useMemo<AgentPermission[]>(() => {
    if (plan === 'custom') return constrainPermissions(caps, customPermissions)
    return resolvePlanPermissions(caps, plan)
  }, [caps, customPermissions, plan])

  const allowedCaps = useMemo(() => effectiveCapabilities(caps, permissions), [caps, permissions])

  function choosePlan(next: PermissionPlanId) {
    // Custom starts from what the current preset actually grants this
    // account, so nothing the holder lacks ever appears ticked.
    if (next === 'custom' && plan !== 'custom') setCustomPermissions(resolvePlanPermissions(caps, plan))
    setPlan(next)
  }

  const needsKey = isInviteMode
  const carriesKey = configCarriesKey(app, isInviteMode)
  const copyValue = useMemo(() => {
    if (!needsKey) return buildAppConfig(app, origin, false)
    if (!created) return buildAppConfig(app, origin, true)
    return buildAppConfig(app, origin, true, created.token)
  }, [app, created, needsKey, origin])

  const steps = useMemo(() => {
    const raw = t(`agents.howto.${app.id}`, { returnObjects: true, url: mcpUrl(origin) })
    return Array.isArray(raw) ? raw.filter((item): item is string => typeof item === 'string') : []
  }, [app.id, origin, t])

  function handleCreate() {
    if (!needsKey) {
      setGenerated(true)
      setCreated(null)
      return
    }
    const name = suggestedConnectionName(
      t(`agents.apps.${app.id}`),
      t(planLabelKey(plan)),
      t('agents.customPlan'),
    )
    create.mutate(
      { name, permissions },
      {
        onSuccess: (token) => {
          setCreated(token)
          setGenerated(true)
        },
      },
    )
  }

  const step3Ready = needsKey ? generated && created !== null : generated

  return (
    <section aria-labelledby={titleId} className="space-y-6 py-6">
      <div className="max-w-[60ch]">
        <h2 id={titleId} className="text-base font-semibold text-ink">
          {t('agents.connectTitle')}
        </h2>
        <p className="mt-1 text-sm text-ink-muted">{t('agents.connectSubtitle')}</p>
        {!needsKey && <p className="mt-1 text-sm text-ink-muted">{t('agents.singleModeHint')}</p>}
      </div>

      <div className="space-y-2">
        <p className="text-sm font-medium text-ink">{t('agents.step1Label')}</p>
        <div className="grid gap-2 sm:grid-cols-2 lg:grid-cols-4" role="radiogroup" aria-label={t('agents.step1Label')}>
          {AI_APPS.map((item) => (
            <label key={item.id} className="rf-choice">
              <input
                type="radio"
                name="ai-app"
                value={item.id}
                checked={appId === item.id}
                onChange={() => setAppId(item.id)}
                className="mt-0.5 h-4 w-4 shrink-0 accent-accent"
              />
              <span className="min-w-0">
                <span className="block text-sm font-medium text-ink">{t(`agents.apps.${item.id}`)}</span>
              </span>
            </label>
          ))}
        </div>
      </div>

      <div className="space-y-2">
        <p className="text-sm font-medium text-ink">{t('agents.step2Label')}</p>
        <div className="grid gap-2 sm:grid-cols-2" role="radiogroup" aria-label={t('agents.step2Label')}>
          {PLAN_ORDER.map((item) => (
            <label key={item} className="rf-choice">
              <input
                type="radio"
                name="permission-plan"
                value={item}
                checked={plan === item}
                onChange={() => choosePlan(item)}
                className="mt-0.5 h-4 w-4 shrink-0 accent-accent"
              />
              <span className="min-w-0">
                <span className="block text-sm font-medium text-ink">{t(planLabelKey(item))}</span>
                <span className="block text-sm text-ink-muted">{t(PLAN_HINT_KEYS[item])}</span>
              </span>
            </label>
          ))}
        </div>
        {plan === 'custom' && (
          <div className="rounded-block bg-canvas p-4">
            <TokenPermissionFields permissions={permissions} caps={caps} onPermissions={setCustomPermissions} />
          </div>
        )}
        {plan !== 'custom' && (
          <p className="text-sm text-ink-muted" aria-live="polite">
            {t('agents.planAllows')}: {allowedCaps.map((cap) => t(CAPABILITY_LABEL_KEYS[cap])).join(t('agents.listSeparator'))}
          </p>
        )}
      </div>

      <div className="space-y-3">
        <p className="text-sm font-medium text-ink">{t('agents.step3Label')}</p>
        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            onClick={handleCreate}
            disabled={needsKey && create.isPending}
            className="rf-btn rf-btn-primary rounded-control"
          >
            {needsKey && create.isPending ? t('agents.creatingConnection') : t('agents.createConnection')}
          </button>
          <CopyButton value={copyValue} label={t('agents.copySettings')} variant="solid" />
        </div>
        {create.isError && (
          <p role="alert" className="text-sm text-bad">
            {t('settings.tokens.createFailed', { message: create.error.message })}
          </p>
        )}
        {step3Ready ? (
          <div className="space-y-3 rounded-block border border-border bg-canvas p-4">
            <p className="flex items-start gap-2 text-sm font-medium text-ink">
              <Check className="mt-0.5 h-4 w-4 shrink-0 text-ok" aria-hidden="true" />
              <span>
                {t('agents.settingsReady')}
                {needsKey && carriesKey ? ' — ' + t('agents.settingsReadyHint') : ''}
              </span>
            </p>
            {needsKey && carriesKey && created && (
              <p className="text-sm text-ink-muted">{t('agents.keyCopiedOnce')}</p>
            )}
            {app.id === 'chatgpt' && needsKey && (
              <p className="text-sm text-ink-muted">{t('agents.chatgptSignInHint')}</p>
            )}
            <ol className="list-decimal space-y-1 pl-5 text-sm text-ink-muted">
              {steps.map((step, index) => (
                <li key={index}>{step}</li>
              ))}
            </ol>
            <pre className="max-h-72 overflow-auto rounded-block bg-surface p-4 font-mono text-xs leading-relaxed text-ink">
              <code>{copyValue}</code>
            </pre>
          </div>
        ) : (
          <p className="text-sm text-ink-muted">{t('agents.generateFirst')}</p>
        )}
      </div>
    </section>
  )
}
