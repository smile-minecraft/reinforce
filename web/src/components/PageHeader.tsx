import type { ReactNode } from 'react'

export function PageHeader({
  title,
  description,
  actions,
}: {
  title: string
  description?: string
  actions?: ReactNode
}) {
  return (
    <header className="flex flex-wrap items-end justify-between gap-4">
      <div className="min-w-0 max-w-[65ch]">
        <h1 className="text-2xl font-semibold tracking-tight text-balance text-ink">{title}</h1>
        {description && <p className="mt-1.5 text-sm text-pretty text-ink-muted">{description}</p>}
      </div>
      {actions}
    </header>
  )
}
