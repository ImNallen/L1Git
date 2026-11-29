use l1_git_core::{Coordinator, RepositoryChange, Watch, WatchRequest};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Runtime};

const EVENT: &str = "l1git-repository-change";

/// Starts the repository watcher, which emits each outside change to the
/// webview the way the updater emits its snapshots.
pub fn start<R: Runtime>(app: AppHandle<R>, coordinator: Arc<Coordinator>) -> Arc<Watch> {
    Arc::new(Watch::new(coordinator, move |change: RepositoryChange| {
        let _ = app.emit(EVENT, &change);
    }))
}

/// Replaces the watched worktree roots. It answers at once, and a root that
/// cannot be watched is only logged, because window focus still rereads.
#[tauri::command]
pub fn repository_watch(
    watch: tauri::State<'_, Arc<Watch>>,
    request: WatchRequest,
) -> serde_json::Map<String, serde_json::Value> {
    watch.set(request.roots);
    serde_json::Map::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use l1_git_core::{Area, Limits};
    use serde_json::{Value, json};
    use std::{
        path::Path,
        process::Command,
        sync::mpsc,
        time::{Duration, Instant},
    };
    use tauri::Listener;
    use tauri::test::{
        INVOKE_KEY, MockRuntime, get_ipc_response, mock_builder, mock_context, noop_assets,
    };
    use tauri::webview::InvokeRequest;

    fn app() -> tauri::App<MockRuntime> {
        mock_builder()
            .invoke_handler(tauri::generate_handler![repository_watch])
            .build(mock_context(noop_assets()))
            .unwrap()
    }

    fn webview(app: &tauri::App<MockRuntime>) -> tauri::WebviewWindow<MockRuntime> {
        tauri::WebviewWindowBuilder::new(app, "main", Default::default())
            .build()
            .unwrap()
    }

    fn invoke(webview: &tauri::WebviewWindow<MockRuntime>, request: Value) -> Result<Value, Value> {
        get_ipc_response(
            webview,
            InvokeRequest {
                cmd: "repository_watch".into(),
                callback: tauri::ipc::CallbackFn(0),
                error: tauri::ipc::CallbackFn(1),
                url: if cfg!(windows) {
                    "http://tauri.localhost"
                } else {
                    "tauri://localhost"
                }
                .parse()
                .unwrap(),
                body: json!({ "request": request }).into(),
                headers: Default::default(),
                invoke_key: INVOKE_KEY.into(),
            },
        )
        .map(|body| body.deserialize().unwrap())
    }

    fn git(root: &Path, args: &[&str]) {
        let mut command = Command::new("git");
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                command.env_remove(key);
            }
        }
        let status = command.arg("-C").arg(root).args(args).status().unwrap();
        assert!(status.success(), "git {args:?}");
    }

    #[test]
    fn an_outside_change_reaches_the_webview_as_an_event() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap().join("repo");
        std::fs::create_dir(&root).unwrap();
        git(&root, &["init", "--quiet"]);
        let app = app();
        let coordinator = Arc::new(Coordinator::new(
            Limits::default(),
            temp.path().join("undo"),
        ));
        let watch = start(app.handle().clone(), coordinator);
        tauri::Manager::manage(&app, Arc::clone(&watch));
        let (sender, changes) = mpsc::channel();
        app.listen(EVENT, move |event| {
            let _ = sender.send(serde_json::from_str::<Value>(event.payload()).unwrap());
        });
        let named = root.to_str().unwrap();
        assert_eq!(
            invoke(&webview(&app), json!({ "roots": [named] })),
            Ok(json!({}))
        );
        let until = Instant::now() + Duration::from_secs(15);
        let change = loop {
            std::fs::write(root.join("probe.txt"), format!("{:?}", Instant::now())).unwrap();
            if let Ok(change) = changes.recv_timeout(Duration::from_millis(500)) {
                break change;
            }
            assert!(Instant::now() < until, "no change arrived");
        };
        assert_eq!(change["root"], named);
        assert!(
            change["areas"]
                .as_array()
                .unwrap()
                .contains(&json!(Area::Files)),
            "{change}"
        );
        watch.stop();
    }

    #[test]
    fn a_watch_request_keeps_its_shape() {
        let app = app();
        let coordinator = Arc::new(Coordinator::new(Limits::default(), "/nonexistent"));
        tauri::Manager::manage(&app, start(app.handle().clone(), coordinator));
        let webview = webview(&app);
        assert_eq!(invoke(&webview, json!({ "roots": [] })), Ok(json!({})));
        assert!(invoke(&webview, json!({ "roots": [], "extra": true })).is_err());
        assert!(invoke(&webview, json!({})).is_err());
    }
}
