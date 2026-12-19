//! **Vault & Sync**: WebCrypto unlock of the published envelope and gated Pages export.
//!
//! The envelope loads from `./data/encrypted-vault.json`. Sync re-reads that
//! file plus `GET /api/demo/info` and `GET /api/apply/vault-status`. Unlock
//! reads the passphrase from the DOM, decrypts in-browser, and wipes the
//! input immediately. The passphrase is never stored in a signal, logged, or
//! exported. Pages publish runs the zero-PII gate on `GET /api/applications`
//! first; a rejected payload is shown as rejected and is not published.
//! `hunt serve` has no `POST /api/publish` or `POST /api/sync`. Desktop IPC
//! exposes `publish_pages`. A static snapshot shows envelope metadata and
//! refuses unlock and publish. A missing host shows one unavailable state.

use hunt_api::routes::{GetApplyVaultStatus, GetDemoInfo, ListApplications};
use hunt_api::{HuntApiError, HuntClient, IpcRequest, TransportKind};
use leptos::ev::SubmitEvent;
use leptos::prelude::*;
use leptos::task::spawn_local;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;

use crate::browser::loopback_client;
use crate::client::Wire;
use crate::vault::{
    availability_copy, can_begin_unlock, decide_publish, gate_ledger_export, lock_state,
    mode_from_failed_host_probe, mode_from_probe, parse_envelope, parse_snapshot_payload,
    unlock_failed_state, ExportGateOutcome, PublishDecision, VaultEnvelopeMeta, VaultLoad,
    VaultMode, VaultSnapshotData, VaultUnlockState, HOST_UNAVAILABLE, HTTP_PUBLISH_UNAVAILABLE,
    STATIC_PUBLISH_REFUSAL, STATIC_UNLOCK_REFUSAL, VAULT_ENVELOPE_PATH,
};

#[wasm_bindgen(inline_js = r#"
export async function decrypt_vault_js(envelope_json, passphrase) {
    const envelope = JSON.parse(envelope_json);
    if (!envelope || typeof envelope !== 'object') throw new Error('No encrypted vault envelope loaded.');
    if (!passphrase) throw new Error('Passphrase is required.');
    if (envelope.version !== 1 || envelope.kdf !== 'PBKDF2-SHA256' || envelope.cipher !== 'AES-256-GCM') {
        throw new Error('Unsupported encrypted vault envelope format.');
    }
    if (!window.crypto || !window.crypto.subtle) throw new Error('WebCrypto subtle API requires HTTPS or localhost.');
    const b64ToBytes = (b64) => Uint8Array.from(atob(b64), c => c.charCodeAt(0));
    const salt = b64ToBytes(envelope.salt_b64);
    const iv = b64ToBytes(envelope.iv_b64);
    const ciphertext = b64ToBytes(envelope.ciphertext_b64);
    const iterations = Number(envelope.iterations || 210000);
    const enc = new TextEncoder();
    const keyMaterial = await window.crypto.subtle.importKey('raw', enc.encode(passphrase), 'PBKDF2', false, ['deriveKey']);
    const aesKey = await window.crypto.subtle.deriveKey(
        { name: 'PBKDF2', salt, iterations, hash: 'SHA-256' },
        keyMaterial,
        { name: 'AES-GCM', length: 256 },
        false,
        ['decrypt']
    );
    let plainBuf;
    try {
        plainBuf = await window.crypto.subtle.decrypt({ name: 'AES-GCM', iv }, aesKey, ciphertext);
    } catch (_) {
        throw new Error('Decryption failed: invalid passphrase or tampered ciphertext.');
    }
    return new TextDecoder().decode(plainBuf);
}
"#)]
extern "C" {
    fn decrypt_vault_js(envelope_json: &str, passphrase: &str) -> js_sys::Promise;
}

fn missing_host(error: &HuntApiError) -> bool {
    matches!(
        error,
        HuntApiError::ReadOnlySnapshot { .. }
            | HuntApiError::Transport(_)
            | HuntApiError::Http {
                status: 0 | 404 | 405 | 502 | 503,
                ..
            }
    )
}

fn js_error_message(err: JsValue) -> String {
    err.as_string()
        .or_else(|| {
            err.dyn_ref::<js_sys::Error>()
                .map(|error| String::from(error.message()))
        })
        .unwrap_or_else(|| "Vault unlock failed.".to_owned())
}

fn passphrase_input() -> Option<web_sys::HtmlInputElement> {
    let document = web_sys::window()?.document()?;
    document
        .get_element_by_id("vault-passphrase")?
        .dyn_into()
        .ok()
}

fn wipe_passphrase() {
    if let Some(input) = passphrase_input() {
        input.set_value("");
    }
}

fn read_json_file(file: web_sys::File, on_text: impl Fn(String) + 'static) {
    let Ok(reader) = web_sys::FileReader::new() else {
        return;
    };
    let reader_for_load = reader.clone();
    let on_load = Closure::once(move |_: web_sys::Event| {
        if let Ok(text) = reader_for_load.result() {
            if let Some(source) = text.as_string() {
                on_text(source);
            }
        }
    });
    reader.set_onload(Some(on_load.as_ref().unchecked_ref()));
    on_load.forget();
    let _ = reader.read_as_text(&file);
}

async fn fetch_envelope() -> Option<hunt_api::EncryptedVaultEnvelope> {
    let client = loopback_client();
    let raw = client
        .wire()
        .fetch_static(VAULT_ENVELOPE_PATH.to_owned())
        .await
        .ok()?;
    parse_envelope(&raw).ok()
}

async fn load_vault() -> VaultLoad {
    let client = loopback_client();
    let snapshot = client.transport() == TransportKind::StaticSnapshot;
    let envelope = fetch_envelope().await;
    let meta = envelope.as_ref().map(VaultEnvelopeMeta::from_envelope);

    if snapshot {
        let mode = VaultMode::Static;
        return VaultLoad {
            mode,
            envelope,
            availability: availability_copy(mode, meta.as_ref()),
            meta,
            credential_vault_hint: None,
        };
    }

    let demo_info = client.call(&GetDemoInfo).await;
    let mode = match &demo_info {
        Ok(info) => mode_from_probe(false, info.demo || info.demo_mode, false),
        Err(_) => mode_from_failed_host_probe(envelope.is_some()),
    };

    let credential_vault_hint = if matches!(mode, VaultMode::Live | VaultMode::Demo) {
        client
            .call(&GetApplyVaultStatus)
            .await
            .ok()
            .map(|status| status.hint)
            .filter(|hint| !hint.trim().is_empty())
    } else {
        None
    };

    VaultLoad {
        mode,
        envelope,
        availability: availability_copy(mode, meta.as_ref()),
        meta,
        credential_vault_hint,
    }
}

async fn decrypt_envelope(
    envelope: &hunt_api::EncryptedVaultEnvelope,
    passphrase: &str,
) -> Result<VaultSnapshotData, String> {
    let envelope_json = serde_json::to_string(envelope)
        .map_err(|_err| "Encrypted vault envelope could not be serialized.".to_owned())?;
    let promise = decrypt_vault_js(&envelope_json, passphrase);
    let value = JsFuture::from(promise).await.map_err(js_error_message)?;
    let plain = value
        .as_string()
        .ok_or_else(|| "Decrypted vault payload was not text.".to_owned())?;
    parse_snapshot_payload(&plain)
}

/// The Vault and Sync tab. `active` is true while its panel is the selected one.
#[component]
pub fn VaultView(#[prop(into)] active: Signal<bool>) -> impl IntoView {
    let mode = RwSignal::new(VaultMode::Static);
    let unlock = RwSignal::new(VaultUnlockState::Locked);
    let loaded = RwSignal::new(false);
    let envelope = RwSignal::new(None::<hunt_api::EncryptedVaultEnvelope>);
    let availability = RwSignal::new(String::from("Checking for ./data/encrypted-vault.json…"));
    let credential_hint = RwSignal::new(None::<String>);
    let snapshot = RwSignal::new(VaultSnapshotData::default());
    let error = RwSignal::new(None::<String>);
    let publish_status = RwSignal::new(None::<(String, bool)>);
    let busy = RwSignal::new(false);

    let apply_load = move |next: VaultLoad| {
        mode.set(next.mode);
        envelope.set(next.envelope);
        availability.set(next.availability);
        credential_hint.set(next.credential_vault_hint);
        loaded.set(true);
        if next.mode.refuses_unlock() {
            unlock.set(VaultUnlockState::Locked);
            snapshot.set(VaultSnapshotData::default());
            wipe_passphrase();
        }
    };

    let refresh = move || {
        spawn_local(async move {
            apply_load(load_vault().await);
        });
    };

    Effect::new(move |_| {
        if active.get() {
            refresh();
        }
    });

    let on_unlock = move |event: SubmitEvent| {
        event.prevent_default();
        error.set(None);
        let current_mode = mode.get_untracked();
        if current_mode == VaultMode::HostMissing {
            error.set(Some(HOST_UNAVAILABLE.to_owned()));
            wipe_passphrase();
            return;
        }
        if current_mode.refuses_unlock() {
            error.set(Some(STATIC_UNLOCK_REFUSAL.to_owned()));
            wipe_passphrase();
            return;
        }
        let has_envelope = envelope.get_untracked().is_some();
        if !can_begin_unlock(current_mode, unlock.get_untracked(), has_envelope) {
            error.set(Some("No encrypted vault envelope loaded.".to_owned()));
            wipe_passphrase();
            return;
        }
        let Some(input) = passphrase_input() else {
            error.set(Some("Passphrase input is unavailable.".to_owned()));
            return;
        };
        let passphrase = input.value();
        input.set_value("");
        if passphrase.is_empty() {
            error.set(Some("Passphrase is required.".to_owned()));
            return;
        }
        let Some(current_envelope) = envelope.get_untracked() else {
            error.set(Some("No encrypted vault envelope loaded.".to_owned()));
            return;
        };
        unlock.set(VaultUnlockState::Unlocking);
        busy.set(true);
        spawn_local(async move {
            match decrypt_envelope(&current_envelope, &passphrase).await {
                Ok(data) => {
                    snapshot.set(data);
                    unlock.set(VaultUnlockState::Unlocked);
                    error.set(None);
                }
                Err(message) => {
                    snapshot.set(VaultSnapshotData::default());
                    unlock.set(unlock_failed_state());
                    error.set(Some(message));
                }
            }
            wipe_passphrase();
            busy.set(false);
        });
    };

    let on_lock = move |_| {
        snapshot.set(VaultSnapshotData::default());
        unlock.set(lock_state());
        error.set(None);
        wipe_passphrase();
    };

    let on_file = move |event: leptos::ev::Event| {
        let Some(target) = event.target() else {
            return;
        };
        let Ok(input) = target.dyn_into::<web_sys::HtmlInputElement>() else {
            return;
        };
        let Some(files) = input.files() else {
            return;
        };
        let Some(file) = files.get(0) else {
            return;
        };
        read_json_file(file, move |raw| match parse_envelope(&raw) {
            Ok(parsed) => {
                let meta = VaultEnvelopeMeta::from_envelope(&parsed);
                envelope.set(Some(parsed));
                if mode.get_untracked() == VaultMode::HostMissing {
                    availability.set(HOST_UNAVAILABLE.to_owned());
                } else {
                    availability.set(availability_copy(mode.get_untracked(), Some(&meta)));
                }
                error.set(None);
            }
            Err(message) => error.set(Some(message)),
        });
    };

    let on_sync = move |_| {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        spawn_local(async move {
            apply_load(load_vault().await);
            publish_status.set(Some((
                "Synced envelope metadata, demo info, and credential vault status.".to_owned(),
                false,
            )));
            busy.set(false);
        });
    };

    let on_publish = move |_| {
        if busy.get_untracked() {
            return;
        }
        let current_mode = mode.get_untracked();
        if current_mode == VaultMode::HostMissing {
            publish_status.set(Some((HOST_UNAVAILABLE.to_owned(), true)));
            return;
        }
        if current_mode.refuses_publish() {
            publish_status.set(Some((STATIC_PUBLISH_REFUSAL.to_owned(), true)));
            return;
        }
        busy.set(true);
        spawn_local(async move {
            let client = loopback_client();
            let gate = match client.call(&ListApplications).await {
                Ok(file) => gate_ledger_export(&file),
                Err(error) if missing_host(&error) => {
                    publish_status.set(Some((HOST_UNAVAILABLE.to_owned(), true)));
                    busy.set(false);
                    return;
                }
                Err(_) => ExportGateOutcome::Rejected(crate::vault::PiiViolation {
                    field: "applications",
                    kind: crate::vault::PiiKind::SecretTokenPrefix,
                }),
            };
            match decide_publish(current_mode, gate) {
                PublishDecision::Refused { reason } => {
                    publish_status.set(Some((reason.to_owned(), true)));
                }
                PublishDecision::Rejected(violation) => {
                    publish_status.set(Some((
                        PublishDecision::Rejected(violation).status_line(),
                        true,
                    )));
                }
                PublishDecision::Ready => {
                    let request = IpcRequest::PublishPages(hunt_api::PublishPagesParams {
                        out_dir: std::path::PathBuf::from("docs"),
                        ui_dir: None,
                        encrypt_passphrase_env: None,
                        daily_goal: None,
                        campaign_name: None,
                        updated_at: None,
                    });
                    match client.wire().invoke(request).await {
                        Ok(_) => publish_status.set(Some((
                            "Pages publish completed on the desktop host.".to_owned(),
                            false,
                        ))),
                        Err(_) => {
                            publish_status.set(Some((HTTP_PUBLISH_UNAVAILABLE.to_owned(), false)))
                        }
                    }
                }
            }
            busy.set(false);
        });
    };

    view! {
        <div class="vault-card" data-testid="vault-view">
            <div class="card-head">
                <div class="vault-title-lockup">
                    <img
                        class="vault-shield-icon"
                        src="./assets/brand/vault-shield.svg"
                        alt="HuntOS WebCrypto Vault Shield"
                        width="54"
                        height="54"
                    />
                    <div>
                        <h2>"Encrypted Sync Vault (WebCrypto AES-256-GCM)"</h2>
                        <p class="card-desc">
                            "Decrypts "
                            <code>"./data/encrypted-vault.json"</code>
                            " locally in browser memory via PBKDF2-SHA256 + AES-256-GCM — zero backend servers"
                        </p>
                    </div>
                </div>
                <div>
                    <span
                        id="vault-status-pill"
                        class=move || mode.get().pill_class(unlock.get())
                    >
                        {move || mode.get().pill(unlock.get())}
                    </span>
                    <button
                        id="vault-lock-btn"
                        class="btn"
                        class:hidden=move || unlock.get() != VaultUnlockState::Unlocked
                        type="button"
                        on:click=on_lock
                    >
                        "Lock Vault"
                    </button>
                </div>
            </div>

            <div class="vault-form-wrap">
                <button
                    id="vault-sync-btn"
                    class="btn btn-sm"
                    type="button"
                    disabled=move || busy.get()
                    on:click=on_sync
                >
                    "Sync"
                </button>
                <button
                    id="vault-publish-btn"
                    class="btn btn-sm"
                    type="button"
                    disabled=move || busy.get() || mode.get().refuses_publish()
                    on:click=on_publish
                >
                    "Publish Pages"
                </button>
            </div>

            <Show when=move || publish_status.get().is_some()>
                <p
                    id="vault-publish-status"
                    class="vault-feedback"
                    class:is-error=move || publish_status.get().is_some_and(|(_, err)| err)
                    role="status"
                >
                    {move || publish_status.get().map(|(text, _)| text).unwrap_or_default()}
                </p>
            </Show>

            <div
                id="vault-locked-view"
                class="vault-form-wrap"
                class:hidden=move || unlock.get() == VaultUnlockState::Unlocked
            >
                <p id="vault-availability" class="card-desc">
                    {move || availability.get()}
                </p>
                <Show when=move || credential_hint.get().is_some()>
                    <p class="card-desc">{move || credential_hint.get().unwrap_or_default()}</p>
                </Show>
                <form id="vault-unlock-form" class="vault-form" on:submit=on_unlock>
                    <label class="field-label" for="vault-passphrase">"Vault Passphrase"</label>
                    <div class="vault-input-row">
                        <input
                            id="vault-passphrase"
                            class="search-input"
                            type="password"
                            placeholder="Enter passphrase to decrypt locally…"
                            autocomplete="off"
                            disabled=move || {
                                mode.get().refuses_unlock()
                                    || unlock.get() == VaultUnlockState::Unlocking
                            }
                        />
                        <button
                            id="vault-unlock-btn"
                            class="btn btn-primary"
                            type="submit"
                            disabled=move || {
                                busy.get()
                                    || mode.get().refuses_unlock()
                                    || unlock.get() == VaultUnlockState::Unlocking
                            }
                        >
                            {move || {
                                if unlock.get() == VaultUnlockState::Unlocking {
                                    "Unlocking…"
                                } else {
                                    "Unlock Vault"
                                }
                            }}
                        </button>
                    </div>
                    <div class="vault-file-row">
                        <label class="field-label-inline" for="vault-file-input">
                            "Or load a local encrypted-vault.json:"
                        </label>
                        <input
                            id="vault-file-input"
                            type="file"
                            accept=".json,application/json"
                            on:change=on_file
                        />
                    </div>
                    <p
                        id="vault-error"
                        class="vault-error"
                        class:hidden=move || error.get().is_none()
                        role="alert"
                    >
                        {move || error.get().unwrap_or_default()}
                    </p>
                </form>
            </div>

            <div
                id="vault-unlocked-view"
                class="vault-unlocked"
                class:hidden=move || unlock.get() != VaultUnlockState::Unlocked
            >
                <div class="vault-columns">
                    <section>
                        <h3>"Recruiter Threads (Email & LinkedIn)"</h3>
                        <div id="vault-threads" class="stack-list">
                            {move || {
                                let rows = snapshot.get().thread_rows();
                                if rows.is_empty() {
                                    view! {
                                        <div class="vault-item">
                                            "No recruiter threads stored in this vault snapshot."
                                        </div>
                                    }
                                        .into_any()
                                } else {
                                    rows.into_iter()
                                        .map(|row| {
                                            view! {
                                                <div class="vault-item">
                                                    <div class="vault-item-head">
                                                        <p class="vault-item-title">{row.company}</p>
                                                        <span class="pill tabular">{row.channel}</span>
                                                    </div>
                                                    <p class="vault-item-meta">
                                                        {format!(
                                                            "{} · {} message(s)",
                                                            row.counterpart, row.message_count
                                                        )}
                                                    </p>
                                                </div>
                                            }
                                        })
                                        .collect_view()
                                        .into_any()
                                }
                            }}
                        </div>
                    </section>
                    <section>
                        <h3>"Interview Prep Packs"</h3>
                        <div id="vault-prep-packs" class="stack-list">
                            {move || {
                                let rows = snapshot.get().pack_rows();
                                if rows.is_empty() {
                                    view! {
                                        <div class="vault-item">
                                            "No interview prep packs stored in this vault snapshot."
                                        </div>
                                    }
                                        .into_any()
                                } else {
                                    rows.into_iter()
                                        .map(|row| {
                                            view! {
                                                <div class="vault-item">
                                                    <div class="vault-item-head">
                                                        <p class="vault-item-title">{row.company}</p>
                                                        <span class="pill tabular">
                                                            {format!("{} topic(s)", row.topic_count)}
                                                        </span>
                                                    </div>
                                                    <p class="vault-item-meta">{row.resume_artifact}</p>
                                                </div>
                                            }
                                        })
                                        .collect_view()
                                        .into_any()
                                }
                            }}
                        </div>
                    </section>
                </div>
                <section class="vault-notes-section">
                    <h3>"Private Notes & Opportunity Context"</h3>
                    <div id="vault-private-notes" class="stack-list">
                        {move || {
                            let rows = snapshot.get().note_rows();
                            if rows.is_empty() {
                                view! {
                                    <div class="vault-item">
                                        "No private notes stored in this vault snapshot."
                                    </div>
                                }
                                    .into_any()
                            } else {
                                rows.into_iter()
                                    .map(|row| {
                                        view! {
                                            <div class="vault-item">
                                                <div class="vault-item-head">
                                                    <p class="vault-item-title">
                                                        {format!("{} — {}", row.company, row.role)}
                                                    </p>
                                                </div>
                                                <p class="vault-msg">{row.notes}</p>
                                            </div>
                                        }
                                    })
                                    .collect_view()
                                    .into_any()
                            }
                        }}
                    </div>
                </section>
            </div>
            <span class="hidden">{move || loaded.get().then_some("loaded")}</span>
        </div>
    }
}
