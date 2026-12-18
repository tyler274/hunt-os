//! Host for the committed `apps/ui/static/assets/wasm/hunt_wasm_bg.wasm` module.
//!
//! The browser loads that file through `hunt_wasm.js`. This host implements the
//! three imports that glue file provides (`Error`, `throw`, and the externref
//! table preamble) and calls the same exports with the same argument order, so
//! a stale bundle fails this gate instead of matching the native crate by
//! construction. The module owns its externref table; the host only stores the
//! `Error` objects the imports return.

use std::path::Path;

use wasmtime::{
    Config, Engine, Error as WasmError, ExternRef, Instance, Linker, Module, Ref, Rooted, Store,
    Table,
};

/// Slots `hunt_wasm.js` writes before any export runs.
const EXTERNREF_UNDEFINED: u32 = 0;
const EXTERNREF_NULL_SLOT: u32 = 1024;
const EXTERNREF_NULL: u32 = 1025;
const EXTERNREF_TRUE: u32 = 1026;
const EXTERNREF_FALSE: u32 = 1027;

const IMPORT_MODULE: &str = "./hunt_wasm_bg.js";

/// One loaded browser bundle.
pub(crate) struct WasmBundle {
    engine: Engine,
    module: Module,
}

/// One `LedgerEngine` living in the module, plus the memory it allocates into.
pub(crate) struct WasmEngine {
    store: Store<Host>,
    instance: Instance,
    ptr: u32,
}

/// What a throwing export becomes. `message` is `Error.prototype.message`.
#[derive(Debug)]
pub(crate) enum WasmOutcome {
    Ok(String),
    Err(String),
}

#[derive(Debug)]
struct Host {
    thrown: Option<String>,
    /// Set once the module is instantiated. `__wbindgen_start` calls the
    /// externref preamble before `instantiate` returns, so the table has to
    /// be found from the store rather than from the finished instance.
    instance: Option<Instance>,
}

impl WasmBundle {
    /// Compiles the committed module. The file bytes are what the browser loads.
    pub(crate) fn open(path: &Path) -> Result<Self, String> {
        let mut config = Config::new();
        config.wasm_reference_types(true);
        config.wasm_multi_value(true);
        config.wasm_bulk_memory(true);
        config.consume_fuel(false);
        let engine = Engine::new(&config).map_err(|err| format!("wasmtime: {err}"))?;
        let bytes = std::fs::read(path).map_err(|err| {
            format!(
                "failed to read the committed WASM module {}: {err}",
                path.display()
            )
        })?;
        let module = Module::from_binary(&engine, &bytes)
            .map_err(|err| format!("the committed WASM module failed to compile: {err}"))?;
        Ok(Self { engine, module })
    }

    fn instantiate(&self) -> Result<(Store<Host>, Instance), String> {
        let mut store = Store::new(
            &self.engine,
            Host {
                thrown: None,
                instance: None,
            },
        );
        let mut linker = Linker::new(&self.engine);
        linker
            .func_wrap(
                IMPORT_MODULE,
                "__wbg_Error_208446807d0d1e30",
                |mut caller: wasmtime::Caller<'_, Host>,
                 ptr: i32,
                 len: i32|
                 -> Result<Option<Rooted<ExternRef>>, WasmError> {
                    let message = read_string(&mut caller, ptr, len)?;
                    // The glue returns this object from the externref table. The
                    // message lives on the ref so a thrown export reports that
                    // string and never a partial JSON result.
                    Ok(Some(ExternRef::new(&mut caller, message)?))
                },
            )
            .map_err(|err| format!("wasm host: {err}"))?;
        linker
            .func_wrap(
                IMPORT_MODULE,
                "__wbg___wbindgen_throw_4c88d8bf264fd984",
                |mut caller: wasmtime::Caller<'_, Host>, ptr: i32, len: i32| {
                    let message = read_string(&mut caller, ptr, len)?;
                    caller.data_mut().thrown = Some(message.clone());
                    Err::<(), _>(WasmError::msg(message))
                },
            )
            .map_err(|err| format!("wasm host: {err}"))?;
        linker
            .func_wrap(
                IMPORT_MODULE,
                "__wbindgen_init_externref_table",
                |mut caller: wasmtime::Caller<'_, Host>| -> Result<(), WasmError> {
                    let table = table(&mut caller)?;
                    for slot in [
                        EXTERNREF_UNDEFINED,
                        EXTERNREF_NULL_SLOT,
                        EXTERNREF_NULL,
                        EXTERNREF_TRUE,
                        EXTERNREF_FALSE,
                    ] {
                        table.set(&mut caller, u64::from(slot), Ref::Extern(None))?;
                    }
                    Ok(())
                },
            )
            .map_err(|err| format!("wasm host: {err}"))?;
        let instance = linker
            .instantiate_pre(&self.module)
            .map_err(|err| format!("the committed WASM module failed to instantiate: {err}"))?
            .instantiate(&mut store)
            .map_err(|err| format!("the committed WASM module failed to instantiate: {err}"))?;
        store.data_mut().instance = Some(instance);
        let start = instance
            .get_typed_func::<(), ()>(&mut store, "__wbindgen_start")
            .map_err(|err| format!("committed WASM module has no __wbindgen_start: {err}"))?;
        start
            .call(&mut store, ())
            .map_err(|err| format!("__wbindgen_start failed: {err}"))?;
        Ok((store, instance))
    }

    /// `engineInfo()` JSON from the committed module.
    pub(crate) fn engine_info(&self) -> Result<String, String> {
        let (mut store, instance) = self.instantiate()?;
        let info = instance
            .get_typed_func::<(), (i32, i32)>(&mut store, "engineInfo")
            .map_err(|err| format!("committed WASM module has no engineInfo: {err}"))?;
        let (ptr, len) = info
            .call(&mut store, ())
            .map_err(|err| format!("engineInfo() failed: {err}"))?;
        let text = read_memory(&mut store, &instance, ptr, len)?;
        free(&mut store, &instance, ptr, len)?;
        Ok(text)
    }

    /// `new LedgerEngine(ledger_json)`.
    pub(crate) fn ledger(&self, ledger_json: &str) -> Result<WasmEngine, String> {
        let (mut store, instance) = self.instantiate()?;
        let (ptr, len) = pass_string(&mut store, &instance, ledger_json)?;
        let constructor = instance
            .get_typed_func::<(i32, i32), (i32, i32, i32)>(&mut store, "ledgerengine_new")
            .map_err(|err| format!("committed WASM module has no ledgerengine_new: {err}"))?;
        let (engine_ptr, exn, is_err) = constructor
            .call(&mut store, (ptr, len))
            .map_err(|err| format!("LedgerEngine constructor trapped: {err}"))?;
        if is_err != 0 {
            let message = take_error(&mut store, &instance, exn)?;
            return Err(format!(
                "LedgerEngine failed to load the demo ledger: {message}"
            ));
        }
        Ok(WasmEngine {
            store,
            instance,
            ptr: u32::try_from(engine_ptr)
                .map_err(|err| format!("LedgerEngine pointer does not fit: {err}"))?,
        })
    }
}

impl WasmEngine {
    pub(crate) fn stats_json(&mut self, today: &str) -> Result<WasmOutcome, String> {
        self.one_string("ledgerengine_statsJson", today)
    }

    pub(crate) fn dashboard_stats_json(&mut self, today: &str) -> Result<WasmOutcome, String> {
        self.one_string("ledgerengine_dashboardStatsJson", today)
    }

    pub(crate) fn charts_json(&mut self, today: &str) -> Result<WasmOutcome, String> {
        self.one_string("ledgerengine_chartsJson", today)
    }

    pub(crate) fn view_json(&mut self, query: &str) -> Result<WasmOutcome, String> {
        self.one_string("ledgerengine_viewJson", query)
    }

    pub(crate) fn search_json(&mut self, query: &str, limit: u32) -> Result<WasmOutcome, String> {
        let (ptr, len) = pass_string(&mut self.store, &self.instance, query)?;
        let function = self
            .instance
            .get_typed_func::<(i32, i32, i32, i32), (i32, i32, i32, i32)>(
                &mut self.store,
                "ledgerengine_searchJson",
            )
            .map_err(|err| {
                format!("committed WASM module has no ledgerengine_searchJson: {err}")
            })?;
        // The JS glue converts the limit with `+limit` and passes the integer.
        let ret = function.call(
            &mut self.store,
            (
                i32::try_from(self.ptr).map_err(|err| format!("pointer: {err}"))?,
                ptr,
                len,
                i32::try_from(limit)
                    .map_err(|err| format!("search limit does not fit an i32: {err}"))?,
            ),
        );
        self.finish_string(ret)
    }

    pub(crate) fn apply_queue_json(
        &mut self,
        query: &str,
        today: &str,
    ) -> Result<WasmOutcome, String> {
        let (ptr0, len0) = pass_string(&mut self.store, &self.instance, query)?;
        let (ptr1, len1) = pass_string(&mut self.store, &self.instance, today)?;
        let function = self
            .instance
            .get_typed_func::<(i32, i32, i32, i32, i32), (i32, i32, i32, i32)>(
                &mut self.store,
                "ledgerengine_applyQueueJson",
            )
            .map_err(|err| {
                format!("committed WASM module has no ledgerengine_applyQueueJson: {err}")
            })?;
        let ret = function.call(
            &mut self.store,
            (
                i32::try_from(self.ptr).map_err(|err| format!("pointer: {err}"))?,
                ptr0,
                len0,
                ptr1,
                len1,
            ),
        );
        self.finish_string(ret)
    }

    fn one_string(&mut self, export: &str, arg: &str) -> Result<WasmOutcome, String> {
        let (ptr, len) = pass_string(&mut self.store, &self.instance, arg)?;
        let function = self
            .instance
            .get_typed_func::<(i32, i32, i32), (i32, i32, i32, i32)>(&mut self.store, export)
            .map_err(|err| format!("committed WASM module has no {export}: {err}"))?;
        let ret = function.call(
            &mut self.store,
            (
                i32::try_from(self.ptr)
                    .map_err(|err| format!("LedgerEngine pointer does not fit an i32: {err}"))?,
                ptr,
                len,
            ),
        );
        self.finish_string(ret)
    }

    /// Turns a string-returning export into text, or into the thrown `Error` message.
    /// A thrown export does not yield its string; the error object is taken instead.
    fn finish_string(
        &mut self,
        ret: Result<(i32, i32, i32, i32), WasmError>,
    ) -> Result<WasmOutcome, String> {
        let (ptr, len, exn, is_err) = ret.map_err(|err| {
            self.store
                .data()
                .thrown
                .clone()
                .unwrap_or_else(|| format!("WASM export trapped: {err}"))
        })?;
        if is_err != 0 {
            return Ok(WasmOutcome::Err(take_error(
                &mut self.store,
                &self.instance,
                exn,
            )?));
        }
        let text = read_memory(&mut self.store, &self.instance, ptr, len)?;
        free(&mut self.store, &self.instance, ptr, len)?;
        Ok(WasmOutcome::Ok(text))
    }
}

impl Drop for WasmEngine {
    fn drop(&mut self) {
        if self.ptr == 0 {
            return;
        }
        if let Ok(free_engine) = self
            .instance
            .get_typed_func::<(i32, i32), ()>(&mut self.store, "__wbg_ledgerengine_free")
        {
            let _ = free_engine.call(&mut self.store, (i32::try_from(self.ptr).unwrap_or(0), 0));
        }
        self.ptr = 0;
    }
}

fn pass_string(
    store: &mut Store<Host>,
    instance: &Instance,
    text: &str,
) -> Result<(i32, i32), String> {
    let bytes = text.as_bytes();
    let malloc = instance
        .get_typed_func::<(i32, i32), i32>(&mut *store, "__wbindgen_malloc")
        .map_err(|err| format!("committed WASM module has no __wbindgen_malloc: {err}"))?;
    let len =
        i32::try_from(bytes.len()).map_err(|err| format!("WASM string is too long: {err}"))?;
    let ptr = malloc
        .call(&mut *store, (len, 1))
        .map_err(|err| format!("__wbindgen_malloc failed: {err}"))?;
    write_memory(store, instance, ptr, bytes)?;
    Ok((ptr, len))
}

fn free(store: &mut Store<Host>, instance: &Instance, ptr: i32, len: i32) -> Result<(), String> {
    if ptr == 0 && len == 0 {
        return Ok(());
    }
    let free = instance
        .get_typed_func::<(i32, i32, i32), ()>(&mut *store, "__wbindgen_free")
        .map_err(|err| format!("committed WASM module has no __wbindgen_free: {err}"))?;
    free.call(&mut *store, (ptr, len, 1))
        .map_err(|err| format!("__wbindgen_free failed: {err}"))
}

fn take_error(store: &mut Store<Host>, instance: &Instance, index: i32) -> Result<String, String> {
    let slot = u64::try_from(index)
        .map_err(|err| format!("WASM error index {index} is negative: {err}"))?;
    let table = table_of(store, instance)?;
    let value = table
        .get(&mut *store, slot)
        .ok_or_else(|| format!("WASM error index {slot} is outside the externref table"))?;
    let rooted = match value {
        Ref::Extern(Some(value)) => value,
        _ => return Err(format!("WASM error index {slot} is not an Error")),
    };
    let message = rooted
        .data(&mut *store)
        .map_err(|err| format!("WASM error was unrooted: {err}"))?
        .and_then(|data| data.downcast_ref::<String>().cloned())
        .ok_or_else(|| format!("WASM error index {slot} has no message"))?;
    if let Ok(dealloc) =
        instance.get_typed_func::<i32, ()>(&mut *store, "__externref_table_dealloc")
    {
        let _ = dealloc.call(&mut *store, index);
    }
    Ok(message)
}

fn read_string(
    caller: &mut wasmtime::Caller<'_, Host>,
    ptr: i32,
    len: i32,
) -> Result<String, WasmError> {
    let memory = caller
        .get_export("memory")
        .and_then(|export| export.into_memory())
        .ok_or_else(|| WasmError::msg("committed WASM module exports no memory"))?;
    let start = usize::try_from(ptr)
        .map_err(|err| WasmError::msg(format!("negative string pointer: {err}")))?;
    let len = usize::try_from(len)
        .map_err(|err| WasmError::msg(format!("negative string length: {err}")))?;
    let mut bytes = vec![0; len];
    memory.read(caller, start, &mut bytes)?;
    String::from_utf8(bytes).map_err(|err| WasmError::msg(err.to_string()))
}

fn read_memory(
    store: &mut Store<Host>,
    instance: &Instance,
    ptr: i32,
    len: i32,
) -> Result<String, String> {
    let memory = instance
        .get_memory(&mut *store, "memory")
        .ok_or_else(|| "committed WASM module exports no memory".to_owned())?;
    let start = usize::try_from(ptr).map_err(|err| format!("WASM pointer {ptr}: {err}"))?;
    let len = usize::try_from(len).map_err(|err| format!("WASM length {len}: {err}"))?;
    let mut bytes = vec![0; len];
    memory
        .read(&mut *store, start, &mut bytes)
        .map_err(|err| format!("failed to read WASM memory: {err}"))?;
    String::from_utf8(bytes).map_err(|err| format!("WASM string is not UTF-8: {err}"))
}

fn write_memory(
    store: &mut Store<Host>,
    instance: &Instance,
    ptr: i32,
    bytes: &[u8],
) -> Result<(), String> {
    let memory = instance
        .get_memory(&mut *store, "memory")
        .ok_or_else(|| "committed WASM module exports no memory".to_owned())?;
    let start = usize::try_from(ptr).map_err(|err| format!("WASM pointer {ptr}: {err}"))?;
    memory
        .write(&mut *store, start, bytes)
        .map_err(|err| format!("failed to write WASM memory: {err}"))
}

fn table(caller: &mut wasmtime::Caller<'_, Host>) -> Result<Table, WasmError> {
    let instance = caller
        .data()
        .instance
        .ok_or_else(|| WasmError::msg("committed WASM module is not instantiated"))?;
    instance
        .get_table(&mut *caller, "__wbindgen_externrefs")
        .ok_or_else(|| WasmError::msg("committed WASM module exports no externref table"))
}

fn table_of(store: &mut Store<Host>, instance: &Instance) -> Result<Table, String> {
    instance
        .get_table(&mut *store, "__wbindgen_externrefs")
        .ok_or_else(|| "committed WASM module exports no externref table".to_owned())
}
