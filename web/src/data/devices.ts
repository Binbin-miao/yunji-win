/** 设备型号表：与安卓 2.1 设备描述符对齐 */

export type ChipType = '43198' | 'cb5100' | 'cb1200'

/** 机型支持的可调参数能力集 */
export interface DeviceCaps {
  mic: boolean
  balance: boolean
  gain: boolean
  filter: boolean
  led: boolean
}

export interface DeviceModel {
  vendorId: number
  productId: number
  vendor: string
  name: string
  /** DAC 芯片，决定音量等参数的取值量程 */
  chip: ChipType
  /** 浏览器通道是否可用。旋润走厂商控制传输，WebHID 无法发起 */
  webSupported: boolean
  /** 该机型实际支持的可调参数 */
  caps: DeviceCaps
  /** 麦克风回读半档（低字节 0x80）是否向上取整，缺省为 false */
  micRoundHalfUp?: boolean
  note?: string
}

/** 全能力机型（TTGK cb5100 系列） */
export const ALL_CAPS: DeviceCaps = { mic: true, balance: true, gain: true, filter: true, led: true }

/** 旋润走厂商控制传输：有平衡/增益/滤波/指示灯，无麦克风 */
const XUANRUN_CAPS: DeviceCaps = { mic: false, balance: true, gain: true, filter: true, led: true }

/** cb1200 机型（Q25、S03、云中剑）只开放音量、麦克风、EQ */
const CB1200_CAPS: DeviceCaps = { mic: true, balance: false, gain: false, filter: false, led: false }

export const DEVICE_MODELS: DeviceModel[] = [
  // 旋润：USB 控制传输，WebHID 不支持
  { vendorId: 0x2fc6, productId: 0xf0fb, vendor: '旋润', name: 'You Got Me', chip: '43198', webSupported: false, note: '厂商控制传输', caps: XUANRUN_CAPS },
  { vendorId: 0x2fc6, productId: 0xf0fc, vendor: '旋润', name: 'YUNJI43198PRO', chip: '43198', webSupported: false, note: '厂商控制传输', caps: XUANRUN_CAPS },
  { vendorId: 0x2fc6, productId: 0xf0fd, vendor: '旋润', name: 'YUNJI43198ULTRA', chip: '43198', webSupported: false, note: '厂商控制传输', caps: XUANRUN_CAPS },
  // TTGK：HID，WebHID 支持
  { vendorId: 0x3302, productId: 0x43e1, vendor: 'TTGK', name: '#TEST_DEVICE#', chip: 'cb5100', webSupported: true, note: '测试型号', caps: ALL_CAPS },
  { vendorId: 0x3302, productId: 0x43ec, vendor: 'TTGK', name: '凌云剑', chip: 'cb5100', webSupported: true, caps: ALL_CAPS, micRoundHalfUp: true },
  { vendorId: 0x3302, productId: 0x4311, vendor: 'TTGK', name: '青云剑', chip: 'cb5100', webSupported: true, caps: ALL_CAPS, micRoundHalfUp: true },
  { vendorId: 0x3302, productId: 0x124f, vendor: 'TTGK', name: 'Q25', chip: 'cb1200', webSupported: true, caps: CB1200_CAPS, micRoundHalfUp: true },
  { vendorId: 0x3302, productId: 0xc215, vendor: 'TTGK', name: 'S03', chip: 'cb1200', webSupported: true, caps: CB1200_CAPS, micRoundHalfUp: true },
  { vendorId: 0x3302, productId: 0x1246, vendor: 'TTGK', name: '云中剑', chip: 'cb1200', webSupported: true, caps: CB1200_CAPS },
]

/** 取机型能力；型号未知时按全能力处理 */
export const capsOf = (model?: DeviceModel): DeviceCaps => model?.caps ?? ALL_CAPS

export const findModel = (vendorId: number, productId: number): DeviceModel | undefined =>
  DEVICE_MODELS.find(m => m.vendorId === vendorId && m.productId === productId)
