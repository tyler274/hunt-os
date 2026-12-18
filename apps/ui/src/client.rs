//! The dashboard's single `HuntClient`, generic over how bytes move.
//!
//! [`Wire`] is the only place that touches the host: browser `fetch` for
//! loopback HTTP and static snapshots, Tauri `invoke` for desktop IPC. Every
//! response is decoded by `hunt-api`, so a body that does not match its type
//! surfaces as `HuntApiError::Decode` on every transport.

use std::future::Future;

use hunt_api::{
    decode_http, decode_ipc, decode_snapshot, snapshot_file_for, Endpoint, HttpReply, HttpRequest,
    HuntApiError, HuntClient, IpcRequest, TransportKind,
};

/// Moves raw request and response bytes for one host.
pub trait Wire {
    /// Sends a loopback request to `hunt serve` and returns status and body.
    fn http(&self, request: HttpRequest) -> impl Future<Output = Result<HttpReply, HuntApiError>>;

    /// Invokes a desktop IPC command and returns the `IpcResponse` envelope JSON.
    fn invoke(&self, request: IpcRequest) -> impl Future<Output = Result<String, HuntApiError>>;

    /// Reads a published snapshot file (for example `data/stats.json`).
    fn fetch_static(&self, path: String) -> impl Future<Output = Result<String, HuntApiError>>;
}

/// Dashboard client bound to one transport.
///
/// On the desktop transport, operations without an IPC command go to the
/// loopback HTTP server the shell runs beside, exactly as they do in a browser.
#[derive(Debug, Clone)]
pub struct UiClient<W> {
    transport: TransportKind,
    snapshot_base: String,
    wire: W,
}

impl<W: Wire> UiClient<W> {
    pub fn loopback(wire: W) -> Self {
        Self::new(TransportKind::LoopbackHttp, wire)
    }

    pub fn desktop(wire: W) -> Self {
        Self::new(TransportKind::DesktopIpc, wire)
    }

    /// Read-only client for a published Pages snapshot rooted at `snapshot_base`
    /// (normally `./data`).
    pub fn snapshot(wire: W, snapshot_base: impl Into<String>) -> Self {
        Self {
            transport: TransportKind::StaticSnapshot,
            snapshot_base: snapshot_base.into(),
            wire,
        }
    }

    fn new(transport: TransportKind, wire: W) -> Self {
        Self {
            transport,
            snapshot_base: "./data".to_owned(),
            wire,
        }
    }

    pub fn wire(&self) -> &W {
        &self.wire
    }

    async fn via_http<E: Endpoint>(&self, endpoint: &E) -> Result<E::Response, HuntApiError> {
        let request = endpoint.http_request()?;
        let reply = self.wire.http(request).await?;
        decode_http(endpoint, &reply)
    }
}

impl<W: Wire> HuntClient for UiClient<W> {
    fn transport(&self) -> TransportKind {
        self.transport
    }

    async fn call<E: Endpoint>(&self, endpoint: &E) -> Result<E::Response, HuntApiError> {
        match self.transport {
            TransportKind::LoopbackHttp => self.via_http(endpoint).await,
            TransportKind::DesktopIpc => match endpoint.ipc_request() {
                Some(request) => {
                    let body = self.wire.invoke(request).await?;
                    decode_ipc::<E>(&body)
                }
                None => self.via_http(endpoint).await,
            },
            TransportKind::StaticSnapshot => {
                let file = snapshot_file_for(endpoint)?;
                let path = format!("{}/{file}", self.snapshot_base.trim_end_matches('/'));
                let body = self.wire.fetch_static(path).await?;
                decode_snapshot::<E>(&body)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};

    use hunt_api::routes::{CreateAnswer, GetStats, ListApplications, ListThreads};
    use hunt_api::{IpcResponse, NewCandidateAnswer};

    use super::*;

    fn block_on<F: Future>(future: F) -> F::Output {
        let mut future = pin!(future);
        let mut cx = Context::from_waker(Waker::noop());
        match future.as_mut().poll(&mut cx) {
            Poll::Ready(value) => value,
            Poll::Pending => panic!("synthetic wire never suspends"),
        }
    }

    #[derive(Debug, Default)]
    struct FakeWire {
        calls: RefCell<Vec<String>>,
        body: String,
    }

    impl Wire for FakeWire {
        async fn http(&self, request: HttpRequest) -> Result<HttpReply, HuntApiError> {
            self.calls
                .borrow_mut()
                .push(format!("{} {}", request.method.as_str(), request.path));
            Ok(HttpReply {
                status: 200,
                body: self.body.clone(),
            })
        }

        async fn invoke(&self, request: IpcRequest) -> Result<String, HuntApiError> {
            self.calls
                .borrow_mut()
                .push(format!("invoke {}", request.command()));
            Ok(self.body.clone())
        }

        async fn fetch_static(&self, path: String) -> Result<String, HuntApiError> {
            self.calls.borrow_mut().push(format!("static {path}"));
            Ok(self.body.clone())
        }
    }

    fn ledger_json() -> String {
        serde_json::json!({
            "schemaVersion": 1, "updatedAt": "2026-12-17T00:00:00Z", "dailyGoal": 100,
            "campaignName": "Synthetic", "applications": []
        })
        .to_string()
    }

    #[test]
    fn each_transport_routes_through_its_wire() {
        let loopback = UiClient::loopback(FakeWire {
            body: ledger_json(),
            ..FakeWire::default()
        });
        let ledger = block_on(loopback.call(&ListApplications)).unwrap();
        assert_eq!(ledger.daily_goal, 100);
        assert_eq!(*loopback.wire().calls.borrow(), ["GET /api/applications"]);

        let snapshot = UiClient::snapshot(
            FakeWire {
                body: ledger_json(),
                ..FakeWire::default()
            },
            "./data/",
        );
        block_on(snapshot.call(&ListApplications)).unwrap();
        assert_eq!(
            *snapshot.wire().calls.borrow(),
            ["static ./data/applications.json"]
        );

        let envelope = serde_json::to_string(&IpcResponse::ok(Vec::<()>::new())).unwrap();
        let desktop = UiClient::desktop(FakeWire {
            body: envelope,
            ..FakeWire::default()
        });
        let threads = block_on(desktop.call(&ListThreads)).unwrap();
        assert!(threads.is_empty());
        assert_eq!(*desktop.wire().calls.borrow(), ["invoke list_threads"]);
    }

    #[test]
    fn desktop_falls_back_to_loopback_for_http_only_routes() {
        let desktop = UiClient::desktop(FakeWire {
            body: ledger_json(),
            ..FakeWire::default()
        });
        block_on(desktop.call(&ListApplications)).unwrap();
        assert_eq!(*desktop.wire().calls.borrow(), ["GET /api/applications"]);
    }

    #[test]
    fn snapshot_refuses_writes_and_bad_bodies_are_decode_errors() {
        let snapshot = UiClient::snapshot(FakeWire::default(), "./data");
        let write = CreateAnswer(NewCandidateAnswer {
            id: None,
            question_pattern: "q".to_owned(),
            category: None,
            status: None,
            answer_text: None,
            notes: None,
            hit_count: None,
        });
        assert_eq!(
            block_on(snapshot.call(&write)).unwrap_err(),
            HuntApiError::ReadOnlySnapshot {
                operation: "create_answer"
            }
        );
        assert!(snapshot.wire().calls.borrow().is_empty());

        let broken = UiClient::loopback(FakeWire {
            body: "{\"byAts\":".to_owned(),
            ..FakeWire::default()
        });
        assert!(matches!(
            block_on(broken.call(&GetStats)),
            Err(HuntApiError::Decode {
                what: "get_stats",
                ..
            })
        ));
    }
}
