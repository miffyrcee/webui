//! 硬件独占 Actor 调度层：静态信息读取 + 定时轮询 + 用户 AT 指令严格串行执行（0 锁）。

pub mod action;
mod handlers;
pub mod telemetry;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use tokio::sync::{mpsc, watch};

use self::action::AtRequest;
pub use self::handlers::{handle_at_request, handle_channel_req};
use self::telemetry::{GlobalTelemetry, serialize_global};
use crate::backend::HardwareBackend;
use crate::logger::push_log;
use crate::sys::{
    CpuSnapshot, get_cpu_usage, get_memory_usage, get_soc_temperature, get_uptime_mins,
};
use crate::web::state::AppState;

const MAX_CONSECUTIVE_FAILURES: u32 = 3;
const IDLE_INTERVAL_SECS: u64 = 15;

/// 统一硬件任务：静态信息读取 + 定时轮询 + 用户 AT 指令。严格串行 Actor + 0 锁
pub async fn hardware_task(
    mut command_rx: mpsc::Receiver<AtRequest>,
    backend: Arc<dyn HardwareBackend>,
    telemetry_tx: watch::Sender<Arc<GlobalTelemetry>>,
    state: Arc<AppState>,
) {
    // Phase 1: 启动时读取静态信息（FW 版本、SIM 槽、运营商、APN）
    // 放在 hardware_task 开头以确保串口独占，无需任何锁
    push_log("INFO", "Actor", "开始获取静态信息...");
    let (firmware_version, active_sim, network_provider, apn) = backend.read_static_info().await;
    {
        let initial_global = Arc::new(GlobalTelemetry {
            firmware_version: Some(firmware_version),
            active_sim: Some(active_sim),
            network_provider: Some(network_provider),
            apn: Some(apn),
            ..Default::default()
        });
        let _ = telemetry_tx.send(initial_global.clone());
        let json_str = serialize_global(&initial_global, "full");
        let _ = state.tx.send(Arc::new(json_str));
    }
    push_log("INFO", "Actor", "静态信息获取完成，进入轮询循环");

    // Phase 2: 轮询循环
    let mut prev_cpu: Option<CpuSnapshot> = None;
    let mut interval_secs = 5u64;
    let mut interval = tokio::time::interval(Duration::from_secs(interval_secs));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    interval.tick().await;
    let mut consecutive_failures = 0u32;
    let mut current_interval_secs = interval_secs;

    loop {
        tokio::select! {
            biased;

            req = command_rx.recv() => {
                if !handle_channel_req(req, &backend, &mut interval_secs, &mut interval, &mut current_interval_secs).await {
                    break;
                }
            }
            _ = interval.tick() => {
                let active = state.active_views.load(Ordering::Acquire) > 0;

                if active {
                    let start_poll = std::time::Instant::now();
                    let mut telemetry = backend.poll_telemetry().await;

                    let telemetry_dead = telemetry.sim_status.is_none()
                        && telemetry.network_mode.is_none()
                        && telemetry.signal_percentage.is_none()
                        && telemetry.ipv4.is_none()
                        && telemetry.ipv6.is_none();
                    consecutive_failures = if telemetry_dead { consecutive_failures + 1 } else { 0 };

                    if telemetry.temperature.is_none() {
                        telemetry.temperature = get_soc_temperature();
                    }

                    if telemetry.internet_connection.is_none() {
                        telemetry.internet_connection = Some(
                            if telemetry.ipv4.is_some() || telemetry.ipv6.is_some() {
                                "Connected"
                            } else {
                                "Disconnected"
                            }
                            .to_string(),
                        );
                    }

                    let uptime_mins = get_uptime_mins();
                    let cpu_usage = get_cpu_usage(&mut prev_cpu);
                    let memory_usage = get_memory_usage();
                    let updated_str = chrono::Local::now().format("%Y/%m/%d %H:%M:%S").to_string();

                    // 构建新全局状态（零锁：从 watch 读取当前值，构建新 Arc 后发送）
                    let new_global = if consecutive_failures >= MAX_CONSECUTIVE_FAILURES {
                        push_log("ERROR", "Poll", &format!("模组连续 {} 次无响应，标记为离线", MAX_CONSECUTIVE_FAILURES));
                        let current = state.telemetry_rx.borrow();
                        let fw = current.firmware_version.clone();
                        let sim = current.active_sim.clone();
                        let prov = current.network_provider.clone();
                        let apn_val = current.apn.clone();
                        drop(current);
                        GlobalTelemetry {
                            firmware_version: fw,
                            active_sim: sim,
                            network_provider: prov,
                            apn: apn_val,
                            internet_connection: Some("Disconnected".to_string()),
                            uptime: Some(format!("{} minutes", uptime_mins)),
                            cpu_usage,
                            memory_usage,
                            updated: Some(updated_str),
                            ..Default::default()
                        }
                    } else {
                        let current = state.telemetry_rx.borrow();
                        let g = GlobalTelemetry::from_telemetry_and_global(
                            &telemetry, &current,
                            Some(format!("{} minutes", uptime_mins)),
                            Some(updated_str),
                            cpu_usage,
                            memory_usage,
                        );
                        drop(current);
                        g
                    };

                    let arc_global = Arc::new(new_global);
                    let _ = telemetry_tx.send(arc_global.clone());

                    // 预序列化为 JSON 字符串并广播（零重复序列化损耗）
                    let json_str = serialize_global(&arc_global, "delta");
                    let _ = state.tx.send(Arc::new(json_str));

                    push_log("INFO", "Poll", &format!("轮询完成 (耗时 {}ms)", start_poll.elapsed().as_millis()));

                } else {
                    push_log("INFO", "Poll", "硬件轮询处于空闲模式 (无活跃视图)");
                }

                let next_secs = if active { interval_secs } else { IDLE_INTERVAL_SECS };
                if next_secs != current_interval_secs {
                    current_interval_secs = next_secs;
                    interval = tokio::time::interval(Duration::from_secs(next_secs));
                    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                    interval.tick().await;
                }
            }
        }
    }
}
