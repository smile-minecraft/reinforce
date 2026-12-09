import { useTranslation } from 'react-i18next'
import type { ContentBlock } from '../../api/types'
import { ReadingBlocks, type ReadingBlockRenderer } from './ReadingBlocks'

/** The stem a question group shares, shown above every question in it. */
export function SharedStemSection({
  blocks,
  renderBlock,
}: {
  blocks: ContentBlock[]
  renderBlock?: ReadingBlockRenderer
}) {
  const { t } = useTranslation()
  return (
    <section className="space-y-3 rounded-block bg-canvas p-5">
      <h2 className="text-sm font-semibold text-ink">
        {t('questionPages.group.sharedStemHeading')}
      </h2>
      <div className="space-y-3">
        <ReadingBlocks blocks={blocks} field="shared_stem_blocks" renderBlock={renderBlock} />
      </div>
    </section>
  )
}
