//! TD Tech MT5700 / MT5700M-CN / Huawei MH5000 (`AT^` 指令集) 响应解析。
//!
//! 字段口径依据鼎桥 MT5700M 手册：
//! - `^HCSQ`:
//!   - `"NR",<rsrp>,<sinr>,<rsrq>`
//!   - `"LTE",<rssi>,<rsrp>,<sinr>,<rsrq>`
//!   - `"WCDMA",<rssi>,<rscp>,<ecio>`
//!   - `"GSM",<rssi>`
//!   换算公式（`255` 表示未知/不可测）：
//!   - RSRP: `-140 + n` dBm
//!   - SINR: `-20 + 0.2 * n` dB
//!   - RSRQ: `-19.5 + 0.5 * n` dB
//!   - RSSI/RSCP: `-121 + n` dBm

use crate::actor::telemetry::TelemetryData;
use crate::at::utils::format_bytes;

use super::fields_after_prefix;

fn decode_rsrp(raw: &str) -> Option<i32> {
    let n = raw.trim().parse::<i32>().ok()?;
    if n == 255 || !(0..=97).contains(&n) {
        None
    } else {
        Some(-140 + n)
    }
}

fn decode_sinr(raw: &str) -> Option<f64> {
    let n = raw.trim().parse::<i32>().ok()?;
    if n == 255 || !(0..=251).contains(&n) {
        None
    } else {
        Some(-20.0 + 0.2 * (n as f64))
    }
}

fn decode_rsrq(raw: &str) -> Option<f64> {
    let n = raw.trim().parse::<i32>().ok()?;
    if n == 255 || !(0..=34).contains(&n) {
        None
    } else {
        Some(-19.5 + 0.5 * (n as f64))
    }
}

fn rsrp_to_percent(rsrp: i32) -> i32 {
    (((rsrp + 140) as f64 / 96.0) * 100.0).round().clamp(0.0, 100.0) as i32
}

fn rsrq_to_percent(rsrq: f64) -> i32 {
    (((rsrq + 19.5) / 16.5) * 100.0).round().clamp(0.0, 100.0) as i32
}

fn sinr_to_percent(sinr: f64) -> i32 {
    (((sinr + 20.0) / 50.0) * 100.0).round().clamp(0.0, 100.0) as i32
}

fn assess_rsrp(rsrp: i32) -> &'static str {
    if rsrp >= -85 {
        "Excellent"
    } else if rsrp >= -95 {
        "Good"
    } else if rsrp >= -105 {
        "Fair"
    } else {
        "Poor"
    }
}

/// 解析 `AT^HCSQ?` 响应并填充信号质量字段。
pub fn parse_hcsq(raw: &str, telemetry: &mut TelemetryData) {
    for line in raw.lines() {
        let Some(fields) = fields_after_prefix(line.trim(), "^HCSQ:") else {
            continue;
        };
        let sysmode = fields
            .first()
            .map(|s| s.trim().to_ascii_uppercase())
            .unwrap_or_default();

        let (rsrp, sinr, rsrq, mode_label) = match sysmode.as_str() {
            "NR" => (
                fields.get(1).and_then(|s| decode_rsrp(s)),
                fields.get(2).and_then(|s| decode_sinr(s)),
                fields.get(3).and_then(|s| decode_rsrq(s)),
                Some("NR5G"),
            ),
            "LTE" => (
                fields.get(2).and_then(|s| decode_rsrp(s)),
                fields.get(3).and_then(|s| decode_sinr(s)),
                fields.get(4).and_then(|s| decode_rsrq(s)),
                Some("LTE"),
            ),
            "WCDMA" => (None, None, None, Some("WCDMA")),
            "GSM" => (None, None, None, Some("GSM")),
            "NOSERVICE" => (None, None, None, None),
            _ => continue,
        };

        if let Some(m) = mode_label {
            if telemetry.network_mode.is_none() {
                telemetry.network_mode = Some(m.to_string());
            }
        }
        if let Some(v) = rsrp {
            let pct = rsrp_to_percent(v);
            telemetry.ss_rsrp = Some(format!("{} dBm / {}%", v, pct));
            telemetry.signal_percentage = Some(format!("{}%", pct));
            telemetry.assessment = Some(assess_rsrp(v).to_string());
        }
        if let Some(v) = rsrq {
            telemetry.ss_rsrq = Some(format!("{:.1} dB / {}%", v, rsrq_to_percent(v)));
        }
        if let Some(v) = sinr {
            telemetry.sinr = Some(format!("{:.1} dB / {}%", v, sinr_to_percent(v)));
        }
        return;
    }
}

/// 解析 `AT^CHIPTEMP?` 响应，取有效测温通道中的最高结温（℃）。
/// 兼容直接返回摄氏度（如 `42`）与十分之一摄氏度（如 `425` -> `42.5°C`）两种固件格式。
pub fn parse_chiptemp(raw: &str) -> Option<String> {
    let mut max_c: Option<f64> = None;

    for line in raw.lines() {
        let Some(fields) = fields_after_prefix(line.trim(), "^CHIPTEMP:") else {
            continue;
        };
        for f in fields {
            let Ok(v) = f.trim().parse::<f64>() else {
                continue;
            };
            // 排除无效占位值（如 65535 / -32768 / 0）
            if v <= -40.0 || v >= 2000.0 || v == 0.0 {
                continue;
            }
            let c = if v > 150.0 { v / 10.0 } else { v };
            if (0.0..=150.0).contains(&c) {
                max_c = Some(max_c.map_or(c, |m| m.max(c)));
            }
        }
    }

    max_c.map(|t| format!("{:.0} °C", t))
}

/// 解析 `AT^ICCID?` 响应（如 `^ICCID: 89860012345678901234`）。
pub fn parse_mt5700_iccid(raw: &str) -> Option<String> {
    raw.lines().find_map(|line| {
        let fields = fields_after_prefix(line.trim(), "^ICCID:")?;
        let val = fields.first()?.trim().to_string();
        if val.is_empty() { None } else { Some(val) }
    })
}

/// 解析 `AT^NDISSTATQRY?` 响应：返回 `Some(true)` 表示已连接，`Some(false)` 表示未连接。
pub fn parse_ndisstatqry(raw: &str) -> Option<bool> {
    raw.lines().find_map(|line| {
        let fields = fields_after_prefix(line.trim(), "^NDISSTATQRY:")?;
        match fields.first()?.trim() {
            "1" => Some(true),
            "0" => Some(false),
            _ => None,
        }
    })
}

/// 解析 `AT^DSFLOWQRY` 响应（16 位十六进制累计字节），格式化为 `TX ... / RX ...`。
pub fn parse_dsflowqry(raw: &str) -> Option<String> {
    raw.lines().find_map(|line| {
        let fields = fields_after_prefix(line.trim(), "^DSFLOWQRY:")?;
        // 典型格式：^DSFLOWQRY: <ds_time>,<tx_rate>,<rx_rate>,<total_tx_hex>,<total_rx_hex>,...
        let tx = u64::from_str_radix(fields.get(3)?.trim(), 16).ok()?;
        let rx = u64::from_str_radix(fields.get(4)?.trim(), 16).ok()?;
        Some(format!("TX {} / RX {}", format_bytes(tx), format_bytes(rx)))
    })
}

/// 解析 `AT^MONSC` 服务小区信息（兼容 NR / LTE / WCDMA 常见字段）。
pub fn parse_monsc(raw: &str, telemetry: &mut TelemetryData) {
    for line in raw.lines() {
        let Some(fields) = fields_after_prefix(line.trim(), "^MONSC:") else {
            continue;
        };
        let rat = fields
            .first()
            .map(|s| s.trim().to_ascii_uppercase())
            .unwrap_or_default();

        match rat.as_str() {
            "NR" => {
                // ^MONSC: NR,<mcc>,<mnc>,<arfcn>,<scell_type>,<cell_id>,<pci>,<tac>,<rsrp>,<rsrq>,<sinr>
                telemetry.network_mode = Some("NR5G".to_string());
                if let (Some(mcc), Some(mnc)) = (fields.get(1), fields.get(2)) {
                    if !mcc.is_empty() && !mnc.is_empty() {
                        telemetry.mccmnc = Some(format!("{}{}", mcc, mnc));
                    }
                }
                if let Some(arfcn) = fields.get(3).filter(|s| !s.is_empty()) {
                    telemetry.earfcn = Some(arfcn.clone());
                }
                if let Some(cid) = fields.get(5).filter(|s| !s.is_empty()) {
                    telemetry.cell_id = Some(cid.clone());
                }
                if let Some(pci) = fields.get(6).filter(|s| !s.is_empty()) {
                    telemetry.pci = Some(pci.clone());
                }
                if let Some(tac) = fields.get(7).filter(|s| !s.is_empty()) {
                    telemetry.tac = Some(tac.clone());
                }
                return;
            }
            "LTE" => {
                // ^MONSC: LTE,<mcc>,<mnc>,<earfcn>,<cell_id>,<pci>,<tac>,...
                telemetry.network_mode = Some("LTE".to_string());
                if let (Some(mcc), Some(mnc)) = (fields.get(1), fields.get(2)) {
                    if !mcc.is_empty() && !mnc.is_empty() {
                        telemetry.mccmnc = Some(format!("{}{}", mcc, mnc));
                    }
                }
                if let Some(earfcn) = fields.get(3).filter(|s| !s.is_empty()) {
                    telemetry.earfcn = Some(earfcn.clone());
                }
                if let Some(cid) = fields.get(4).filter(|s| !s.is_empty()) {
                    telemetry.cell_id = Some(cid.clone());
                }
                if let Some(pci) = fields.get(5).filter(|s| !s.is_empty()) {
                    telemetry.pci = Some(pci.clone());
                }
                if let Some(tac) = fields.get(6).filter(|s| !s.is_empty()) {
                    telemetry.tac = Some(tac.clone());
                }
                return;
            }
            _ => continue,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_hcsq_nr() {
        let mut tel = TelemetryData::default();
        // RSRP: -140 + 55 = -85 dBm; SINR: -20 + 0.2*175 = 15.0 dB; RSRQ: -19.5 + 0.5*17 = -11.0 dB
        parse_hcsq("^HCSQ: \"NR\",55,175,17\r\nOK\r\n", &mut tel);
        assert_eq!(tel.network_mode.as_deref(), Some("NR5G"));
        assert!(tel.ss_rsrp.as_deref().unwrap().starts_with("-85 dBm"));
        assert!(tel.sinr.as_deref().unwrap().starts_with("15.0 dB"));
        assert!(tel.ss_rsrq.as_deref().unwrap().starts_with("-11.0 dB"));
        assert_eq!(tel.assessment.as_deref(), Some("Excellent"));
    }

    #[test]
    fn test_parse_hcsq_lte_with_unknown_value() {
        let mut tel = TelemetryData::default();
        // LTE 顺序: rssi, rsrp, sinr, rsrq; 255 表示不可测
        parse_hcsq("^HCSQ: \"LTE\",40,45,255,15\r\n", &mut tel);
        assert_eq!(tel.network_mode.as_deref(), Some("LTE"));
        assert!(tel.ss_rsrp.as_deref().unwrap().starts_with("-95 dBm"));
        assert!(tel.sinr.is_none());
        assert!(tel.ss_rsrq.as_deref().unwrap().starts_with("-12.0 dB"));
    }

    #[test]
    fn test_parse_chiptemp_variants() {
        // 直接摄氏度
        assert_eq!(
            parse_chiptemp("^CHIPTEMP: 38,44,41,65535\r\nOK\r\n"),
            Some("44 °C".to_string())
        );
        // 十分之一摄氏度
        assert_eq!(
            parse_chiptemp("^CHIPTEMP: 410,462,395\r\nOK\r\n"),
            Some("46 °C".to_string())
        );
        // 无有效传感器
        assert_eq!(parse_chiptemp("^CHIPTEMP: 65535,0,-32768\r\n"), None);
    }

    #[test]
    fn test_parse_mt5700_iccid_and_ndis_and_flow() {
        assert_eq!(
            parse_mt5700_iccid("^ICCID: 89860012345678901234\r\nOK\r\n").as_deref(),
            Some("89860012345678901234")
        );
        assert_eq!(parse_ndisstatqry("^NDISSTATQRY: 1,,,\"IPV4\"\r\n"), Some(true));
        assert_eq!(parse_ndisstatqry("^NDISSTATQRY: 0,,,\"IPV4\"\r\n"), Some(false));
        let flow = parse_dsflowqry("^DSFLOWQRY: 00000100,00000000,00000000,0000000000000400,0000000000000800\r\n").unwrap();
        assert!(flow.contains("TX 1.00 KB") && flow.contains("RX 2.00 KB"));
    }

    #[test]
    fn test_parse_monsc_nr_and_lte() {
        let mut nr = TelemetryData::default();
        parse_monsc(
            "^MONSC: NR,460,00,627264,0,12345678,321,1001,-88,-11,15\r\n",
            &mut nr,
        );
        assert_eq!(nr.mccmnc.as_deref(), Some("46000"));
        assert_eq!(nr.earfcn.as_deref(), Some("627264"));
        assert_eq!(nr.cell_id.as_deref(), Some("12345678"));
        assert_eq!(nr.pci.as_deref(), Some("321"));
        assert_eq!(nr.tac.as_deref(), Some("1001"));

        let mut lte = TelemetryData::default();
        parse_monsc("^MONSC: LTE,460,01,1850,ABCDEF,251,4521\r\n", &mut lte);
        assert_eq!(lte.mccmnc.as_deref(), Some("46001"));
        assert_eq!(lte.earfcn.as_deref(), Some("1850"));
        assert_eq!(lte.pci.as_deref(), Some("251"));
        assert_eq!(lte.tac.as_deref(), Some("4521"));
    }
}
