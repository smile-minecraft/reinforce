import { ImageOff, Maximize2 } from 'lucide-react'
import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { resourceBlobUrl } from '../api/client'
import { ImageLightbox } from '../components/ImageLightbox'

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
  // The button that opened the viewer, so focus can go back to it.
  const [viewerTrigger, setViewerTrigger] = useState<HTMLElement | null>(null)
  const failed = failedId === resourceId
  return (
    <figure className="my-4">
      {failed ? (
        <div
          role="alert"
          className="flex items-center gap-2 rounded-block border border-border bg-subtle px-4 py-6 text-sm text-ink-muted"
        >
          <ImageOff className="h-5 w-5 shrink-0" />
          <span>{t('blocks.imageLoadFailed')}</span>
        </div>
      ) : (
        <>
          {/* The whole picture is the button, so a thumb anywhere on it opens
              the viewer on a phone. */}
          <button
            type="button"
            onClick={(event) => setViewerTrigger(event.currentTarget)}
            aria-label={alt ? t('imageViewer.openNamed', { name: alt }) : t('imageViewer.open')}
            className="group relative mx-auto flex max-w-full cursor-zoom-in rounded-block"
          >
            <img
              src={resourceBlobUrl(resourceId)}
              alt=""
              loading="lazy"
              onError={() => setFailedId(resourceId)}
              className="block h-auto max-h-[70svh] max-w-full rounded-block"
            />
            <span
              aria-hidden="true"
              className="absolute top-2 right-2 flex h-9 w-9 items-center justify-center rounded-full bg-ink/60 text-canvas transition-opacity group-hover:opacity-100 group-focus-visible:opacity-100 sm:opacity-0 sm:group-hover:opacity-100"
            >
              <Maximize2 className="h-4 w-4" />
            </span>
          </button>
          {viewerTrigger && (
            <ImageLightbox
              src={resourceBlobUrl(resourceId)}
              alt={alt}
              onClose={() => setViewerTrigger(null)}
              returnFocusTo={viewerTrigger}
            />
          )}
        </>
      )}
      {caption && (
        <figcaption className="mt-2 text-center text-sm text-ink-muted">{caption}</figcaption>
      )}
    </figure>
  )
}
