import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import { plainText } from './plainText.ts'

describe('plainText', () => {
  it('drops Markdown marks but keeps the words and numbers', () => {
    assert.equal(
      plainText([{ type: 'markdown', text: '## 題目\n請寫出圖釘 **#2** 的[名稱](x)，3 * 4 與 a_b' }]),
      '題目 請寫出圖釘 #2 的名稱，3 * 4 與 a_b',
    )
  })
})
