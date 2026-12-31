//! 最小化 HID 报告描述符解析（对照 Python `app/yunji/usb/hid_report.py`）
//!
//! 只做一件事：从描述符字节流里提取 **Output(0x91)** 项的 (report_id, 字节长度)。
//!
//! HID 短项（short item）编码：
//! ```text
//! byte0 = 1010 tt nn
//!     nn = 后续数据字节数（0/1/2/4；值 3 表示 4 字节）
//!     tt = 类型 0=Main 1=Global 2=Local 3=Reserved
//!     高 4 位 = tag
//! ```
//! 注意：Input/Output/Feature 属于 **Main** 项（tt=0），
//!       Report ID / Size / Count 属于 **Global** 项（tt=1）。

use crate::logging::log_info;

// Global 项 tag
const TAG_REPORT_SIZE: u8 = 0x7;
const TAG_REPORT_ID: u8 = 0x8;
const TAG_REPORT_COUNT: u8 = 0x9;

// Main 项 tag
const TAG_OUTPUT: u8 = 0x9;

/// 遍历描述符短项，产出 `(type, tag, value)`
///
/// 与 Python `_iter_items` 一致：long item（0xFE）跳过；截断/越界时停止遍历。
fn iter_items(desc: &[u8]) -> Vec<(u8, u8, u32)> {
    let mut out = Vec::new();
    let mut i: usize = 0;
    let n = desc.len();
    while i < n {
        let b = desc[i];
        if b == 0xFE {
            // long item：跳过
            if i + 2 >= n {
                return out;
            }
            let size = desc[i + 1] as usize;
            i = match i.checked_add(3).and_then(|v| v.checked_add(size)) {
                Some(v) => v,
                None => return out,
            };
            continue;
        }
        let mut size = (b & 0x03) as usize;
        if size == 3 {
            size = 4;
        }
        let typ = (b >> 2) & 0x03;
        let tag = (b >> 4) & 0x0F;
        if i + 1 + size > n {
            return out;
        }
        let mut value: u32 = 0;
        for (k, byte) in desc[i + 1..i + 1 + size].iter().enumerate() {
            value |= (*byte as u32) << (8 * k);
        }
        i += 1 + size;
        out.push((typ, tag, value));
    }
    out
}

/// 返回 `[(report_id, size_bytes), ...]`
///
/// `report_id` 为 0 表示该报告没有 ID 前缀。
/// 同一 Report ID 下可能有多个 Output 主项（例如 63 字节 + 1 字节分两段声明）；
/// 这里按 Report ID **累加位宽**（先求和 ReportSize × ReportCount，再统一
/// `(bits + 7) / 8` 向上取整），顺序按 Report ID 首次出现排列（正确性笔记 A5）。
/// 只取第一条会低估输出报告长度，导致 `REPORT_BUF` 偏小、写入被截断。
pub fn parse_output_reports(desc: &[u8]) -> Vec<(u8, usize)> {
    // (report_id, 累计 bit 数)，保持首次出现顺序
    let mut acc: Vec<(u8, u32)> = Vec::new();
    let mut report_id: u8 = 0;
    let mut report_size_bits: u32 = 8;
    let mut report_count: u32 = 0;

    for (typ, tag, value) in iter_items(desc) {
        if typ == 1 {
            // Global
            match tag {
                TAG_REPORT_ID => report_id = (value & 0xFF) as u8,
                TAG_REPORT_SIZE => report_size_bits = value,
                TAG_REPORT_COUNT => report_count = value,
                _ => {}
            }
        } else if typ == 0 && tag == TAG_OUTPUT {
            // Main / Output
            let bits = report_size_bits.saturating_mul(report_count);
            if bits == 0 {
                continue;
            }
            match acc.iter_mut().find(|(rid, _)| *rid == report_id) {
                Some((_, total)) => *total = total.saturating_add(bits),
                None => acc.push((report_id, bits)),
            }
        }
    }
    acc.into_iter()
        .map(|(rid, bits)| {
            let bytes = (bits as usize).saturating_add(7) / 8;
            (rid, bytes)
        })
        .filter(|(_, bytes)| *bytes > 0)
        .collect()
}

/// 按报告 ID 查长度，找不到返回 None
pub fn find_output_report(desc: &[u8], report_id: u8) -> Option<usize> {
    for (rid, size) in parse_output_reports(desc) {
        if rid == report_id {
            return Some(size);
        }
    }
    None
}

/// 报告布局的简短日志文本（对齐 Python `log.info("HID 输出报告布局: %s", reports)`）
pub fn format_report_layout(reports: &[(u8, usize)]) -> String {
    let mut s = String::from("[");
    for (i, (rid, size)) in reports.iter().enumerate() {
        if i > 0 {
            s.push_str(", ");
        }
        s.push_str(&format!("(0x{:02X}, {})", rid, size));
    }
    s.push(']');
    s
}

/// 记录输出报告布局（供 HID 后端打开时打印一条 info 日志）
pub fn log_report_layout(reports: &[(u8, usize)]) {
    log_info!("HID 输出报告布局: {}", format_report_layout(reports));
}

#[cfg(test)]
mod tests {
    use super::*;

    // 与真机同构的最小描述符：两个输出报告 0x4B / 0x54，负载各 63 字节
    const DESC: [u8; 24] = [
        0x06, 0x00, 0xFF, // Usage Page (Vendor)
        0x09, 0x01, // Usage
        0xA1, 0x01, // Collection (Application)
        0x85, 0x4B, //   Report ID (0x4B)
        0x75, 0x08, //   Report Size (8)
        0x95, 0x3F, //   Report Count (63)
        0x91, 0x02, //   Output
        0x85, 0x54, //   Report ID (0x54)
        0x75, 0x08, //   Report Size (8)
        0x95, 0x3F, //   Report Count (63)
        0x91, 0x02, //   Output
        0xC0, // End Collection
    ];

    #[test]
    fn parses_two_output_reports() {
        assert_eq!(parse_output_reports(&DESC), vec![(0x4B, 63), (0x54, 63)]);
    }

    #[test]
    fn find_by_id() {
        assert_eq!(find_output_report(&DESC, 0x4B), Some(63));
        assert_eq!(find_output_report(&DESC, 0x54), Some(63));
    }

    #[test]
    fn missing_id_returns_none() {
        assert_eq!(find_output_report(&DESC, 0x99), None);
    }

    #[test]
    fn input_reports_ignored() {
        let desc = [0x85, 0x01, 0x75, 0x08, 0x95, 0x08, 0x81, 0x02];
        assert!(parse_output_reports(&desc).is_empty());
    }

    #[test]
    fn feature_reports_ignored() {
        let desc = [0x85, 0x01, 0x75, 0x08, 0x95, 0x08, 0xB1, 0x02];
        assert!(parse_output_reports(&desc).is_empty());
    }

    #[test]
    fn empty_descriptor() {
        assert!(parse_output_reports(&[]).is_empty());
    }

    #[test]
    fn truncated_descriptor_does_not_crash() {
        assert!(parse_output_reports(&DESC[..6]).is_empty());
    }

    #[test]
    fn long_item_skipped() {
        let mut desc = vec![0xFE, 0x03, 0x00, 1, 2, 3];
        desc.extend_from_slice(&DESC);
        assert_eq!(parse_output_reports(&desc), vec![(0x4B, 63), (0x54, 63)]);
    }

    #[test]
    fn report_without_id() {
        let desc = [0x75, 0x08, 0x95, 0x10, 0x91, 0x02];
        assert_eq!(parse_output_reports(&desc), vec![(0, 16)]);
    }

    #[test]
    fn long_item_header_truncated_stops() {
        assert!(parse_output_reports(&[0xFE, 0x03]).is_empty());
        assert!(parse_output_reports(&[0xFE]).is_empty());
    }

    #[test]
    fn report_count_zero_yields_nothing() {
        // Report Count 未设置（0）→ 长度 0 → 不产出
        let desc = [0x85, 0x4B, 0x75, 0x08, 0x91, 0x02];
        assert!(parse_output_reports(&desc).is_empty());
    }

    #[test]
    fn multi_byte_report_size_and_count() {
        // Report Size 16 bits (0x75 0x10)，Report Count 4 (0x95 0x04) → 8 字节
        let desc = [0x85, 0x4B, 0x75, 0x10, 0x95, 0x04, 0x91, 0x02];
        assert_eq!(parse_output_reports(&desc), vec![(0x4B, 8)]);
    }

    // ---------------- A5：同一 Report ID 下多个 Output 主项累加 ----------------

    /// 同一 Report ID 0x4B 先声明 63 字节再声明 1 字节（正确性笔记 A5 的实测形态）
    const SPLIT_4B: [u8; 14] = [
        0x85, 0x4B, // Report ID (0x4B)
        0x75, 0x08, // Report Size (8)
        0x95, 0x3F, // Report Count (63)
        0x91, 0x02, // Output
        0x75, 0x08, // Report Size (8)
        0x95, 0x01, // Report Count (1)
        0x91, 0x02, // Output
    ];

    #[test]
    fn same_id_output_items_are_summed_a5() {
        // 旧 Python 只取第一条 → (0x4B, 63)；Rust 必须累加为 64 字节负载
        assert_eq!(parse_output_reports(&SPLIT_4B), vec![(0x4B, 64)]);
        assert_eq!(find_output_report(&SPLIT_4B, 0x4B), Some(64));
    }

    #[test]
    fn report_buf_is_payload_plus_report_id_a5() {
        // REPORT_BUF = 输出报告负载字节数 + 1（报告 ID 占 1 字节）
        let payload = find_output_report(&SPLIT_4B, 0x4B).unwrap_or(0);
        assert_eq!(payload + 1, 65);
        // 常规 63 字节报告 → REPORT_BUF 64
        let payload = find_output_report(&DESC, 0x4B).unwrap_or(0);
        assert_eq!(payload + 1, 64);
    }

    #[test]
    fn sum_bits_before_rounding_to_bytes_a5() {
        // 先求和 bits 再 (bits+7)/8：12 bit + 4 bit = 16 bit → 2 字节（不是 2+1=3）
        let desc = [
            0x85, 0x4B, 0x75, 0x01, 0x95, 0x0C, 0x91, 0x02, // 1 bit × 12 = 12 bit
            0x85, 0x4B, 0x75, 0x01, 0x95, 0x04, 0x91, 0x02, // 1 bit × 4  = 4 bit
        ];
        assert_eq!(parse_output_reports(&desc), vec![(0x4B, 2)]);
        // 12 bit + 5 bit = 17 bit → 3 字节
        let desc = [
            0x85, 0x4B, 0x75, 0x01, 0x95, 0x0C, 0x91, 0x02,
            0x85, 0x4B, 0x75, 0x01, 0x95, 0x05, 0x91, 0x02,
        ];
        assert_eq!(parse_output_reports(&desc), vec![(0x4B, 3)]);
    }

    #[test]
    fn aggregated_ids_keep_first_seen_order_a5() {
        let desc = [
            0x85, 0x54, 0x75, 0x08, 0x95, 0x01, 0x91, 0x02, // 0x54: 1 字节
            0x85, 0x4B, 0x75, 0x08, 0x95, 0x02, 0x91, 0x02, // 0x4B: 2 字节
            0x85, 0x54, 0x75, 0x08, 0x95, 0x03, 0x91, 0x02, // 0x54 再 +3 → 4 字节
        ];
        assert_eq!(parse_output_reports(&desc), vec![(0x54, 4), (0x4B, 2)]);
    }

    #[test]
    fn zero_count_output_does_not_create_entry_a5() {
        // 第一次 Output 位宽为 0 → 不建立条目；后续同 ID 的有效 Output 仍正常累加
        let desc = [
            0x85, 0x4B, 0x75, 0x08, 0x95, 0x00, 0x91, 0x02, // 0 字节
            0x85, 0x4B, 0x75, 0x08, 0x95, 0x04, 0x91, 0x02, // 4 字节
        ];
        assert_eq!(parse_output_reports(&desc), vec![(0x4B, 4)]);
    }

    #[test]
    fn layout_format() {
        assert_eq!(format_report_layout(&[(0x4B, 63), (0x54, 63)]), "[(0x4B, 63), (0x54, 63)]");
        assert_eq!(format_report_layout(&[]), "[]");
    }
}
