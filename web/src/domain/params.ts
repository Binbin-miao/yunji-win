/**
 * 参数显示换算。
 *
 * 设备返回的是参数原始值。麦克风、平衡的显示值 = 原始值，
 * 只有音量需要按芯片量程加 offset 再显示。
 */

import type { ChipType } from '../data/devices'

export interface VolRange {
  min: number
  max: number
  /** 显示值 = 原始值 + offset */
  offset: number
}

/** 各芯片的音量量程：cb5100 原始 −60..0、cb1200 原始 −8..4、43198 原始 0..60 */
export const DAC_VOL: Record<ChipType, VolRange> = {
  cb5100: { min: -60, max: 0, offset: 60 },
  cb1200: { min: -8, max: 4, offset: 0 },
  '43198': { min: 0, max: 60, offset: 0 },
}

/** 音量显示值（cb5100 为 0..60，cb1200 为 −8..+4，43198 为 0..60） */
export const volDisplay = (raw: number, chip: ChipType): number => raw + DAC_VOL[chip].offset

/** 滑杆的显示值区间——滑块必须用这个，不能用 0..span，否则 cb1200 的负档拖不到 */
export const volBounds = (chip: ChipType): { min: number; max: number } => {
  const r = DAC_VOL[chip]
  return { min: r.min + r.offset, max: r.max + r.offset }
}

/** 显示值反算原始值，并夹到芯片量程内 */
export const volRaw = (display: number, chip: ChipType): number => {
  const r = DAC_VOL[chip]
  return Math.max(r.min, Math.min(r.max, Math.round(display - r.offset)))
}

/** 麦克风：原始值即显示值，范围 −30..30 */
export const micDisplay = (raw: number): string => (raw > 0 ? `+${raw}` : String(raw))

/** 声道平衡：原始值即显示值，−20..20 */
export const balDisplay = (raw: number): string =>
  raw > 0 ? `右 ${raw}` : raw < 0 ? `左 ${-raw}` : '居中'
