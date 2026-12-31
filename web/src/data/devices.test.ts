import { describe, expect, it } from 'vitest'
import { ALL_CAPS, DEVICE_MODELS, capsOf, type DeviceCaps } from './devices'

const capsTrueKeys = (caps: DeviceCaps) =>
  (Object.keys(caps) as Array<keyof DeviceCaps>).filter(k => caps[k])

describe('设备型号表', () => {
  it('共列出 9 款机型', () => {
    expect(DEVICE_MODELS).toHaveLength(9)
  })

  it('S03 为 0x3302:0xc215，cb1200，WebHID 可用，仅支持麦克风', () => {
    const s03 = DEVICE_MODELS.find(m => m.name === 'S03')
    expect(s03).toBeDefined()
    expect(s03!.vendorId).toBe(0x3302)
    expect(s03!.productId).toBe(0xc215)
    expect(s03!.chip).toBe('cb1200')
    expect(s03!.webSupported).toBe(true)
    expect(s03!.caps).toEqual({ mic: true, balance: false, gain: false, filter: false, led: false })
    expect(capsTrueKeys(s03!.caps)).toEqual(['mic'])
  })

  it('#TEST_DEVICE# 为 0x3302:0x43e1，麦克风回读不向上取整', () => {
    const test = DEVICE_MODELS.find(m => m.name === '#TEST_DEVICE#')
    expect(test).toBeDefined()
    expect(test!.vendorId).toBe(0x3302)
    expect(test!.productId).toBe(0x43e1)
    expect(test!.chip).toBe('cb5100')
    expect(test!.micRoundHalfUp).not.toBe(true)
  })

  it('旋润 3 款为 43198 芯片且 WebHID 不支持、无麦克风', () => {
    const xr = DEVICE_MODELS.filter(m => m.vendor === '旋润')
    expect(xr).toHaveLength(3)
    for (const m of xr) {
      expect(m.chip).toBe('43198')
      expect(m.webSupported).toBe(false)
      expect(m.caps).toEqual({ mic: false, balance: true, gain: true, filter: true, led: true })
    }
  })

  it('凌云剑、青云剑、Q25、S03 的麦克风回读半档向上取整', () => {
    for (const name of ['凌云剑', '青云剑', 'Q25', 'S03']) {
      const m = DEVICE_MODELS.find(d => d.name === name)
      expect(m, `${name} 不存在`).toBeDefined()
      expect(m!.micRoundHalfUp, `${name} 应为向上取整`).toBe(true)
    }
  })

  it('云中剑、#TEST_DEVICE# 与旋润系列不开启半档向上取整', () => {
    for (const name of ['云中剑', '#TEST_DEVICE#', 'You Got Me', 'YUNJI43198PRO', 'YUNJI43198ULTRA']) {
      const m = DEVICE_MODELS.find(d => d.name === name)
      expect(m, `${name} 不存在`).toBeDefined()
      expect(m!.micRoundHalfUp, `${name} 不应为 true`).not.toBe(true)
    }
  })

  it('型号未知时回退到全能力', () => {
    expect(capsOf(undefined)).toBe(ALL_CAPS)
  })
})
