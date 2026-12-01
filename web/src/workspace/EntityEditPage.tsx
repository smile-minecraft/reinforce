import { ArrowLeft } from 'lucide-react'
import { useEffect, useMemo, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Link, useNavigate, useParams } from 'react-router'
import { ApiError } from '../api/client'
import { entityKeys } from '../api/hooks/useEntities'
import { useKnowledgeCards } from '../api/hooks/useKnowledgeCards'
import { useNotes } from '../api/hooks/useNotes'
import { useExamSets, useQuestions } from '../api/hooks/useQuestions'
import { api } from '../api/client'
import { useQuery } from '@tanstack/react-query'
import type { ReviseEntityKind, ReviseableEntity } from '../api/types'
import { Notice } from '../components/Notice'
import { EntityRevisionEditor } from '../editor/EntityRevisionEditor.tsx'
import { ReviewWorkbench } from './ReviewWorkbench.tsx'
import {
  editPathForEntry,
  entityWorkbenchEntry,
  type WorkbenchEntry,
} from './workbenchModel.ts'

const REVISE_KINDS: ReviseEntityKind[] = [
  'knowledge_card',
  'question_card',
  'note',
  'exam_set',
  'question_group',
]

function parseKind(value: string | undefined): ReviseEntityKind | null {
  return REVISE_KINDS.find((kind) => kind === value) ?? null
}

export function EntityEditPage() {
  const { t } = useTranslation()
  const navigate = useNavigate()
  const { kind: kindParam, id } = useParams<{ kind: string; id: string }>()
  const kind = parseKind(kindParam)
  const [toast, setToast] = useState<string | null>(null)

  useEffect(() => {
    if (!toast) return
    const timer = window.setTimeout(() => setToast(null), 2600)
    return () => window.clearTimeout(timer)
  }, [toast])

  const entityQuery = useQuery({
    queryKey: entityKeys.detail(kind ?? 'knowledge_card', id ?? ''),
    enabled: Boolean(kind && id),
    queryFn: async (): Promise<ReviseableEntity> => {
      const entityId = id!
      switch (kind!) {
        case 'knowledge_card':
          return api.getKnowledgeCard(entityId)
        case 'question_card':
          return api.getQuestion(entityId)
        case 'note':
          return api.getNote(entityId)
        case 'exam_set':
          return api.getExamSet(entityId)
        case 'question_group':
          return api.getQuestionGroup(entityId)
      }
    },
  })

  const cards = useKnowledgeCards({ limit: 200 })
  const questions = useQuestions({ limit: 200 })
  const notes = useNotes({ limit: 200 })
  const examSets = useExamSets({ limit: 200 })
  const groups = useQuery({
    queryKey: entityKeys.all('question_group'),
    queryFn: () => api.listQuestionGroups(),
  })

  const entries = useMemo<WorkbenchEntry[]>(() => {
    const list: WorkbenchEntry[] = [
      ...(cards.data ?? []).map((card) => entityWorkbenchEntry('knowledge_card', card)),
      ...(notes.data ?? []).map((note) => entityWorkbenchEntry('note', note)),
      ...(questions.data ?? []).map((question) => entityWorkbenchEntry('question_card', question)),
      ...(examSets.data ?? []).map((examSet) => entityWorkbenchEntry('exam_set', examSet)),
      ...(groups.data ?? []).map((group) => entityWorkbenchEntry('question_group', group)),
    ]
    const current = entityQuery.data
    if (!kind || !current) return list
    const currentEntry = entityWorkbenchEntry(kind, current as ReviseableEntity)
    return list.some((entry) => entry.key === currentEntry.key)
      ? list
      : [currentEntry, ...list]
  }, [cards.data, notes.data, questions.data, examSets.data, groups.data, entityQuery.data, kind])

  if (!kind || !id) {
    return (
      <div className="mx-auto max-w-3xl px-4 py-10 sm:px-6">
        <Notice tone="bad">{t('editor.invalidKind')}</Notice>
      </div>
    )
  }

  if (entityQuery.isLoading) {
    return <div className="py-16 text-center text-sm text-ink-muted">{t('common.loading')}</div>
  }

  if (entityQuery.error || !entityQuery.data) {
    const forbidden = entityQuery.error instanceof ApiError && entityQuery.error.status === 403
    const message = forbidden
      ? t('triage.ownerOnlyDesc')
      : entityQuery.error instanceof Error
        ? entityQuery.error.message
        : t('common.errorGeneric')
    return (
      <div className="mx-auto max-w-3xl space-y-4 px-4 py-10 sm:px-6">
        <Link to="/triage" className="inline-flex min-h-11 items-center gap-1.5 text-sm font-medium text-accent hover:underline">
          <ArrowLeft className="h-4 w-4" />
          <span>{t('common.back')}</span>
        </Link>
        <Notice tone={forbidden ? 'warn' : 'bad'}>{message}</Notice>
      </div>
    )
  }

  const entity = entityQuery.data
  const active = entries.find((entry) => entry.kind === kind && entry.entityId === id)

  return (
    <ReviewWorkbench
      entries={entries}
      activeKey={active?.key ?? null}
      onSelect={(entry) => void navigate(editPathForEntry(entry))}
      heading={active?.title ?? id}
      description={
        <span className="rf-meta">
          <span>{t(`triage.ops.${kind}`)}</span>
          <span className="font-mono">{id}</span>
        </span>
      }
      actions={
        <Link to="/triage" className="rf-btn rf-btn-quiet rf-btn-sm">
          <ArrowLeft className="h-4 w-4" />
          {t('nav.triage')}
        </Link>
      }
    >
      {toast && <Notice tone="ok">{toast}</Notice>}
      <EntityRevisionEditor
        key={`${kind}:${id}`}
        kind={kind}
        entity={entity}
        onSaved={setToast}
      />
    </ReviewWorkbench>
  )
}
