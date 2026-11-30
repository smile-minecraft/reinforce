import { AlertTriangle, CheckCircle2, Info } from 'lucide-react'
import type { ReactNode } from 'react'

const TONES = {
  bad: { box: 'bg-bad-soft text-bad', icon: AlertTriangle },
  warn: { box: 'bg-warn-soft text-warn', icon: AlertTriangle },
  ok: { box: 'bg-ok-soft text-ok', icon: CheckCircle2 },
  info: { box: 'bg-subtle text-ink', icon: Info },
}

/** Inline message. Errors are announced at once, everything else politely. */
export function Notice({
  tone,
  children,
  action,
}: {
  tone: keyof typeof TONES
  children: ReactNode
  action?: ReactNode
}) {
  const { box, icon: Icon } = TONES[tone]
  return (
    <div
      role={tone === 'bad' ? 'alert' : 'status'}
      className={`flex flex-wrap items-center gap-x-3 gap-y-2 rounded-xl px-4 py-3 text-sm ${box}`}
    >
      <Icon className="h-4 w-4 shrink-0" aria-hidden="true" />
      <div className="min-w-0 flex-1">{children}</div>
      {action}
    </div>
  )
}

export function EmptyState({ children, action }: { children: ReactNode; action?: ReactNode }) {
  return (
    <div className="space-y-3 rounded-xl bg-canvas px-5 py-6 text-sm text-ink-muted">
      <p className="max-w-[60ch]">{children}</p>
      {action}
    </div>
  )
}

/** Rows in the shape of the list that is loading. */
export function ListSkeleton({ rows = 3, label }: { rows?: number; label: string }) {
  return (
    <div role="status" aria-label={label} className="divide-y divide-border border-y border-border">
      {Array.from({ length: rows }, (_, index) => (
        <div key={index} className="space-y-2.5 py-4">
          <div className="h-4 w-2/5 rounded bg-subtle" />
          <div className="h-3 w-3/5 rounded bg-subtle" />
        </div>
      ))}
    </div>
  )
}
