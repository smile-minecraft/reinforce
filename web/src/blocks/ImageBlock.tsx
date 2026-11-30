import { ImageOff } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { resourceBlobUrl } from '../api/client'

export function ImageBlock({
  resourceId,
  alt,
  caption,
}: {
  resourceId: string
  alt: string
  caption: string | null
}) {
  const { t } = useTranslation()
  // Keyed by file: the same slot shows another image on the next question.
  const [failedId, setFailedId] = useState<string | null>(null)
  const failed = failedId === resourceId
  return (
    <figure className="my-4">
      {failed ? (
        <div
          role="alert"
          className="flex items-center gap-2 rounded-xl border border-border bg-subtle px-4 py-6 text-sm text-ink-muted"
        >
          <ImageOff className="h-5 w-5 shrink-0" />
          <span>{t('blocks.imageLoadFailed')}</span>
        </div>
      ) : (
        <img
          src={resourceBlobUrl(resourceId)}
          alt={alt}
          loading="lazy"
          onError={() => setFailedId(resourceId)}
          className="mx-auto block h-auto max-h-[70svh] max-w-full rounded-lg"
        />
      )}
      {caption && (
        <figcaption className="mt-2 text-center text-sm text-ink-muted">{caption}</figcaption>
      )}
    </figure>
  )
}
