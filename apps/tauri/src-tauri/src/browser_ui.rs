use std::sync::Mutex;

use serde_json::{json, Value};
use tauri::webview::{Color, WebviewBuilder};
use tauri::{AppHandle, LogicalPosition, LogicalSize, Manager, State, WebviewUrl};
use url::Url;

use hunt_store::{BrowserScriptFilter, NewBrowserScript};

use crate::ipc::HuntDesktopHost;
use crate::scripts::{self, BUILTIN_SCRIPT_ID};

const BROWSER_LABEL: &str = "browser";

/// Runs after Tauri's own document-start scripts. `__TAURI_INTERNALS__` is
/// installed as a non-configurable property, so deletion can fail. The child
/// webview is omitted from the shell capability, which is what rejects IPC.
const STRIP_HOST_BRIDGE: &str = "\
try { delete window.__TAURI__; } catch (e) {}\n\
try { window.__TAURI__ = undefined; } catch (e) {}\n\
try { delete window.__TAURI_INTERNALS__; } catch (e) {}\n";

#[derive(Debug, Clone)]
struct Viewport {
    visible: bool,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[derive(Debug)]
struct BrowserSession {
    url: Mutex<Option<String>>,
    viewport: Mutex<Viewport>,
    /// URL, user-agent preset, and initialization script of the child currently open.
    loaded: Mutex<Option<String>>,
    user_agent: Mutex<String>,
}

pub fn run_desktop_shell(db_path: Option<std::path::PathBuf>) -> Result<(), String> {
    let host = HuntDesktopHost::open(db_path.as_deref()).map_err(|err| err.to_string())?;
    tauri::Builder::default()
        .manage(Mutex::new(host))
        .manage(BrowserSession {
            url: Mutex::new(None),
            viewport: Mutex::new(Viewport {
                visible: false,
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 0.0,
            }),
            loaded: Mutex::new(None),
            user_agent: Mutex::new("default".to_owned()),
        })
        .invoke_handler(tauri::generate_handler![
            browser_list_scripts,
            browser_upsert_script,
            browser_delete_script,
            browser_navigate,
            browser_set_viewport,
            browser_set_user_agent,
        ])
        .run(tauri::generate_context!("../tauri.conf.json"))
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn browser_list_scripts(host: State<'_, Mutex<HuntDesktopHost>>) -> Result<Value, String> {
    let host = host.lock().map_err(|err| err.to_string())?;
    let catalog = host.list_browser_scripts().map_err(|err| err.to_string())?;
    serde_json::to_value(catalog).map_err(|err| err.to_string())
}

#[tauri::command]
async fn browser_upsert_script(
    app: AppHandle,
    host: State<'_, Mutex<HuntDesktopHost>>,
    script: NewBrowserScript,
) -> Result<Value, String> {
    let saved = {
        let mut host = host.lock().map_err(|err| err.to_string())?;
        host.upsert_browser_script(script)
            .map_err(|err| err.to_string())?
    };
    reload_embedded_page(&app)?;
    serde_json::to_value(saved).map_err(|err| err.to_string())
}

#[tauri::command]
async fn browser_delete_script(
    app: AppHandle,
    host: State<'_, Mutex<HuntDesktopHost>>,
    id: String,
) -> Result<Value, String> {
    if id == BUILTIN_SCRIPT_ID {
        return Err("the built-in document-start script cannot be deleted".to_owned());
    }
    {
        let mut host = host.lock().map_err(|err| err.to_string())?;
        host.delete_browser_script(&id)
            .map_err(|err| err.to_string())?;
    }
    reload_embedded_page(&app)?;
    Ok(json!({ "deleted": id }))
}

#[tauri::command]
async fn browser_navigate(
    app: AppHandle,
    session: State<'_, BrowserSession>,
    url: String,
) -> Result<Value, String> {
    scripts::require_http_url(&url).map_err(|err| err.to_string())?;
    let parsed = Url::parse(url.trim()).map_err(|err| err.to_string())?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Err("browser navigation accepts only http and https URLs".to_owned());
    }
    *session.url.lock().map_err(|err| err.to_string())? = Some(parsed.to_string());
    let shown = reload_embedded_page(&app)?;
    Ok(json!({ "url": parsed.to_string(), "injected": shown }))
}

#[tauri::command]
async fn browser_set_viewport(
    app: AppHandle,
    session: State<'_, BrowserSession>,
    visible: bool,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<Value, String> {
    *session.viewport.lock().map_err(|err| err.to_string())? = Viewport {
        visible,
        x,
        y,
        width,
        height,
    };
    let shown = reload_embedded_page(&app)?;
    Ok(json!({ "visible": visible, "shown": shown }))
}

#[tauri::command]
async fn browser_set_user_agent(
    app: AppHandle,
    session: State<'_, BrowserSession>,
    id: String,
) -> Result<Value, String> {
    let preset = scripts::user_agent_preset(&id).map_err(|err| err.to_string())?;
    *session.user_agent.lock().map_err(|err| err.to_string())? = preset.id.to_owned();
    let shown = reload_embedded_page(&app)?;
    Ok(json!({
        "id": preset.id,
        "label": preset.label,
        "shown": shown,
    }))
}

/// Returns whether a child webview is on screen. A stored URL with a hidden
/// or zero-size viewport does not count: the shell placeholder is still what
/// the person sees.
fn reload_embedded_page(app: &AppHandle) -> Result<bool, String> {
    let session = app.state::<BrowserSession>();
    let url = session.url.lock().map_err(|err| err.to_string())?.clone();
    let viewport = session
        .viewport
        .lock()
        .map_err(|err| err.to_string())?
        .clone();
    let show = viewport.visible && viewport.width >= 2.0 && viewport.height >= 2.0;
    let Some(url) = url else {
        close_browser(app)?;
        *session.loaded.lock().map_err(|err| err.to_string())? = None;
        return Ok(false);
    };
    if !show {
        if let Some(existing) = app.get_webview(BROWSER_LABEL) {
            existing.hide().map_err(|err| err.to_string())?;
        }
        return Ok(false);
    }

    let host = app.state::<Mutex<HuntDesktopHost>>();
    let user_agent_id = session
        .user_agent
        .lock()
        .map_err(|err| err.to_string())?
        .clone();
    let preset = scripts::user_agent_preset(&user_agent_id)
        .or_else(|_| scripts::user_agent_preset("default"))
        .map_err(|err| err.to_string())?;
    let rows = {
        let host = host.lock().map_err(|err| err.to_string())?;
        host.store()
            .list_browser_scripts(BrowserScriptFilter::All)
            .map_err(|err| err.to_string())?
    };
    let mask = scripts::attention_mask_enabled(&rows);
    let bundle =
        scripts::build_injection_bundle(&rows, &url, mask).map_err(|err| err.to_string())?;
    let init = format!("{STRIP_HOST_BRIDGE}{bundle}");
    let signature = format!("{url}\n{}\n{init}", preset.id);
    let unchanged = session
        .loaded
        .lock()
        .map_err(|err| err.to_string())?
        .as_deref()
        == Some(signature.as_str());
    if unchanged {
        if let Some(existing) = app.get_webview(BROWSER_LABEL) {
            existing
                .set_position(LogicalPosition::new(viewport.x, viewport.y))
                .map_err(|err| err.to_string())?;
            existing
                .set_size(LogicalSize::new(viewport.width, viewport.height))
                .map_err(|err| err.to_string())?;
            existing.show().map_err(|err| err.to_string())?;
            return Ok(true);
        }
    }

    close_browser(app)?;
    let parsed = Url::parse(&url).map_err(|err| err.to_string())?;
    let window = app
        .get_window("main")
        .ok_or_else(|| "main window is not open".to_owned())?;
    let mut builder = WebviewBuilder::new(BROWSER_LABEL, WebviewUrl::External(parsed))
        .initialization_script(init)
        .background_color(Color(255, 255, 255, 255))
        .on_navigation(|next| next.scheme() == "http" || next.scheme() == "https");
    if let Some(user_agent) = preset.user_agent {
        builder = builder.user_agent(user_agent);
    }
    window
        .add_child(
            builder,
            LogicalPosition::new(viewport.x, viewport.y),
            LogicalSize::new(viewport.width, viewport.height),
        )
        .map_err(|err| err.to_string())?;
    *session.loaded.lock().map_err(|err| err.to_string())? = Some(signature);
    Ok(true)
}

fn close_browser(app: &AppHandle) -> Result<(), String> {
    if let Some(existing) = app.get_webview(BROWSER_LABEL) {
        existing.close().map_err(|err| err.to_string())?;
    }
    Ok(())
}
