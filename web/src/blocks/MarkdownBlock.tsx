import DOMPurify from 'dompurify'
import { useMemo } from 'react'
import { MARKDOWN_SANITIZE_CONFIG, renderMarkdownHtml } from './markdownMath.ts'

export function MarkdownBlock({ text, className = '' }: { text: string; className?: string }) {
  const safeHtml = useMemo(
    () => DOMPurify.sanitize(renderMarkdownHtml(text), MARKDOWN_SANITIZE_CONFIG),
    [text],
  )

  return (
    <div
      className={`rf-prose max-w-none break-words ${className}`}
      dangerouslySetInnerHTML={{ __html: safeHtml }}
    />
  )
}
