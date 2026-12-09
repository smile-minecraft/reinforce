import { Download } from 'lucide-react'
import { useEffect, useMemo, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { ApiError } from '../api/client'
import { asApiErrorTranslator, localizedErrorMessage } from '../api/errors'
import { useExportContent } from '../api/hooks/useExport'
import { useKnowledgeCards } from '../api/hooks/useKnowledgeCards'
import { useNotes } from '../api/hooks/useNotes'
import { useWeaknessReport } from '../api/hooks/useStudySession'
import { Notice } from '../components/Notice'
import { PageHeader } from '../components/PageHeader'
import type { ExportFormat, ExportPreset, ExportRequest, ExportScope } from '../api/types'
import { formatByteSize } from '../lib/format'

type ScopeKind = ExportScope['kind']

const PRESETS: ExportPreset[] = ['standard', 'goodnotes', 'worksheet']

function formatBytes(bytes: number, language?: string): string {
  return formatByteSize(bytes, language, { b: 'B', kb: 'KB', mb: 'MB' })
}

function triggerDownload(url: string, filename: string) {
  const link = document.createElement('a')
  link.href = url
  link.download = filename
  link.rel = 'noreferrer'
  document.body.appendChild(link)
  link.click()
  document.body.removeChild(link)
}

interface GeneratedArtifact {
  format: ExportFormat
  url: string
  filename: string
  sizeBytes: number
}

export function ExportCenterPage() {
  const { t, i18n } = useTranslation()
  const { data: notes = [], isLoading: loadingNotes } = useNotes()
  const { data: cards = [] } = useKnowledgeCards()
  const { data: weakness } = useWeaknessReport(100)
  const exportMutation = useExportContent()

  const [scopeKind, setScopeKind] = useState<ScopeKind>('note')
  const [selectedNoteId, setSelectedNoteId] = useState<string>('')
  const [selectedSubject, setSelectedSubject] = useState<string>('')
  const [threshold, setThreshold] = useState<number>(0.35)
  const [format, setFormat] = useState<ExportFormat>('pdf')
  const [preset, setPreset] = useState<ExportPreset>('standard')
  const [webBaseUrl, setWebBaseUrl] = useState<string>(() =>
    typeof window !== 'undefined' ? window.location.origin : '',
  )

  const [artifact, setArtifact] = useState<GeneratedArtifact | null>(null)
  const [errorState, setErrorState] = useState<{ kind: 'warn' | 'bad'; message: string } | null>(
    null,
  )
  const activeUrlRef = useRef<string | null>(null)

  useEffect(() => {
    return () => {
      if (activeUrlRef.current) {
        URL.revokeObjectURL(activeUrlRef.current)
        activeUrlRef.current = null
      }
    }
  }, [])

  const subjects = useMemo(() => {
    const set = new Set<string>()
    for (const n of notes) set.add(n.subject)
    for (const c of cards) set.add(c.subject)
    return Array.from(set).sort()
  }, [notes, cards])

  const effectiveNoteId =
    selectedNoteId && notes.some((n) => n.id === selectedNoteId)
      ? selectedNoteId
      : (notes[0]?.id ?? '')

  const effectiveSubject =
    selectedSubject && subjects.includes(selectedSubject)
      ? selectedSubject
      : (subjects[0] ?? '')

  const weaknessStats = useMemo(() => {
    if (!weakness) return { cards: 0, questions: 0 }
    return {
      cards: weakness.knowledge_cards.filter((c) => c.score >= threshold).length,
      questions: weakness.questions.filter((q) => q.score >= threshold).length,
    }
  }, [weakness, threshold])

  const canSubmit =
    !exportMutation.isPending &&
    ((scopeKind === 'note' && Boolean(effectiveNoteId)) ||
      (scopeKind === 'subject' && Boolean(effectiveSubject)) ||
      scopeKind === 'weakness')

  function buildRequest(): ExportRequest | null {
    let scope: ExportScope
    if (scopeKind === 'note') {
      if (!effectiveNoteId) return null
      scope = { kind: 'note', note_id: effectiveNoteId }
    } else if (scopeKind === 'subject') {
      if (!effectiveSubject) return null
      scope = { kind: 'subject', subject: effectiveSubject }
    } else {
      scope = { kind: 'weakness', threshold }
    }

    const req: ExportRequest = {
      format,
      scope,
    }
    if (format === 'pdf') {
      req.preset = preset
    }
    const trimmedUrl = webBaseUrl.trim()
    if (trimmedUrl) {
      req.web_base_url = trimmedUrl
    }
    return req
  }

  async function handleExport() {
    const req = buildRequest()
    if (!req) return
    setErrorState(null)

    try {
      const res = await exportMutation.mutateAsync(req)
      if (activeUrlRef.current) {
        URL.revokeObjectURL(activeUrlRef.current)
      }
      const nextUrl = URL.createObjectURL(res.blob)
      activeUrlRef.current = nextUrl

      const nextArtifact: GeneratedArtifact = {
        format: req.format,
        url: nextUrl,
        filename: res.filename,
        sizeBytes: res.blob.size,
      }
      setArtifact(nextArtifact)

      if (req.format === 'markdown') {
        triggerDownload(nextUrl, res.filename)
      }
    } catch (err) {
      if (err instanceof ApiError) {
        if (err.code === 'empty_export') {
          setErrorState({ kind: 'warn', message: t('export.errors.emptyExport') })
          return
        }
        if (err.code === 'fonts_missing') {
          setErrorState({ kind: 'warn', message: t('export.errors.fontsMissing') })
          return
        }
        if (err.status === 404) {
          setErrorState({ kind: 'warn', message: t('export.errors.serverUpdateRequired') })
          return
        }
        setErrorState({ kind: 'bad', message: localizedErrorMessage(err, asApiErrorTranslator(t)) })
        return
      }
      setErrorState({ kind: 'bad', message: t('common.errorGeneric') })
    }
  }

  return (
    <div className="mx-auto max-w-6xl px-5 pt-8 pb-16 sm:px-8">
      <PageHeader title={t('export.title')} description={t('export.subtitle')} />

      <div className="mt-8 grid grid-cols-1 gap-10 xl:grid-cols-[minmax(0,1fr)_minmax(0,1.2fr)] xl:items-start">
        <form
          onSubmit={(event) => {
            event.preventDefault()
            void handleExport()
          }}
          className="space-y-8"
        >
          <fieldset className="space-y-3">
            <legend className="text-base font-semibold text-ink">{t('export.scopeHeading')}</legend>
            <div className="space-y-2">
              {(
                [
                  { kind: 'note', title: t('export.scopeNote'), desc: t('export.scopeNoteDesc') },
                  {
                    kind: 'subject',
                    title: t('export.scopeSubject'),
                    desc: t('export.scopeSubjectDesc'),
                  },
                  {
                    kind: 'weakness',
                    title: t('export.scopeWeakness'),
                    desc: t('export.scopeWeaknessDesc'),
                  },
                ] as const
              ).map(({ kind, title, desc }) => (
                <label key={kind} className="rf-choice">
                  <input
                    type="radio"
                    name="export-scope"
                    checked={scopeKind === kind}
                    onChange={() => setScopeKind(kind)}
                  />
                  <span className="min-w-0">
                    <span className="block text-sm font-semibold text-ink">{title}</span>
                    <span className="block text-sm text-ink-muted">{desc}</span>
                  </span>
                </label>
              ))}
            </div>

            {scopeKind === 'note' && (
              <label className="flex flex-col gap-1.5">
                <span className="text-sm text-ink">{t('export.selectNote')}</span>
                {loadingNotes ? (
                  <span className="block text-sm text-ink-muted">{t('common.loading')}</span>
                ) : notes.length === 0 ? (
                  <span className="block text-sm text-ink-muted">{t('export.noNotes')}</span>
                ) : (
                  <select
                    value={effectiveNoteId}
                    onChange={(e) => setSelectedNoteId(e.target.value)}
                    className="rf-field"
                  >
                    {notes.map((n) => (
                      <option key={n.id} value={n.id}>
                        {n.title} ({n.subject})
                      </option>
                    ))}
                  </select>
                )}
              </label>
            )}

            {scopeKind === 'subject' && (
              <label className="flex flex-col gap-1.5">
                <span className="text-sm text-ink">{t('export.selectSubject')}</span>
                {subjects.length === 0 ? (
                  <span className="block text-sm text-ink-muted">{t('export.noSubjects')}</span>
                ) : (
                  <select
                    value={effectiveSubject}
                    onChange={(e) => setSelectedSubject(e.target.value)}
                    className="rf-field"
                  >
                    {subjects.map((subj) => (
                      <option key={subj} value={subj}>
                        {subj}
                      </option>
                    ))}
                  </select>
                )}
              </label>
            )}

            {scopeKind === 'weakness' && (
              <div>
                <div className="flex items-baseline justify-between gap-3 text-sm">
                  <label htmlFor="export-weakness-range" className="text-ink">
                    {t('export.weaknessThreshold')}
                  </label>
                  <span className="font-semibold text-ink tabular-nums">
                    {Math.round(threshold * 100)}%
                  </span>
                </div>
                <input
                  id="export-weakness-range"
                  type="range"
                  min={0}
                  max={1}
                  step={0.05}
                  value={threshold}
                  onChange={(e) => setThreshold(Number(e.target.value))}
                  className="rf-range"
                />
                <p className="text-sm text-ink-muted tabular-nums">
                  {t('export.weaknessMatchSummary', {
                    cards: weaknessStats.cards,
                    questions: weaknessStats.questions,
                  })}
                </p>
              </div>
            )}
          </fieldset>

          <fieldset className="space-y-3">
            <legend className="text-base font-semibold text-ink">
              {t('export.formatHeading')}
            </legend>
            <div className="rf-segments flex w-full">
              {(['pdf', 'markdown'] as const).map((option) => (
                <button
                  key={option}
                  type="button"
                  aria-pressed={format === option}
                  onClick={() => setFormat(option)}
                  className="flex-1 justify-center"
                >
                  {t(option === 'pdf' ? 'export.formatPdf' : 'export.formatMarkdown')}
                </button>
              ))}
            </div>
            <p className="text-sm text-ink-muted">
              {t(format === 'pdf' ? 'export.formatPdfDesc' : 'export.formatMarkdownDesc')}
            </p>

            {format === 'pdf' && (
              <div
                role="radiogroup"
                aria-label={t('export.presetHeading')}
                className="space-y-2 pt-2"
              >
                {PRESETS.map((p) => (
                  <label key={p} className="rf-choice">
                    <input
                      type="radio"
                      name="export-preset"
                      checked={preset === p}
                      onChange={() => setPreset(p)}
                    />
                    <span className="min-w-0">
                      <span className="block text-sm font-semibold text-ink">
                        {t(`export.presets.${p}.name`)}
                      </span>
                      <span className="block text-sm text-ink-muted">
                        {t(`export.presets.${p}.desc`)}
                      </span>
                    </span>
                  </label>
                ))}
              </div>
            )}
          </fieldset>

          <label className="flex flex-col gap-1.5">
            <span className="text-sm text-ink">{t('export.deepLinkHeading')}</span>
            <input
              type="url"
              value={webBaseUrl}
              onChange={(e) => setWebBaseUrl(e.target.value)}
              placeholder={t('export.deepLinkPlaceholder')}
              className="rf-field"
            />
            <span className="block text-sm text-ink-muted">{t('export.deepLinkHint')}</span>
          </label>

          {errorState && <Notice tone={errorState.kind}>{errorState.message}</Notice>}

          <button
            type="submit"
            disabled={!canSubmit}
            className={`rf-btn w-full ${artifact ? 'rf-btn-quiet' : 'rf-btn-primary'}`}
          >
            {exportMutation.isPending
              ? t('export.generating')
              : format === 'pdf'
                ? t('export.generatePdf')
                : t('export.downloadMarkdown')}
          </button>
        </form>

        <section aria-live="polite" aria-busy={exportMutation.isPending}>
          <div className="mb-3 flex min-h-11 flex-wrap items-center justify-between gap-2">
            <h2 className="text-base font-semibold text-ink">{t('export.previewHeading')}</h2>
            {artifact?.format === 'pdf' && (
              <div className="flex flex-wrap gap-2">
                <a
                  href={artifact.url}
                  target="_blank"
                  rel="noreferrer"
                  className="rf-btn rf-btn-quiet rf-btn-sm"
                >
                  {t('export.openPdfTab')}
                </a>
                <button
                  type="button"
                  onClick={() => triggerDownload(artifact.url, artifact.filename)}
                  className="rf-btn rf-btn-primary"
                >
                  <Download className="h-4 w-4" />
                  {t('export.downloadPdf')}
                </button>
              </div>
            )}
          </div>

          {!artifact ? (
            <div className="flex min-h-40 items-center justify-center rounded-block bg-canvas p-8 text-center text-sm text-ink-muted xl:min-h-[60dvh]">
              <p className="max-w-xs">
                {exportMutation.isPending ? t('export.generating') : t('export.previewEmpty')}
              </p>
            </div>
          ) : artifact.format === 'pdf' ? (
            <div className="space-y-2">
              <iframe
                src={artifact.url}
                title={artifact.filename}
                className="h-[70dvh] w-full rounded-block border border-border bg-subtle"
              />
              <p className="flex justify-between gap-3 text-sm text-ink-muted">
                <span className="truncate">{artifact.filename}</span>
                <span className="shrink-0 tabular-nums">{formatBytes(artifact.sizeBytes, i18n.language)}</span>
              </p>
            </div>
          ) : (
            <Notice
              tone="ok"
              action={
                <button
                  type="button"
                  onClick={() => triggerDownload(artifact.url, artifact.filename)}
                  className="rf-btn rf-btn-quiet"
                >
                  <Download className="h-4 w-4" />
                  {t('export.downloadAgain')}
                </button>
              }
            >
              {t('export.markdownReady', {
                filename: artifact.filename,
                size: formatBytes(artifact.sizeBytes, i18n.language),
              })}
            </Notice>
          )}
        </section>
      </div>
    </div>
  )
}
