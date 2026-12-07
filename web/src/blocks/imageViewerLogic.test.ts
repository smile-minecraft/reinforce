import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { describe, it } from 'node:test'
import {
  MAX_SCALE,
  MIN_SCALE,
  clampPan,
  clampScale,
  fitPlate,
  panLimits,
  pictureRect,
  pinOverlay,
  pinchScale,
  placedPoint,
  stepScale,
  type Size,
} from './imageViewerLogic.ts'

const near = (actual: number, expected: number) =>
  assert.ok(
    Math.abs(actual - expected) < 1e-6,
    `expected ${expected}, received ${actual}`,
  )

const stage: Size = { width: 1200, height: 800 }
// An 800×500 picture fitted into that stage: 1200 wide, 750 tall.
const plate = fitPlate({ width: 800, height: 500 }, stage)
const pin = { x: 0.4, y: 0.41 }
const label = { x: 0.54, y: 0.25 }

describe('zoom limits', () => {
  it('stays between 1x and 4x at whole percent steps', () => {
    assert.equal(clampScale(0.2), MIN_SCALE)
    assert.equal(clampScale(9), MAX_SCALE)
    assert.equal(clampScale(2.3456), 2.35)
    assert.equal(clampScale(Number.NaN), MIN_SCALE)
  })

  it('steps up and down without passing the limits', () => {
    assert.equal(stepScale(1, 0.5), 1.5)
    assert.equal(stepScale(1, -0.5), 1)
    assert.equal(stepScale(3.8, 0.5), 4)
  })

  it('zooms as the two fingers spread, never past the limits', () => {
    assert.equal(pinchScale(1, 100, 150), 1.5)
    assert.equal(pinchScale(2, 100, 50), 1)
    assert.equal(pinchScale(3, 100, 400), MAX_SCALE)
    // A cancelled pinch can report no distance at all; keep the current zoom.
    assert.equal(pinchScale(1.5, 0, 0), 1.5)
  })
})

describe('fitting the picture', () => {
  it('fills the narrower side and keeps the picture ratio', () => {
    assert.deepEqual(plate, { width: 1200, height: 750 })
    assert.deepEqual(fitPlate({ width: 500, height: 1000 }, stage), { width: 400, height: 800 })
  })

  it('fits a phone-width stage', () => {
    const mobile = fitPlate({ width: 800, height: 500 }, { width: 390, height: 600 })
    near(mobile.width, 390)
    near(mobile.height, 243.75)
  })

  it('falls back to a landscape ratio for a picture without an intrinsic size', () => {
    const guessed = fitPlate({ width: 0, height: 0 }, { width: 1200, height: 800 })
    near(guessed.width, 1200)
    near(guessed.height, 750)
  })
})

describe('panning', () => {
  it('cannot move a picture that already fits', () => {
    assert.deepEqual(panLimits(plate, stage, 1), { x: 0, y: 0 })
    assert.deepEqual(clampPan({ x: 40, y: -40 }, { x: 0, y: 0 }), { x: 0, y: 0 })
  })

  it('lets the picture travel its own overhang and no further', () => {
    const limits = panLimits(plate, stage, 2)
    assert.deepEqual(limits, { x: 600, y: 350 })
    assert.deepEqual(clampPan({ x: 900, y: -900 }, limits), { x: 600, y: -350 })
  })

  it('keeps an unchanged pan without allocating', () => {
    const pan = { x: 10, y: 20 }
    assert.equal(clampPan(pan, { x: 600, y: 350 }), pan)
  })
})

describe('pin alignment', () => {
  it('keeps a pin on its spot of the picture at 1x, 2x and 4x', () => {
    const atOne = pictureRect(plate, stage, 1, { x: 0, y: 0 })
    assert.deepEqual(atOne, { left: 0, top: 25, width: 1200, height: 750 })
    // The pin sits at 40% of 1200px across and 41% of 750px down, inside the box.
    let point = placedPoint(pin, atOne)
    near(point.x, 480)
    near(point.y, 332.5)
    point = placedPoint(label, atOne)
    near(point.x, 648)
    near(point.y, 212.5)

    const atTwo = pictureRect(plate, stage, 2, { x: 0, y: 0 })
    assert.deepEqual(atTwo, { left: -600, top: -350, width: 2400, height: 1500 })
    point = placedPoint(pin, atTwo)
    near(point.x, 360)
    near(point.y, 265)

    const atFour = pictureRect(plate, stage, 4, { x: 0, y: 0 })
    assert.deepEqual(atFour, { left: -1800, top: -1100, width: 4800, height: 3000 })
    point = placedPoint(pin, atFour)
    near(point.x, 120)
    near(point.y, 130)
  })

  it('moves the pins with the picture while it is panned', () => {
    const limits = panLimits(plate, stage, 2)
    const panned = pictureRect(plate, stage, 2, { x: limits.x, y: -limits.y })
    const point = placedPoint(pin, panned)
    near(point.x, 960)
    near(point.y, -85)
    // The pin stays on the same spot of the picture, not of the screen.
    near((point.x - panned.left) / panned.width, pin.x)
    near((point.y - panned.top) / panned.height, pin.y)
  })
})

describe('what a pin picture may show', () => {
  it('shows pins, labels and the overlay by default', () => {
    assert.deepEqual(pinOverlay({ hasOverlay: true, overlayShownByUser: true }), {
      showPins: true,
      showLabels: true,
      showOverlay: true,
      showTermControls: true,
      showPinInspection: true,
      showPinSwitch: true,
    })
  })

  it('hides the labels together with the pins the learner turned off', () => {
    const overlay = pinOverlay({ pinsHiddenByUser: true, hasOverlay: true })
    assert.equal(overlay.showPins, false)
    assert.equal(overlay.showLabels, false)
    assert.equal(overlay.showOverlay, false)
  })

  it('takes the pin prompt and the detail bar away with the hidden pins, and gives them back', () => {
    const hidden = pinOverlay({ pinsHiddenByUser: true, hasOverlay: true })
    assert.equal(hidden.showPins, false)
    assert.equal(hidden.showPinInspection, false)

    // The same switch, pressed again, brings the prompt and the detail bar back.
    const shownAgain = pinOverlay({ pinsHiddenByUser: false, hasOverlay: true })
    assert.equal(shownAgain.showPins, true)
    assert.equal(shownAgain.showPinInspection, true)
  })

  it('never explains a pin that practice or exam mode keeps hidden', () => {
    for (const options of [
      { hideTermsByMode: true },
      { hidePinsByMode: true },
      { hideTermsByMode: true, hidePinsByMode: true },
    ]) {
      for (const pinsHiddenByUser of [false, true]) {
        const overlay = pinOverlay({ ...options, pinsHiddenByUser, hasOverlay: true })
        assert.equal(overlay.showPinInspection, false, JSON.stringify({ options, pinsHiddenByUser }))
      }
    }
  })

  it('never lets a practice or exam question show terms or the answer overlay', () => {
    for (const pinsHiddenByUser of [false, true]) {
      const overlay = pinOverlay({
        hideTermsByMode: true,
        pinsHiddenByUser,
        labelsShownByUser: true,
        hasOverlay: true,
        overlayShownByUser: true,
      })
      assert.equal(overlay.showTermControls, false)
      assert.equal(overlay.showLabels, false)
      assert.equal(overlay.showOverlay, false)
      assert.equal(overlay.showPinInspection, false)
    }
  })

  it('never lets a switch reveal the pins the mode hides', () => {
    const overlay = pinOverlay({
      hidePinsByMode: true,
      hideTermsByMode: true,
      pinsHiddenByUser: false,
      labelsShownByUser: true,
      hasOverlay: true,
      overlayShownByUser: true,
    })
    assert.equal(overlay.showPins, false)
    assert.equal(overlay.showPinSwitch, false)
    assert.equal(overlay.showLabels, false)
    assert.equal(overlay.showOverlay, false)
  })

  it('offers the pins switch when only the labels are gated', () => {
    const overlay = pinOverlay({ hideTermsByMode: true, hasOverlay: true })
    assert.equal(overlay.showPins, true)
    assert.equal(overlay.showPinSwitch, true)
    assert.equal(overlay.showOverlay, false)
  })
})

describe('viewer translations', () => {
  const load = (locale: string) =>
    JSON.parse(
      readFileSync(new URL(`../i18n/locales/${locale}.json`, import.meta.url), 'utf8'),
    ) as { blocks: Record<string, string>; imageViewer: Record<string, string> }

  const en = load('en')
  const zhTW = load('zh-TW')
  const keys = [
    ...Object.keys(en.imageViewer).map((key) => `imageViewer.${key}`),
    'blocks.pinsOn',
    'blocks.pinsOff',
  ]
  const pick = (locale: typeof en, key: string) => {
    const [section, name] = key.split('.')
    return (locale[section as 'blocks' | 'imageViewer'] as Record<string, string>)[name]
  }
  const placeholders = (value: string) =>
    [...value.matchAll(/{{\s*(\w+)\s*}}/g)].map((match) => match[1]).sort()

  it('has every viewer string in English and Traditional Chinese', () => {
    assert.ok(keys.length >= 10)
    for (const key of keys) {
      assert.ok(pick(en, key)?.trim(), `missing en: ${key}`)
      assert.ok(pick(zhTW, key)?.trim(), `missing zh-TW: ${key}`)
    }
  })

  it('uses the same interpolation variables in both languages', () => {
    for (const key of keys) {
      assert.deepEqual(placeholders(pick(zhTW, key)), placeholders(pick(en, key)), key)
    }
  })
})
