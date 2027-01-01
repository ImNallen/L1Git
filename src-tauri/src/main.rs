#![cfg_attr(all(not(debug_assertions), windows), windows_subsystem = "windows")]

mod activity;
mod fonts;
mod host;
mod updater;
mod watch;

use l1_git_core::{Coordinator, ErrorKind, Limits, RepositoryError, Request, Response};
use l1_git_host::{ClientId, Endpoints, GhChoice, HostConfig, Hosts, VaultChoice};
use std::sync::Arc;
use tauri::Manager;
use tauri::webview::PageLoadEvent;

fn git_failed(message: &str) -> RepositoryError {
    RepositoryError {
        kind: ErrorKind::GitFailed,
        message: message.into(),
    }
}

#[tauri::command]
async fn repository_run(
    coordinator: tauri::State<'_, Arc<Coordinator>>,
    activity: tauri::State<'_, Arc<activity::RepositoryActivity>>,
    request: Request,
) -> Result<Response, RepositoryError> {
    // This wait holds no work of its own, and an install may stop the write it
    // watches, as quitting does.
    let permit = match request {
        Request::WaitForCommitGraph { .. } => None,
        _ => Some(activity.admit().map_err(git_failed)?),
    };
    let coordinator = Arc::clone(&coordinator);
    tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        l1_git_core::run(&coordinator, request)
    })
    .await
    .map_err(|_| git_failed("Git stopped unexpectedly. Try again."))?
}

fn main() {
    if let Err(error) = l1_git_core::stop_git_on_exit_signals(l1_git_core::OnQuit::Exit) {
        eprintln!("L1 Git cannot stop Git when a signal ends it: {error}");
    }
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            let undo_dir = app.path().app_data_dir()?.join("undo");
            let coordinator = Arc::new(Coordinator::new(Limits::default(), undo_dir));
            app.manage(watch::start(app.handle().clone(), Arc::clone(&coordinator)));
            app.manage(coordinator);
            app.manage(Arc::new(Hosts::new(HostConfig {
                dir: app.path().app_config_dir()?,
                vault: VaultChoice::System {
                    service: app.config().identifier.clone(),
                },
                gh: GhChoice::Search,
                github: Endpoints::github_com(),
                client_id: ClientId::compiled(),
            })));
            let activity = Arc::new(activity::RepositoryActivity::default());
            let updater = Arc::new(updater::Updater::new(
                app.handle().clone(),
                Arc::clone(&activity),
            )?);
            app.manage(activity);
            app.manage(Arc::clone(&updater));
            updater.start();
            Ok(())
        })
        .on_page_load(|webview, payload| {
            if payload.event() == PageLoadEvent::Finished {
                let _ = webview.window().show();
            }
        })
        .invoke_handler(tauri::generate_handler![
            repository_run,
            watch::repository_watch,
            fonts::installed_fonts,
            host::host_run,
            updater::updater_snapshot,
            updater::updater_check,
            updater::updater_select_track,
            updater::updater_download,
            updater::updater_install
        ])
        .build(tauri::generate_context!())
        .expect("L1 Git could not start")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                if let Some(watch) = app.try_state::<Arc<l1_git_core::Watch>>() {
                    watch.stop();
                }
                l1_git_core::stop_all_git();
            }
        });
}
