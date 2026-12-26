//! 无线侧 AT 响应解析：带宽码表、`+QENG`、`+QCAINFO`、`neighbourcell`。

use super::{ParsedLine, parse_single_line};
use crate::at::response::{QcainfoEntry, QengNeighbourCell, QengServingCell};

/// 将移远 5G NR 频宽索引代码转换为实际 MHz 数
pub(super) fn decode_nr_bandwidth(code: i32) -> f64 {
    match code {
        0 => 5.0,
        1 => 10.0,
        2 => 15.0,
        3 => 20.0,
        4 => 25.0,
        5 => 30.0,
        6 => 40.0,
        7 => 50.0,
        8 => 60.0,
        9 => 70.0,
        10 => 80.0,
        11 => 90.0,
        12 => 100.0,
        13 => 200.0,
        14 => 400.0,
        15 => 35.0,
        16 => 45.0,
        other => other as f64,
    }
}

/// 将移远 LTE 频宽代码转换为实际 MHz 数：
/// - `+QENG` 返回索引编码 `0..=5`（0=1.4, 1=3, 2=5, 3=10, 4=15, 5=20 MHz）
/// - `+QCAINFO` 返回 Resource Blocks 数量（6/15/25/50/75/100）
pub(super) fn decode_lte_bandwidth(code: i32) -> f64 {
    match code {
        0 => 1.4,
        1 => 3.0,
        2 => 5.0,
        3 => 10.0,
        4 => 15.0,
        5 => 20.0,
        6 => 1.4,
        15 => 3.0,
        25 => 5.0,
        50 => 10.0,
        75 => 15.0,
        100 => 20.0,
        other => other as f64,
    }
}

/// Write accumulated carrier aggregation info (bands, bandwidth, earfcn, pci) to telemetry.
fn set_carrier_telemetry(
    bands: &[String],
    bw_parts: &[String],
    total_bw: f64,
    earfcns: &[String],
    pcis: &[String],
    is_nr: bool,
    telemetry: &mut crate::actor::telemetry::TelemetryData,
) {
    if !bands.is_empty() {
        telemetry.bands = Some(bands.join(", "));
    }
    if !bw_parts.is_empty() {
        let prefix = if is_nr { "NR " } else { "" };
        telemetry.bandwidth = if bw_parts.len() > 1 {
            Some(format!(
                "{}{} MHz ({})",
                prefix,
                total_bw,
                bw_parts.join("+")
            ))
        } else {
            Some(format!("{}{} MHz", prefix, total_bw))
        };
    }
    if !earfcns.is_empty() {
        telemetry.earfcn = Some(earfcns.join(", "));
    }
    if !pcis.is_empty() {
        telemetry.pci = Some(pcis.join(", "));
    }
}

/// 判断 NR5G-NSA 行是否为未激活占位哨兵值（RM500Q/RM502Q 在空闲 EN-DC 下常输出 pci=65535, rsrp=-32768）
fn is_inactive_nsa_sentinel(cell: &QengServingCell) -> bool {
    cell.rat == "NR5G-NSA" && (cell.pci == "65535" || cell.rsrp == "-32768")
}

/// Parse +QENG "servingcell" response string and populate TelemetryData
pub fn parse_qeng(qeng_res: &str, telemetry: &mut crate::actor::telemetry::TelemetryData) {
    if qeng_res.is_empty() {
        println!("未找到 +QENG 响应");
        return;
    }

    // Collect all servingcell lines (carrier aggregation can have multiple)。
    // 无 RAT 的行（如 NSA 的 `+QENG: "servingcell","NOCONN"` 状态行）不含任何小区
    // 数据，必须剔除；同时过滤 RM502Q-AE 在未分配 NR 载波时吐出的 NR5G-NSA 哨兵行。
    let serving_cells: Vec<QengServingCell> = qeng_res
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            match parse_single_line(trimmed) {
                Some(ParsedLine::QengServingCell(cell))
                    if !cell.rat.is_empty() && !is_inactive_nsa_sentinel(&cell) =>
                {
                    Some(cell)
                }
                _ => None,
            }
        })
        .collect();

    if serving_cells.is_empty() {
        println!("未找到 +QENG servingcell 数据");
        return;
    }

    // Use first line (PCC/main carrier) for base fields
    let pcc = &serving_cells[0];

    // 5G NSA (EN-DC) 下 PCC 是 LTE 锚点，若照搬 pcc.rat 会显示成 "LTE FDD"，
    // 用户会误以为自己没连上 5G，因此检测到 NR 从载波时显式标注组网形态。
    let has_nsa_carrier = serving_cells.iter().any(|c| c.rat == "NR5G-NSA");
    telemetry.network_mode = Some(if has_nsa_carrier && pcc.rat == "LTE" {
        "NR5G-NSA (LTE 锚点)".to_string()
    } else if pcc.opmode.is_empty() {
        pcc.rat.clone()
    } else {
        format!("{} {}", pcc.rat, pcc.opmode)
    });
    telemetry.mccmnc = Some(format!("{}{}", pcc.mcc, pcc.mnc));
    telemetry.cell_id = Some(pcc.cell_id.clone());
    // 3GPP 规范：LTE ECI 为 28-bit（最多 7 位 Hex，末 2 位是 8-bit Sector ID），
    // NR NCI 为 36-bit（最多 9 位 Hex，末 3 位是 12-bit Sector ID），
    // 因此基站编号的截断长度必须随制式变化 —— 写死 -3 会算错 LTE 的 eNB ID。
    // cell_id 来自模组 AT 响应，通常为 ASCII 十六进制字符串；
    // 先整体判断 is_ascii() 再切片，避免多字节 UTF-8 乱码导致切片边界 panic
    let sector_hex_len = if pcc.rat.contains("NR5G") { 3 } else { 2 };
    telemetry.enb_id = if pcc.cell_id.is_empty() {
        None
    } else if pcc.cell_id.is_ascii() && pcc.cell_id.len() > sector_hex_len {
        Some(pcc.cell_id[..pcc.cell_id.len() - sector_hex_len].to_string())
    } else {
        Some(pcc.cell_id.clone())
    };
    telemetry.tac = if pcc.tac.is_empty() {
        None
    } else {
        Some(pcc.tac.clone())
    };

    // Signal metrics
    let rsrp: i32 = pcc.rsrp.parse().unwrap_or(-140);
    let rsrq: i32 = pcc.rsrq.parse().unwrap_or(-20);
    let sinr: i32 = pcc.sinr.parse().unwrap_or(-20);

    let rsrp_pct = ((rsrp + 140) as f32 / 96.0 * 100.0).clamp(0.0, 100.0) as i32;
    let rsrq_pct = ((rsrq + 20) as f32 / 17.0 * 100.0).clamp(0.0, 100.0) as i32;
    let sinr_pct = ((sinr + 20) as f32 / 50.0 * 100.0).clamp(0.0, 100.0) as i32;

    telemetry.assessment = Some(
        if rsrp > -80 && sinr > 20 {
            "Excellent"
        } else {
            "Good"
        }
        .to_string(),
    );

    telemetry.ss_rsrp = Some(format!("{} / {}%", rsrp, rsrp_pct));
    telemetry.ss_rsrq = Some(format!("{} / {}%", rsrq, rsrq_pct));
    telemetry.sinr = Some(format!("{} / {}%", sinr, sinr_pct));
    telemetry.signal_percentage = Some(format!("{}%", rsrp_pct));

    // Collect carrier aggregation info
    let mut bands: Vec<String> = Vec::new();
    let mut earfcns = Vec::new();
    let mut pcis = Vec::new();
    let mut total_bw = 0.0f64;
    let mut bw_parts: Vec<String> = Vec::new();

    for cell in &serving_cells {
        let is_nr = cell.rat.contains("NR5G");
        if !cell.band.is_empty() && cell.band != "-" {
            let band = if is_nr {
                format!("NR5G BAND {}", cell.band)
            } else {
                format!("LTE BAND {}", cell.band)
            };
            if !bands.contains(&band) {
                bands.push(band);
            }
        }
        if let Ok(code) = cell.bandwidth.parse::<i32>() {
            let actual_bw = if is_nr {
                decode_nr_bandwidth(code)
            } else {
                decode_lte_bandwidth(code)
            };
            total_bw += actual_bw;
            bw_parts.push(actual_bw.to_string());
        }
        if !cell.earfcn.is_empty() && cell.earfcn != "-" {
            earfcns.push(cell.earfcn.clone());
        }
        if !cell.pci.is_empty() && cell.pci != "-" {
            pcis.push(cell.pci.clone());
        }
    }

    // 带宽前缀由主载波（PCC）制式决定，不可写死为 NR
    let is_nr_pcc = pcc.rat.contains("NR5G");
    set_carrier_telemetry(
        &bands, &bw_parts, total_bw, &earfcns, &pcis, is_nr_pcc, telemetry,
    );
}

/// Parse +QCAINFO response and populate TelemetryData
pub fn parse_qcainfo(qca_res: &str, telemetry: &mut crate::actor::telemetry::TelemetryData) {
    if qca_res.is_empty() {
        return;
    }

    let entries: Vec<QcainfoEntry> = qca_res
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            if let Some(ParsedLine::Qcainfo(entry)) = parse_single_line(trimmed) {
                Some(entry)
            } else {
                None
            }
        })
        .collect();

    if entries.is_empty() {
        return;
    }

    let mut bands: Vec<String> = Vec::new();
    let mut earfcns = Vec::new();
    let mut pcis = Vec::new();
    let mut total_bw = 0.0f64;
    let mut bw_parts: Vec<String> = Vec::new();

    for entry in entries.iter() {
        let band_upper = entry.band.trim().to_ascii_uppercase();
        let is_nr = band_upper.starts_with("NR5G");
        if let Ok(code) = entry.bandwidth.parse::<i32>() {
            let actual_bw = if is_nr {
                decode_nr_bandwidth(code)
            } else {
                decode_lte_bandwidth(code)
            };
            total_bw += actual_bw;
            bw_parts.push(actual_bw.to_string());
        }
        if !entry.earfcn.is_empty() && entry.earfcn != "-" {
            earfcns.push(entry.earfcn.clone());
        }
        if !entry.pci.is_empty() && entry.pci != "-" {
            pcis.push(entry.pci.clone());
        }

        if !band_upper.is_empty() && band_upper != "-" {
            let band_label = if band_upper.starts_with("NR5G") || band_upper.starts_with("LTE") {
                band_upper
            } else {
                format!("LTE BAND {}", band_upper)
            };
            if !bands.contains(&band_label) {
                bands.push(band_label);
            }
        }
    }

    let is_nr_agg = entries
        .iter()
        .any(|e| e.band.trim().to_ascii_uppercase().starts_with("NR5G"));
    set_carrier_telemetry(
        &bands, &bw_parts, total_bw, &earfcns, &pcis, is_nr_agg, telemetry,
    );

    crate::logger::push_log(
        "INFO",
        "QCAINFO",
        &format!(
            "QCAINFO parsed: bands={:?} bw={:?} earfcn={:?} pci={:?}",
            telemetry.bands, telemetry.bandwidth, telemetry.earfcn, telemetry.pci
        ),
    );
}

/// Parse +QENG: "neighbourcell" response and return a list of neighbour cells
pub fn parse_qeng_neighbour(raw: &str) -> Vec<QengNeighbourCell> {
    raw.lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            match parse_single_line(trimmed) {
                Some(ParsedLine::QengNeighbourCell(cell)) => Some(cell),
                _ => None,
            }
        })
        .collect()
}
