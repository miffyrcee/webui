//! 进程引导：环境装配、状态接线与端口监听。

use std::ffi::OsString;
use std::sync::Arc;

use quectel_webui::{
    actor::hardware_task,
    atcmd::{ATCMD_SUBCOMMAND, run_cli},
    backend::{HardwareBackend, MockBackend, RealBackend},
    config::AppConfig,
    logger::{init_log_worker, log_worker_task, push_log},
    web::{build_router, serve::serve_web, state::AppState},
};

fn main() -> anyhow::Result<()> {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    // 优先拦截内置 `atcmd` 子命令，避免启动 Tokio 运行时与 TLS 初始化开销
    if args.first().and_then(|a| a.to_str()) == Some(ATCMD_SUBCOMMAND) {
        std::process::exit(run_cli(args.into_iter().skip(1)));
    }

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    rt.block_on(run_server())
}

async fn run_server() -> anyhow::Result<()> {
    // 注册纯 Rust 的 RustCrypto 为全局 TLS Provider（关键：避免拉取 aws-lc-rs/ring C 依赖）
    rustls_rustcrypto::provider()
        .install_default()
        .expect("Failed to install RustCrypto provider");

    let log_rx = init_log_worker();
    tokio::spawn(log_worker_task(log_rx));

    let config = AppConfig::from_env();

    // 根据串口设备是否存在选择后端（需在 AppState 前完成模组检测，便于向前端下发能力 Profile）
    let backend: Arc<dyn HardwareBackend> = if std::path::Path::new(&config.serial_path).exists() {
        Arc::new(RealBackend::new(config.serial_path.clone()).await)
    } else {
        push_log("WARN", "System", "未检测到串口设备，已自动开启模拟测试模式 (MockBackend)");
        Arc::new(MockBackend)
    };
    let device_name = backend.device_name().to_string();
    push_log("INFO", "System", &format!("检测到设备: {}", device_name));

    let (app_state, command_rx, telemetry_tx) = AppState::new(&config, backend.device_profile());

    // 启动硬件后台轮询与指令消费任务（内含静态信息初始化）
    tokio::spawn({
        let (backend, telemetry_tx, state) =
            (backend.clone(), telemetry_tx.clone(), app_state.clone());
        async move { hardware_task(command_rx, backend, telemetry_tx, state).await }
    });

    // 组装路由并按配置启动监听（HTTPS / HTTP 重定向 / 纯 HTTP 回退）
    serve_web(
        build_router(app_state.clone()),
        &config,
        &device_name,
        app_state,
    )
    .await;

    Ok(())
}
