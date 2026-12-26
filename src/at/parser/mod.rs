//! Parsers for AT command responses.

use crate::at::{response::*, utils::decode_hex_ucs2};

fn split_at_fields(body: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;

    for ch in body.chars() {
        match ch {
            '"' => in_quotes = !in_quotes,
            ',' if !in_quotes => {
                fields.push(current.trim().to_string());
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    fields.push(current.trim().to_string());

    fields
}

fn fields_after_prefix(line: &str, prefix: &str) -> Option<Vec<String>> {
    line.strip_prefix(prefix)
        .map(|body| split_at_fields(body.trim()))
}

/// 判断 APN 是否为可用的数据 APN（跳过 ims 等信令 APN）
pub fn is_valid_data_apn(apn: &str) -> bool {
    !apn.is_empty()
        && !apn.contains("placeholder")
        && !apn.starts_with("apn")
        && !apn.eq_ignore_ascii_case("ims")
}

/// Represents a single parsed line from an AT response
#[derive(Debug, Clone)]
pub enum ParsedLine {
    Cpin(CpinResponse),
    Quimslot(QuimslotResponse),
    Qspn(QspnResponse),
    Cops(CopsResponse),
    Cgdcont(CgdcontEntry),
    TrafficStats(TrafficStats),
    Cgpaddr(CgpaddrEntry),
    QengServingCell(QengServingCell),
    QengNeighbourCell(QengNeighbourCell),
    Qcainfo(QcainfoEntry),
    Cnum(CnumResponse),
    Qmbncfg(QmbncfgEntry),
    Qccid(String),
    Cimi(String),
    Qtemp(QtempResponse),
    Ok,
    Error,
    Other(String),
}

mod mt5700;
mod radio;
mod status;

pub use self::mt5700::{
    parse_chiptemp, parse_dsflowqry, parse_hcsq, parse_monsc, parse_mt5700_iccid, parse_ndisstatqry,
};
pub use self::radio::{parse_qcainfo, parse_qeng, parse_qeng_neighbour};
pub use self::status::{
    parse_cgpaddr, parse_cops_scan, parse_net_status, parse_qtemp_temperature, parse_signal_quality,
};

#[cfg(test)]
mod tests;

/// Parse a single line of AT response using prefix matching + AT CSV field split.
pub fn parse_single_line(line: &str) -> Option<ParsedLine> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed == "OK" {
        return Some(ParsedLine::Ok);
    }
    if trimmed == "ERROR"
        || trimmed.starts_with("+CME ERROR:")
        || trimmed.starts_with("+CMS ERROR:")
    {
        return Some(ParsedLine::Error);
    }

    if let Some(values) = fields_after_prefix(trimmed, "+CPIN:") {
        return Some(ParsedLine::Cpin(CpinResponse {
            status: values.into_iter().next().unwrap_or_default(),
        }));
    }
    if let Some(values) = fields_after_prefix(trimmed, "+QUIMSLOT:") {
        return Some(ParsedLine::Quimslot(QuimslotResponse {
            slot: values.first().and_then(|s| s.parse().ok()).unwrap_or(1),
        }));
    }
    if let Some(values) = fields_after_prefix(trimmed, "+QSPN:") {
        let mut resp = QspnResponse::default();
        if let Some(v) = values.first() {
            let decoded = decode_hex_ucs2(v);
            resp.fnn = if decoded.is_empty() {
                v.clone()
            } else {
                decoded
            };
        }
        if let Some(v) = values.get(1) {
            resp.snn = v.clone();
        }
        if let Some(v) = values.get(2) {
            resp.spn = v.clone();
        }
        if let Some(v) = values.get(3) {
            resp.alphabet = v.clone();
        }
        return Some(ParsedLine::Qspn(resp));
    }
    if let Some(values) = fields_after_prefix(trimmed, "+COPS:") {
        return Some(ParsedLine::Cops(CopsResponse {
            mode: values.first().cloned().unwrap_or_default(),
            format: values.get(1).cloned(),
            oper: values.get(2).cloned(),
            act: values.get(3).cloned(),
        }));
    }
    if let Some(values) = fields_after_prefix(trimmed, "+CGDCONT:") {
        return Some(ParsedLine::Cgdcont(CgdcontEntry {
            cid: values.first().and_then(|s| s.parse().ok()).unwrap_or(0),
            pdp_type: values.get(1).cloned().unwrap_or_default(),
            apn: values.get(2).cloned().unwrap_or_default(),
            pdp_addr: values.get(3).cloned().unwrap_or_default(),
            d_comp: values.get(4).cloned().unwrap_or_default(),
            h_comp: values.get(5).cloned().unwrap_or_default(),
        }));
    }
    if let Some(values) = fields_after_prefix(trimmed, "+QGDNRCNT:")
        .or_else(|| fields_after_prefix(trimmed, "+QGDAT:"))
    {
        return Some(ParsedLine::TrafficStats(TrafficStats {
            tx_bytes: values.first().and_then(|s| s.parse().ok()).unwrap_or(0),
            rx_bytes: values.get(1).and_then(|s| s.parse().ok()).unwrap_or(0),
        }));
    }
    if let Some(values) = fields_after_prefix(trimmed, "+CGPADDR:") {
        return Some(ParsedLine::Cgpaddr(CgpaddrEntry {
            cid: values.first().and_then(|s| s.parse().ok()).unwrap_or(0),
            ipv4: values.get(1).cloned().unwrap_or_default(),
            ipv6: values.get(2).cloned().unwrap_or_default(),
        }));
    }
    if let Some(values) = fields_after_prefix(trimmed, "+QENG:") {
        let tag = values.first().map(String::as_str).unwrap_or_default();
        let get = |i: usize| values.get(i).cloned().unwrap_or_default();

        if tag == "servingcell" {
            let mut cell = QengServingCell::default();
            // RAT 决定字段布局：LTE 无前置 TAC 且带宽分 UL/DL 两段，WCDMA 无 duplex_mode
            let rat = get(2);
            let is_nr = rat.contains("NR5G");

            cell.connection_status = get(1);
            cell.rat = rat.clone();

            if rat == "WCDMA" {
                // WCDMA: state,"WCDMA",mcc,mnc,lac,cellid,uarfcn,psc,rac,rscp,ecio,...
                cell.mcc = get(3);
                cell.mnc = get(4);
                cell.tac = get(5);
                cell.cell_id = get(6);
                cell.earfcn = get(7);
                cell.pci = get(8);
                cell.rsrp = get(10);
                cell.rsrq = get(11);
            } else {
                cell.opmode = get(3);
                cell.mcc = get(4);
                cell.mnc = get(5);
                cell.cell_id = get(6);
                cell.pci = get(7);

                if is_nr {
                    // NR5G: pci,tac,arfcn,band,bw,rsrp,rsrq,sinr,srxlev,rssi
                    cell.tac = get(8);
                    cell.earfcn = get(9);
                    cell.band = get(10);
                    cell.bandwidth = get(11);
                    cell.rsrp = get(12);
                    cell.rsrq = get(13);
                    cell.sinr = get(14);
                    cell.srxlev = get(15);
                    cell.rssi = get(16);
                } else {
                    // LTE: pci,earfcn,band,ul_bw,dl_bw,tac,rsrp,rsrq,rssi,sinr（带宽取 DL 段）
                    cell.earfcn = get(8);
                    cell.band = get(9);
                    cell.bandwidth = get(11);
                    cell.tac = get(12);
                    cell.rsrp = get(13);
                    cell.rsrq = get(14);
                    cell.rssi = get(15);
                    cell.sinr = get(16);
                }
            }
            return Some(ParsedLine::QengServingCell(cell));
        }

        // 5G NSA (EN-DC) 下模组会额外返回两行 servingcell 数据，二者都以 RAT 作为
        // 首个字段、没有 "servingcell" 前缀，字段布局也与 SA 不同，需单独解析：
        //   +QENG: "LTE",<is_tdd>,<mcc>,<mnc>,<cellid>,<pci>,<earfcn>,<band>,<ul_bw>,<dl_bw>,<tac>,<rsrp>,<rsrq>,<rssi>,<sinr>,<srxlev>
        //   +QENG: "NR5G-NSA",<mcc>,<mnc>,<pci>,<rsrp>,<sinr>,<rsrq>,<arfcn>,<band>,<bw>
        if tag == "LTE" {
            return Some(ParsedLine::QengServingCell(QengServingCell {
                rat: "LTE".to_string(),
                opmode: get(1),
                mcc: get(2),
                mnc: get(3),
                cell_id: get(4),
                pci: get(5),
                earfcn: get(6),
                band: get(7),
                bandwidth: get(9),
                tac: get(10),
                rsrp: get(11),
                rsrq: get(12),
                rssi: get(13),
                sinr: get(14),
                srxlev: get(15),
                ..Default::default()
            }));
        }
        if tag == "NR5G-NSA" {
            return Some(ParsedLine::QengServingCell(QengServingCell {
                rat: "NR5G-NSA".to_string(),
                mcc: get(1),
                mnc: get(2),
                pci: get(3),
                rsrp: get(4),
                sinr: get(5),
                rsrq: get(6),
                earfcn: get(7),
                band: get(8),
                bandwidth: get(9),
                ..Default::default()
            }));
        }

        if tag == "neighbourcell" {
            return Some(ParsedLine::QengNeighbourCell(QengNeighbourCell {
                rat: get(1),
                mcc: get(2),
                mnc: get(3),
                pci: get(4),
                earfcn: get(5),
                rsrp: get(6),
                rsrq: get(7),
                sinr: get(8),
                srxlev: get(9),
            }));
        }
        if tag == "neighbourcell intra" || tag == "neighbourcell inter" {
            // 移远 RM502Q-AE / RM520N 实测邻区格式：
            // +QENG: "neighbourcell intra","LTE",<EARFCN>,<PCI>,<RSRQ>,<RSRP>,<RSSI>,<SINR>,<srxlev>,...
            return Some(ParsedLine::QengNeighbourCell(QengNeighbourCell {
                rat: get(1),
                mcc: String::new(),
                mnc: String::new(),
                earfcn: get(2),
                pci: get(3),
                rsrq: get(4),
                rsrp: get(5),
                sinr: get(7),
                srxlev: get(8),
            }));
        }
    }
    if let Some(values) = fields_after_prefix(trimmed, "+QCAINFO:") {
        // RM500Q/RM502Q 部分固件返回小写 "pcc" / "scc"，统一归一化为大写
        let mut entry = QcainfoEntry {
            component: values
                .first()
                .map(|s| s.to_ascii_uppercase())
                .unwrap_or_default(),
            earfcn: values.get(1).cloned().unwrap_or_default(),
            bandwidth: values.get(2).cloned().unwrap_or_default(),
            band: values.get(3).cloned().unwrap_or_default(),
            ..Default::default()
        };
        if entry.component == "SCC" || values.len() >= 6 {
            // SCC 与 LTE 完整 PCC（10 字段）在 index 4 处为 state，真正 PCI 位于 index 5
            entry.scc_idx = values.get(4).cloned();
            entry.pci = values.get(5).cloned().unwrap_or_default();
            entry.rsrp = values.get(6).cloned();
            entry.rsrq = values.get(7).cloned();
            entry.sinr = values.get(9).or_else(|| values.get(8)).cloned();
        } else {
            // NR5G PCC 精简 5 字段格式: "PCC",<freq>,<bw>,<band>,<pci>
            entry.pci = values.get(4).cloned().unwrap_or_default();
        }
        return Some(ParsedLine::Qcainfo(entry));
    }
    if let Some(values) = fields_after_prefix(trimmed, "+CNUM:") {
        return Some(ParsedLine::Cnum(CnumResponse {
            number: values.get(1).cloned().unwrap_or_default(),
        }));
    }
    if let Some(values) = fields_after_prefix(trimmed, "+QCCID:") {
        return Some(ParsedLine::Qccid(
            values.into_iter().next().unwrap_or_default(),
        ));
    }
    if let Some(values) = fields_after_prefix(trimmed, "+CIMI:") {
        return Some(ParsedLine::Cimi(
            values.into_iter().next().unwrap_or_default(),
        ));
    }
    if let Some(values) = fields_after_prefix(trimmed, "+QTEMP:") {
        return Some(ParsedLine::Qtemp(QtempResponse {
            sensor: values.first().cloned().unwrap_or_default(),
            temperature: values.get(1).and_then(|v| v.parse::<f64>().ok()),
        }));
    }
    if let Some(values) = fields_after_prefix(trimmed, "+QMBNCFG:")
        && values.first().map(String::as_str) == Some("List")
    {
        // 兼容多种 List 行格式（不同固件字段数量/顺序不同）：
        //   A) +QMBNCFG: "List",<index>,<state>,"<name>"
        //   B) +QMBNCFG: "List",<index>,"<name>",<state>
        //   C) +QMBNCFG: "List",<index>,<state>,<status>,"<name>",<version>,<date>（实测 RM520N）
        // 判定规则：
        //   - 字段数≥5 且第 3 字段（state 之后）仍为纯数字 → 格式 C，name 在第 4 字段；
        //   - 否则第 2 字段为纯数字 → 格式 A（name 在末位）；否则 → 格式 B。
        if values.len() >= 5
            && values
                .get(3)
                .map(|v| v.parse::<u32>().is_ok())
                .unwrap_or(false)
        {
            let name = values.get(4).cloned().unwrap_or_default();
            if !name.is_empty() {
                let index = values.get(1).and_then(|s| s.parse().ok()).unwrap_or(0);
                let state = values.get(2).and_then(|s| s.parse().ok()).unwrap_or(0);
                return Some(ParsedLine::Qmbncfg(QmbncfgEntry { index, state, name }));
            }
            return None;
        }
        if values
            .get(2)
            .map(|v| v.parse::<u32>().is_ok())
            .unwrap_or(false)
        {
            let name = values.get(3).cloned().unwrap_or_default();
            if !name.is_empty() {
                let index = values.get(1).and_then(|s| s.parse().ok()).unwrap_or(0);
                let state = values.get(2).and_then(|s| s.parse().ok()).unwrap_or(0);
                return Some(ParsedLine::Qmbncfg(QmbncfgEntry { index, state, name }));
            }
            return None;
        } else {
            let name = values.get(2).cloned().unwrap_or_default();
            if !name.is_empty() {
                let index = values.get(1).and_then(|s| s.parse().ok()).unwrap_or(0);
                let state = values.get(3).and_then(|s| s.parse().ok()).unwrap_or(0);
                return Some(ParsedLine::Qmbncfg(QmbncfgEntry { index, state, name }));
            }
            return None;
        }
    }

    Some(ParsedLine::Other(trimmed.to_string()))
}
