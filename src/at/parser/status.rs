//! 链路与状态 AT 响应解析：`+CGPADDR`、`+QTEMP`、`+CREG`、`+CSQ`、`+COPS=?`。

use super::{ParsedLine, fields_after_prefix, parse_single_line};

/// Parse +CGPADDR response and populate TelemetryData
pub fn parse_cgpaddr(gpad_res: &str, telemetry: &mut crate::actor::telemetry::TelemetryData) {
    use crate::at::utils::{convert_dotted_ipv6_to_standard, is_valid_ipv4, is_valid_ipv6};

    for line in gpad_res.lines() {
        let trimmed = line.trim();
        if let Some(ParsedLine::Cgpaddr(entry)) = parse_single_line(trimmed) {
            let ipv4 = entry.ipv4;
            let ipv6 = entry.ipv6;

            if !ipv4.is_empty() && ipv4 != "0.0.0.0" {
                if is_valid_ipv4(&ipv4) {
                    if telemetry.ipv4.is_none() {
                        telemetry.ipv4 = Some(ipv4.to_string());
                    }
                } else if telemetry.ipv6.is_none() {
                    // 纯 IPv6 PDP 上下文时，模组会把 IPv6（冒号格式或 16 段点分格式）放在第 1 个地址槽位
                    let normalized = convert_dotted_ipv6_to_standard(&ipv4);
                    if is_valid_ipv6(&normalized) {
                        telemetry.ipv6 = Some(normalized);
                    }
                }
            }
            if !ipv6.is_empty() && ipv6 != "0.0.0.0" {
                let normalized = convert_dotted_ipv6_to_standard(&ipv6);
                if is_valid_ipv6(&normalized) && telemetry.ipv6.is_none() {
                    telemetry.ipv6 = Some(normalized);
                }
            }
        }
    }

    // Don't set default "--" for Option<String>; keep as None
}

/// 判断 +QTEMP 传感器名是否属于模组核心 CPU / 基带传感器。
/// - SDX62 (RM520N / RG520N): `cpuss-0-usr`, `mdmss-0-usr` 等
/// - SDX55 (RM502Q-AE / RM500Q / RG500Q): `cpu0-a7-usr`, `mdm-core-usr`, `mdm-5g-usr`,
///   `mdm-q6-usr`, `mdm-vpe-usr`, `sdx-case-therm-usr` 等
fn is_core_temp_sensor(sensor: &str) -> bool {
    let lower = sensor.to_ascii_lowercase();
    lower.contains("cpuss")
        || lower.contains("mdmss")
        || lower.contains("cpu0")
        || lower.contains("mdm-core")
        || lower.contains("mdm-5g")
        || lower.contains("mdm-q6")
        || lower.contains("mdm-vpe")
        || lower.contains("sdx-case-therm")
}

/// Parse AT+QTEMP response and extract module temperature from core CPU/modem sensors (SDX62 + SDX55)
pub fn parse_qtemp_temperature(qtemp_res: &str) -> Option<String> {
    qtemp_res
        .lines()
        .find_map(|l| {
            match parse_single_line(l) {
                Some(ParsedLine::Qtemp(qtemp)) => {
                    if is_core_temp_sensor(&qtemp.sensor) {
                        qtemp.temperature.map(|t| format!("{:.0} °C", t))
                    } else {
                        None
                    }
                }
                _ => None,
            }
        })
}

/// Parse +CREG response to get network registration status
pub fn parse_net_status(creg_raw: &str) -> String {
    for line in creg_raw.lines() {
        if let Some(values) = fields_after_prefix(line.trim(), "+CREG:") {
            if let Some(stat) = values.get(1) {
                return match stat.as_str() {
                    "1" => "Registered (home)",
                    "5" => "Registered (roaming)",
                    "2" | "3" | "4" => "Not registered",
                    _ => "Unknown",
                }
                .to_string();
            }
        }
    }
    "Unknown".to_string()
}

/// Parse +CSQ response to get signal quality in dBm
pub fn parse_signal_quality(csq_raw: &str) -> String {
    for line in csq_raw.lines() {
        if let Some(values) = fields_after_prefix(line.trim(), "+CSQ:") {
            if let Some(rssi_str) = values.first() {
                if let Ok(rssi) = rssi_str.parse::<i32>() {
                    if rssi == 99 {
                        return "Unknown".to_string();
                    }
                    let dbm = -113 + (rssi * 2);
                    return format!("{} dBm", dbm);
                }
            }
        }
    }
    "Unknown".to_string()
}

/// Parse AT+COPS=? scan result into network list
pub fn parse_cops_scan(resp: &str) -> Vec<serde_json::Value> {
    let mut networks = Vec::new();
    for line in resp.lines() {
        let line = line.trim();
        if !line.starts_with("+COPS:") { continue; }
        let body = line.strip_prefix("+COPS:").unwrap_or("").trim();
        let mut depth = 0i32;
        let mut start: Option<usize> = None;
        for (i, ch) in body.char_indices() {
            match ch {
                '(' => {
                    depth += 1;
                    if depth == 1 { start = Some(i + 1); }
                }
                ')' => {
                    if depth == 1 {
                        if let Some(s) = start {
                            let entry = &body[s..i];
                            let parts: Vec<&str> = entry.split(',').map(|s| s.trim().trim_matches('"')).collect();
                            if parts.len() >= 5 {
                                // 3GPP TS 27.007 <AcT> 定义：
                                // 0/1 GSM, 2 UTRAN, 3 GSM w/ EGPRS,
                                // 4/5/6 UTRAN w/ HSDPA/HSUPA, 7 E-UTRAN(LTE),
                                // 8 EC-GSM-IoT(eMTC), 9 NB-IoT,
                                // 10/11/12/13 5GC 相关(NR5G / EN-DC)
                                let tech = match parts[4].trim() {
                                    "0" | "1" | "3" => "GSM",
                                    "2" | "4" | "5" | "6" => "WCDMA",
                                    "7" => "LTE",
                                    "8" => "eMTC",
                                    "9" => "NB-IoT",
                                    "10" | "11" | "12" | "13" => "NR5G",
                                    _ => "Unknown",
                                };
                                let stat = match parts[0] {
                                    "0" => "Unknown",
                                    "1" => "Available",
                                    "2" => "Current",
                                    "3" => "Forbidden",
                                    _ => "Unknown",
                                };
                                networks.push(serde_json::json!({
                                    "operator": parts.get(1).unwrap_or(&""),
                                    "short_name": parts.get(2).unwrap_or(&""),
                                    "mccmnc": parts.get(3).unwrap_or(&""),
                                    "technology": tech,
                                    "status": stat,
                                    "band": "",
                                }));
                            }
                        }
                        start = None;
                    }
                    depth -= 1;
                }
                _ => {}
            }
        }
    }
    networks
}

