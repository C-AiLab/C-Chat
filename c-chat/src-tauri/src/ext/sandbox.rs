//! Extension wasm sandbox (card 3).
//!
//! #![allow(dead_code)] is deliberate: the loader and meter land here, and
//! card 4 (events/commands/quota) is the first real caller. Everything in this
//! file is exercised by its own tests today.
//!
//! ## What this is
//!
//! A *core* WebAssembly module runs in a store with:
//!   * no WASI, no filesystem, no clock, no random, no network;
//!   * **zero host imports** (a module that declares any import is refused —
//!     card 4 introduces the storage/send imports behind explicit grants);
//!   * a hard linear-memory ceiling;
//!   * a fuel budget per call, so a `loop {}` dies instead of hanging the app.
//!
//! ## The ABI (JSON in, JSON out — same shape as `wit/plugin.wit`)
//!
//!   * `memory`            — the guest's linear memory (required)
//!   * `cc_alloc(len) -> ptr`  — guest returns a buffer for the host to fill
//!   * `cc_handle(ptr, len) -> i64` — packed result: `(ptr << 32) | len`, `0` = empty
//!   * `cc_free(ptr, len)` — optional; called best-effort after each exchange
//!
//! The typed-component version of this contract is `wit/plugin.wit`; it stays
//! the target shape, and moving to it is a transport change, not an API change
//! (both sides speak JSON strings).

use wasmtime::{Config, Engine, Instance, Memory, Module, Store, StoreLimits, StoreLimitsBuilder};

/// A module larger than this is not an extension, it is a blob.
const MAX_MODULE_BYTES: usize = 32 * 1024 * 1024;
/// Linear-memory ceiling per instance (wasm pages are 64 KiB, so 256 pages).
const MAX_MEMORY_BYTES: usize = 16 * 1024 * 1024;
/// Fuel for one `cc_handle` call. Tuned to allow real work (~10^7 ops) while
/// killing runaway loops in well under a second on this machine.
pub const FUEL_PER_CALL: u64 = 20_000_000;
/// Input/output caps — a sandboxed call is a message, not a file transfer.
const MAX_INPUT: usize = 64 * 1024;
const MAX_OUTPUT: usize = 64 * 1024;

struct HostState {
    limits: StoreLimits,
}

fn engine() -> Result<&'static Engine, String> {
    static ENGINE: std::sync::OnceLock<Result<Engine, String>> = std::sync::OnceLock::new();
    match ENGINE.get_or_init(|| {
        let mut cfg = Config::new();
        cfg.consume_fuel(true);
        // Core modules only: the component-model feature is simply not compiled in.
        Engine::new(&cfg).map_err(|e| e.to_string())
    }) {
        Ok(e) => Ok(e),
        Err(e) => Err(format!("wasm engine init failed: {e}")),
    }
}

pub struct Sandbox {
    store: Store<HostState>,
    instance: Instance,
    memory: Memory,
}

impl std::fmt::Debug for Sandbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sandbox")
            .field("memory_bytes", &self.memory.data_size(&self.store))
            .finish_non_exhaustive()
    }
}

impl Sandbox {
    /// Compile + instantiate. Refuses oversized blobs, modules with imports
    /// and modules missing the ABI exports — all before any guest code runs.
    pub fn load(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > MAX_MODULE_BYTES {
            return Err(format!(
                "module is {} MiB, over the {} MiB cap",
                bytes.len() / (1024 * 1024),
                MAX_MODULE_BYTES / (1024 * 1024)
            ));
        }
        let engine = engine()?;
        let module = Module::from_binary(engine, bytes)
            .map_err(|e| format!("not a valid WebAssembly module: {e}"))?;

        let imports: Vec<String> = module
            .imports()
            .map(|i| format!("{}::{}", i.module(), i.name()))
            .collect();
        if !imports.is_empty() {
            return Err(format!(
                "module imports host functions ({}) — the sandbox exposes none yet; \
                 host calls arrive with explicit permission grants in the event layer",
                imports.join(", ")
            ));
        }

        let limits = StoreLimitsBuilder::new()
            .memory_size(MAX_MEMORY_BYTES)
            .build();
        let mut store = Store::new(engine, HostState { limits });
        store.limiter(|s| &mut s.limits);
        store
            .set_fuel(FUEL_PER_CALL)
            .map_err(|e| format!("fuel setup failed: {e}"))?;

        let instance = Instance::new(&mut store, &module, &[])
            .map_err(|e| format!("instantiation failed (memory over {MAX_MEMORY_BYTES} bytes?): {e}"))?;

        let memory = instance
            .get_memory(&mut store, "memory")
            .ok_or("module does not export its linear `memory`")?;
        // Probe the ABI up front so a broken package fails at load, not on the
        // first message that needs it.
        instance
            .get_typed_func::<i32, i32>(&mut store, "cc_alloc")
            .map_err(|_| "module does not export `cc_alloc(len) -> ptr`")?;
        instance
            .get_typed_func::<(i32, i32), i64>(&mut store, "cc_handle")
            .map_err(|_| "module does not export `cc_handle(ptr, len) -> i64`")?;

        Ok(Sandbox {
            store,
            instance,
            memory,
        })
    }

    /// One request/response exchange with the guest. `input` and the result are
    /// both JSON strings; a guest may return an empty string.
    pub fn handle(&mut self, input: &str) -> Result<String, String> {
        if input.len() > MAX_INPUT {
            return Err(format!(
                "input is {} bytes, over the {MAX_INPUT} byte cap",
                input.len()
            ));
        }
        let bytes = input.as_bytes();
        let len = bytes.len();

        let alloc = self
            .instance
            .get_typed_func::<i32, i32>(&mut self.store, "cc_alloc")
            .map_err(|_| "`cc_alloc` disappeared".to_string())?;
        let ptr = self
            .alloc(len, &alloc)?
            .ok_or("cc_alloc returned a null pointer")?;
        let mem_len = self.memory.data_size(&self.store);
        if ptr as usize + len > mem_len {
            return Err(format!(
                "cc_alloc returned {ptr} for {len} bytes, past the {mem_len}-byte memory"
            ));
        }

        // Only the reserved region is written; the guest cannot reach host
        // state, so a wrong pointer is a guest bug, not an escape.
        self.memory.data_mut(&mut self.store)[ptr as usize..ptr as usize + len]
            .copy_from_slice(bytes);

        self.store
            .set_fuel(FUEL_PER_CALL)
            .map_err(|e| format!("fuel reset failed: {e}"))?;
        let handle = self
            .instance
            .get_typed_func::<(i32, i32), i64>(&mut self.store, "cc_handle")
            .map_err(|_| "`cc_handle` disappeared".to_string())?;
        let packed = handle
            .call(&mut self.store, (ptr, len as i32))
            .map_err(|e| {
                let text = e.to_string();
                let out_of_fuel = matches!(
                    e.downcast_ref::<wasmtime::Trap>(),
                    Some(wasmtime::Trap::OutOfFuel)
                ) || text.contains("fuel");
                if out_of_fuel {
                    format!("guest exhausted its fuel budget ({FUEL_PER_CALL} units) — call aborted")
                } else {
                    format!("guest trapped: {text}")
                }
            })?;

        self.free(ptr, len as i32);

        let out_ptr = (packed >> 32) as u32 as usize;
        let out_len = (packed & 0xffff_ffff) as u32 as usize;
        if out_len == 0 {
            return Ok(String::new());
        }
        if out_len > MAX_OUTPUT {
            return Err(format!(
                "guest returned {out_len} bytes, over the {MAX_OUTPUT} byte cap"
            ));
        }
        let mem_len = self.memory.data_size(&self.store);
        if out_ptr + out_len > mem_len {
            return Err(format!(
                "guest returned a {out_len}-byte result at {out_ptr}, past the {mem_len}-byte memory"
            ));
        }
        let raw: Vec<u8> = self.memory.data(&self.store)[out_ptr..out_ptr + out_len].to_vec();
        self.free(out_ptr as i32, out_len as i32);
        String::from_utf8(raw).map_err(|_| "guest result is not UTF-8".to_string())
    }

    /// Fuel the guest has left after the last call (observability hook for the
    /// quota layer in card 4; `None` if fuel metering is off, which it never is).
    pub fn fuel_left(&self) -> Option<u64> {
        self.store.get_fuel().ok()
    }

    /// Bytes of linear memory currently mapped by the guest.
    pub fn memory_bytes(&self) -> usize {
        self.memory.data_size(&self.store)
    }

    fn alloc(
        &mut self,
        len: usize,
        f: &wasmtime::TypedFunc<i32, i32>,
    ) -> Result<Option<i32>, String> {
        if len == 0 {
            return Ok(Some(0));
        }
        f.call(&mut self.store, len as i32)
            .map(Some)
            .map_err(|e| format!("cc_alloc trapped: {e}"))
    }

    fn free(&mut self, ptr: i32, len: i32) {
        if let Ok(f) = self
            .instance
            .get_typed_func::<(i32, i32), ()>(&mut self.store, "cc_free")
        {
            let _ = f.call(&mut self.store, (ptr, len));
        }
    }
}

// ---------------------------------------------------------------------------
// Tests — inline WAT, no external toolchain
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn wat(src: &str) -> Vec<u8> {
        wat::parse_str(src).expect("fixture WAT must assemble")
    }

    /// Ignores the input, returns 7 bytes of JSON from a data segment.
    const ECHO_OK: &str = r#"
        (module
          (memory (export "memory") 2)
          (data (i32.const 2048) "{\"ok\":1}")
          (func (export "cc_alloc") (param i32) (result i32) (i32.const 1024))
          (func (export "cc_free") (param i32 i32))
          (func (export "cc_handle") (param i32 i32) (result i64)
            (i64.or (i64.shl (i64.const 2048) (i64.const 32)) (i64.const 8))
          )
        )
    "#;

    #[test]
    fn a_well_formed_module_runs_and_returns_its_bytes() {
        let mut sb = Sandbox::load(&wat(ECHO_OK)).expect("loads");
        let out = sb.handle(r#"{"kind":"on-load"}"#).expect("call succeeds");
        assert_eq!(out, r#"{"ok":1}"#);
        assert!(sb.memory_bytes() >= 1024, "guest memory is mapped");
        // Fuel is reloaded for every call, so a second call works identically.
        let again = sb.handle(r#"{"kind":"on-load"}"#).expect("second call");
        assert_eq!(again, r#"{"ok":1}"#);
        assert!(sb.fuel_left().is_some());
    }

    #[test]
    fn an_infinite_loop_dies_on_fuel_instead_of_hanging() {
        let infinite = r#"
            (module
              (memory (export "memory") 1)
              (func (export "cc_alloc") (param i32) (result i32) (i32.const 512))
              (func (export "cc_handle") (param i32 i32) (result i64)
                (loop $spin (br $spin))
                i64.const 0))
        "#;
        let mut sb = Sandbox::load(&wat(infinite)).expect("loads");
        let err = sb.handle("{}").unwrap_err();
        assert!(err.contains("fuel budget"), "got: {err}");
        // The host survived and the store is still usable for a fresh budget.
        assert!(sb.handle("{}").is_err(), "still refusing to spin");
    }

    #[test]
    fn host_imports_are_refused_before_instantiation() {
        let with_import = r#"
            (module
              (import "host" "storage_get" (func (param i32) (result i32)))
              (memory (export "memory") 1)
              (func (export "cc_alloc") (param i32) (result i32) (i32.const 0))
              (func (export "cc_handle") (param i32 i32) (result i64) (i64.const 0)))
        "#;
        let err = Sandbox::load(&wat(with_import)).unwrap_err();
        assert!(err.contains("imports host functions"), "got: {err}");
        assert!(err.contains("host::storage_get"), "names the offending import: {err}");
    }

    #[test]
    fn memory_over_the_ceiling_fails_to_instantiate() {
        // 400 pages = 25.6 MiB, past the 16 MiB cap.
        let big = r#"
            (module
              (memory (export "memory") 400)
              (func (export "cc_alloc") (param i32) (result i32) (i32.const 0))
              (func (export "cc_handle") (param i32 i32) (result i64) (i64.const 0)))
        "#;
        let err = Sandbox::load(&wat(big)).unwrap_err();
        assert!(err.contains("instantiation failed"), "got: {err}");
    }

    #[test]
    fn missing_abi_exports_are_reported_at_load() {
        let no_handle = r#"
            (module
              (memory (export "memory") 1)
              (func (export "cc_alloc") (param i32) (result i32) (i32.const 0)))
        "#;
        let err = Sandbox::load(&wat(no_handle)).unwrap_err();
        assert!(err.contains("cc_handle"), "got: {err}");

        let no_memory = r#"
            (module
              (func (export "cc_alloc") (param i32) (result i32) (i32.const 0))
              (func (export "cc_handle") (param i32 i32) (result i64) (i64.const 0)))
        "#;
        let err = Sandbox::load(&wat(no_memory)).unwrap_err();
        assert!(err.contains("linear `memory`"), "got: {err}");
    }

    #[test]
    fn oversized_module_and_oversized_input_are_refused() {
        let junk = vec![0u8; MAX_MODULE_BYTES + 1];
        let err = Sandbox::load(&junk).unwrap_err();
        assert!(err.contains("over the"), "got: {err}");

        let mut sb = Sandbox::load(&wat(ECHO_OK)).expect("loads");
        let big = "x".repeat(MAX_INPUT + 1);
        let err = sb.handle(&big).unwrap_err();
        assert!(err.contains("over the"), "got: {err}");
    }

    #[test]
    fn a_guest_pointer_outside_its_memory_is_rejected() {
        // Claims a 64 KiB result starting at 63 KiB — runs off the end.
        let liar = r#"
            (module
              (memory (export "memory") 1)
              (func (export "cc_alloc") (param i32) (result i32) (i32.const 0))
              (func (export "cc_handle") (param i32 i32) (result i64)
                (i64.or (i64.shl (i64.const 64512) (i64.const 32)) (i64.const 65535))
              )
            )
        "#;
        let mut sb = Sandbox::load(&wat(liar)).expect("loads");
        let err = sb.handle("{}").unwrap_err();
        assert!(err.contains("past the"), "got: {err}");
    }
}
