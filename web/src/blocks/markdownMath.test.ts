import assert from 'node:assert/strict'
import { describe, it } from 'node:test'
import createDOMPurify from 'dompurify'
import { JSDOM } from 'jsdom'
import { MARKDOWN_SANITIZE_CONFIG, renderMarkdownHtml } from './markdownMath.ts'

const purify = createDOMPurify(new JSDOM('').window as unknown as Parameters<typeof createDOMPurify>[0])

function render(src: string): string {
  return purify.sanitize(renderMarkdownHtml(src), MARKDOWN_SANITIZE_CONFIG)
}

describe('markdown math rendering', () => {
  it('renders inline math in paragraphs, lists, tables and callouts', () => {
    const paragraph = render('Area is $x^2$ here.')
    assert.match(paragraph, /<span class="katex">/)
    assert.doesNotMatch(paragraph, /\$x\^2\$/)

    const list = render('- first $a$\n- second $b$')
    assert.equal((list.match(/<span class="katex">/g) ?? []).length, 2)

    const table = render('| name | formula |\n| --- | --- |\n| area | $x^2$ |')
    assert.match(table, /<td>area<\/td>/)
    assert.match(table, /<td><span class="katex">/)

    const callout = render('> [!tip] Tip\n> Use $y_1$ here.')
    assert.match(callout, /<details class="rf-callout"/)
    assert.match(callout, /Use <span class="katex">/)
  })

  it('renders display math in paragraphs, lists and callouts, including mhchem', () => {
    const display = render('$$\n\\frac{a}{b}\n$$')
    assert.match(display, /<div class="rf-math-display">/)
    assert.match(display, /<span class="katex-display">/)

    const inList = render('- equation\n\n  $$\n  x + y = z\n  $$')
    assert.match(inList, /equation/)
    assert.match(inList, /<li>[\s\S]*<span class="katex-display">[\s\S]*<\/li>/)

    const inCallout = render('> [!note] Chemistry\n> $$\n> \\ce{H2O -> H+ + OH-}\n> $$')
    assert.match(inCallout, /<span class="katex-display">/)
    assert.doesNotMatch(inCallout, /\\ce\{/)

    const mhchem = render('Water is $\\ce{H2O}$.')
    assert.match(mhchem, /<span class="katex">/)
    assert.match(mhchem, /mathrm/)
    assert.doesNotMatch(mhchem, /\\ce\{/)
  })

  it('leaves dollars in code, escaped dollars and money amounts untouched', () => {
    const code = render('Inline `$x^2$` and fenced:\n\n```tex\n$x^2$\n```')
    assert.match(code, /<code>\$x\^2\$<\/code>/)
    assert.match(code, /<code class="language-tex">\$x\^2\$/)
    assert.doesNotMatch(code, /katex/)

    const escaped = render('Literal \\$x^2\\$ only.')
    assert.match(escaped, /\$x\^2\$/)
    assert.doesNotMatch(escaped, /katex/)

    const money = render('It costs $5 and $10 today.')
    assert.match(money, /\$5 and \$10/)
    assert.doesNotMatch(money, /katex/)
  })

  it('keeps sanitized output free of scripts, event attributes and javascript URLs', () => {
    const attacks = [
      '$\\href{javascript:alert(1)}{click}$',
      '$\\htmlId{xid}{abc}$',
      '$\\includegraphics{javascript:alert(1)}$',
      '$<script>alert(1)</script>$',
      '$\\text{onerror=alert(1)}$',
      '$\\frac{1}{0$',
      '<img src=x onerror=alert(1)>',
      '$$\\href{javascript:alert(1)}{x}$$',
    ]

    for (const source of attacks) {
      const html = render(source)
      assert.doesNotMatch(html, /<script/i, source)
      assert.doesNotMatch(html, /\son[a-z]+\s*=/i, source)
      assert.doesNotMatch(html, /javascript:/i, source)
      assert.doesNotMatch(html, /\s(?:href|src|action)\s*=\s*["']?\s*javascript:/i, source)
    }
  })

  it('renders invalid formulas in error style without breaking the block', () => {
    const html = render('Before $\\frac{1}{0$ after.')
    assert.match(html, /katex-error/)
    assert.match(html, /Before /)
    assert.match(html, / after\./)
  })
})
