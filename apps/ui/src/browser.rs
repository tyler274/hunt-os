//! Browser [`Wire`]: same-origin `fetch` to `hunt serve` and to published
//! snapshot files. Desktop IPC is not available in a plain browser tab.

use hunt_api::{HttpReply, HttpRequest, HuntApiError, IpcRequest};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{Request, RequestInit, Response};

use crate::client::{UiClient, Wire};

/// `fetch`-backed wire for the dashboard served by `hunt serve --ui-dir`.
#[derive(Debug, Clone, Copy, Default)]
pub struct FetchWire;

/// Loopback client used by every view.
pub type BrowserClient = UiClient<FetchWire>;

pub fn loopback_client() -> BrowserClient {
    UiClient::loopback(FetchWire)
}

fn js_error(context: &str, err: JsValue) -> HuntApiError {
    let detail = err
        .as_string()
        .or_else(|| {
            err.dyn_ref::<js_sys::Error>()
                .map(|e| String::from(e.message()))
        })
        .unwrap_or_else(|| format!("{err:?}"));
    HuntApiError::Transport(format!("{context}: {detail}"))
}

async fn send(method: &str, path: &str, body: Option<&str>) -> Result<(u16, String), HuntApiError> {
    let init = RequestInit::new();
    init.set_method(method);
    if let Some(body) = body {
        init.set_body(&JsValue::from_str(body));
    }
    let request = Request::new_with_str_and_init(path, &init)
        .map_err(|err| js_error("build request", err))?;
    if body.is_some() {
        request
            .headers()
            .set("Content-Type", "application/json")
            .map_err(|err| js_error("set content type", err))?;
    }
    let window =
        web_sys::window().ok_or_else(|| HuntApiError::Transport("no browser window".to_owned()))?;
    let response: Response = JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(|err| js_error(path, err))?
        .dyn_into()
        .map_err(|err| js_error("fetch returned a non-Response", err))?;
    let text = JsFuture::from(
        response
            .text()
            .map_err(|err| js_error("read response body", err))?,
    )
    .await
    .map_err(|err| js_error("read response body", err))?;
    Ok((response.status(), text.as_string().unwrap_or_default()))
}

impl Wire for FetchWire {
    async fn http(&self, request: HttpRequest) -> Result<HttpReply, HuntApiError> {
        let (status, body) = send(
            request.method.as_str(),
            &request.path,
            request.body.as_deref(),
        )
        .await?;
        Ok(HttpReply { status, body })
    }

    async fn invoke(&self, request: IpcRequest) -> Result<String, HuntApiError> {
        let _ = request;
        Err(HuntApiError::Unsupported {
            operation: "invoke",
            transport: "browser fetch",
        })
    }

    async fn fetch_static(&self, path: String) -> Result<String, HuntApiError> {
        let (status, body) = send("GET", &path, None).await?;
        if (200..300).contains(&status) {
            Ok(body)
        } else {
            Err(HuntApiError::Http {
                status,
                message: format!("snapshot file {path} unavailable"),
            })
        }
    }
}
