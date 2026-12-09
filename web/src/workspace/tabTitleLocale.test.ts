import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { before, describe, it } from 'node:test'
import i18next, { type TFunction } from 'i18next'
import {
  migrateLegacyTabs,
  openWorkspaceTab,
  persistedTab,
  resolveTabTitle,
  type OpenTabRequest,
  type TabTitleTranslator,
  type WorkspaceTab,
} from './workspaceLogic.ts'

function load(locale: string): Record<string, unknown> {
  const path = new URL(`../i18n/locales/${locale}.json`, import.meta.url)
  return JSON.parse(readFileSync(path, 'utf8')) as Record<string, unknown>
}

let en: TabTitleTranslator
let zh: TabTitleTranslator

function translator(t: TFunction): TabTitleTranslator {
  return (key, options) => (options ? t(key, options) : t(key))
}

before(async () => {
  const i18n = i18next.createInstance()
  await i18n.init({
    resources: {
      en: { translation: load('en') },
      'zh-TW': { translation: load('zh-TW') },
    },
    lng: 'en',
    fallbackLng: 'en',
    interpolation: { escapeValue: false },
  })
  en = translator(i18n.getFixedT('en'))
  zh = translator(i18n.getFixedT('zh-TW'))
})

/** Opens one tab the way `openTab` does, then reads it back as stored. */
function openOne(request: OpenTabRequest): WorkspaceTab {
  const result = openWorkspaceTab([], request)
  const tab = result.tabs.find((item) => item.id === result.activeId)
  assert.ok(tab, `opened tab ${request.id}`)
  return tab
}

/** The built-in pages the sidebar, header and note page open by translated label. */
const BUILT_IN = [
  { id: 'home', kind: 'home', path: '/', label: 'nav.reading', en: 'Home', zh: '首頁' },
  { id: 'study', kind: 'study', path: '/study', label: 'nav.study', en: 'Practice', zh: '練習' },
  { id: 'analytics', kind: 'analytics', path: '/analytics', label: 'nav.analytics', en: 'Analytics', zh: '分析' },
  { id: 'export', kind: 'export', path: '/export', label: 'nav.export', en: 'Export', zh: '匯出' },
  { id: 'requests', kind: 'requests', path: '/requests', label: 'nav.requests', en: 'My requests', zh: '我的請求' },
  { id: 'triage', kind: 'triage', path: '/triage', label: 'nav.triage', en: 'Triage', zh: '審核' },
  { id: 'agents', kind: 'agents', path: '/manage/agents', label: 'nav.agents', en: 'Agents and tokens', zh: '代理與權杖' },
  { id: 'access', kind: 'access', path: '/manage/access', label: 'nav.access', en: 'Access management', zh: '存取權管理' },
  { id: 'settings', kind: 'settings', path: '/settings', label: 'nav.settings', en: 'Settings', zh: '設定' },
] as const

describe('built-in tab titles follow the current language', () => {
  for (const page of BUILT_IN) {
    it(`re-translates the ${page.id} tab opened with a translated title`, () => {
      // The sidebar passes `title: item.label`, already translated, and no titleKey.
      const tab = openOne({ id: page.id, kind: page.kind, path: page.path, title: zh(page.label) })
      assert.equal(resolveTabTitle(tab, zh), page.zh)
      assert.equal(resolveTabTitle(tab, en), page.en)

      // A reload reads the stored tab back from sessionStorage.
      const [restored] = migrateLegacyTabs(JSON.parse(JSON.stringify([persistedTab(tab)])))
      assert.equal(resolveTabTitle(restored, en), page.en)
      assert.equal(resolveTabTitle(restored, zh), page.zh)
    })
  }

  it('repairs a stored layout whose built-in tabs were locked to one language', () => {
    // What earlier builds wrote: the translated label kept as the entity title.
    const stored = [
      { id: 'home', kind: 'home', path: '/', title: '', titleKey: 'workspace.tabs.home', entityTitle: '知識筆記', fallbackTitle: '知識筆記' },
      { id: 'export', kind: 'export', path: '/export', title: '', titleKey: 'workspace.tabs.export', entityTitle: '匯出', fallbackTitle: '匯出' },
      { id: 'settings', kind: 'settings', path: '/settings', title: '', entityTitle: '設定' },
      { id: 'agents', kind: 'agents', path: '/manage/agents', title: '', titleKey: 'nav.agents', entityTitle: '代理與權杖' },
      { id: 'triage', kind: 'triage', path: '/triage', title: '', titleKey: 'workspace.tabs.triage', entityTitle: '審核' },
      { id: 'note:n1', kind: 'note', path: '/notes/n1', title: '', entityId: 'n1', entityTitle: 'My note' },
    ]
    const tabs = migrateLegacyTabs(stored)
    assert.deepEqual(
      tabs.map((tab) => resolveTabTitle(tab, en)),
      ['Home', 'Export', 'Settings', 'Agents and tokens', 'Triage', 'My note'],
    )
    assert.deepEqual(
      tabs.map((tab) => resolveTabTitle(tab, zh)),
      ['首頁', '匯出', '設定', '代理與權杖', '審核', 'My note'],
    )
    // The repaired tabs no longer carry the locked label at all.
    for (const tab of tabs.slice(0, 5)) {
      assert.equal(persistedTab(tab).entityTitle, undefined, tab.id)
      assert.equal(persistedTab(tab).fallbackTitle, undefined, tab.id)
    }
  })

  it('still re-translates a built-in tab that keeps a locked title in memory', () => {
    const locked: WorkspaceTab = {
      id: 'export', kind: 'export', path: '/export', title: '', titleKey: 'workspace.tabs.export', entityTitle: '匯出',
    }
    assert.equal(resolveTabTitle(locked, en), 'Export')
  })
})

describe('entity tab titles', () => {
  it('re-translates the fallback of an untitled entity and keeps its id hint', () => {
    const cases = [
      { id: 'questionGroup:01a21714-c98d-7931-a48a-6a1d5cd39901', kind: 'questionGroup', path: '/question-groups/01a21714-c98d-7931-a48a-6a1d5cd39901', titleKey: 'questionPages.group.untitled', en: 'Untitled question group · 5cd39901', zh: '未命名題組 · 5cd39901' },
      { id: 'note:01a21714-c98d-769f-be7a-f92b11e5cc60', kind: 'note', path: '/notes/01a21714-c98d-769f-be7a-f92b11e5cc60', titleKey: 'reading.missingTitle', en: 'Removed or not visible to you · 11e5cc60', zh: '內容已移除或無法檢視 · 11e5cc60' },
      { id: 'examSet:01a21714-c98d-7931-a48a-6a1d5cd348bd', kind: 'examSet', path: '/exam-sets/01a21714-c98d-7931-a48a-6a1d5cd348bd', titleKey: 'reading.missingTitle', en: 'Removed or not visible to you · 5cd348bd', zh: '內容已移除或無法檢視 · 5cd348bd' },
      { id: 'question:01a21714-c98d-70f7-90ba-1bced11dd072', kind: 'question', path: '/questions/01a21714-c98d-70f7-90ba-1bced11dd072', titleKey: 'reading.missingTitle', en: 'Removed or not visible to you · d11dd072', zh: '內容已移除或無法檢視 · d11dd072' },
    ] as const
    for (const item of cases) {
      const tab = openOne({ id: item.id, kind: item.kind, path: item.path, titleKey: item.titleKey })
      assert.equal(resolveTabTitle(tab, en), item.en)
      assert.equal(resolveTabTitle(tab, zh), item.zh)
      const [restored] = migrateLegacyTabs(JSON.parse(JSON.stringify([persistedTab(tab)])))
      assert.equal(resolveTabTitle(restored, zh), item.zh)
    }
  })

  it('keeps a named entity tab on the entity name in every language', () => {
    const tab = openOne({ id: 'examSet:e1', kind: 'examSet', path: '/exam-sets/e1', title: '113 學測自然' })
    assert.equal(resolveTabTitle(tab, en), '113 學測自然')
    assert.equal(resolveTabTitle(tab, zh), '113 學測自然')
    const [restored] = migrateLegacyTabs(JSON.parse(JSON.stringify([persistedTab(tab)])))
    assert.equal(resolveTabTitle(restored, en), '113 學測自然')
  })

  it('re-translates a review session tab named after a subject', () => {
    const tab = openOne({
      id: 'session:s1',
      kind: 'session',
      path: '/study/session/s1',
      titleKey: 'workspace.tabs.reviewWithTitle',
      navOptions: { title: '物理' },
    })
    assert.equal(resolveTabTitle(tab, en), 'Review 物理')
    assert.equal(resolveTabTitle(tab, zh), '複習 物理')
  })
})
