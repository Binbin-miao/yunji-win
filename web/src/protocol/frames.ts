/**
 * 帧构造与解析（纯函数，无浏览器依赖）。
 *
 * 约定见 docs/web-hid-framing.md：
 * - WebHID 的报告 ID 是独立参数，负载里不能出现首字节 0x4B
 * - 负载补零到 63 字节
 * - 响应以 inputreport 到达，data 去掉报告 ID 后即协议帧
 */

export const REPORT_ID = 0x4b
export const PAYLOAD_LEN = 63

/** 写方向标记（读取用 0x80） */
export const DIR_WRITE = 0x01

export const CMD = {
  mic: 0x02,
  volume: 0x03,
  commit: 0x04,
  eqBand: 0x09,
  eqCommit: 0x0a,
  firmware: 0x0c,
  filter: 0x11,
  balance: 0x16,
  led: 0x18,
  gain: 0x19,
} as const

/** 组装一帧发送负载（不含报告 ID），补零到 63 字节 */
export function buildPayload(body: number[], payloadLen = PAYLOAD_LEN): Uint8Array<ArrayBuffer> {
  const out = new Uint8Array(payloadLen)
  out.set(body.slice(0, payloadLen))
  return out
}

const i16le = (v: number): [number, number] => [v & 0xff, (v >> 8) & 0xff]
const clampInt = (v: number, lo: number, hi: number) => Math.max(lo, Math.min(hi, Math.trunc(v)))

/** 读请求：80 <cmd> [args...] */
export const readFrame = (cmd: number, args: number[] = []): number[] => [0x80, cmd, ...args]

/** 写请求：01 <cmd> <len> <payload...> */
export function writeFrame(cmd: number, payload: number[]): number[] {
  return [DIR_WRITE, cmd, payload.length, ...payload]
}

/** 音量写入帧：01 03 02 <lo> <hi>（值 = level × 256）
 *  量程随芯片不同（cb5100 −60..0 / cb1200 −8..4 / 43198 0..60），由 domain/params 的 volRaw 负责钳制 */
export const volumeWriteFrame = (raw: number): number[] =>
  writeFrame(CMD.volume, i16le(Math.trunc(raw) * 256))

/** 麦克风写入帧：01 02 02 <lo> <hi>，写完需要提交 */
export const micWriteFrame = (raw: number): number[] =>
  writeFrame(CMD.mic, i16le(clampInt(raw, -30, 30) * 256))

/** 滤波器：01 11 01 <mode>，不需要提交 */
export const filterWriteFrame = (mode: number): number[] =>
  writeFrame(CMD.filter, [clampInt(mode, 0, 4)])

/** 增益档位：01 19 01 <level> */
export const gainWriteFrame = (level: number): number[] =>
  writeFrame(CMD.gain, [clampInt(level, 0, 1)])

/** 指示灯：01 18 01 <value>（0 关；不同固件「开」的编码可能是 1 或 2） */
export const ledValueFrame = (value: number): number[] =>
  writeFrame(CMD.led, [clampInt(value, 0, 4)])

export const ledWriteFrame = (on: boolean): number[] => ledValueFrame(on ? 1 : 0)

/**
 * 声道平衡：左右两个包成对下发，衰减作用在被压低的那一侧。
 * 形如 [01 16 04 <arg> <lo> <hi>]，arg=0 为左、1 为右。
 */
export function balanceWriteFrames(raw: number): number[][] {
  const v = Math.max(-20, Math.min(20, Math.trunc(raw)))
  const att = i16le(-Math.abs(v) * 256)
  const left = [DIR_WRITE, CMD.balance, 4, 0, 0, 0]
  const right = [DIR_WRITE, CMD.balance, 4, 1, 0, 0]
  if (v > 0) [left[4], left[5]] = att
  else if (v < 0) [right[4], right[5]] = att
  return [left, right]
}

/** 提交帧：01 04 00 */
export const commitFrame = (): number[] => writeFrame(CMD.commit, [])

/** 判断响应是否属于某个命令（丢弃错位回包） */
export function isResponseFor(data: Uint8Array, cmd: number): boolean {
  return data.length >= 3 && data[0] === 0x80 && data[1] === cmd
}

export const le16 = (b: Uint8Array, i: number): number => {
  const v = b[i] | (b[i + 1] << 8)
  return v & 0x8000 ? v - 0x10000 : v
}

/**
 * 麦克风回读值解码（与安卓 2.1、Rust 桌面版一致）。
 *
 * 设备回读为 i16，单位 1/256 dB。部分机型（roundHalfUp 为真）在半档时
 * 低字节恰为 0x80，需要向上取整一档；其余情况一律向下取整：
 * - raw16 在 [−30×256, 30×256] 内、且低字节为 0x80、且该机型 roundHalfUp 为真：
 *   结果 = (raw16 >> 8) + 1
 * - 其余：结果 = Math.floor(raw16 / 256)
 */
export function decodeMicRaw(raw16: number, roundHalfUp: boolean): number {
  const HALF_LOW_BYTE = 0x80
  const RANGE = 30 * 256
  if (roundHalfUp && raw16 >= -RANGE && raw16 <= RANGE && (raw16 & 0xff) === HALF_LOW_BYTE) {
    return (raw16 >> 8) + 1
  }
  return Math.floor(raw16 / 256)
}
